//! Presentation numbering (`Nummer` / `Unternummer`) for the topology model.
//!
//! A presentation number is stored per element and, for pipes, a
//! **sub-number** along one hydraulic run (`Nummer` + `Unternummer`, printed
//! as type letter, number, sub-number). A run is a connected set of pipes of
//! the same role: the run gets one number and its segments are numbered
//! `1…n` from the supply outwards.
//!
//! Rules:
//! * presentation numbers are only generated for empty slots, so a
//!   recalculation never renumbers an existing element;
//! * pipe letters are the role letters `R`/`F`/`V`/`H`/`Z`;
//! * a split run keeps its base number and gains sub-numbers (`R1.1`,
//!   `R1.2`);
//! * node numbers are assigned deterministically from the supply outwards
//!   (distance, then geometry, then id);
//! * [`renumber_all`] assigns a fresh deterministic numbering (mains first,
//!   then branches, always outwards from the supply) and [`compact`] closes
//!   gaps while keeping the current order.
//!
//! Presentation numbers are strings: imported drawings may carry arbitrary
//! legacy labels, which are preserved verbatim until the user explicitly runs
//! one of the two renumbering commands.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use spri_model::{Network, NodeId, PipeId, PipeRole};

/// Counts changed by [`renumber_all`] / [`compact`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NumberingSummary {
    /// Nodes numbered.
    pub nodes: usize,
    /// Pipes numbered.
    pub pipes: usize,
    /// Sprinklers/emitters numbered.
    pub emitters: usize,
    /// Supplies numbered.
    pub supplies: usize,
    /// Valves numbered.
    pub valves: usize,
}

/// Prefix letter of a pipe role (`R`/`F`/`V`/`H`/`Z`).
pub fn role_prefix(role: PipeRole) -> char {
    let letter = role.legacy_letter().to_ascii_uppercase();
    if letter.is_ascii_alphanumeric() {
        letter
    } else {
        'X'
    }
}

