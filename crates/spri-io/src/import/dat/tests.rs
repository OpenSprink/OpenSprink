//! Unit tests (synthetic sets) and env-gated tests over real exchange sets for
//! `sprink_dat_to_project` / `wasser_to_results`.
//!
//! The real-file tests read the exchange sets from the configured test
//! directory and are skipped with a message when it is unset; no input content
//! is stored in the repository (only documented counts are asserted).

use super::*;

use crate::dat::{KeyNode, Line17, Line27, Record, RegularRole};
use spri_model::network::{Node, Pipe};
use spri_model::Severity as IssueSeverity;

// ---------------------------------------------------------------------------
// Synthetic fixtures
// ---------------------------------------------------------------------------

fn pipe_record(
    kind: PipeKind,
    start: i32,
    end: i32,
    dn: i32,
    len3d_m: f64,
    nummer: i32,
    unter: i32,
) -> PipeRecord {
    PipeRecord {
        start_node: start,
        end_node: end,
        water_l_min: None,
        c_value: 120.0,
        z_end_m: 0.0,
        fitting_packed1: 0,
        fitting_packed2: 0,
        dn,
        sprinkler_marker: false,
        len3d_m,
        kind,
        nummer,
        unter_nummer: unter,
        total_len_m: 0.0,
        fitting_type_id: 0,
    }
}

fn sprinkler_record(
    node: i32,
    id: i32,
    flow_l_min: f64,
    k: f64,
    mindestdruck: f64,
) -> SprinklerRecord {
    SprinklerRecord {
        node,
        internal_id: id,
        nummer: 1,
        flow_l_min,
        k_factor: k,
        mindestdruck_bar: mindestdruck,
        lechler: false,
        dn_zuleitung: 20,
        curve_name: String::new(),
    }
}

/// A `Sprink.dat` that parses to an empty skeleton (32 header lines, no
/// records) — the base our synthetic set mutates. `ProjectStrings` is not
/// re-exported by `crate::dat`, so the header strings are set field by field
/// on the parsed value instead of constructing the struct.
const MINIMAL_SPRINK: &str = concat!(
    "Version=2.01\r\n",
    // Lines 2–16: the 15 project strings (empty here).
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    "\r\n",
    // Line 17: 6 fields, 35 characters.
    "    0    0    0    0    0     0.000\r\n",
    // Lines 18–26: nine Regelschutz rows (zeros).
    "       0.000       0.000       0.000       0.000       0.000\r\n",
    "       0.000       0.000       0.000       0.000       0.000\r\n",
    "       0.000       0.000       0.000       0.000       0.000\r\n",
    "       0.000       0.000       0.000       0.000       0.000\r\n",
    "    0    0    0    0    0\r\n",
    "    0    0    0    0    0\r\n",
    "    0    0    0    0    0\r\n",
    "    0    0    0    0    0\r\n",
    "       0.000       0.000       0.000       0.000       0.000\r\n",
    // Line 27: 8 fields, 50 characters.
    "    1    2    0    1    1    0     0.000     0.000\r\n",
    // Line 28 (key node): 5 fields, 30 characters → older variant.
    "    1    1    0     6.000    0\r\n",
    // Line 29 (gitter) and lines 30–32 (three empty lines).
    "\r\n\r\n\r\n\r\n",
);

