//! Export a sprinkler network to a `.SPR` file.
//!
//! The `.SPR` format describes the network as *elements* (pipe runs: `R`, `F`, `V`, `H`,
//! `Z`), each a chain of segments. A segment boundary names what sits there: a sprinkler
//! *type* (`S1`…), a neighbouring element, or the external source `E0`.
//! Two elements meet by naming each other: the branch names the main at its end, the main
//! names the branch at one of its boundaries.
//!
//! The export
//! 1. orients the network from the supply (a loop-closing pipe ends an element at the
//!    node another element also reaches),
//! 2. grows elements outward: an element continues through a node along a pipe of its own
//!    role, every other pipe there starts a new element attached to it,
//! 3. merges pipes between plain bends into one segment (bends become elbow counts),
//! 4. gives a boundary that has to name several things (a sprinkler and a branch, two
//!    branches) one extra 1 mm segment per extra item, because a boundary names one thing,
//! 5. fills every stream of the empty project built in code (`spr::template`: one branch,
//!    one sprinkler, one supply, no project or company text), so project data, flags and
//!    the calculation header carry the format's defaults.
//!
//! Stored results are not written; the reading program calculates on demand.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use spri_model::{EmitterId, FittingKind, Network, NodeId, PipeId, PipeRole};

use crate::spr::{CRohrObj, CSpriObj, CSubRohr, IntOrDouble, SprFile, SprRef, StreamKind};

/// DN ladder of the `.SPR` format (`CSubRohr` stores the position in it).
const DN_LADDER: [i32; 19] = [
    15, 20, 25, 32, 40, 50, 65, 80, 100, 125, 150, 200, 250, 300, 350, 400, 450, 500, 600,
];

/// Length of the extra segment that separates two items at one node, m.
const SEPARATOR_M: f64 = 0.001;

/// Why a network cannot be exported.
#[derive(Debug, thiserror::Error)]
pub enum SprExportError {
    /// The network has no water supply to start from.
    #[error("the network has no water supply")]
    NoSupply,
    /// A pipe size the format does not have.
    #[error("pipe size DN {0} is not in the .SPR size list")]
    UnknownDn(i32),
    /// The template could not be read (a build problem).
    #[error(".SPR template: {0}")]
    Template(String),
}

/// The exported file and what was simplified on the way.
#[derive(Debug)]
pub struct SprExport {
    /// The file, ready for [`crate::spr::write_bytes`].
    pub file: SprFile,
    /// Plain-language notes (skipped pipes, a second supply, …).
    pub notes: Vec<String>,
}

/// One `.SPR` element under construction.
#[derive(Debug)]
struct Element {
    role: PipeRole,
    /// Path nodes from the supply side outward (boundaries of the element).
    nodes: Vec<NodeId>,
    /// Pipes per segment (between `nodes[k]` and `nodes[k + 1]`).
    segments: Vec<Vec<PipeId>>,
    /// The element and node this one starts from (`None`: at the supply).
    parent: Option<(usize, NodeId)>,
    /// A loop-closing element: its last node is reached by another element too
    /// (gridded systems).
    closes_at: Option<NodeId>,
}

/// An element still to grow: first pipe, start node, next node, parent (element, node).
type Pending = (PipeId, NodeId, NodeId, Option<(usize, NodeId)>);

/// What a boundary names.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Item {
    /// The external source `E0`.
    Source,
    /// Sprinkler type (0-based).
    Sprinkler(usize),
    /// Another element.
    Element(usize),
}

/// Export `network`. `name` becomes the project title. The sprinklers assigned
/// to a design area (`Emitter::design_area`) form the design area
/// (Wirkfläche); see [`network_to_spr_with_area`].
pub fn network_to_spr(network: &Network, name: &str) -> Result<SprExport, SprExportError> {
    let flowing: BTreeSet<EmitterId> = network
        .emitters
        .values()
        .filter(|emitter| emitter.design_area.is_some())
        .map(|emitter| emitter.id)
        .collect();
    network_to_spr_with_area(network, name, &flowing)
}