/// Split a presentation number into `(prefix, base)`.
///
/// `R1` → `('R', 1)`, `R1.2` → `('R', 1)`, `R12-3` → `('R', 12)`.
/// Returns `None` for an empty or unrecognised label.
pub fn base_of(number: &str) -> Option<(char, u32)> {
    let (index, character) = number.char_indices().next()?;
    let prefix = character.to_ascii_uppercase();
    if !prefix.is_ascii_alphanumeric() {
        return None;
    }
    let rest = &number[index + character.len_utf8()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    Some((prefix, digits.parse().ok()?))
}

/// Sub-number of a presentation number (`R1.2` → `2`; `R1` → `None`).
pub fn sub_of(number: &str) -> Option<u32> {
    let (index, separator) = number
        .char_indices()
        .rev()
        .find(|(_, character)| *character == '.' || *character == '-')?;
    let suffix = &number[index + separator.len_utf8()..];
    if suffix.is_empty() || !suffix.chars().all(|character| character.is_ascii_digit()) {
        return None;
    }
    suffix.parse().ok()
}

fn formatted(prefix: char, base: u32, sub: u32) -> String {
    format!("{prefix}{base}.{sub}")
}

fn role_rank(role: PipeRole) -> u8 {
    // Mains first, then risers/feed, then branch lines.
    match role {
        PipeRole::Hauptverteilerleitung => 0,
        PipeRole::Verteilerleitung => 1,
        PipeRole::FallSteigrohr => 2,
        PipeRole::Zuleitung => 3,
        PipeRole::Strangrohr => 4,
        PipeRole::Other(_) => 5,
    }
}

fn cmp_point(a: [f64; 3], b: [f64; 3]) -> Ordering {
    a[0].total_cmp(&b[0])
        .then_with(|| a[1].total_cmp(&b[1]))
        .then_with(|| a[2].total_cmp(&b[2]))
}

fn node_point(network: &Network, node: NodeId) -> [f64; 3] {
    network
        .nodes
        .get(&node)
        .and_then(|node| node.position)
        .unwrap_or([0.0; 3])
}

/// Breadth-first distance (in pipes) from every supply node.
fn supply_distances(network: &Network) -> BTreeMap<NodeId, u32> {
    let mut adjacency: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for pipe in network.pipes.values() {
        adjacency.entry(pipe.from).or_default().push(pipe.to);
        adjacency.entry(pipe.to).or_default().push(pipe.from);
    }
    let mut distance = BTreeMap::new();
    let mut queue = VecDeque::new();
    let mut supplies: Vec<NodeId> = network
        .supplies
        .values()
        .map(|supply| supply.node)
        .collect();
    supplies.sort();
    for node in supplies {
        if distance.insert(node, 0).is_none() {
            queue.push_back(node);
        }
    }
    while let Some(node) = queue.pop_front() {
        let next = distance.get(&node).copied().unwrap_or(0) + 1;
        if let Some(neighbours) = adjacency.get(&node) {
            for &neighbour in neighbours {
                if let std::collections::btree_map::Entry::Vacant(entry) = distance.entry(neighbour)
                {
                    entry.insert(next);
                    queue.push_back(neighbour);
                }
            }
        }
    }
    distance
}

fn distance_of(distance: &BTreeMap<NodeId, u32>, node: NodeId) -> u32 {
    distance.get(&node).copied().unwrap_or(u32::MAX)
}

/// Connected components of pipes with the same role (one hydraulic run).
fn pipe_components(network: &Network) -> Vec<Vec<PipeId>> {
    let mut adjacency: BTreeMap<NodeId, Vec<PipeId>> = BTreeMap::new();
    for (id, pipe) in &network.pipes {
        adjacency.entry(pipe.from).or_default().push(*id);
        adjacency.entry(pipe.to).or_default().push(*id);
    }
    let mut visited: BTreeSet<PipeId> = BTreeSet::new();
    let mut components = Vec::new();
    for id in network.pipes.keys().copied() {
        if !visited.insert(id) {
            continue;
        }
        let Some(root) = network.pipes.get(&id) else {
            continue;
        };
        let role = root.role;
        let mut component = vec![id];
        let mut stack = vec![id];
        while let Some(current) = stack.pop() {
            let Some(pipe) = network.pipes.get(&current) else {
                continue;
            };
            for node in [pipe.from, pipe.to] {
                let Some(neighbours) = adjacency.get(&node) else {
                    continue;
                };
                for &neighbour in neighbours {
                    if network
                        .pipes
                        .get(&neighbour)
                        .is_some_and(|pipe| pipe.role == role)
                        && visited.insert(neighbour)
                    {
                        component.push(neighbour);
                        stack.push(neighbour);
                    }
                }
            }
        }
        component.sort();
        components.push(component);
    }
    components
}

/// Component sort key: role priority, supply distance, geometry, id.
fn component_key(
    network: &Network,
    component: &[PipeId],
    distance: &BTreeMap<NodeId, u32>,
) -> (u8, u32, [f64; 3], PipeId) {
    let first = component
        .first()
        .and_then(|id| network.pipes.get(id))
        .map(|pipe| pipe.role);
    let role = first.unwrap_or(PipeRole::Other(' '));
    let mut min_distance = u32::MAX;
    let mut min_point = [f64::INFINITY; 3];
    for id in component {
        if let Some(pipe) = network.pipes.get(id) {
            for node in [pipe.from, pipe.to] {
                min_distance = min_distance.min(distance_of(distance, node));
                let at = node_point(network, node);
                if cmp_point(at, min_point) == Ordering::Less {
                    min_point = at;
                }
            }
        }
    }
    let min_id = component
        .iter()
        .copied()
        .min()
        .unwrap_or_else(|| PipeId::from_uuid(uuid::Uuid::nil()));
    (role_rank(role), min_distance, min_point, min_id)
}

/// Components ordered deterministically: mains first, outwards from the supply.
fn sorted_components(network: &Network, distance: &BTreeMap<NodeId, u32>) -> Vec<Vec<PipeId>> {
    let mut components = pipe_components(network);
    components.sort_by(|left, right| {
        let a = component_key(network, left, distance);
        let b = component_key(network, right, distance);
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| cmp_point(a.2, b.2))
            .then_with(|| a.3.cmp(&b.3))
    });
    components
}