/// A tiny two-branch network:
///
/// ```text
///  1 --R 1-1--> 2 --V 1-1--> 3        (format-D duplicate 3→2 in between)
///               |            |
///             stub(2→4)    stub(3→5)
///               |            |
///             S5001        S5002 (Lechler)
/// ```
///
/// Supply (key node) at node 1, 6 bar; branch record carries the `*` marker.
fn synthetic_sprink() -> SprinkDat {
    let mut branch = pipe_record(PipeKind::Branch, 1, 2, 50, 2.5, 1, 1);
    branch.sprinkler_marker = true;
    branch.z_end_m = 1.5;

    let mut distribution = pipe_record(
        PipeKind::Regular(RegularRole::Verteilerleitung),
        2,
        3,
        32,
        3.0,
        1,
        1,
    );
    distribution.z_end_m = 0.0;
    distribution.fitting_packed1 = 201; // cnt3 = 2, cnt2 = 1
    distribution.fitting_packed2 = 30_000; // cnt1 = 3
    distribution.total_len_m = 1.25;

    let mut format_d = pipe_record(PipeKind::Stub, 3, 2, 0, 0.0, 0, 0);
    // Deliberately divergent from the A/C value of node 2 (1.5 m) to pin the
    // precedence rule: the A/C record comes first in file order and wins.
    format_d.z_end_m = 9.9;
    // A second format-D record (reversed duplicate of the branch pipe): it is
    // the *only* record that ends at node 1, so node 1's elevation can come
    // from it alone (the reader keeps one z entry per pipe line, format-D
    // lines included).
    let mut format_d_branch = pipe_record(PipeKind::Stub, 2, 1, 0, 0.0, 0, 0);
    format_d_branch.z_end_m = 3.25;

    let mut s1 = sprinkler_record(2, 5001, -96.0, 80.0, 1.0);
    s1.curve_name = "Typ A".to_string();
    let mut s2 = sprinkler_record(3, 5002, -50.0, 70.0, 0.0);
    s2.lechler = true;

    let mut sprink =
        SprinkDat::parse(MINIMAL_SPRINK.as_bytes()).expect("minimal Sprink.dat parses");
    sprink.project.projektnummer = "P-42".to_string();
    sprink.project.bauvorhaben1 = "BV 1".to_string();
    sprink.project.objekt = "Halle".to_string();
    sprink.project.datum = "01.02.2009".to_string();
    sprink.project.sachbearbeiter = "Prüfer".to_string();
    sprink.project.lagergut = "Bauteile".to_string();
    sprink.project.rohrrauigkeit = "1200".to_string();
    sprink.project.rohre_nach_din = "DIN 2448".to_string();
    sprink.project.sprueh_wasser_bezeichnung = "Wasser".to_string();
    sprink.line17 = Line17 {
        pumpen_kennlinie: 31,
        ..Line17::default()
    };
    sprink.line27 = Line27 {
        conversion_table_id: 2,
        ..Line27::default()
    };
    sprink.key_node = KeyNode::new(1, 1, 6.0);
    sprink.records = vec![
        Record::Pipe(branch),
        Record::Pipe(distribution),
        Record::Pipe(format_d),
        Record::Pipe(format_d_branch),
        Record::Sprinkler(s1),
        Record::Sprinkler(s2),
    ];
    sprink
}

fn synthetic_set() -> SprinkDatSet {
    SprinkDatSet::new(synthetic_sprink()).with_pumpe_akt(PumpeAktDat::Single { grid_id: 31 })
}

fn row(a: i32, b: i32, q: f64, p: f64, dp: f64, v: f64) -> WasserRecord {
    WasserRecord {
        node_a: a,
        node_b: b,
        flow_l_min: q,
        pressure_at_node_b_bar: p,
        pressure_loss_a_to_b_bar: dp,
        velocity_m_s: v,
    }
}

fn has_code(report: &ImportReport, code: &str) -> bool {
    report.notes.iter().any(|note| note.code == code)
}

fn pipe_by_number<'a>(project: &'a Project, number: &str) -> &'a Pipe {
    project
        .network
        .pipes
        .values()
        .find(|pipe| pipe.number == number)
        .unwrap_or_else(|| panic!("no pipe numbered {number}"))
}

fn node_by_number(project: &Project, number: i32) -> &Node {
    let wanted = number.to_string();
    project
        .network
        .nodes
        .values()
        .find(|node| node.number == wanted)
        .unwrap_or_else(|| panic!("no node {number}"))
}

fn assert_no_validation_errors(project: &Project) {
    let errors: Vec<String> = project
        .validate()
        .iter()
        .filter(|issue| issue.severity == IssueSeverity::Error)
        .map(ToString::to_string)
        .collect();
    assert!(errors.is_empty(), "validation errors: {errors:#?}");
}

// ---------------------------------------------------------------------------
// Unit tests: sprink_dat_to_project
// ---------------------------------------------------------------------------

