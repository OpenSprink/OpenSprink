//! Round-trip tests for the `.SPR` export ([`super::spr`]).
//!
//! Every test builds a **synthetic** [`Network`] (never a real project), then
//!
//! 1. [`network_to_spr`] → `spr::write_bytes` → `spr::read_bytes` →
//!    `import::spr::spr_to_project`, and
//! 2. compares the re-imported graph with the input: pipes per role after
//!    merging plain bends, total length per role (± 1 mm per separator),
//!    DN per pipe, sprinkler K-factors and node height differences.
//!
//! The importer's topology notes (`dangling-ref`, `junction-mismatch`,
//! `ref-mismatch-element-vs-segment`, `role-code-stream-mismatch`) and
//! `Network::validate` errors must stay empty.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use spri_model::{
    Emitter, EmitterId, EmitterKind, KFactor, Length, Network, Node, NodeId, Pipe, PipeId,
    PipeRole, Pressure, Severity, Supply, SupplyId,
};

use super::{network_to_spr, SprExportError};
use crate::import::spr::spr_to_project;
use crate::spr::{read_bytes, write_bytes, SprFile, StreamKind};

// ---------------------------------------------------------------------------
// Synthetic network builder
// ---------------------------------------------------------------------------

/// Small builder so each test reads as the drawn network.
#[derive(Debug, Default)]
struct Builder {
    network: Network,
    serial: usize,
}

impl Builder {
    fn new() -> Self {
        Self::default()
    }

    fn node(&mut self, name: &str, z_m: f64) -> NodeId {
        let id = NodeId::new();
        let mut node = Node::new(id, name);
        node.elevation = Length::from_m(z_m);
        self.network.insert_node(node);
        id
    }

    fn pipe(&mut self, from: NodeId, to: NodeId, role: PipeRole, dn: i32, length_m: f64) -> PipeId {
        self.serial += 1;
        let id = PipeId::new();
        let mut pipe = Pipe::new(
            id,
            format!("{}{}", role.legacy_letter(), self.serial),
            from,
            to,
            role,
        );
        pipe.nominal_dn = dn;
        pipe.inner_diameter =
            Length::from_mm(spri_catalog::seamless_inner_diameter_mm(dn).unwrap_or(0.0));
        pipe.length = Length::from_m(length_m);
        self.network.insert_pipe(pipe);
        id
    }

    fn sprinkler(&mut self, node: NodeId, k: f64) -> EmitterId {
        self.serial += 1;
        let id = EmitterId::new();
        let mut emitter = Emitter::new(
            id,
            format!("S{}", self.serial),
            EmitterKind::Sprinkler,
            node,
        );
        emitter.k_factor = KFactor::from_l_min_bar(k, 0.5);
        emitter.min_pressure = Some(Pressure::from_bar(0.5));
        self.network.insert_emitter(emitter);
        id
    }

    fn supply(&mut self, node: NodeId) {
        let mut supply = Supply::new(SupplyId::new(), "E0", node);
        supply.kind = spri_model::SupplyKind::FixedPressure(Pressure::from_bar(4.0));
        self.network.insert_supply(supply);
    }

    fn finish(self) -> Network {
        self.network
    }
}

/// One merged pipe run (a `CSubRohr`): plain bends are folded in.
#[derive(Debug, Clone, PartialEq)]
struct Segment {
    role: PipeRole,
    dn: i32,
    length_m: f64,
    dz_m: f64,
}

/// Height the exporter stores (`position[2]` first, else `elevation`).
fn elevation(network: &Network, node: NodeId) -> f64 {
    let node = &network.nodes[&node];
    node.position
        .map(|p| p[2])
        .unwrap_or_else(|| node.elevation.m())
}