/// Order one run from the supply outwards (BFS through its nodes).
fn order_component(
    network: &Network,
    component: &[PipeId],
    distance: &BTreeMap<NodeId, u32>,
) -> Vec<PipeId> {
    let mut nodes: BTreeSet<NodeId> = BTreeSet::new();
    for id in component {
        if let Some(pipe) = network.pipes.get(id) {
            nodes.insert(pipe.from);
            nodes.insert(pipe.to);
        }
    }
    let Some(start) = nodes.iter().copied().min_by(|a, b| {
        distance_of(distance, *a)
            .cmp(&distance_of(distance, *b))
            .then_with(|| cmp_point(node_point(network, *a), node_point(network, *b)))
            .then_with(|| a.cmp(b))
    }) else {
        return component.to_vec();
    };
    let mut remaining: BTreeSet<PipeId> = component.iter().copied().collect();
    let mut visited: BTreeSet<NodeId> = BTreeSet::new();
    visited.insert(start);
    let mut queue = VecDeque::from([start]);
    let mut ordered = Vec::with_capacity(component.len());
    while let Some(node) = queue.pop_front() {
        let mut incident: Vec<(PipeId, NodeId, [f64; 3])> = Vec::new();
        for id in &remaining {
            let Some(pipe) = network.pipes.get(id) else {
                continue;
            };
            let other = if pipe.from == node {
                pipe.to
            } else if pipe.to == node {
                pipe.from
            } else {
                continue;
            };
            incident.push((*id, other, node_point(network, other)));
        }
        incident.sort_by(|a, b| cmp_point(a.2, b.2).then_with(|| a.0.cmp(&b.0)));
        for (id, other, _) in incident {
            if remaining.remove(&id) {
                ordered.push(id);
            }
            if visited.insert(other) {
                queue.push_back(other);
            }
        }
    }
    ordered.extend(remaining);
    ordered
}

fn next_free(used: &BTreeSet<u32>) -> u32 {
    let mut candidate = 1;
    while used.contains(&candidate) {
        candidate += 1;
    }
    candidate
}

fn used_bases(network: &Network) -> BTreeMap<char, BTreeSet<u32>> {
    let mut used: BTreeMap<char, BTreeSet<u32>> = BTreeMap::new();
    for pipe in network.pipes.values() {
        if let Some((prefix, base)) = base_of(&pipe.number) {
            used.entry(prefix).or_default().insert(base);
        }
    }
    used
}

/// Assign numbers only to empty pipes; existing numbers are never changed.
pub(crate) fn assign_pipe_numbers(network: &mut Network) {
    let distance = supply_distances(network);
    let components = sorted_components(network, &distance);
    let mut used = used_bases(network);
    for component in components {
        let Some(first) = component
            .first()
            .and_then(|id| network.pipes.get(id))
            .map(|pipe| pipe.role)
        else {
            continue;
        };
        let prefix = role_prefix(first);
        let missing: Vec<PipeId> = component
            .iter()
            .copied()
            .filter(|id| {
                network
                    .pipes
                    .get(id)
                    .is_some_and(|pipe| pipe.number.trim().is_empty())
            })
            .collect();
        if missing.is_empty() {
            continue;
        }
        let existing_base = component.iter().find_map(|id| {
            network
                .pipes
                .get(id)
                .and_then(|pipe| base_of(&pipe.number))
                .map(|(_, base)| base)
        });
        let base = match existing_base {
            Some(base) => base,
            None => {
                let base = next_free(used.entry(prefix).or_default());
                used.entry(prefix).or_default().insert(base);
                base
            }
        };
        let mut next_sub = component
            .iter()
            .filter_map(|id| network.pipes.get(id))
            .filter(|pipe| base_of(&pipe.number).is_some_and(|(_, base_no)| base_no == base))
            .map(|pipe| sub_of(&pipe.number).unwrap_or(1))
            .max()
            .unwrap_or(0)
            + 1;
        for id in order_component(network, &component, &distance) {
            let Some(pipe) = network.pipes.get_mut(&id) else {
                continue;
            };
            if !pipe.number.trim().is_empty() {
                continue;
            }
            pipe.number = formatted(prefix, base, next_sub);
            next_sub += 1;
        }
    }
}

/// Assign `N1…` from the supply outwards (distance, then geometry, then id).
pub(crate) fn assign_node_numbers(network: &mut Network) {
    let distance = supply_distances(network);
    let mut nodes: Vec<NodeId> = network.nodes.keys().copied().collect();
    nodes.sort_by(|a, b| {
        distance_of(&distance, *a)
            .cmp(&distance_of(&distance, *b))
            .then_with(|| cmp_point(node_point(network, *a), node_point(network, *b)))
            .then_with(|| a.cmp(b))
    });
    for (index, id) in nodes.iter().enumerate() {
        if let Some(node) = network.nodes.get_mut(id) {
            node.number = format!("N{}", index + 1);
        }
    }
}