#[test]
fn import_maps_nodes_pipes_lengths_and_diameters() {
    let set = synthetic_set();
    let result = sprink_dat_to_project(&set).expect("import succeeds");
    let project = result.project;

    // Nodes: base 1..3 plus the two appended stub targets 4 and 5.
    assert_eq!(project.network.nodes.len(), 5);

    // Elevation from `z_end` of **every** record, format-D included; first
    // occurrence in file order wins; appended stub nodes inherit their
    // source's z.
    assert_eq!(
        node_by_number(&project, 2).elevation.m(),
        1.5,
        "A/C branch z_end = 1.5 m beats the later divergent format-D value (9.9 m)"
    );
    assert_eq!(
        node_by_number(&project, 1).elevation.m(),
        3.25,
        "node 1 is never an A/C end node — its z comes from the format-D record (2→1)"
    );
    assert_eq!(node_by_number(&project, 4).elevation.m(), 1.5);
    assert_eq!(node_by_number(&project, 5).elevation.m(), 0.0);
    assert!(has_code(&result.report, "elevation-from-format-d"));
    assert!(has_code(&result.report, "node-elevation-conflict"));
    assert!(
        !has_code(&result.report, "node-elevation-missing"),
        "every node has an elevation from some record"
    );

    // Base pipes: designation, role, DN, inner diameter, length split, C.
    let branch = pipe_by_number(&project, "R 1-1");
    assert_eq!(branch.role, PipeRole::Strangrohr);
    assert_eq!(branch.nominal_dn, 50);
    approx::assert_relative_eq!(branch.inner_diameter.m(), 0.053, max_relative = 1e-12);
    approx::assert_relative_eq!(branch.length.m(), 2.5, max_relative = 1e-12);
    approx::assert_relative_eq!(
        branch.extra_equivalent_length.m(),
        0.0,
        max_relative = 1e-12
    );
    assert_eq!(branch.c_factor, Some(120.0));
    // A DAT file names an AEQUIVAL conversion table, not a pipe series; the
    // the old table label was not a catalog variant and warned on every load.
    assert_eq!(branch.material, None);
    assert!(branch.fittings.is_empty());

    let distribution = pipe_by_number(&project, "V 1-1");
    assert_eq!(distribution.role, PipeRole::Verteilerleitung);
    assert_eq!(distribution.nominal_dn, 32);
    approx::assert_relative_eq!(
        distribution.inner_diameter.m(),
        0.0359,
        max_relative = 1e-12
    );
    // Length split: geometric vs. the folded-in extra length of col 84.
    approx::assert_relative_eq!(distribution.length.m(), 3.0, max_relative = 1e-12);
    approx::assert_relative_eq!(
        distribution.extra_equivalent_length.m(),
        1.25,
        max_relative = 1e-12
    );
    // Packed counts → 3× Winkel, 1× Bogen, 2× T-Stück.
    assert_eq!(
        distribution.fittings,
        vec![
            FittingCount::new(FittingKind::Winkel, 3),
            FittingCount::new(FittingKind::Bogen, 1),
            FittingCount::new(FittingKind::TStueck, 2),
        ]
    );

    // The format-D record was skipped (only 2 base + 2 stub pipes exist).
    assert_eq!(
        project.network.pipes.len(),
        4,
        "format-D record must not become a pipe"
    );
    assert!(has_code(&result.report, "format-d-records-skipped"));
}

/// A format-B input: `1 --branch--> 2 --stub--> 3 (sprinkler)`. The stub's
/// `z_end` is the sprinkler node's elevation; its start (tee) node gets the
/// branch's `z_end` (0 m).
fn format_b_set(stub_z_end_m: f64) -> SprinkDatSet {
    let mut branch = pipe_record(PipeKind::Branch, 1, 2, 50, 2.5, 1, 1);
    branch.z_end_m = 0.0;
    branch.sprinkler_marker = true;
    let mut stub = pipe_record(PipeKind::SupplyStub, 2, 3, 20, 0.0, 1, 1);
    stub.z_end_m = stub_z_end_m;
    let sprinkler = sprinkler_record(3, 5001, -96.0, 80.0, 1.0);

    let mut sprink =
        SprinkDat::parse(MINIMAL_SPRINK.as_bytes()).expect("minimal Sprink.dat parses");
    sprink.key_node = KeyNode::new(1, 1, 6.0);
    sprink.records = vec![
        Record::Pipe(branch),
        Record::Pipe(stub),
        Record::Sprinkler(sprinkler),
    ];
    SprinkDatSet::new(sprink)
}

#[test]
fn format_b_stub_keeps_its_geometric_length_and_fitting_counts() {
    // The DAT contract is `L = len3d + col84 + Σ eq(counts)`; the fold must
    // keep all three.
    let mut with_geometry = format_b_set(0.0);
    let mut with_counts = format_b_set(0.0);
    for set in [&mut with_geometry, &mut with_counts] {
        let stub = set
            .sprink
            .records
            .iter_mut()
            .find_map(|record| match record {
                Record::Pipe(pipe) if pipe.kind == PipeKind::SupplyStub => Some(pipe),
                _ => None,
            })
            .expect("stub record");
        stub.len3d_m = 0.5;
        stub.total_len_m = 0.25;
    }
    {
        let stub = with_counts
            .sprink
            .records
            .iter_mut()
            .find_map(|record| match record {
                Record::Pipe(pipe) if pipe.kind == PipeKind::SupplyStub => Some(pipe),
                _ => None,
            })
            .expect("stub record");
        stub.fitting_packed1 = 1; // one 90° bend
    }
    let geometry = sprink_dat_to_project(&with_geometry).expect("import");
    let connection = geometry
        .project
        .network
        .emitters
        .values()
        .next()
        .expect("emitter")
        .connection
        .as_ref()
        .expect("folded connection");
    assert!(
        (connection.equivalent_length_m - 0.75).abs() < 1e-12,
        "len3d 0.5 m + col84 0.25 m survive: {}",
        connection.equivalent_length_m
    );
    assert!(has_code(&geometry.report, "format-b-connection-len3d"));

    let counts = sprink_dat_to_project(&with_counts).expect("import");
    let with_count = counts
        .project
        .network
        .emitters
        .values()
        .next()
        .expect("emitter")
        .connection
        .as_ref()
        .expect("folded connection")
        .equivalent_length_m;
    assert!(
        with_count > connection.equivalent_length_m,
        "the packed fitting count is priced on top: {with_count} m vs {} m",
        connection.equivalent_length_m
    );
}