/// Split the network into the segments the exporter writes, oriented from the
/// supply: a node with exactly one child pipe of the same role and DN is a
/// plain bend and does not start a new segment (the same
/// `significant` rule as `export::spr::network_to_spr`).
fn tree_segments(network: &Network) -> Vec<Segment> {
    let Some(supply) = network.supplies.values().next() else {
        return Vec::new();
    };
    let root = supply.node;

    let mut adjacency: HashMap<NodeId, Vec<(PipeId, NodeId)>> = HashMap::new();
    for (id, pipe) in &network.pipes {
        adjacency.entry(pipe.from).or_default().push((*id, pipe.to));
        adjacency.entry(pipe.to).or_default().push((*id, pipe.from));
    }
    let emitter_nodes: HashSet<NodeId> = network
        .emitters
        .values()
        .map(|emitter| emitter.node)
        .collect();

    let mut children: HashMap<NodeId, Vec<(PipeId, NodeId)>> = HashMap::new();
    let mut parent_pipe: HashMap<NodeId, PipeId> = HashMap::new();
    let mut order: Vec<(NodeId, PipeId, NodeId)> = Vec::new();
    let mut visited: HashSet<NodeId> = HashSet::from([root]);
    let mut queue = VecDeque::from([root]);
    while let Some(node) = queue.pop_front() {
        for (pipe, other) in adjacency.get(&node).cloned().unwrap_or_default() {
            if !visited.insert(other) {
                continue;
            }
            children.entry(node).or_default().push((pipe, other));
            parent_pipe.insert(other, pipe);
            order.push((node, pipe, other));
            queue.push_back(other);
        }
    }

    let significant = |node: NodeId, incoming: PipeId| -> bool {
        if node == root || emitter_nodes.contains(&node) {
            return true;
        }
        match children.get(&node).map(Vec::as_slice) {
            Some([(next, _)]) => {
                let a = &network.pipes[&incoming];
                let b = &network.pipes[next];
                a.role != b.role || a.nominal_dn != b.nominal_dn
            }
            _ => true,
        }
    };

    let mut segment_of_pipe: HashMap<PipeId, usize> = HashMap::new();
    let mut segments: Vec<Segment> = Vec::new();
    for (node, pipe_id, next) in order {
        let pipe = &network.pipes[&pipe_id];
        let starts_segment = node == root || significant(node, parent_pipe[&node]);
        let dz = elevation(network, next) - elevation(network, node);
        if starts_segment {
            segment_of_pipe.insert(pipe_id, segments.len());
            segments.push(Segment {
                role: pipe.role,
                dn: pipe.nominal_dn,
                length_m: pipe.length.m(),
                dz_m: dz,
            });
        } else {
            let parent = parent_pipe[&node];
            let index = *segment_of_pipe
                .get(&parent)
                .expect("a continued pipe has a parent segment");
            let segment = &mut segments[index];
            segment.length_m += pipe.length.m();
            segment.dz_m += dz;
            segment_of_pipe.insert(pipe_id, index);
        }
    }
    segments
}

fn is_separator(length_m: f64) -> bool {
    (length_m - 0.001).abs() < 1e-9
}

/// The extra 1 mm separator segments the exporter wrote, per role.
fn exported_separators(file: &SprFile) -> HashMap<PipeRole, usize> {
    let mut out: HashMap<PipeRole, usize> = HashMap::new();
    let project = file.projects.first().expect("one project");
    for stream in &project.streams {
        if let StreamKind::PipeList(list) = &stream.kind {
            for pipe in &list.pipes {
                for segment in &pipe.sub_pipes {
                    if is_separator(segment.length_m) {
                        *out.entry(PipeRole::from_legacy_code(pipe.role_code))
                            .or_insert(0) += 1;
                    }
                }
            }
        }
    }
    out
}

fn sorted_f64(values: impl IntoIterator<Item = f64>) -> Vec<f64> {
    let mut values: Vec<f64> = values.into_iter().collect();
    values.sort_by(f64::total_cmp);
    values
}