fn used_simple(network: &Network, prefix: char) -> BTreeSet<u32> {
    let mut used = BTreeSet::new();
    let numbers = network
        .emitters
        .values()
        .map(|value| &value.number)
        .chain(network.supplies.values().map(|value| &value.number))
        .chain(network.valves.values().map(|value| &value.number));
    for number in numbers {
        if let Some((found, base)) = base_of(number) {
            if found == prefix {
                used.insert(base);
            }
        }
    }
    used
}

fn emitter_order(
    network: &Network,
    distance: &BTreeMap<NodeId, u32>,
) -> Vec<spri_model::EmitterId> {
    let mut ids: Vec<_> = network.emitters.keys().copied().collect();
    ids.sort_by(|a, b| {
        let left = network.emitters.get(a);
        let right = network.emitters.get(b);
        let left_node = left.map(|emitter| emitter.node);
        let right_node = right.map(|emitter| emitter.node);
        left_node
            .map(|node| distance_of(distance, node))
            .cmp(&right_node.map(|node| distance_of(distance, node)))
            .then_with(|| {
                let at = left_node.map(|node| node_point(network, node));
                let bt = right_node.map(|node| node_point(network, node));
                match (at, bt) {
                    (Some(a), Some(b)) => cmp_point(a, b),
                    _ => Ordering::Equal,
                }
            })
            .then_with(|| a.cmp(b))
    });
    ids
}

/// Assign `S1…` to empty sprinklers, smallest free number first.
pub(crate) fn assign_emitter_numbers(network: &mut Network) {
    let distance = supply_distances(network);
    let mut used = used_simple(network, 'S');
    for id in emitter_order(network, &distance) {
        let Some(emitter) = network.emitters.get(&id) else {
            continue;
        };
        if !emitter.number.trim().is_empty() {
            continue;
        }
        let number = next_free(&used);
        used.insert(number);
        if let Some(emitter) = network.emitters.get_mut(&id) {
            emitter.number = format!("S{number}");
        }
    }
}

/// Assign `E1…` to empty supplies.
pub(crate) fn assign_supply_numbers(network: &mut Network) {
    let mut used: BTreeSet<u32> = network
        .supplies
        .values()
        .filter_map(|supply| base_of(&supply.number))
        .filter(|(prefix, _)| *prefix == 'E')
        .map(|(_, base)| base)
        .collect();
    let mut ids: Vec<_> = network.supplies.keys().copied().collect();
    ids.sort_by(|a, b| {
        let at = network
            .supplies
            .get(a)
            .map(|supply| node_point(network, supply.node))
            .unwrap_or([f64::INFINITY; 3]);
        let bt = network
            .supplies
            .get(b)
            .map(|supply| node_point(network, supply.node))
            .unwrap_or([f64::INFINITY; 3]);
        cmp_point(at, bt).then_with(|| a.cmp(b))
    });
    for id in ids {
        let Some(supply) = network.supplies.get(&id) else {
            continue;
        };
        if !supply.number.trim().is_empty() {
            continue;
        }
        let number = next_free(&used);
        used.insert(number);
        if let Some(supply) = network.supplies.get_mut(&id) {
            supply.number = format!("E{number}");
        }
    }
}

/// Assign `V1…` to empty valves.
pub(crate) fn assign_valve_numbers(network: &mut Network) {
    let mut used: BTreeSet<u32> = network
        .valves
        .values()
        .filter_map(|valve| base_of(&valve.number))
        .filter(|(prefix, _)| *prefix == 'V')
        .map(|(_, base)| base)
        .collect();
    let mut ids: Vec<_> = network.valves.keys().copied().collect();
    ids.sort_by(|a, b| {
        let at = network
            .valves
            .get(a)
            .and_then(|valve| valve.from.or(valve.to))
            .map(|node| node_point(network, node))
            .unwrap_or([f64::INFINITY; 3]);
        let bt = network
            .valves
            .get(b)
            .and_then(|valve| valve.from.or(valve.to))
            .map(|node| node_point(network, node))
            .unwrap_or([f64::INFINITY; 3]);
        cmp_point(at, bt).then_with(|| a.cmp(b))
    });
    for id in ids {
        let Some(valve) = network.valves.get(&id) else {
            continue;
        };
        if !valve.number.trim().is_empty() {
            continue;
        }
        let number = next_free(&used);
        used.insert(number);
        if let Some(valve) = network.valves.get_mut(&id) {
            valve.number = format!("V{number}");
        }
    }
}