#[test]
fn format_b_stub_without_any_dn_is_reported_instead_of_silently_dropped() {
    // Neither the stub nor the S record names a DN; the connection cannot be
    // calculated, but the import must say so.
    let mut set = format_b_set(2.5);
    for record in &mut set.sprink.records {
        match record {
            Record::Pipe(pipe) if pipe.kind == PipeKind::SupplyStub => pipe.dn = 0,
            Record::Sprinkler(sprinkler) => sprinkler.dn_zuleitung = 0,
            _ => {}
        }
    }
    let result = sprink_dat_to_project(&set).expect("import");
    let connection = result
        .project
        .network
        .emitters
        .values()
        .next()
        .expect("emitter")
        .connection
        .as_ref()
        .expect("the connection (and its height) is kept");
    assert_eq!(connection.nominal_dn, 0);
    assert!((connection.height_m - 2.5).abs() < 1e-12);
    assert!(has_code(&result.report, "format-b-connection-no-dn"));
}

#[test]
fn format_b_stub_with_equal_elevations_is_folded_into_the_connection() {
    // The written form of the undrawn arm-over connection becomes
    // `Emitter::connection`; the emitter moves to the tee.
    let result = sprink_dat_to_project(&format_b_set(0.0)).expect("import");
    let project = result.project;
    let emitter = project.network.emitters.values().next().expect("emitter");
    let connection = emitter
        .connection
        .as_ref()
        .expect("equal-height stub is folded");
    assert_eq!(connection.equivalent_length_m, 0.0);
    assert_eq!(connection.nominal_dn, 20);
    assert_eq!(project.network.nodes[&emitter.node].number, "2");
    assert_eq!(project.network.pipes.len(), 1, "stub is not a pipe");
    assert_eq!(project.network.nodes.len(), 2, "stub target is removed");
    assert!(has_code(&result.report, "format-b-connection"));
    assert!(!has_code(&result.report, "format-b-connection-height"));
}

#[test]
fn a_wasser_row_for_a_folded_connection_maps_to_the_emitter() {
    // WASSER.DAT has one row per stub. After the format-B fold the stub
    // target node is gone; the row must become the emitter's result, never
    // fail or land on a branch pipe.
    let result = sprink_dat_to_project(&format_b_set(0.0)).expect("import");
    let project = result.project;
    let emitter = project.network.emitters.values().next().expect("emitter");
    assert!(emitter.connection.is_some());

    let w = synthetic_wasser(vec![
        row(1, 2, 96.0, 5.5, 0.0322, 1.58),
        // The folded stub's target node (3) was removed from the model.
        row(2, 3, 96.2, 2.0736, 0.12, 1.1),
    ]);
    let results = wasser_to_results(&w, &project).expect("connection row resolves");
    assert_eq!(results.pipe.len(), 1, "only the branch has a pipe result");
    assert_eq!(results.emitter.len(), 1, "the stub row feeds the emitter");
    let emitter_result = results.emitter.get(&emitter.id).expect("emitter result");
    approx::assert_relative_eq!(emitter_result.flow.l_min(), 96.2, max_relative = 1e-12);
    approx::assert_relative_eq!(emitter_result.pressure.bar(), 2.0736, max_relative = 1e-12);
    let branch = pipe_by_number(&project, "R 1-1");
    approx::assert_relative_eq!(
        results.pipe[&branch.id].flow.l_min(),
        96.0,
        max_relative = 1e-12
    );
}

#[test]
fn format_b_stub_with_a_height_difference_is_folded_with_its_height() {
    // The stub's z_end is the sprinkler node's elevation. The 2.5 m riser
    // folds into `EmitterConnection::height_m` instead of staying a real pipe
    // — no height is lost.
    let result = sprink_dat_to_project(&format_b_set(2.5)).expect("import");
    let project = result.project;
    let emitter = project.network.emitters.values().next().expect("emitter");
    let connection = emitter
        .connection
        .as_ref()
        .expect("a stub with a height is folded");
    assert!(
        (connection.height_m - 2.5).abs() < 1e-12,
        "stored riser height: {}",
        connection.height_m
    );
    assert_eq!(connection.equivalent_length_m, 0.0);
    assert_eq!(
        project.network.nodes[&emitter.node].number, "2",
        "the emitter sits on the tee; the height is on the connection"
    );
    assert_eq!(project.network.pipes.len(), 1, "stub is not a pipe");
    assert_eq!(project.network.nodes.len(), 2, "stub target is removed");
    assert!(has_code(&result.report, "format-b-connection-height"));
    assert!(has_code(&result.report, "format-b-connection"));
}

#[test]
fn format_b_stub_with_a_dropped_sprinkler_keeps_a_negative_height() {
    // The sign matters: below the tee is a negative static head (one known
    // sprinkler has d5 = −0.05886 bar).
    let result = sprink_dat_to_project(&format_b_set(-0.7)).expect("import");
    let emitter = result
        .project
        .network
        .emitters
        .values()
        .next()
        .expect("emitter");
    let connection = emitter.connection.as_ref().expect("folded connection");
    assert!(
        (connection.height_m + 0.7).abs() < 1e-12,
        "negative height survives: {}",
        connection.height_m
    );
    assert!(has_code(&result.report, "format-b-connection-height"));
}