/// Export, encode, decode, import and compare with `network`.
fn assert_round_trip(name: &str, network: &Network) {
    let export = network_to_spr(network, name).expect("export");
    let bytes = write_bytes(&export.file).expect("encode");
    let decoded = read_bytes(&bytes).expect("decode");
    let imported = spr_to_project(&decoded, 0).expect("import");

    // 1. No topology notes, no validation errors.
    const TOPOLOGY: [&str; 4] = [
        "dangling-ref",
        "junction-mismatch",
        "ref-mismatch-element-vs-segment",
        "role-code-stream-mismatch",
    ];
    for note in &imported.report.notes {
        assert!(
            !TOPOLOGY.contains(&note.code),
            "{name}: import topology note {note:?}"
        );
    }
    let errors: Vec<_> = imported
        .project
        .validate()
        .into_iter()
        .filter(|issue| issue.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{name}: validation errors {errors:?}");

    // 2. Segments per role after merging plain bends. The imported graph has
    //    one extra 1 mm separator segment per item that shared a node.
    let input = tree_segments(network);
    let mut actual = tree_segments(&imported.project.network);
    let separators = exported_separators(&decoded);
    let mut seen_separators: HashMap<PipeRole, usize> = HashMap::new();
    actual.retain(|segment| {
        if is_separator(segment.length_m) {
            *seen_separators.entry(segment.role).or_insert(0) += 1;
            false
        } else {
            true
        }
    });
    assert_eq!(
        seen_separators, separators,
        "{name}: separator segments in the re-import differ from the written file"
    );
    assert_eq!(
        input.len(),
        actual.len(),
        "{name}: segment count after merging plain bends (input {input:?}, imported {actual:?})"
    );

    let key = |segment: &Segment| {
        (
            segment.role.legacy_code(),
            segment.dn,
            (segment.length_m * 1e6).round() as i64,
            (segment.dz_m * 1e6).round() as i64,
        )
    };
    let mut expected: Vec<_> = input.iter().collect();
    let mut got: Vec<_> = actual.iter().collect();
    expected.sort_by_key(|segment| key(segment));
    got.sort_by_key(|segment| key(segment));
    for (expected, got) in expected.iter().zip(&got) {
        assert_eq!(expected.role, got.role, "{name}: segment role");
        assert_eq!(expected.dn, got.dn, "{name}: segment DN");
        assert_eq!(
            (expected.length_m * 1e6).round() as i64,
            (got.length_m * 1e6).round() as i64,
            "{name}: segment length (expected {expected:?}, got {got:?})"
        );
        assert_eq!(
            (expected.dz_m * 1e6).round() as i64,
            (got.dz_m * 1e6).round() as i64,
            "{name}: segment height difference (expected {expected:?}, got {got:?})"
        );
    }

    // 3. Total pipe length per role = input + 1 mm per separator.
    for role in [
        PipeRole::Strangrohr,
        PipeRole::FallSteigrohr,
        PipeRole::Verteilerleitung,
        PipeRole::Hauptverteilerleitung,
        PipeRole::Zuleitung,
    ] {
        let input_length: f64 = network
            .pipes
            .values()
            .filter(|pipe| pipe.role == role)
            .map(|pipe| pipe.length.m())
            .sum();
        let imported_length: f64 = imported
            .project
            .network
            .pipes
            .values()
            .filter(|pipe| pipe.role == role)
            .map(|pipe| pipe.length.m())
            .sum();
        let separator_length = 0.001
            * exported_separators(&decoded)
                .get(&role)
                .copied()
                .unwrap_or(0) as f64;
        assert!(
            (imported_length - input_length - separator_length).abs() <= 2e-6,
            "{name}: {role:?} total length: input {input_length}, imported {imported_length}, \
             separators {separator_length}"
        );
    }

    // 4. Sprinklers: count and K-factors.
    assert_eq!(
        network.emitters.len(),
        imported.project.network.emitters.len(),
        "{name}: sprinkler count"
    );
    assert_eq!(
        sorted_f64(network.emitters.values().map(|e| e.k_factor.l_min_bar())),
        sorted_f64(
            imported
                .project
                .network
                .emitters
                .values()
                .map(|e| e.k_factor.l_min_bar())
        ),
        "{name}: sprinkler K-factors"
    );
    assert_eq!(
        sorted_f64(
            network
                .emitters
                .values()
                .map(|e| { e.min_pressure.map(|pressure| pressure.bar()).unwrap_or(0.5) })
        ),
        sorted_f64(
            imported
                .project
                .network
                .emitters
                .values()
                .map(|e| { e.min_pressure.map(|pressure| pressure.bar()).unwrap_or(0.5) })
        ),
        "{name}: sprinkler minimum pressures"
    );

    // 5. Node height offsets from the supply (separators duplicate a node, so
    //    compare the distinct set).
    let input_supply = network.supplies.values().next().expect("supply").node;
    let imported_supply = imported
        .project
        .network
        .supplies
        .values()
        .next()
        .expect("imported supply")
        .node;
    let input_z = elevation(network, input_supply);
    let imported_z = elevation(&imported.project.network, imported_supply);
    let offsets = |network: &Network, base: f64| -> BTreeSet<i64> {
        network
            .nodes
            .values()
            .map(|node| {
                let z = node
                    .position
                    .map(|p| p[2])
                    .unwrap_or_else(|| node.elevation.m());
                ((z - base) * 1e6).round() as i64
            })
            .collect()
    };
    assert_eq!(
        offsets(network, input_z),
        offsets(&imported.project.network, imported_z),
        "{name}: node height offsets"
    );
}

// ---------------------------------------------------------------------------
// Network fixtures
// ---------------------------------------------------------------------------

/// Append `count` sprinkler nodes along one branch line.
fn add_branch(
    builder: &mut Builder,
    from: NodeId,
    prefix: &str,
    count: usize,
    dn: i32,
    length_m: f64,
    height_m: f64,
) -> NodeId {
    let mut previous = from;
    for index in 0..count {
        let node = builder.node(&format!("{prefix}{}", index + 1), height_m);
        builder.pipe(previous, node, PipeRole::Strangrohr, dn, length_m);
        builder.sprinkler(node, 80.0);
        previous = node;
    }
    previous
}

/// (a) supply → Z → R with 3 sprinklers, flat.
fn network_a() -> Network {
    let mut builder = Builder::new();
    let source = builder.node("E0", 0.0);
    let z1 = builder.node("Z1", 0.0);
    builder.pipe(source, z1, PipeRole::Zuleitung, 50, 5.0);
    add_branch(&mut builder, z1, "A", 3, 32, 3.0, 0.0);
    builder.supply(source);
    builder.finish()
}

/// (b) supply → Z → H → V, three R branches with 4 sprinklers each, one
/// sprinkler at the tee node V1 and a cross at V2 (two branches from one node).
fn network_b() -> Network {
    let mut builder = Builder::new();
    let source = builder.node("E0", 0.0);
    let z1 = builder.node("Z1", 0.0);
    let h1 = builder.node("H1", 0.0);
    let v1 = builder.node("V1", 0.0);
    let v2 = builder.node("V2", 0.0);
    builder.pipe(source, z1, PipeRole::Zuleitung, 50, 5.0);
    builder.pipe(z1, h1, PipeRole::Hauptverteilerleitung, 50, 5.0);
    builder.pipe(h1, v1, PipeRole::Verteilerleitung, 40, 3.0);
    builder.pipe(v1, v2, PipeRole::Verteilerleitung, 40, 3.0);

    // Sprinkler at the tee node V1, then three more along branch A.
    builder.sprinkler(v1, 80.0);
    add_branch(&mut builder, v1, "A", 3, 25, 3.0, 0.0);
    // Branch B and the second arm C of the cross at V2.
    add_branch(&mut builder, v2, "B", 4, 25, 3.0, 0.0);
    add_branch(&mut builder, v2, "C", 4, 25, 3.0, 0.0);

    builder.supply(source);
    builder.finish()
}

/// (c) risers/drops (F), height differences and a DN change at a plain bend.
fn network_c() -> Network {
    let mut builder = Builder::new();
    let source = builder.node("E0", 0.0);
    let z1 = builder.node("Z1", 0.0);
    let f1 = builder.node("F1", 3.0);
    let h1 = builder.node("H1", 3.0);
    let v1 = builder.node("V1", 3.0);
    let v2 = builder.node("V2", 3.0);
    builder.pipe(source, z1, PipeRole::Zuleitung, 50, 5.0);
    builder.pipe(z1, f1, PipeRole::FallSteigrohr, 50, 4.0);
    builder.pipe(f1, h1, PipeRole::Hauptverteilerleitung, 50, 6.0);
    builder.pipe(h1, v1, PipeRole::Verteilerleitung, 40, 3.0);
    builder.pipe(v1, v2, PipeRole::Verteilerleitung, 40, 3.0);

    // Branch A: one sprinkler at the tee V1, then A1, a plain DN change at A2
    // (DN 25 → 32), then A3 and A4.
    builder.sprinkler(v1, 80.0);
    let a1 = builder.node("A1", 3.2);
    let a2 = builder.node("A2", 2.8);
    let a3 = builder.node("A3", 2.8);
    let a4 = builder.node("A4", 2.4);
    builder.pipe(v1, a1, PipeRole::Strangrohr, 25, 2.0);
    builder.pipe(a1, a2, PipeRole::Strangrohr, 25, 2.0);
    builder.pipe(a2, a3, PipeRole::Strangrohr, 32, 2.0);
    builder.pipe(a3, a4, PipeRole::Strangrohr, 32, 2.0);
    builder.sprinkler(a1, 80.0);
    builder.sprinkler(a3, 115.0);
    builder.sprinkler(a4, 115.0);

    // Branch B: riser F from V2 up to F2, then four sprinklers.
    let f2 = builder.node("F2", 4.5);
    builder.pipe(v2, f2, PipeRole::FallSteigrohr, 40, 1.5);
    add_branch(&mut builder, f2, "B", 4, 32, 3.0, 4.5);

    // Branch C: four sprinklers with a drop F from C1 down to F3.
    let c1 = builder.node("C1", 3.0);
    let f3 = builder.node("F3", 2.0);
    let c2 = builder.node("C2", 2.0);
    let c3 = builder.node("C3", 2.0);
    let c4 = builder.node("C4", 2.0);
    builder.pipe(v2, c1, PipeRole::Strangrohr, 25, 2.0);
    builder.pipe(c1, f3, PipeRole::FallSteigrohr, 25, 1.0);
    builder.pipe(f3, c2, PipeRole::Strangrohr, 25, 2.0);
    builder.pipe(c2, c3, PipeRole::Strangrohr, 25, 2.0);
    builder.pipe(c3, c4, PipeRole::Strangrohr, 25, 2.0);
    builder.sprinkler(c1, 80.0);
    builder.sprinkler(c2, 80.0);
    builder.sprinkler(c3, 80.0);
    builder.sprinkler(c4, 80.0);

    builder.supply(source);
    builder.finish()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// Writes the two synthetic check files to a scratch directory. Ignored so a
/// normal test run does not touch the repository; run with
/// `cargo test -p spri-io write_export_check -- --ignored`.
#[test]
#[ignore = "writes synthetic .SPR files for a manual check"]
fn write_winsprink_check_files() {
    let dir = std::env::temp_dir().join("spri-spr-export-check");
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    for (name, network) in [("w9-a", network_a()), ("w9-b", network_b())] {
        let export = network_to_spr(&network, name).expect("export");
        let path = dir.join(format!("{name}.SPR"));
        crate::spr::write(&path, &export.file).expect("write .SPR");
        println!("wrote {} ({:?})", path.display(), export.notes);
    }
}

#[test]
fn supply_branch_three_sprinklers_round_trip() {
    assert_round_trip("a", &network_a());
}

#[test]
fn tee_separator_and_cross_round_trip() {
    assert_round_trip("b", &network_b());
}

#[test]
fn risers_drops_and_dn_change_round_trip() {
    assert_round_trip("c", &network_c());
}

#[test]
fn a_closed_loop_round_trips_as_a_mesh() {
    let mut builder = Builder::new();
    let source = builder.node("E0", 0.0);
    let z1 = builder.node("Z1", 0.0);
    let r1 = builder.node("R1", 0.0);
    let r2 = builder.node("R2", 0.0);
    builder.pipe(source, z1, PipeRole::Zuleitung, 50, 5.0);
    builder.pipe(z1, r1, PipeRole::Strangrohr, 32, 3.0);
    builder.pipe(r1, r2, PipeRole::Strangrohr, 32, 3.0);
    builder.pipe(r2, z1, PipeRole::Strangrohr, 32, 3.0);
    builder.sprinkler(r1, 80.0);
    builder.sprinkler(r2, 80.0);
    builder.supply(source);
    let network = builder.finish();

    // A grid cell / ring is written as an element graph (the format solves
    // meshes): the importer must get the same loop back.
    let export = network_to_spr(&network, "loop").expect("looped export");
    assert!(
        export.notes.iter().any(|note| note.contains("loop")),
        "{:?}",
        export.notes
    );
    let decoded = read_bytes(&write_bytes(&export.file).expect("encode")).expect("decode");
    let imported = spr_to_project(&decoded, 0).expect("import");
    for note in &imported.report.notes {
        assert!(
            ![
                "dangling-ref",
                "junction-mismatch",
                "ref-mismatch-element-vs-segment"
            ]
            .contains(&note.code),
            "import topology note {note:?}"
        );
    }
    let real: Vec<_> = imported
        .project
        .network
        .pipes
        .values()
        .filter(|pipe| !is_separator(pipe.length.m()))
        .collect();
    let total: f64 = real.iter().map(|pipe| pipe.length.m()).sum();
    assert!((total - 14.0).abs() < 1e-6, "total length {total}");
    assert_eq!(imported.project.network.emitters.len(), 2);
    let net = &imported.project.network;
    let cycles = net.pipes.len() as i64 - net.nodes.len() as i64 + 1;
    assert_eq!(cycles, 1, "one independent loop after the round trip");
}

#[test]
fn a_network_without_a_supply_is_refused() {
    let mut builder = Builder::new();
    let a = builder.node("A", 0.0);
    let b = builder.node("B", 0.0);
    builder.pipe(a, b, PipeRole::Strangrohr, 32, 3.0);
    builder.sprinkler(b, 80.0);
    let network = builder.finish();

    assert!(matches!(
        network_to_spr(&network, "no supply"),
        Err(SprExportError::NoSupply)
    ));
}

#[test]
fn a_dn_outside_the_winsprink_ladder_is_refused() {
    let mut builder = Builder::new();
    let source = builder.node("E0", 0.0);
    let r1 = builder.node("R1", 0.0);
    builder.pipe(source, r1, PipeRole::Strangrohr, 33, 3.0);
    builder.sprinkler(r1, 80.0);
    builder.supply(source);
    let network = builder.finish();

    assert!(matches!(
        network_to_spr(&network, "dn"),
        Err(SprExportError::UnknownDn(33))
    ));
}

/// Flags of every exported segment, in file order.
fn design_area_flags(file: &SprFile) -> Vec<i32> {
    let mut flags = Vec::new();
    for project in &file.projects {
        for stream in &project.streams {
            if let StreamKind::PipeList(list) = &stream.kind {
                for pipe in &list.pipes {
                    flags.extend(pipe.sub_pipes.iter().map(|s| s.unknown_flag_0x8c));
                }
            }
        }
    }
    flags
}

/// A design area (Wirkfläche) is needed to calculate: the segment ending at
/// each flowing sprinkler carries a flag and the project data the count.
#[test]
fn flowing_sprinklers_form_the_winsprink_design_area() {
    let network = network_a();
    let all: BTreeSet<_> = network.emitters.keys().copied().collect();
    let export = super::network_to_spr_with_area(&network, "a", &all).expect("export");
    let flags = design_area_flags(&export.file);
    assert_eq!(flags.iter().filter(|f| **f == 1).count(), 3, "{flags:?}");
    let file = read_bytes(&write_bytes(&export.file).expect("encode")).expect("decode");
    let counts: Vec<_> = file.projects[0]
        .streams
        .iter()
        .filter_map(|stream| match &stream.kind {
            StreamKind::Projektdaten(data) => Some((
                data.proj.unknown_obj_0xa8,
                data.tail.as_ref().map(|t| t.unknown_obj_0x179c),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(counts, vec![(Some(3), Some(3))]);

    // The same flags as a file saved after marking the three sprinklers.
    let saved = std::env::temp_dir().join("spri-spr-export-check/w9-a.SPR");
    if let Ok(bytes) = std::fs::read(&saved) {
        let saved = read_bytes(&bytes).expect("decode saved file");
        assert_eq!(
            design_area_flags(&saved),
            flags,
            "flags as a saved file stores them"
        );
    }

    // Without a design area nothing is flagged and the notes say so.
    let none = super::network_to_spr_with_area(&network, "a", &BTreeSet::new()).expect("export");
    assert!(design_area_flags(&none.file).iter().all(|f| *f == 0));
    assert!(none.notes.iter().any(|note| note.contains("design area")));
}

/// A pipe stub without a sprinkler carries no flow and is left out:
/// The format rejects an element naming itself at an open end (error 103).
/// No exported element may name itself.
#[test]
fn dead_end_stubs_are_left_out_and_nothing_names_itself() {
    let mut builder = Builder::new();
    let source = builder.node("E0", 0.0);
    let z1 = builder.node("Z1", 0.0);
    builder.pipe(source, z1, PipeRole::Zuleitung, 50, 5.0);
    add_branch(&mut builder, z1, "A", 3, 32, 3.0, 0.0);
    let stub = builder.node("stub", 0.0);
    builder.pipe(z1, stub, PipeRole::Strangrohr, 80, 1.0);
    builder.supply(source);
    let network = builder.finish();
    let export = network_to_spr(&network, "stub").expect("export");
    assert!(
        export.notes.iter().any(|note| note.contains("dead-end")),
        "{:?}",
        export.notes
    );
    for project in &export.file.projects {
        for stream in &project.streams {
            if let StreamKind::PipeList(list) = &stream.kind {
                for pipe in &list.pipes {
                    for end in [&pipe.ref_from, &pipe.ref_to] {
                        assert_ne!(end.element_name, pipe.element_name, "names itself");
                    }
                    assert!(pipe.sub_pipes.iter().all(|s| s.dn != 80), "stub exported");
                }
            }
        }
    }
}

/// A ring whose loop-closing pipe starts at a plain node, where a dead-end drop
/// without a sprinkler was left out: no boundary may name its own element
/// (WinSprink error 103 "Verbindung von R 1 nach R 1 fehlt").
#[test]
fn a_loop_starting_where_a_stub_was_left_out_names_no_element_itself() {
    let mut builder = Builder::new();
    let source = builder.node("E0", 0.0);
    let z1 = builder.node("Z1", 0.0);
    let a = builder.node("A", 0.0);
    let b = builder.node("B", 0.0);
    let c = builder.node("C", 0.0);
    let d = builder.node("D", 0.0);
    let stub = builder.node("stub", -0.5);
    builder.pipe(source, z1, PipeRole::Zuleitung, 50, 5.0);
    builder.pipe(z1, a, PipeRole::Strangrohr, 32, 3.0);
    builder.pipe(z1, d, PipeRole::Strangrohr, 32, 3.0);
    builder.pipe(a, b, PipeRole::Strangrohr, 32, 3.0);
    builder.pipe(d, c, PipeRole::Strangrohr, 32, 3.0);
    // Closes the ring from the plain node B.
    builder.pipe(b, c, PipeRole::Strangrohr, 32, 3.0);
    builder.pipe(b, stub, PipeRole::FallSteigrohr, 25, 0.5);
    for node in [a, c, d] {
        builder.sprinkler(node, 80.0);
    }
    builder.supply(source);
    let network = builder.finish();
    let export = network_to_spr(&network, "ring-stub").expect("export");
    assert!(
        export.notes.iter().any(|note| note.contains("dead-end")),
        "{:?}",
        export.notes
    );
    for project in &export.file.projects {
        for stream in &project.streams {
            if let StreamKind::PipeList(list) = &stream.kind {
                for pipe in &list.pipes {
                    for end in [&pipe.ref_from, &pipe.ref_to] {
                        assert_ne!(end.element_name, pipe.element_name, "element names itself");
                    }
                    for segment in &pipe.sub_pipes {
                        for end in [&segment.ref_from, &segment.ref_to] {
                            assert_ne!(
                                end.element_name, pipe.element_name,
                                "segment {} of {} names its own element",
                                segment.segment_index, pipe.element_name
                            );
                        }
                    }
                }
            }
        }
    }
    let decoded = read_bytes(&write_bytes(&export.file).expect("encode")).expect("decode");
    let imported = spr_to_project(&decoded, 0).expect("import");
    let net = &imported.project.network;
    let cycles = net.pipes.len() as i64 - net.nodes.len() as i64 + 1;
    assert_eq!(cycles, 1, "the ring survives the round trip");
}

/// The sprinkler connection (arm-over length/DN) is kept on the sprinkler type
/// and inline valves are counted on the segment through their node (missing,
/// they cost +0.30 / +0.04 bar on one real network).
#[test]
fn arm_overs_and_valves_are_exported() {
    let mut network = network_a();
    for emitter in network.emitters.values_mut() {
        emitter.connection = Some(spri_model::EmitterConnection {
            equivalent_length_m: 3.0,
            nominal_dn: 32,
            c_factor: None,
            height_m: 0.0,
            elbow_count: 0,
            series: None,
        });
    }
    let z1 = network
        .pipes
        .values()
        .find(|pipe| pipe.role == PipeRole::Zuleitung)
        .expect("feed")
        .to;
    let mut gate = spri_model::Valve::new(
        spri_model::ValveId::new(),
        "V1",
        spri_model::ValveKind::Gate,
    );
    gate.from = Some(z1);
    gate.to = Some(z1);
    let mut alarm = spri_model::Valve::new(
        spri_model::ValveId::new(),
        "V2",
        spri_model::ValveKind::WetAlarm,
    );
    alarm.from = Some(z1);
    network.valves.insert(gate.id, gate);
    network.valves.insert(alarm.id, alarm);

    let export = network_to_spr(&network, "arm").expect("export");
    let mut types = Vec::new();
    let (mut gates, mut alarms) = (0, 0);
    for stream in &export.file.projects[0].streams {
        match &stream.kind {
            StreamKind::Sprinkler(list) => types.extend(
                list.records
                    .iter()
                    .map(|r| (r.unknown_d1, r.unknown_obj_0x88)),
            ),
            StreamKind::PipeList(list) => {
                for segment in list.pipes.iter().flat_map(|p| &p.sub_pipes) {
                    gates += segment.gate_valve_count;
                    alarms += segment.valve_count;
                }
            }
            _ => {}
        }
    }
    assert_eq!(types, vec![(3.0, 32)]);
    assert_eq!((gates, alarms), (1, 1), "each valve counted once");
}

/// Several design areas: each sprinkler's segment carries its Wirkfläche
/// number, `Stempelfeld` selects the calculated one and the counts are that
/// area's.
#[test]
fn several_wirkflaechen_carry_their_numbers() {
    let network = network_b();
    let ids: Vec<_> = network.emitters.keys().copied().collect();
    let areas: std::collections::BTreeMap<_, _> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| (*id, if i < 5 { 2 } else { 4 }))
        .collect();
    let export = super::network_to_spr_with_areas(&network, "areas", &areas, 4).expect("export");
    let flags = design_area_flags(&export.file);
    assert_eq!(flags.iter().filter(|f| **f == 2).count(), 5, "{flags:?}");
    assert_eq!(
        flags.iter().filter(|f| **f == 4).count(),
        ids.len() - 5,
        "{flags:?}"
    );
    let mut selector = None;
    let mut count = None;
    for stream in &export.file.projects[0].streams {
        match &stream.kind {
            StreamKind::Stempelfeld(anlage) => selector = Some(anlage.unknown_obj_0xc8),
            StreamKind::Projektdaten(data) => count = data.proj.unknown_obj_0xa8,
            _ => {}
        }
    }
    assert_eq!(selector, Some(4));
    assert_eq!(count, Some((ids.len() - 5) as i32));
}

// ---------------------------------------------------------------------------
// Calculation mode in the stamp sheet
// ---------------------------------------------------------------------------

/// `(Arbeitsweise index, flag, prescribed supply pressure)` of an export.
fn stamp_sheet(export: &super::SprExport) -> (i32, i32, f64) {
    for stream in &export.file.projects[0].streams {
        if let StreamKind::Stempelfeld(anlage) = &stream.kind {
            return (
                anlage.unknown_obj_0xc0,
                anlage.unknown_obj_0xc4,
                anlage.unknown_double_0x58,
            );
        }
    }
    panic!("the export has no Stempelfeld");
}

/// One branch off a feed: enough for a well-formed file.
fn tiny_tree() -> Network {
    let mut builder = Builder::new();
    let supply = builder.node("E0", 0.0);
    let head = builder.node("K1", 0.0);
    let end = builder.node("K2", 0.0);
    builder.pipe(supply, head, PipeRole::Zuleitung, 80, 5.0);
    builder.pipe(head, end, PipeRole::Strangrohr, 32, 6.0);
    builder.sprinkler(end, 80.0);
    builder.supply(supply);
    builder.finish()
}

#[test]
fn stamp_sheet_carries_the_calculation_mode_and_the_given_pressure() {
    let network = tiny_tree();
    let required = network_to_spr(&network, "required").expect("export");
    assert_eq!(
        stamp_sheet(&required),
        (2, 1, 5.0),
        "the two-pass mode keeps the format's default 2/1 and the 5.0 bar starting pressure"
    );

    let given = super::network_to_spr_with_areas_and_calculation(
        &network,
        "given",
        &BTreeMap::new(),
        1,
        super::SprCalculation::GivenSupply { pressure_bar: 3.25 },
    )
    .expect("export");
    // No sprinkler is in a design area in this call; the mode is what matters.
    assert_eq!(
        stamp_sheet(&given),
        (0, 0, 3.25),
        "the given-supply mode writes index 0 and the prescribed pressure"
    );
}