/// Export `network` with `flowing` as design area 1.
///
/// A file without one cannot be calculated. The area is marked on the pipe
/// segment that ends at each flowing sprinkler (`CSubRohr` flag = 1, else 0)
/// and the sprinkler count is stored in `CProjDat` and the tail
/// (`ProjektdatenTail`).
pub fn network_to_spr_with_area(
    network: &Network,
    name: &str,
    flowing: &BTreeSet<EmitterId>,
) -> Result<SprExport, SprExportError> {
    let areas: BTreeMap<EmitterId, u32> = flowing.iter().map(|id| (*id, 1)).collect();
    network_to_spr_with_areas(network, name, &areas, 1)
}

/// Export `network` with several design areas (Wirkflächen): `areas` gives
/// each sprinkler its Wirkfläche number (1-based); `active` is the one that is
/// calculated.
///
/// The number is stored on the segment ending at the sprinkler (`CSubRohr`, 0
/// = none), the calculated area is selected with `Stempelfeld` and that area's
/// sprinkler count is kept in `CProjDat` / `ProjektdatenTail` (a sprinkler is
/// in at most one area).
pub fn network_to_spr_with_areas(
    network: &Network,
    name: &str,
    areas: &BTreeMap<EmitterId, u32>,
    active: u32,
) -> Result<SprExport, SprExportError> {
    network_to_spr_with_areas_and_calculation(
        network,
        name,
        areas,
        active,
        SprCalculation::RequiredSupply,
    )
}

/// How the reference program should calculate the exported file
/// (`ANLAGE/Stempelfeld`, the *Arbeitsweise* of the project dialog).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SprCalculation {
    /// Two passes (*Berechnung des ungünstigsten Sprinklers*, stamp-sheet index
    /// 2): the program determines the worst sprinkler from the prescribed
    /// starting pressure and prints the **required** supply pressure.
    RequiredSupply,
    /// One pass at a prescribed supply pressure (*Druck am Einspeisepunkt*,
    /// stamp-sheet index 0): the pressure goes into `+0x58`, the field the
    /// *Arbeitsweise* dialog's "Druck [bar]" writes.
    GivenSupply {
        /// Prescribed supply pressure, bar.
        pressure_bar: f64,
    },
}