#[test]
fn dat_anlagenart_imports_the_system_type() {
    // The file stores the 1-based `Anlagenart`; the plugin and the calculator
    // use the 0-based index. Every type (including tandem and hydrant) must
    // reach `PluginSettings::system` through the shared mapping, and the
    // dry-with-quick-opener type sets the accelerator flag.
    let rows = [
        (1, "wet", false),
        (2, "dry", false),
        (3, "dry", true),
        (4, "pre-action", false),
        (5, "tail-end", false),
        (6, "deluge", false),
        (7, "hydrant", false),
        (8, "foam", false),
    ];
    for (dat_field, slug, quick_opener) in rows {
        let mut set = synthetic_set();
        set.sprink.line27.anlagenart = dat_field;
        let project = sprink_dat_to_project(&set)
            .unwrap_or_else(|error| panic!("Anlagenart {dat_field}: {error}"))
            .project;
        let settings = project
            .legacy
            .get("ocs.plugin_settings")
            .unwrap_or_else(|| panic!("Anlagenart {dat_field}: no plugin settings"));
        assert_eq!(
            settings["system"], slug,
            "Anlagenart {dat_field} must import as {slug}"
        );
        assert_eq!(
            settings["dry_accelerator"].as_bool().unwrap_or(false),
            quick_opener,
            "Anlagenart {dat_field} quick-opener flag"
        );
    }
}

#[test]
fn import_replicates_the_spri_calc_read_transform() {
    let set = synthetic_set();
    let result = sprink_dat_to_project(&set).expect("import succeeds");
    let project = result.project;

    // One Zuleitung stub per sprinkler, appended nodes after base_max = 3.
    let stub1 = pipe_by_number(&project, "R 1-1 4");
    let node2 = node_by_number(&project, 2).id;
    assert_eq!(stub1.from, node2);
    assert_eq!(stub1.to, node_by_number(&project, 4).id);
    assert_eq!(
        stub1.role,
        PipeRole::Strangrohr,
        "format B is written as 'R'"
    );
    assert_eq!(stub1.nominal_dn, 20, "DN = dNWertZuleitung of the S record");
    approx::assert_relative_eq!(stub1.inner_diameter.m(), 0.0216, max_relative = 1e-12);
    approx::assert_relative_eq!(stub1.length.m(), 0.0, max_relative = 1e-12);
    assert_eq!(stub1.c_factor, Some(120.0), "inherits the branch pipe's C");

    // The second sprinkler's node has no `*`-marked pipe → designation falls
    // back to the first pipe touching the node and is reported.
    let stub2 = pipe_by_number(&project, "V 1-1 5");
    assert_eq!(stub2.from, node_by_number(&project, 3).id);
    assert_eq!(stub2.to, node_by_number(&project, 5).id);

    // Emitters moved onto the stub targets.
    assert_eq!(project.network.emitters.len(), 2);
    let emitter1 = project
        .network
        .emitters
        .values()
        .find(|emitter| emitter.number == "S5001")
        .expect("S5001");
    assert_eq!(emitter1.node, node_by_number(&project, 4).id);
    assert_eq!(emitter1.kind, EmitterKind::Sprinkler);
    approx::assert_relative_eq!(emitter1.k_factor.l_min_bar(), 80.0, max_relative = 1e-12);
    approx::assert_relative_eq!(emitter1.k_factor.exponent(), 0.5, max_relative = 1e-12);
    approx::assert_relative_eq!(
        emitter1.min_pressure.expect("min pressure given").bar(),
        1.0,
        max_relative = 1e-12
    );
    approx::assert_relative_eq!(emitter1.min_flow.l_min(), 96.0, max_relative = 1e-12);
    assert_eq!(emitter1.type_name.as_deref(), Some("Typ A"));

    let emitter2 = project
        .network
        .emitters
        .values()
        .find(|emitter| emitter.number == "S5002")
        .expect("S5002");
    assert_eq!(emitter2.node, node_by_number(&project, 5).id);
    assert_eq!(emitter2.kind, EmitterKind::Nozzle, "Lechler flag set");
    approx::assert_relative_eq!(emitter2.k_factor.l_min_bar(), 70.0, max_relative = 1e-12);
    approx::assert_relative_eq!(emitter2.k_factor.exponent(), 0.4, max_relative = 1e-12);
    assert!(
        emitter2.min_pressure.is_none(),
        "Mindestdruck 0 in the file → None"
    );
    assert!(has_code(&result.report, "sprinkler-stub-transform"));
    assert!(has_code(&result.report, "stub-designation-missing"));
    assert!(has_code(&result.report, "min-pressure-absent"));
}