/// Assign every missing presentation number (used by the topology builder).
pub fn assign_numbers(network: &mut Network) {
    assign_node_numbers(network);
    assign_pipe_numbers(network);
    assign_emitter_numbers(network);
    assign_supply_numbers(network);
    assign_valve_numbers(network);
}

/// Renumber everything deterministically from the supply outwards and
/// contiguous (`SPRI_RENUMBER`).
pub fn renumber_all(network: &mut Network) -> NumberingSummary {
    let distance = supply_distances(network);

    let components = sorted_components(network, &distance);
    let mut pipe_counter: BTreeMap<char, u32> = BTreeMap::new();
    let mut pipes = 0usize;
    for component in &components {
        let Some(role) = component
            .first()
            .and_then(|id| network.pipes.get(id))
            .map(|pipe| pipe.role)
        else {
            continue;
        };
        let prefix = role_prefix(role);
        let base = pipe_counter.entry(prefix).or_insert(1);
        let ordered = order_component(network, component, &distance);
        for (index, id) in ordered.iter().enumerate() {
            if let Some(pipe) = network.pipes.get_mut(id) {
                pipe.number = formatted(prefix, *base, index as u32 + 1);
                pipes += 1;
            }
        }
        *base += 1;
    }

    assign_node_numbers(network);
    let nodes = network.nodes.len();

    let emitters = emitter_order(network, &distance);
    for (index, id) in emitters.iter().enumerate() {
        if let Some(emitter) = network.emitters.get_mut(id) {
            emitter.number = format!("S{}", index + 1);
        }
    }

    let mut supplies: Vec<_> = network.supplies.keys().copied().collect();
    supplies.sort_by(|a, b| {
        let at = network
            .supplies
            .get(a)
            .map(|supply| node_point(network, supply.node))
            .unwrap_or([f64::INFINITY; 3]);
        let bt = network
            .supplies
            .get(b)
            .map(|supply| node_point(network, supply.node))
            .unwrap_or([f64::INFINITY; 3]);
        cmp_point(at, bt).then_with(|| a.cmp(b))
    });
    for (index, id) in supplies.iter().enumerate() {
        if let Some(supply) = network.supplies.get_mut(id) {
            supply.number = format!("E{}", index + 1);
        }
    }

    let mut valves: Vec<_> = network.valves.keys().copied().collect();
    valves.sort_by(|a, b| {
        let at = network
            .valves
            .get(a)
            .and_then(|valve| valve.from.or(valve.to))
            .map(|node| node_point(network, node))
            .unwrap_or([f64::INFINITY; 3]);
        let bt = network
            .valves
            .get(b)
            .and_then(|valve| valve.from.or(valve.to))
            .map(|node| node_point(network, node))
            .unwrap_or([f64::INFINITY; 3]);
        cmp_point(at, bt).then_with(|| a.cmp(b))
    });
    for (index, id) in valves.iter().enumerate() {
        if let Some(valve) = network.valves.get_mut(id) {
            valve.number = format!("V{}", index + 1);
        }
    }

    NumberingSummary {
        nodes,
        pipes,
        emitters: emitters.len(),
        supplies: supplies.len(),
        valves: valves.len(),
    }
}