/// [`network_to_spr_with_areas`] with the calculation mode the exported file
/// selects.
pub fn network_to_spr_with_areas_and_calculation(
    network: &Network,
    name: &str,
    areas: &BTreeMap<EmitterId, u32>,
    active: u32,
    calculation: SprCalculation,
) -> Result<SprExport, SprExportError> {
    let mut notes = Vec::new();
    let supply = network
        .supplies
        .values()
        .next()
        .ok_or(SprExportError::NoSupply)?;
    let mut adjacency: HashMap<NodeId, Vec<(PipeId, NodeId)>> = HashMap::new();
    for (id, pipe) in &network.pipes {
        adjacency.entry(pipe.from).or_default().push((*id, pipe.to));
        adjacency.entry(pipe.to).or_default().push((*id, pipe.from));
    }

    // The format has one feed and one pump curve per project, no pump
    // element. With pumps, E0 goes where the pump discharge joins the network
    // and the pump trains (tanks, suction, pumps) stay out; the user enters
    // the supply/pump curve in the program.
    let mut excluded: BTreeSet<PipeId> = BTreeSet::new();
    let root = match pump_header(network, supply.node, &adjacency) {
        Some(header) => {
            let supplies: BTreeSet<NodeId> = network.supplies.values().map(|s| s.node).collect();
            for (_, next) in adjacency.get(&header).cloned().unwrap_or_default() {
                let side = reachable_without(next, header, &adjacency);
                if side.iter().any(|node| supplies.contains(node)) {
                    // The whole pump train on that side.
                    excluded.extend(network.pipes.iter().filter_map(|(id, pipe)| {
                        (side.contains(&pipe.from) || side.contains(&pipe.to)).then_some(*id)
                    }));
                }
            }
            notes.push(format!(
                "E0 is the pump discharge header; {} pump(s) and {} supply(ies) are not in the \
                 file: enter the supply and the pump curve in WinSprink (parallel pumps: one \
                 combined curve)",
                network.pumps.len(),
                network.supplies.len()
            ));
            header
        }
        None => {
            if network.supplies.len() > 1 {
                notes.push(format!(
                    "{} water supplies; only the first ({}) is exported",
                    network.supplies.len(),
                    supply.label
                ));
            }
            supply.node
        }
    };

    // Tree from the supply: parent pipe of every reached node, children per node.
    let mut children: HashMap<NodeId, Vec<(PipeId, NodeId)>> = HashMap::new();
    let mut reached: BTreeSet<NodeId> = BTreeSet::from([root]);
    let mut used: BTreeSet<PipeId> = BTreeSet::new();
    let mut queue = VecDeque::from([root]);
    let mut chords: Vec<(PipeId, NodeId, NodeId)> = Vec::new();
    while let Some(node) = queue.pop_front() {
        for (pipe, other) in adjacency.get(&node).cloned().unwrap_or_default() {
            if used.contains(&pipe) || excluded.contains(&pipe) {
                continue;
            }
            if reached.contains(&other) {
                // A pipe between two reached nodes closes a loop (a grid cell,
                // a ring main). `.SPR` files are an element graph and carry
                // loops: it becomes its own element, named from both ends.
                used.insert(pipe);
                chords.push((pipe, node, other));
                continue;
            }
            used.insert(pipe);
            reached.insert(other);
            children.entry(node).or_default().push((pipe, other));
            queue.push_back(other);
        }
    }
    // Dead ends without a sprinkler carry no flow: leave them out. The format
    // rejects an open end (the element naming itself: error 103 "Verbindung
    // von R14 nach R14 fehlt"). Pruned leaf by leaf, so a whole empty
    // sub-branch goes.
    let emitter_nodes: BTreeSet<NodeId> = network.emitters.values().map(|e| e.node).collect();
    let mut degree: HashMap<NodeId, usize> = HashMap::new();
    for pipe in used.iter().map(|id| &network.pipes[id]) {
        *degree.entry(pipe.from).or_default() += 1;
        *degree.entry(pipe.to).or_default() += 1;
    }
    let mut pruned: BTreeSet<PipeId> = BTreeSet::new();
    let mut leaves: Vec<NodeId> = degree
        .iter()
        .filter(|(node, d)| **d == 1 && **node != root && !emitter_nodes.contains(node))
        .map(|(node, _)| *node)
        .collect();
    while let Some(leaf) = leaves.pop() {
        let Some((pipe, other)) = adjacency
            .get(&leaf)
            .into_iter()
            .flatten()
            .find(|(pipe, _)| used.contains(pipe) && !pruned.contains(pipe))
            .copied()
        else {
            continue;
        };
        pruned.insert(pipe);
        let d = degree.entry(other).or_default();
        *d -= 1;
        if *d == 1 && other != root && !emitter_nodes.contains(&other) {
            leaves.push(other);
        }
    }
    if !pruned.is_empty() {
        for list in children.values_mut() {
            list.retain(|(pipe, _)| !pruned.contains(pipe));
        }
        notes.push(format!(
            "{} dead-end pipe(s) without a sprinkler (no flow) left out",
            pruned.len()
        ));
    }

    // Loop-closing pipes start from their first node like any branch.
    let chord_pipes: BTreeSet<PipeId> = chords.iter().map(|c| c.0).collect();
    // Only the far end of a loop-closing pipe is a boundary of its own (the element that
    // reached it is named there). The near end is an ordinary node: when the closing pipe
    // is the only way on, the element simply continues into it. Marking it too left an
    // empty boundary where a dead-end stub had been left out, and the element named itself
    // there (WinSprink error 103 "Verbindung von R 1 nach R 1 fehlt").
    let chord_ends: BTreeSet<NodeId> = chords.iter().map(|c| c.2).collect();
    for (pipe, from, to) in &chords {
        children.entry(*from).or_default().push((*pipe, *to));
    }
    if !chords.is_empty() {
        notes.push(format!(
            "{} loop(s) (gridded system) exported as closing elements",
            chords.len()
        ));
    }
    let skipped = network.pipes.len() - used.len() - excluded.len();
    if skipped > 0 {
        notes.push(format!(
            "{skipped} pipe(s) not connected to the supply were left out"
        ));
    }

    // Sprinkler types: one per distinct K, minimum pressure, area, density and
    // connection (arm-over length and DN). The format keeps the connection on
    // the type (`CSpriObj d1` length, DN): without it a 3 m DN32 arm-over is
    // missing (+0.30 bar on one real network).
    let mut type_of_node: HashMap<NodeId, usize> = HashMap::new();
    let mut types: Vec<SprinklerType> = Vec::new();
    let mut arm_elbows = 0u32;
    for emitter in network.emitters.values() {
        if !reached.contains(&emitter.node) || type_of_node.contains_key(&emitter.node) {
            continue;
        }
        let connection = emitter.connection.as_ref();
        arm_elbows += connection.map_or(0, |c| c.elbow_count);
        let key = SprinklerType {
            k: emitter.k_factor.l_min_bar(),
            min_bar: emitter.min_pressure.map(|p| p.bar()).unwrap_or(0.5),
            area: emitter.coverage_area_m2.unwrap_or(0.0),
            density: emitter.density_mm_min.unwrap_or(0.0),
            arm_m: connection.map_or(0.0, |c| c.equivalent_length_m),
            arm_dn: connection.map_or(0, |c| c.nominal_dn),
        };
        let same = |a: &SprinklerType| {
            (a.k - key.k).abs() < 1e-6
                && (a.min_bar - key.min_bar).abs() < 1e-6
                && (a.area - key.area).abs() < 1e-6
                && (a.density - key.density).abs() < 1e-6
                && (a.arm_m - key.arm_m).abs() < 1e-6
                && a.arm_dn == key.arm_dn
        };
        let index = match types.iter().position(same) {
            Some(index) => index,
            None => {
                types.push(key);
                types.len() - 1
            }
        };
        type_of_node.insert(emitter.node, index);
    }
    if arm_elbows > 0 {
        notes.push(format!(
            "{arm_elbows} arm-over elbow(s) are not in the file (WinSprink stores only the \
             arm-over length and DN per sprinkler type)"
        ));
    }

    // Inline valves (gate, check/butterfly, alarm/globe) at their node: the
    // segment through that node counts them (S, K, V). Missing, they cost
    // +0.04 bar on one real network.
    let mut valve_counts: HashMap<NodeId, [i32; 3]> = HashMap::new();
    for valve in network.valves.values() {
        let Some(node) = valve.from.or(valve.to) else {
            continue;
        };
        let slot = match valve.kind {
            spri_model::ValveKind::Gate => 0,
            spri_model::ValveKind::Check | spri_model::ValveKind::Butterfly => 1,
            _ => 2,
        };
        valve_counts.entry(node).or_insert([0; 3])[slot] += 1;
    }
    let mut valves_placed: BTreeSet<NodeId> = BTreeSet::new();

    // Wirkfläche number of each sprinkler node reached from the supply, and
    // the nodes of the calculated area.
    let area_of_node: HashMap<NodeId, u32> = network
        .emitters
        .values()
        .filter(|emitter| reached.contains(&emitter.node))
        .filter_map(|emitter| {
            areas
                .get(&emitter.id)
                .filter(|number| **number > 0)
                .map(|number| (emitter.node, *number))
        })
        .collect();
    let flowing_nodes: BTreeSet<NodeId> = area_of_node
        .iter()
        .filter(|(_, number)| **number == active)
        .map(|(node, _)| *node)
        .collect();
    if flowing_nodes.is_empty() {
        notes.push(
            "no sprinkler is in a design area: WinSprink will not calculate until one is marked"
                .to_string(),
        );
    }

    // A node ends a segment when something sits there or the pipe changes.
    let pipe_of = |id: &PipeId| &network.pipes[id];
    let significant = |node: NodeId, incoming: PipeId| -> bool {
        if node == root || type_of_node.contains_key(&node) || chord_ends.contains(&node) {
            return true;
        }
        match children.get(&node).map(Vec::as_slice) {
            Some([(next, _)]) => {
                let (a, b) = (pipe_of(&incoming), pipe_of(next));
                a.role != b.role || !same_bore(a, b)
            }
            _ => true,
        }
    };

    // Grow the elements outward from the supply.
    let mut elements: Vec<Element> = Vec::new();
    let mut pending: Vec<Pending> = children
        .get(&root)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|(pipe, next)| (pipe, root, next, None))
        .collect();
    while let Some((first, start, mut next, parent)) = pending.pop() {
        let index = elements.len();
        let role = pipe_of(&first).role;
        let mut element = Element {
            role,
            nodes: vec![start],
            segments: Vec::new(),
            parent,
            closes_at: None,
        };
        let mut segment = vec![first];
        let mut incoming = first;
        loop {
            if !significant(next, incoming) {
                let (pipe, after) = children[&next][0];
                segment.push(pipe);
                incoming = pipe;
                next = after;
                continue;
            }
            element.nodes.push(next);
            element.segments.push(std::mem::take(&mut segment));
            if chord_pipes.contains(&incoming) {
                // The far node belongs to the element that reached it.
                element.closes_at = Some(next);
                break;
            }
            let mut outgoing = children.get(&next).cloned().unwrap_or_default();
            // A size change at a plain bend starts a new element: one boundary
            // names one thing, and the element cannot name itself (`.SPR`
            // files name the next element there). At a sprinkler the boundary
            // names the sprinkler, so the size may change inside the element.
            let incoming_pipe = pipe_of(&incoming);
            let continuation = outgoing.iter().position(|(pipe, _)| {
                let pipe = pipe_of(pipe);
                pipe.role == role
                    && (same_bore(pipe, incoming_pipe) || type_of_node.contains_key(&next))
            });
            for (pipe, after) in outgoing
                .iter()
                .enumerate()
                .filter(|(position, _)| Some(*position) != continuation)
                .map(|(_, child)| *child)
            {
                pending.push((pipe, next, after, Some((index, next))));
            }
            match continuation {
                Some(position) => {
                    let (pipe, after) = outgoing.swap_remove(position);
                    segment.push(pipe);
                    incoming = pipe;
                    next = after;
                }
                None => break,
            }
        }
        elements.push(element);
    }

    // Number the elements per role (R, F, V, H, Z), in creation order.
    let mut number: Vec<i32> = vec![0; elements.len()];
    let mut per_role: BTreeMap<i32, i32> = BTreeMap::new();
    for (index, element) in elements.iter().enumerate() {
        let counter = per_role.entry(role_code(&element.role)).or_insert(0);
        number[index] = *counter;
        *counter += 1;
    }
    let element_ref = |index: usize| {
        let element = &elements[index];
        SprRef {
            element_name: format!("{}{}", role_letter(&element.role), number[index] + 1),
            element_index: number[index],
            role_code: role_code(&element.role),
        }
    };
    let item_ref = |item: Item| match item {
        Item::Source => SprRef {
            element_name: "E0".to_string(),
            element_index: -1,
            role_code: 7,
        },
        Item::Sprinkler(t) => SprRef {
            element_name: format!("S{}", t + 1),
            element_index: t as i32,
            role_code: 1,
        },
        Item::Element(e) => element_ref(e),
    };

    // Items at each node of each element.
    // The element that reached each node (a closing element's last node
    // belongs to the other one), and the closing elements ending there.
    let mut owner: HashMap<NodeId, usize> = HashMap::new();
    let mut closing: HashMap<NodeId, Vec<usize>> = HashMap::new();
    for (index, element) in elements.iter().enumerate() {
        for node in &element.nodes[1..] {
            if element.closes_at == Some(*node) {
                closing.entry(*node).or_default().push(index);
            } else {
                owner.entry(*node).or_insert(index);
            }
        }
    }
    let mut attached: HashMap<(usize, NodeId), Vec<usize>> = HashMap::new();
    for (index, element) in elements.iter().enumerate() {
        if let Some(parent) = element.parent {
            attached.entry(parent).or_default().push(index);
        }
    }

    // Read the template and build the element records.
    let mut file = crate::spr::template::empty_project();
    let project = file
        .projects
        .first_mut()
        .ok_or_else(|| SprExportError::Template("no project".to_string()))?;
    let template_pipe = project
        .streams
        .iter()
        .find_map(|stream| match &stream.kind {
            StreamKind::PipeList(list) => list.pipes.first().cloned(),
            _ => None,
        })
        .ok_or_else(|| SprExportError::Template("no pipe record".to_string()))?;
    let template_segment = template_pipe
        .sub_pipes
        .first()
        .cloned()
        .ok_or_else(|| SprExportError::Template("no segment record".to_string()))?;

    let elevation = |node: NodeId| {
        let node = &network.nodes[&node];
        node.position
            .map(|p| p[2])
            .unwrap_or_else(|| node.elevation.m())
    };
    let mut records: BTreeMap<i32, Vec<CRohrObj>> = BTreeMap::new();
    let mut dead_ends = 0usize;
    for (index, element) in elements.iter().enumerate() {
        // Boundaries: (node, item), supply side first.
        let mut boundaries: Vec<(NodeId, Option<Item>)> = Vec::new();
        // Segments: (from node, to node, pipes); separators carry no pipes.
        let mut segs: Vec<(NodeId, NodeId, Vec<PipeId>)> = Vec::new();
        for (k, node) in element.nodes.iter().enumerate() {
            let mut items: Vec<Item> = Vec::new();
            if k == 0 {
                items.push(match element.parent {
                    Some((parent, _)) => Item::Element(parent),
                    None => Item::Source,
                });
            } else if element.closes_at == Some(*node) {
                // Name the element on the other side of the loop.
                items.push(match owner.get(node) {
                    Some(other) => Item::Element(*other),
                    None => Item::Source,
                });
            } else {
                if let Some(t) = type_of_node.get(node) {
                    items.push(Item::Sprinkler(*t));
                }
                for child in attached.get(&(index, *node)).into_iter().flatten() {
                    items.push(Item::Element(*child));
                }
                if owner.get(node) == Some(&index) {
                    for other in closing.get(node).into_iter().flatten() {
                        items.push(Item::Element(*other));
                    }
                }
            }
            if k > 0 {
                segs.push((element.nodes[k - 1], *node, element.segments[k - 1].clone()));
            }
            if items.is_empty() {
                if k + 1 == element.nodes.len() {
                    dead_ends += 1;
                }
                boundaries.push((*node, None));
                continue;
            }
            for (j, item) in items.iter().enumerate() {
                if j > 0 {
                    segs.push((*node, *node, Vec::new()));
                }
                boundaries.push((*node, Some(*item)));
            }
        }
        // The format writes the supply element towards `E0`: reverse the root
        // elements.
        let reversed = element.parent.is_none();
        if reversed {
            boundaries.reverse();
            segs.reverse();
            for seg in &mut segs {
                std::mem::swap(&mut seg.0, &mut seg.1);
            }
        }
        let own = element_ref(index);
        let boundary_ref = |b: usize| match boundaries[b].1 {
            Some(item) => item_ref(item),
            // Nothing sits here (a size change at a plain bend, an open end): the element
            // names itself, so no other element is joined at this boundary.
            None => own.clone(),
        };
        let mut sub_pipes = Vec::with_capacity(segs.len());
        for (s, (from, to, pipes)) in segs.iter().enumerate() {
            let reference = pipes
                .first()
                .map(pipe_of)
                .or_else(|| {
                    // A separator takes the size of the neighbouring real segment.
                    segs.iter()
                        .flat_map(|seg| seg.2.first())
                        .next()
                        .map(pipe_of)
                })
                .expect("an element has at least one pipe");
            let dn = reference.nominal_dn;
            let ladder = DN_LADDER
                .iter()
                .position(|value| *value == dn)
                .ok_or(SprExportError::UnknownDn(dn))?;
            let length: f64 = if pipes.is_empty() {
                SEPARATOR_M
            } else {
                pipes.iter().map(|id| pipe_of(id).length.m()).sum()
            };
            let mut counts = [0i32; 5];
            for id in pipes {
                let pipe = pipe_of(id);
                for fitting in &pipe.fittings {
                    let slot = match fitting.kind {
                        FittingKind::Bogen | FittingKind::Winkel => 0,
                        FittingKind::TStueck => 1,
                        FittingKind::Schieber => 2,
                        FittingKind::Klappe => 3,
                        FittingKind::Ventil => 4,
                        _ => continue,
                    };
                    counts[slot] += fitting.count as i32;
                }
                for node in [pipe.from, pipe.to] {
                    if let Some(valves) = valve_counts.get(&node) {
                        if valves_placed.insert(node) {
                            counts[2] += valves[0];
                            counts[3] += valves[1];
                            counts[4] += valves[2];
                        }
                    }
                }
            }
            let inner_mm = reference
                .inner_diameter_override
                .unwrap_or(reference.inner_diameter)
                .mm();
            let c_value = reference.c_factor.unwrap_or(120.0);
            sub_pipes.push(CSubRohr {
                segment_index: s as i32,
                c_wert: c_value,
                unknown_obj_0x18: role_code(&element.role),
                dn,
                section_group_id: ladder as i32,
                unknown_design_value_0x28: inner_mm,
                length_m: length,
                total_length_m: length,
                height_m: elevation(*to) - elevation(*from),
                elbow_count: counts[0],
                tee_count: counts[1],
                gate_valve_count: counts[2],
                check_valve_count: counts[3],
                valve_count: counts[4],
                ref_from: boundary_ref(s),
                ref_to: boundary_ref(s + 1),
                // Design area: the segment that ends (away from the supply) at a
                // flowing sprinkler; root elements are written reversed.
                unknown_flag_0x8c: {
                    let end = if reversed { s } else { s + 1 };
                    if matches!(boundaries[end].1, Some(Item::Sprinkler(_))) {
                        area_of_node
                            .get(&boundaries[end].0)
                            .map_or(0, |n| *n as i32)
                    } else {
                        0
                    }
                },
                ..template_segment.clone()
            });
        }
        let mut record = template_pipe.clone();
        record.header.title = format!("{}_{}", role_title(&element.role), number[index] + 1);
        record.number_zero_based = number[index];
        record.role_code = role_code(&element.role);
        record.c_wert = sub_pipes.first().map(|s| s.c_wert).unwrap_or(120.0);
        record.element_name = own.element_name.clone();
        record.role_letter = role_letter(&element.role).to_string();
        record.element_name_copy = own.element_name.clone();
        record.ref_from = boundary_ref(0);
        record.ref_to = boundary_ref(boundaries.len() - 1);
        record.sub_count = sub_pipes.len() as u32;
        record.sub_pipes = sub_pipes;
        records.entry(record.role_code).or_default().push(record);
    }
    if dead_ends > 0 {
        notes.push(format!(
            "{dead_ends} pipe end(s) without a sprinkler or connection (open ends)"
        ));
    }

    // Fill the streams.
    let template_type = project
        .streams
        .iter()
        .find_map(|stream| match &stream.kind {
            StreamKind::Sprinkler(list) => list.records.first().cloned(),
            _ => None,
        });
    for stream in &mut project.streams {
        match &mut stream.kind {
            StreamKind::PipeList(list) => {
                let pipes = records.remove(&list.list_field2).unwrap_or_default();
                list.count = pipes.len() as u32;
                list.pipes = pipes;
            }
            StreamKind::Sprinkler(list) => {
                let Some(template) = template_type.clone() else {
                    continue;
                };
                list.records = types
                    .iter()
                    .enumerate()
                    .map(|(t, kind)| sprinkler_type(&template, t, kind))
                    .collect();
                list.count = list.records.len() as u32;
                list.list_field1 = list.records.len() as i32;
            }
            StreamKind::Stempelfeld(anlage) => {
                // Arbeitsweise: the mode index the format stores. `2` =
                // "Berechnung des ungünstigsten Sprinklers" (required pressure
                // at the feed, 2/1 in every known file), `0` = "Druck am
                // Einspeisepunkt" with the pressure in `+0x58`.
                match calculation {
                    SprCalculation::RequiredSupply => {
                        anlage.unknown_obj_0xc0 = 2;
                        anlage.unknown_obj_0xc4 = 1;
                        anlage.unknown_double_0x58 = 5.0;
                    }
                    SprCalculation::GivenSupply { pressure_bar } => {
                        anlage.unknown_obj_0xc0 = 0;
                        anlage.unknown_obj_0xc4 = 0;
                        anlage.unknown_double_0x58 = pressure_bar;
                    }
                }
                // The calculated Wirkfläche.
                anlage.unknown_obj_0xc8 = active.max(1) as i32;
            }
            StreamKind::Projektdaten(data) => {
                if !name.trim().is_empty() {
                    data.header.title = name.trim().to_string();
                }
                let count = flowing_nodes.len() as i32;
                if data.proj.unknown_obj_0xa8.is_some() {
                    data.proj.unknown_obj_0xa8 = Some(count);
                }
                if let Some(tail) = data.tail.as_mut() {
                    tail.unknown_obj_0x179c = count;
                }
            }
            _ => {}
        }
    }
    if !records.is_empty() {
        notes.push("some pipe roles have no WinSprink list and were left out".to_string());
    }
    Ok(SprExport { file, notes })
}