#[test]
fn import_maps_supply_header_and_legacy() {
    let set = synthetic_set();
    let result = sprink_dat_to_project(&set).expect("import succeeds");
    let project = result.project;

    // Supply at the key node with the key-node pressure.
    assert_eq!(project.network.supplies.len(), 1);
    let supply = project.network.supplies.values().next().expect("supply");
    assert_eq!(supply.number, "E0");
    assert_eq!(supply.node, node_by_number(&project, 1).id);
    match supply.kind {
        SupplyKind::FixedPressure(pressure) => {
            approx::assert_relative_eq!(pressure.bar(), 6.0, max_relative = 1e-12);
        }
        ref other => panic!("expected fixed pressure, got {other:?}"),
    }
    assert!(has_code(&result.report, "pump-curve-id"));
    assert!(!has_code(&result.report, "supply-pressure-zero"));

    // Header strings.
    let header = &project.header;
    assert_eq!(header.project_number, "P-42");
    assert_eq!(header.object_name, "Halle");
    assert_eq!(header.date, "01.02.2009");
    assert_eq!(header.clerk, "Prüfer");
    assert_eq!(header.fluid_name, "Wasser");
    assert_eq!(header.pipe_standard, "DIN 2448");
    assert_eq!(header.storage_type, "Bauteile");
    assert_eq!(header.c_value_default, 120.0);
    assert_eq!(header.fluid_density.kg_m3(), 1000.0, "line 27 writes 0");
    assert!(has_code(&result.report, "storage-type-mapped"));

    // Lossless legacy blocks.
    for key in [
        "dat.projectStrings",
        "dat.line17",
        "dat.regelschutz",
        "dat.line27",
        "dat.keyNode",
        "dat.gitterLine",
        "dat.pumpeAkt",
    ] {
        assert!(project.legacy.contains_key(key), "legacy key {key} missing");
    }
    assert_eq!(
        project.legacy["dat.pumpeAkt"]["gridId"],
        serde_json::json!(31)
    );
    assert_eq!(
        project.legacy["dat.line17"]["pumpenKennlinie"],
        serde_json::json!(31)
    );
    assert!(has_code(&result.report, "kept-in-legacy"));
    assert!(has_code(&result.report, "inner-diameter-table"));

    // The real-file import validates: zero-length stubs are warnings only.
    assert_no_validation_errors(&project);
    let warnings = project
        .validate()
        .iter()
        .filter(|issue| issue.severity == IssueSeverity::Warning)
        .count();
    assert_eq!(
        warnings, 2,
        "both zero-length stubs are Nullelement warnings"
    );
}

/// A node that no record (A/C or format-D) ever ends at keeps 0 m and is
/// reported — the complement of the format-D elevation fix.
#[test]
fn dat_method_round_trips_all_three_values_through_model_and_export() {
    // Line 27 field 6 is `Method` 0/1/2 (older layout: the
    // `schaumLoeschAnlage` flag). Import → model → export must preserve all
    // three values; Method 2 also carries the premix id (field 9).
    for method in 0..=2 {
        let mut sprink = synthetic_sprink();
        sprink.line27.set_method(method);
        if method == 2 {
            // Premix id 3: water at 20 °C in the plugin's premix table.
            sprink.line27.premix_id = Some(3);
        }
        let imported = sprink_dat_to_project(&SprinkDatSet::new(sprink.clone()))
            .expect("import with a DAT method succeeds");
        assert_eq!(
            imported.project.header.dat_method(),
            method,
            "model keeps DAT method {method}"
        );

        if method == 2 {
            assert_eq!(
                imported.project.header.friction_method,
                spri_model::FrictionMethod::PowerLaw
            );
            let premix = imported
                .project
                .header
                .foam
                .as_ref()
                .and_then(|foam| foam.premix.as_ref())
                .expect("premix id 3 resolves");
            assert_eq!(premix.id, 3);
            assert!(imported.project.header.foam_enabled);
        }

        // Export uses the same typed conversion; the bytes re-parse to the
        // same method (and premix id) instead of collapsing 2 to a boolean.
        let mut exported = sprink;
        exported
            .line27
            .set_method(imported.project.header.dat_method());
        let bytes = exported.to_bytes().expect("write Sprink.dat");
        let reparsed = SprinkDat::parse(&bytes).expect("read back Sprink.dat");
        assert_eq!(reparsed.line27.method(), method);
        assert_eq!(reparsed.line27.premix_id, exported.line27.premix_id);
    }
}