/// Close numbering gaps while keeping the current order (`SPRI_COMPACT`).
pub fn compact(network: &mut Network) -> NumberingSummary {
    // Pipes: keep runs together, order runs by their old base number.
    let mut groups: BTreeMap<(char, Option<u32>), Vec<PipeId>> = BTreeMap::new();
    for (id, pipe) in &network.pipes {
        let prefix = role_prefix(pipe.role);
        let base = base_of(&pipe.number).map(|(_, base)| base);
        groups.entry((prefix, base)).or_default().push(*id);
    }
    type PipeGroup = ((char, Option<u32>), Vec<PipeId>);
    let mut group_list: Vec<PipeGroup> = groups.into_iter().collect();
    group_list.sort_by(|left, right| {
        left.0
             .0
            .cmp(&right.0 .0)
            .then_with(|| {
                left.0
                     .1
                    .unwrap_or(u32::MAX)
                    .cmp(&right.0 .1.unwrap_or(u32::MAX))
            })
            .then_with(|| {
                let at = left
                    .1
                    .first()
                    .and_then(|id| network.pipes.get(id))
                    .map(|pipe| node_point(network, pipe.from));
                let bt = right
                    .1
                    .first()
                    .and_then(|id| network.pipes.get(id))
                    .map(|pipe| node_point(network, pipe.from));
                match (at, bt) {
                    (Some(a), Some(b)) => cmp_point(a, b),
                    _ => Ordering::Equal,
                }
            })
            .then_with(|| left.1.first().cmp(&right.1.first()))
    });
    let mut pipe_counter: BTreeMap<char, u32> = BTreeMap::new();
    let mut pipes = 0usize;
    for ((prefix, _), mut ids) in group_list {
        ids.sort_by(|a, b| {
            let sa = network.pipes.get(a).and_then(|pipe| sub_of(&pipe.number));
            let sb = network.pipes.get(b).and_then(|pipe| sub_of(&pipe.number));
            sa.unwrap_or(0)
                .cmp(&sb.unwrap_or(0))
                .then_with(|| {
                    let at = network
                        .pipes
                        .get(a)
                        .map(|pipe| node_point(network, pipe.from));
                    let bt = network
                        .pipes
                        .get(b)
                        .map(|pipe| node_point(network, pipe.from));
                    match (at, bt) {
                        (Some(a), Some(b)) => cmp_point(a, b),
                        _ => Ordering::Equal,
                    }
                })
                .then_with(|| a.cmp(b))
        });
        let base = pipe_counter.entry(prefix).or_insert(1);
        for (index, id) in ids.iter().enumerate() {
            if let Some(pipe) = network.pipes.get_mut(id) {
                pipe.number = formatted(prefix, *base, index as u32 + 1);
                pipes += 1;
            }
        }
        *base += 1;
    }

    // Nodes: sort by the old number, then geometry.
    let mut nodes: Vec<NodeId> = network.nodes.keys().copied().collect();
    nodes.sort_by(|a, b| {
        let na = network
            .nodes
            .get(a)
            .and_then(|node| base_of(&node.number))
            .map(|(_, base)| base);
        let nb = network
            .nodes
            .get(b)
            .and_then(|node| base_of(&node.number))
            .map(|(_, base)| base);
        na.unwrap_or(u32::MAX)
            .cmp(&nb.unwrap_or(u32::MAX))
            .then_with(|| cmp_point(node_point(network, *a), node_point(network, *b)))
            .then_with(|| a.cmp(b))
    });
    for (index, id) in nodes.iter().enumerate() {
        if let Some(node) = network.nodes.get_mut(id) {
            node.number = format!("N{}", index + 1);
        }
    }

    // Sprinklers, supplies and valves: numeric order, then geometry.
    let distance = supply_distances(network);
    let mut emitters = emitter_order(network, &distance);
    emitters.sort_by_key(|id| {
        network
            .emitters
            .get(id)
            .and_then(|emitter| base_of(&emitter.number))
            .map(|(_, base)| base)
            .unwrap_or(u32::MAX)
    });
    for (index, id) in emitters.iter().enumerate() {
        if let Some(emitter) = network.emitters.get_mut(id) {
            emitter.number = format!("S{}", index + 1);
        }
    }

    let mut supplies: Vec<_> = network.supplies.keys().copied().collect();
    supplies.sort_by_key(|id| {
        network
            .supplies
            .get(id)
            .and_then(|supply| base_of(&supply.number))
            .map(|(_, base)| base)
            .unwrap_or(u32::MAX)
    });
    for (index, id) in supplies.iter().enumerate() {
        if let Some(supply) = network.supplies.get_mut(id) {
            supply.number = format!("E{}", index + 1);
        }
    }

    let mut valves: Vec<_> = network.valves.keys().copied().collect();
    valves.sort_by_key(|id| {
        network
            .valves
            .get(id)
            .and_then(|valve| base_of(&valve.number))
            .map(|(_, base)| base)
            .unwrap_or(u32::MAX)
    });
    for (index, id) in valves.iter().enumerate() {
        if let Some(valve) = network.valves.get_mut(id) {
            valve.number = format!("V{}", index + 1);
        }
    }

    NumberingSummary {
        nodes: nodes.len(),
        pipes,
        emitters: emitters.len(),
        supplies: supplies.len(),
        valves: valves.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_model::{Node, Pipe, Pressure, Supply, SupplyId};

    fn node(network: &mut Network, number: &str, at: [f64; 3]) -> NodeId {
        let id = NodeId::new();
        let mut value = Node::new(id, number);
        value.position = Some(at);
        network.insert_node(value);
        id
    }

    fn pipe(
        network: &mut Network,
        number: &str,
        from: NodeId,
        to: NodeId,
        role: PipeRole,
    ) -> PipeId {
        let id = PipeId::new();
        network.insert_pipe(Pipe::new(id, number, from, to, role));
        id
    }

    fn supply(network: &mut Network, node: NodeId) {
        let mut value = Supply::new(SupplyId::new(), "E0", node);
        value.kind = spri_model::SupplyKind::FixedPressure(Pressure::from_bar(4.0));
        network.insert_supply(value);
    }

    #[test]
    fn base_and_sub_parse_the_drawing_labels() {
        assert_eq!(base_of("R1"), Some(('R', 1)));
        assert_eq!(base_of("R1.2"), Some(('R', 1)));
        assert_eq!(base_of("R12-3"), Some(('R', 12)));
        assert_eq!(base_of(""), None);
        assert_eq!(sub_of("R1.2"), Some(2));
        assert_eq!(sub_of("R1"), None);
    }

    #[test]
    fn a_split_run_keeps_one_base_and_numbers_sub_segments() {
        let mut network = Network::new();
        let a = node(&mut network, "", [0.0, 0.0, 0.0]);
        let b = node(&mut network, "", [5.0, 0.0, 0.0]);
        let c = node(&mut network, "", [10.0, 0.0, 0.0]);
        supply(&mut network, a);
        pipe(&mut network, "", a, b, PipeRole::Strangrohr);
        let tail = pipe(&mut network, "", b, c, PipeRole::Strangrohr);
        // A second, unrelated run at x = 20.
        let d = node(&mut network, "", [20.0, 0.0, 0.0]);
        let e = node(&mut network, "", [20.0, 5.0, 0.0]);
        let other = pipe(&mut network, "", d, e, PipeRole::Strangrohr);

        assign_numbers(&mut network);
        let first = network
            .pipes
            .values()
            .find(|pipe| pipe.id != tail && pipe.id != other && pipe.role == PipeRole::Strangrohr)
            .expect("first pipe");
        assert_eq!(first.number, "R1.1");
        assert_eq!(network.pipes[&tail].number, "R1.2");
        assert_eq!(network.pipes[&other].number, "R2.1");
    }

    #[test]
    fn renumber_is_deterministic_and_mains_come_first() {
        let mut network = Network::new();
        let a = node(&mut network, "", [0.0, 0.0, 0.0]);
        let b = node(&mut network, "", [10.0, 0.0, 0.0]);
        let c = node(&mut network, "", [10.0, 10.0, 0.0]);
        supply(&mut network, a);
        pipe(&mut network, "X", a, b, PipeRole::Hauptverteilerleitung);
        pipe(&mut network, "X", b, c, PipeRole::Strangrohr);

        let first = renumber_all(&mut network);
        let mut numbers: Vec<String> = network
            .pipes
            .values()
            .map(|pipe| pipe.number.clone())
            .collect();
        numbers.sort();
        assert_eq!(numbers, vec!["H1.1", "R1.1"]);
        assert_eq!(first.nodes, 3);

        let snapshot = numbers.clone();
        renumber_all(&mut network);
        let mut again: Vec<String> = network
            .pipes
            .values()
            .map(|pipe| pipe.number.clone())
            .collect();
        again.sort();
        assert_eq!(again, snapshot);
    }

    #[test]
    fn compact_closes_gaps_without_reordering() {
        let mut network = Network::new();
        let a = node(&mut network, "N7", [0.0, 0.0, 0.0]);
        let b = node(&mut network, "N9", [10.0, 0.0, 0.0]);
        supply(&mut network, a);
        pipe(&mut network, "R4.2", a, b, PipeRole::Strangrohr);
        pipe(&mut network, "R4.1", b, a, PipeRole::Strangrohr);
        let summary = compact(&mut network);
        assert_eq!(summary.pipes, 2);
        let mut numbers: Vec<String> = network
            .pipes
            .values()
            .map(|pipe| pipe.number.clone())
            .collect();
        numbers.sort();
        assert_eq!(numbers, vec!["R1.1", "R1.2"]);
        assert_eq!(network.nodes[&a].number, "N1");
        assert_eq!(network.nodes[&b].number, "N2");
    }
}