/// The node where the pump discharge joins the network: walking from the
/// supply along single pipes, the first junction after a pump node. `None`
/// without pumps or when the path branches before a pump.
fn pump_header(
    network: &Network,
    supply: NodeId,
    adjacency: &HashMap<NodeId, Vec<(PipeId, NodeId)>>,
) -> Option<NodeId> {
    let pumps: BTreeSet<NodeId> = network.pumps.values().filter_map(|p| p.node).collect();
    if pumps.is_empty() {
        return None;
    }
    let (mut previous, mut node) = (None, supply);
    let mut passed_pump = pumps.contains(&node);
    for _ in 0..=network.nodes.len() {
        let next: Vec<NodeId> = adjacency
            .get(&node)
            .into_iter()
            .flatten()
            .map(|(_, other)| *other)
            .filter(|other| Some(*other) != previous)
            .collect();
        match next.as_slice() {
            [single] => {
                previous = Some(node);
                node = *single;
                passed_pump |= pumps.contains(&node);
            }
            [] => return None,
            _ => return passed_pump.then_some(node),
        }
    }
    None
}

/// Nodes reachable from `start` without passing `blocked`.
fn reachable_without(
    start: NodeId,
    blocked: NodeId,
    adjacency: &HashMap<NodeId, Vec<(PipeId, NodeId)>>,
) -> BTreeSet<NodeId> {
    let mut seen = BTreeSet::from([start]);
    let mut queue = VecDeque::from([start]);
    while let Some(node) = queue.pop_front() {
        for (_, other) in adjacency.get(&node).into_iter().flatten() {
            if *other != blocked && seen.insert(*other) {
                queue.push_back(*other);
            }
        }
    }
    seen
}