/// Method 1/2: the pipe C column (cols 36–42) is the absolute roughness ε
/// [mm], not a Hazen–Williams C (the XML reader switches between `C-Value` and
/// `Roughness`). The importer must put it in `Pipe::roughness` and leave
/// `c_factor` empty — no post-import workaround.
#[test]
fn darcy_and_power_law_imports_store_the_c_column_as_roughness() {
    for (method, expected) in [
        (1, spri_model::FrictionMethod::DarcyWeisbach),
        (2, spri_model::FrictionMethod::PowerLaw),
    ] {
        let mut sprink = synthetic_sprink();
        sprink.line27.set_method(method);
        // A roughness that cannot be mistaken for the Hazen–Williams C = 120.
        for record in &mut sprink.records {
            if let Record::Pipe(pipe) = record {
                pipe.c_value = 0.05;
            }
        }
        let result = sprink_dat_to_project(&SprinkDatSet::new(sprink)).expect("import");
        let project = &result.project;
        assert_eq!(project.header.friction_method, expected, "method {method}");
        assert_eq!(
            project.header.default_roughness,
            Some(Length::from_mm(0.05)),
            "method {method}: first value becomes the project default"
        );
        assert!(!project.network.pipes.is_empty());
        for pipe in project.network.pipes.values() {
            assert_eq!(
                pipe.c_factor, None,
                "method {method}: pipe {} must not carry a C factor",
                pipe.number
            );
            assert_eq!(
                pipe.roughness,
                Some(Length::from_mm(0.05)),
                "method {method}: pipe {} roughness",
                pipe.number
            );
        }
        assert!(!has_code(&result.report, "c-factor-defaulted"));
    }

    // Method 0 keeps the Hazen–Williams reading: same file, same column.
    let mut sprink = synthetic_sprink();
    for record in &mut sprink.records {
        if let Record::Pipe(pipe) = record {
            pipe.c_value = 120.0;
        }
    }
    let project = sprink_dat_to_project(&SprinkDatSet::new(sprink))
        .expect("import")
        .project;
    for pipe in project.network.pipes.values() {
        assert_eq!(pipe.c_factor, Some(120.0));
        assert_eq!(pipe.roughness, None);
    }
    assert_eq!(project.header.default_roughness, None);
}

#[test]
fn nodes_without_any_end_record_elevation_are_reported() {
    let mut sprink = synthetic_sprink();
    sprink.records.retain(|record| {
        !matches!(
            record,
            Record::Pipe(pipe) if matches!(pipe.kind, PipeKind::Stub)
        )
    });
    let result = sprink_dat_to_project(&SprinkDatSet::new(sprink)).expect("import succeeds");
    assert_eq!(
        node_by_number(&result.project, 1).elevation.m(),
        0.0,
        "node 1 has no z in any record without the format-D lines"
    );
    assert!(has_code(&result.report, "node-elevation-missing"));
    assert!(!has_code(&result.report, "elevation-from-format-d"));
}

#[test]
fn import_rejects_unknown_dn_and_missing_feeding_point() {
    // Unknown DN: no inner diameter can be determined.
    let mut sprink = synthetic_sprink();
    for record in &mut sprink.records {
        if let Record::Pipe(pipe) = record {
            if pipe.dn == 32 {
                pipe.dn = 77;
            }
        }
    }
    let error = sprink_dat_to_project(&SprinkDatSet::new(sprink))
        .expect_err("DN 77 has no diameter table entry");
    match error {
        ImportError::Inconsistent { element, message } => {
            assert!(message.contains("DN 77"), "message: {message}");
            assert!(!element.is_empty());
        }
        other => panic!("expected Inconsistent, got {other}"),
    }

    // Feeding point that is not a node of the network.
    let mut sprink = synthetic_sprink();
    sprink.key_node = KeyNode::new(99, 1, 6.0);
    let error =
        sprink_dat_to_project(&SprinkDatSet::new(sprink)).expect_err("node 99 does not exist");
    match error {
        ImportError::Inconsistent { message, .. } => {
            assert!(message.contains("99"), "message: {message}");
        }
        other => panic!("expected Inconsistent, got {other}"),
    }
}

// ---------------------------------------------------------------------------
// Unit tests: wasser_to_results
// ---------------------------------------------------------------------------

fn synthetic_wasser(records: Vec<WasserRecord>) -> WasserDat {
    WasserDat {
        records,
        marker_node: 96,
        marker_second: 0,
        trailing: vec![6.143, 6460.621],
    }
}

#[test]
fn wasser_maps_every_row_to_exactly_one_pipe() {
    let set = synthetic_set();
    let result = sprink_dat_to_project(&set).expect("import succeeds");
    let project = result.project;

    let w = synthetic_wasser(vec![
        row(1, 2, 96.0, 5.5, 0.0322, 1.58),
        row(2, 4, 96.2, 2.0736, 0.0, 0.0), // stub row → emitter feed
        row(2, 3, 46.0, 5.0, 0.04, 1.2),
        row(5, 3, 50.0, 1.9, 0.01, 0.0), // reversed vs. our stub 3→5
    ]);
    let results = wasser_to_results(&w, &project).expect("mapping succeeds");
    assert_eq!(results.pipe.len(), w.records.len());
    assert_eq!(
        results.pipe.len(),
        project.network.pipes.len(),
        "bijection between WASSER rows and project pipes"
    );

    let branch = pipe_by_number(&project, "R 1-1");
    let branch_result = results.pipe.get(&branch.id).expect("row 1→2");
    approx::assert_relative_eq!(branch_result.flow.l_min(), 96.0, max_relative = 1e-12);
    approx::assert_relative_eq!(
        branch_result.friction_loss.bar(),
        0.0322,
        max_relative = 1e-12
    );
    assert_eq!(branch_result.velocity_m_s, 1.58);
    // WASSER carries friction only → total equals friction.
    approx::assert_relative_eq!(
        branch_result.total_loss.bar(),
        branch_result.friction_loss.bar(),
        max_relative = 1e-15
    );

    // Stub row fills the emitter behind it.
    let stub = pipe_by_number(&project, "R 1-1 4");
    let stub_result = results.pipe.get(&stub.id).expect("row 2→4");
    approx::assert_relative_eq!(stub_result.flow.l_min(), 96.2, max_relative = 1e-12);
    assert_eq!(
        results.emitter.len(),
        1,
        "only the stub-fed emitter gets a row"
    );
    let emitter = project
        .network
        .emitters
        .values()
        .find(|emitter| emitter.number == "S5001")
        .expect("S5001");
    let emitter_result = results.emitter.get(&emitter.id).expect("emitter result");
    approx::assert_relative_eq!(emitter_result.flow.l_min(), 96.2, max_relative = 1e-12);
    approx::assert_relative_eq!(emitter_result.pressure.bar(), 2.0736, max_relative = 1e-12);

    // Reversed row: signs flip (Q and Δp of the stored orientation).
    let stub2 = pipe_by_number(&project, "V 1-1 5");
    let stub2_result = results.pipe.get(&stub2.id).expect("row 5→2");
    approx::assert_relative_eq!(stub2_result.flow.l_min(), -50.0, max_relative = 1e-12);
    approx::assert_relative_eq!(
        stub2_result.friction_loss.bar(),
        -0.01,
        max_relative = 1e-12
    );

    // Node pressures: one per row's B side; first row wins for node 2.
    assert_eq!(results.node.len(), 3);
    let node2 = node_by_number(&project, 2).id;
    let node4 = node_by_number(&project, 4).id;
    approx::assert_relative_eq!(
        results.node.get(&node2).expect("node 2").pressure.bar(),
        5.5,
        max_relative = 1e-12
    );
    approx::assert_relative_eq!(
        results.node.get(&node4).expect("node 4").pressure.bar(),
        2.0736,
        max_relative = 1e-12
    );

    // Summary.
    approx::assert_relative_eq!(
        results.summary.min_node_pressure.bar(),
        2.0736,
        max_relative = 1e-12
    );
    approx::assert_relative_eq!(
        results.summary.max_node_pressure.bar(),
        5.5,
        max_relative = 1e-12
    );
    approx::assert_relative_eq!(
        results.summary.total_demand.l_min(),
        96.2,
        max_relative = 1e-12
    );
    // Net outflow at supply node 1.
    approx::assert_relative_eq!(
        results.summary.total_supply.l_min(),
        96.0,
        max_relative = 1e-12
    );
    assert!(results.summary.converged);
    assert!(results.settings_fingerprint.contains("WASSER.DAT"));
}

#[test]
fn wasser_rejects_duplicate_and_unmapped_rows() {
    let set = synthetic_set();
    let project = sprink_dat_to_project(&set).expect("import").project;

    // The same node pair twice → the second row cannot map to a fresh pipe.
    let duplicate = synthetic_wasser(vec![
        row(1, 2, 96.0, 5.5, 0.03, 1.5),
        row(1, 2, 10.0, 5.0, 0.01, 0.5),
    ]);
    let error = wasser_to_results(&duplicate, &project).expect_err("duplicate row");
    match error {
        ImportError::Inconsistent { message, .. } => {
            assert!(
                message.contains("already has a result"),
                "message: {message}"
            )
        }
        other => panic!("expected Inconsistent, got {other}"),
    }

    // A node pair that matches no pipe and no stub fallback.
    let unmapped = synthetic_wasser(vec![row(9, 10, 1.0, 1.0, 0.0, 0.0)]);
    let error = wasser_to_results(&unmapped, &project).expect_err("unmapped row");
    match error {
        ImportError::Inconsistent { element, .. } => {
            assert!(element.contains("9"), "element: {element}")
        }
        other => panic!("expected Inconsistent, got {other}"),
    }

    // The stub fallback matches rows whose appended node number we could not
    // reproduce (the calculator numbers them from its internal walk).
    let fallback = synthetic_wasser(vec![row(2, 999, 96.2, 2.0, 0.0, 0.0)]);
    let results = wasser_to_results(&fallback, &project).expect("fallback match");
    assert_eq!(results.pipe.len(), 1);
}

// ---------------------------------------------------------------------------
// Tests over external exchange sets (env-gated)
// ---------------------------------------------------------------------------