/// Same DN and the same effective inner diameter: one `.SPR` segment has one
/// diameter, so a pipe with its own bore (an override) starts a new segment.
/// Merged into its neighbours, one 207.3 mm DN200 pipe gave a whole 90 m main
/// that bore.
fn same_bore(a: &spri_model::Pipe, b: &spri_model::Pipe) -> bool {
    let bore = |p: &spri_model::Pipe| p.inner_diameter_override.unwrap_or(p.inner_diameter).mm();
    a.nominal_dn == b.nominal_dn && (bore(a) - bore(b)).abs() < 0.05
}

/// One sprinkler type of the export.
#[derive(Debug, Clone, Copy)]
struct SprinklerType {
    k: f64,
    min_bar: f64,
    area: f64,
    density: f64,
    /// Arm-over (connection) length, m, and DN; 0 / 0 without one.
    arm_m: f64,
    arm_dn: u32,
}

/// One sprinkler type record from the template.
fn sprinkler_type(template: &CSpriObj, index: usize, kind: &SprinklerType) -> CSpriObj {
    let mut record = template.clone();
    record.name = format!("S{}", index + 1);
    record.k_factor = IntOrDouble::Double(kind.k);
    record.min_pressure_bar = Some(kind.min_bar);
    if kind.area > 0.0 && kind.density > 0.0 {
        record.design_area_m2 = kind.area;
        record.water_density_mm_per_min = kind.density;
        record.negative_water_outflow_rate = -(kind.area * kind.density);
    }
    // Connection: `d1` = length (report "Länge"), a separate field = DN
    // ("DN-Wert Sprinkler"); the calculation takes the inner diameter from its
    // own table.
    if kind.arm_dn > 0 {
        record.unknown_d1 = kind.arm_m;
        record.unknown_obj_0x88 = kind.arm_dn as i32;
    } else {
        record.unknown_d1 = 0.0;
    }
    record
}

fn role_code(role: &PipeRole) -> i32 {
    match role {
        PipeRole::Strangrohr | PipeRole::Other(_) => 2,
        PipeRole::FallSteigrohr => 3,
        PipeRole::Verteilerleitung => 4,
        PipeRole::Hauptverteilerleitung => 5,
        PipeRole::Zuleitung => 6,
    }
}

fn role_letter(role: &PipeRole) -> &'static str {
    match role {
        PipeRole::Strangrohr | PipeRole::Other(_) => "R",
        PipeRole::FallSteigrohr => "F",
        PipeRole::Verteilerleitung => "V",
        PipeRole::Hauptverteilerleitung => "H",
        PipeRole::Zuleitung => "Z",
    }
}

fn role_title(role: &PipeRole) -> &'static str {
    match role {
        PipeRole::Strangrohr | PipeRole::Other(_) => "Strangrohr",
        PipeRole::FallSteigrohr => "Fall- und Steigrohr",
        PipeRole::Verteilerleitung => "Verteilerleitung",
        PipeRole::Hauptverteilerleitung => "Hauptverteilerleitung",
        PipeRole::Zuleitung => "Zuleitung",
    }
}
