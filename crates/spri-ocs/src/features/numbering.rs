//! Element numbering (Nummerierung).
//!
//! Pipes are numbered with a type letter plus a number and a sub-number
//! (`R1.2`, `F3.1`, …; format `%c%i-%i`,
//! `Nummer`/`Unternummer`), sprinklers `S1…`
//! (Sprinkler), nodes `N1…` and supplies/valves
//! with their own series. The topology builder assigns a number to every new
//! element ([`spri_geom::numbering`]); this module owns the two commands that
//! change existing numbers:
//!
//! * `SPRI_RENUMBER` — renumber everything deterministically from the supply
//!   outwards, mains first, then branches, after a confirmation dialog;
//!   `SPRI_RENUMBER_APPLY` performs the work (also used by the dialog).
//! * `SPRI_COMPACT` — close gaps while keeping the current order
//!   (`updsprink`; run gap reuse).
//!
//!
//! Numbers live in the project record (`spri_model`) and are mirrored into the
//! elements' stamps (`nr` extra key) and Properties records. The
//! [`apply_to_project`] gather hook keeps the stored number of an element
//! across a recalculation by stable id; new elements only get the next free
//! number. A physical pipe split (`snap_onto_pipe`) copies the stamp, so both
//! halves inherit the run's base number and gain sub-numbers.

use crate::i18n::{t, tf};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};
use spri_geom::EntityMap;
use spri_model::{Network, NodeId, PipeId, Project};

use crate::features::{Feature, Group, Tool};
use crate::persist::{self, EntityStamp, StampedEntity};

/// Stamp `extra` key carrying an element's presentation number.
///
/// Old drawings lack the key; the project record remains authoritative, so a
/// missing key simply means "no number stored on this entity yet".
pub const STAMP_NUMBER_KEY: &str = "nr";

/// Result of [`renumber`] / [`compact`], forwarded to the command line.
pub type NumberingSummary = spri_geom::numbering::NumberingSummary;

/// Errors of the numbering commands.
#[derive(Debug, thiserror::Error)]
pub enum NumberingError {
    /// The drawing could not be gathered or persisted.
    #[error("persistence: {0}")]
    Persist(#[from] persist::PersistError),
    /// `calc::gather` rejected the drawing.
    #[error("{0}")]
    Gather(#[from] crate::calc::CalcError),
}

/// Feature registration (`SPRI_RENUMBER`, `SPRI_COMPACT`).
pub static FEATURE: Feature = Feature {
    name: "numbering",
    commands: &["SPRI_RENUMBER", "SPRI_RENUMBER_APPLY", "SPRI_COMPACT"],
    dispatch,
    tools: &[
        Tool {
            group: Group::Calculate,
            command: "SPRI_RENUMBER",
            label: "ribbon.renumber",
            icon: include_bytes!("../../icons/convert.svg"),
            large: false,
        },
        Tool {
            group: Group::Calculate,
            command: "SPRI_COMPACT",
            label: "ribbon.compact",
            icon: include_bytes!("../../icons/edit.svg"),
            large: false,
        },
    ],
};

/// Dispatch the numbering commands; `false` for unrelated command names.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let trimmed = cmd.trim();
    let (name, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (trimmed, ""),
    };
    match name {
        "SPRI_RENUMBER" => {
            if matches!(
                rest.to_ascii_lowercase().as_str(),
                "yes" | "confirm" | "apply" | "1"
            ) {
                apply(host, Mode::Renumber);
            } else {
                crate::interactive::start(host, Box::new(RenumberCommand::new()));
            }
            true
        }
        "SPRI_RENUMBER_APPLY" => {
            apply(host, Mode::Renumber);
            true
        }
        "SPRI_COMPACT" => {
            apply(host, Mode::Compact);
            true
        }
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Renumber,
    Compact,
}

fn apply(host: &mut dyn HostApi, mode: Mode) {
    if let Err(error) = run(host, mode) {
        let command = match mode {
            Mode::Renumber => "SPRI_RENUMBER",
            Mode::Compact => "SPRI_COMPACT",
        };
        host.push_error(&format!("{command}: {error}"));
    }
}

fn run(host: &mut dyn HostApi, mode: Mode) -> Result<(), NumberingError> {
    let gathered = crate::calc::gather(host)?;
    let mut project = gathered.project;
    let summary = match mode {
        Mode::Renumber => renumber(&mut project),
        Mode::Compact => compact(&mut project),
    };
    let label = match mode {
        Mode::Renumber => t("num.renumber"),
        Mode::Compact => t("num.compact_numbers"),
    };
    host.push_undo(label);
    persist::save_project(host, &project)?;
    write_numbers(host, &project, &gathered.entity_map)?;

    let verb = match mode {
        Mode::Renumber => "renumbered",
        Mode::Compact => "compacted",
    };
    host.push_info(&tf(
        "num.node_s_pipe_s_sprinkler",
        &[
            ("verb", &verb),
            ("nodes", &summary.nodes),
            ("pipes", &summary.pipes),
            ("emitters", &summary.emitters),
            ("supplies", &summary.supplies),
            ("valves", &summary.valves),
        ],
    ));
    Ok(())
}

/// Renumber everything deterministically from the supply outwards.
pub fn renumber(project: &mut Project) -> NumberingSummary {
    spri_geom::numbering::renumber_all(&mut project.network)
}

/// Close number gaps while keeping the current order.
pub fn compact(project: &mut Project) -> NumberingSummary {
    spri_geom::numbering::compact(&mut project.network)
}

/// Interactive confirmation for `SPRI_RENUMBER`.
pub struct RenumberCommand {
    pending: bool,
}

impl RenumberCommand {
    /// New command; shows the confirmation dialog first.
    pub fn new() -> Self {
        Self { pending: true }
    }
}

impl Default for RenumberCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl InteractiveCommand for RenumberCommand {
    fn prompt(&self) -> String {
        t("num.renumber_all_elements").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.pending.then(|| {
            DialogDef::new(t("num.renumber_2"))
                .width(440.0)
                .with_control(DialogControl::InfoText {
                    text: t("num.assign_a_new_deterministic_numbering").to_string(),
                    align_h: None,
                })
                .with_control(DialogControl::Checkbox {
                    id: "confirm".to_string(),
                    label: t("num.renumber_all_elements_2").to_string(),
                    default: false,
                })
        })
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        match response {
            DialogResponse::Submitted(values) => {
                self.pending = false;
                if crate::dialog_values::flag(&values, "confirm") == Some(true) {
                    crate::command_line::dispatch("SPRI_RENUMBER_APPLY")
                } else {
                    CommandStep::Cancel
                }
            }
            DialogResponse::Cancelled => {
                self.pending = false;
                CommandStep::Cancel
            }
        }
    }
}

/// Write the project's final numbers into the element stamps and Properties
/// records.
fn write_numbers(
    host: &mut dyn HostApi,
    project: &Project,
    entity_map: &EntityMap,
) -> Result<(), persist::PersistError> {
    for (id, raw) in &entity_map.pipe_entity {
        let Some(pipe) = project.network.pipes.get(id) else {
            continue;
        };
        let handle = ocs_plugin_api::host::Handle::new(*raw);
        let Ok(Some(EntityStamp::Pipe(mut stamp))) = persist::read_stamp(host, handle) else {
            continue;
        };
        if stamp.extra.get(STAMP_NUMBER_KEY).map(String::as_str) == Some(pipe.number.as_str()) {
            continue;
        }
        stamp
            .extra
            .insert(STAMP_NUMBER_KEY.to_string(), pipe.number.clone());
        persist::write_stamp_and_record(host, handle, &EntityStamp::Pipe(stamp), Some(project))?;
    }
    for (id, raw) in &entity_map.emitter_entity {
        let Some(emitter) = project.network.emitters.get(id) else {
            continue;
        };
        write_insert_number(
            host,
            ocs_plugin_api::host::Handle::new(*raw),
            &emitter.number,
            Some(project),
        )?;
    }
    for (id, raw) in &entity_map.valve_entity {
        let Some(valve) = project.network.valves.get(id) else {
            continue;
        };
        write_insert_number(
            host,
            ocs_plugin_api::host::Handle::new(*raw),
            &valve.number,
            Some(project),
        )?;
    }
    for (id, raw) in &entity_map.supply_entity {
        let Some(supply) = project.network.supplies.get(id) else {
            continue;
        };
        write_insert_number(
            host,
            ocs_plugin_api::host::Handle::new(*raw),
            &supply.number,
            Some(project),
        )?;
    }
    Ok(())
}

fn write_insert_number(
    host: &mut dyn HostApi,
    handle: ocs_plugin_api::host::Handle,
    number: &str,
    project: Option<&Project>,
) -> Result<(), persist::PersistError> {
    if number.is_empty() {
        return Ok(());
    }
    let Ok(Some(mut stamp)) = persist::read_stamp(host, handle) else {
        return Ok(());
    };
    let has = match &stamp {
        EntityStamp::Emitter(value) => value.extra.get(STAMP_NUMBER_KEY),
        EntityStamp::Valve(value) => value.extra.get(STAMP_NUMBER_KEY),
        EntityStamp::Supply(value) => value.extra.get(STAMP_NUMBER_KEY),
        EntityStamp::Pump(value) => value.extra.get(STAMP_NUMBER_KEY),
        EntityStamp::Pipe(value) => value.extra.get(STAMP_NUMBER_KEY),
        EntityStamp::Area(_) | EntityStamp::Result(_) => return Ok(()),
    };
    if has.map(String::as_str) == Some(number) {
        return Ok(());
    }
    match &mut stamp {
        EntityStamp::Emitter(value) => {
            value
                .extra
                .insert(STAMP_NUMBER_KEY.to_string(), number.to_string());
        }
        EntityStamp::Valve(value) => {
            value
                .extra
                .insert(STAMP_NUMBER_KEY.to_string(), number.to_string());
        }
        EntityStamp::Supply(value) => {
            value
                .extra
                .insert(STAMP_NUMBER_KEY.to_string(), number.to_string());
        }
        EntityStamp::Pump(value) => {
            value
                .extra
                .insert(STAMP_NUMBER_KEY.to_string(), number.to_string());
        }
        EntityStamp::Pipe(value) => {
            value
                .extra
                .insert(STAMP_NUMBER_KEY.to_string(), number.to_string());
        }
        EntityStamp::Area(_) | EntityStamp::Result(_) => return Ok(()),
    }
    persist::write_stamp_and_record(host, handle, &stamp, project)
}

/// Gather hook: keep numbers stable across a recalculation and mirror them
/// into the element stamps.
///
/// Called from `calc::gather` after the stamps have become a [`Project`].
/// `stored` is the project record loaded before the rebuild.
pub fn apply_to_project(
    host: &mut dyn HostApi,
    project: &mut Project,
    stored: &Network,
    found: &[StampedEntity],
    entity_map: &EntityMap,
) {
    preserve_stored_numbers(project, stored);
    restore_split_bases(project, stored, found, entity_map);
    give_new_elements_free_numbers(project, stored);
    write_stamp_numbers(host, project, found);
}

/// Renumber the segments of one pipe number `1, 2, 3 …` along the run
///
///
/// A physical split (`draw::symbols::snap_onto_pipe`) clones the pipe's stamp,
/// so both halves initially carry the same `Nummer`/`Unternummer`. This runs
/// after the typed identity has been applied: every group of pipes sharing one
/// number whose sub-numbers are duplicated (or missing) is ordered from the
/// supply outwards and renumbered contiguously. Groups whose sub-numbers are
/// already unique are left untouched, and a non-integer sub-number is kept
/// verbatim for the check to report.
pub(crate) fn renumber_split_segments(network: &mut Network) {
    let distance = node_distances(network);
    let mut groups: BTreeMap<String, Vec<PipeId>> = BTreeMap::new();
    for (id, pipe) in &network.pipes {
        let number = pipe.number.trim();
        if !number.is_empty() {
            groups.entry(number.to_string()).or_default().push(*id);
        }
    }
    for ids in groups.values() {
        if ids.len() < 2 || !has_broken_sub_numbers(network, ids) {
            continue;
        }
        for (index, id) in order_run(network, ids, &distance).iter().enumerate() {
            if let Some(pipe) = network.pipes.get_mut(id) {
                pipe.set_sub_number_index(index as u32 + 1);
            }
        }
    }
}

/// Whether a group's sub-numbers are duplicated or missing. Non-integer text
/// is left alone (it is reported, not rewritten).
fn has_broken_sub_numbers(network: &Network, ids: &[PipeId]) -> bool {
    let mut seen = BTreeSet::new();
    for id in ids {
        let Some(pipe) = network.pipes.get(id) else {
            continue;
        };
        let sub = pipe.sub_number.trim();
        if sub.is_empty() {
            return true;
        }
        let Ok(index) = sub.parse::<u32>() else {
            return false;
        };
        if index == 0 || !seen.insert(index) {
            return true;
        }
    }
    false
}

/// Breadth-first distance (in pipes) from every supply node.
fn node_distances(network: &Network) -> BTreeMap<NodeId, u32> {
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

fn node_point(network: &Network, node: NodeId) -> [f64; 3] {
    network
        .nodes
        .get(&node)
        .and_then(|node| node.position)
        .unwrap_or([0.0; 3])
}

fn cmp_point(a: [f64; 3], b: [f64; 3]) -> Ordering {
    a[0].total_cmp(&b[0])
        .then_with(|| a[1].total_cmp(&b[1]))
        .then_with(|| a[2].total_cmp(&b[2]))
}

fn distance_of(distance: &BTreeMap<NodeId, u32>, node: NodeId) -> u32 {
    distance.get(&node).copied().unwrap_or(u32::MAX)
}

/// Order one pipe number's segments from the supply outwards (distance, then
/// geometry, then id), matching the numbering order used elsewhere.
fn order_run(network: &Network, ids: &[PipeId], distance: &BTreeMap<NodeId, u32>) -> Vec<PipeId> {
    let mut remaining: BTreeSet<PipeId> = ids.iter().copied().collect();
    let mut nodes: BTreeSet<NodeId> = BTreeSet::new();
    for id in ids {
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
        return ids.to_vec();
    };
    let mut visited: BTreeSet<NodeId> = BTreeSet::from([start]);
    let mut queue = VecDeque::from([start]);
    let mut ordered = Vec::with_capacity(ids.len());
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
        incident.sort_by(|a, b| {
            distance_of(distance, a.1)
                .cmp(&distance_of(distance, b.1))
                .then_with(|| cmp_point(a.2, b.2))
                .then_with(|| a.0.cmp(&b.0))
        });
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

/// New elements (copies, newly drawn parts) get the topology builder's fresh
/// numbering, which restarts at 1 and may collide with the stored numbers of
/// existing elements. Every new element whose number is already taken gets
/// the next free base of its prefix (`SPRI_GROUP_COPY`, `PIP-16`).
fn give_new_elements_free_numbers(project: &mut Project, stored: &Network) {
    let network = &mut project.network;
    renumber_colliding(
        network
            .nodes
            .iter_mut()
            .map(|(id, node)| (stored.nodes.contains_key(id), &mut node.number)),
    );
    renumber_colliding(
        network
            .emitters
            .iter_mut()
            .map(|(id, emitter)| (stored.emitters.contains_key(id), &mut emitter.number)),
    );
    renumber_colliding(
        network
            .supplies
            .iter_mut()
            .map(|(id, supply)| (stored.supplies.contains_key(id), &mut supply.number)),
    );
    renumber_colliding(
        network
            .valves
            .iter_mut()
            .map(|(id, valve)| (stored.valves.contains_key(id), &mut valve.number)),
    );
    renumber_colliding(
        network
            .pumps
            .iter_mut()
            .map(|(id, pump)| (stored.pumps.contains_key(id), &mut pump.number)),
    );
    renumber_colliding_pipes(project, stored);
}

/// Per prefix letter, the highest base number in use.
fn max_bases<'a>(numbers: impl Iterator<Item = &'a str>) -> BTreeMap<char, u32> {
    let mut max: BTreeMap<char, u32> = BTreeMap::new();
    for number in numbers {
        if let Some((prefix, base)) = spri_geom::numbering::base_of(number) {
            let slot = max.entry(prefix).or_insert(0);
            *slot = (*slot).max(base);
        }
    }
    max
}

/// Entries are `(existing before this gather, number)`. A new entry whose
/// number equals another entry's number gets `prefix + (max base + 1)`; new
/// entries are handled in the order of their builder numbers so the result is
/// deterministic.
fn renumber_colliding<'a>(entries: impl Iterator<Item = (bool, &'a mut String)>) {
    let mut entries: Vec<(bool, &mut String)> = entries.collect();
    let mut max = max_bases(entries.iter().map(|(_, number)| number.as_str()));
    let mut used: BTreeSet<String> = entries
        .iter()
        .filter(|(existing, number)| *existing && !number.trim().is_empty())
        .map(|(_, number)| number.to_string())
        .collect();
    let mut fresh: Vec<&mut String> = entries
        .iter_mut()
        .filter(|(existing, _)| !*existing)
        .map(|(_, number)| &mut **number)
        .collect();
    fresh.sort_by_key(|number| {
        let (prefix, base) = spri_geom::numbering::base_of(number).unwrap_or(('~', 0));
        (prefix, base)
    });
    for number in fresh {
        let Some((prefix, _)) = spri_geom::numbering::base_of(number) else {
            continue;
        };
        if used.insert(number.clone()) {
            continue;
        }
        let slot = max.entry(prefix).or_insert(0);
        *slot += 1;
        *number = format!("{prefix}{slot}");
        used.insert(number.clone());
    }
}

/// Pipes: a new pipe whose exact number (`R3.2`) is taken keeps its sub-number
/// but moves, together with the other colliding new pipes of the same run, to
/// a free base (`R9.2`).
fn renumber_colliding_pipes(project: &mut Project, stored: &Network) {
    let mut max = max_bases(
        project
            .network
            .pipes
            .values()
            .map(|pipe| pipe.number.as_str()),
    );
    let mut used: BTreeSet<String> = project
        .network
        .pipes
        .iter()
        .filter(|(id, pipe)| stored.pipes.contains_key(id) && !pipe.number.trim().is_empty())
        .map(|(_, pipe)| pipe.number.clone())
        .collect();
    let mut new_pipes: Vec<(PipeId, String)> = project
        .network
        .pipes
        .iter()
        .filter(|(id, _)| !stored.pipes.contains_key(id))
        .map(|(id, pipe)| (*id, pipe.number.clone()))
        .collect();
    new_pipes.sort_by_key(|(id, number)| {
        (
            spri_geom::numbering::base_of(number).unwrap_or(('~', 0)),
            spri_geom::numbering::sub_of(number).unwrap_or(0),
            *id,
        )
    });
    let mut moved: BTreeMap<(char, u32), u32> = BTreeMap::new();
    for (id, number) in new_pipes {
        let Some((prefix, base)) = spri_geom::numbering::base_of(&number) else {
            continue;
        };
        if let Some(new_base) = moved.get(&(prefix, base)) {
            let sub = spri_geom::numbering::sub_of(&number).unwrap_or(1);
            let renumbered = format!("{prefix}{new_base}.{sub}");
            used.insert(renumbered.clone());
            if let Some(pipe) = project.network.pipes.get_mut(&id) {
                pipe.number = renumbered;
            }
        } else if used.insert(number.clone()) {
            continue;
        } else {
            let slot = max.entry(prefix).or_insert(0);
            *slot += 1;
            let sub = spri_geom::numbering::sub_of(&number).unwrap_or(1);
            let renumbered = format!("{prefix}{slot}.{sub}");
            moved.insert((prefix, base), *slot);
            used.insert(renumbered.clone());
            if let Some(pipe) = project.network.pipes.get_mut(&id) {
                pipe.number = renumbered;
            }
        }
    }
}

/// Overlay the previous project's numbers by stable id.
fn preserve_stored_numbers(project: &mut Project, stored: &Network) {
    for (id, node) in &mut project.network.nodes {
        if let Some(old) = stored.nodes.get(id) {
            if !old.number.trim().is_empty() {
                node.number = old.number.clone();
            }
        }
    }
    for (id, pipe) in &mut project.network.pipes {
        if let Some(old) = stored.pipes.get(id) {
            if !old.number.trim().is_empty() {
                pipe.number = old.number.clone();
            }
        }
    }
    for (id, emitter) in &mut project.network.emitters {
        if let Some(old) = stored.emitters.get(id) {
            if !old.number.trim().is_empty() {
                emitter.number = old.number.clone();
            }
        }
    }
    for (id, supply) in &mut project.network.supplies {
        if let Some(old) = stored.supplies.get(id) {
            if !old.number.trim().is_empty() {
                supply.number = old.number.clone();
            }
        }
    }
    for (id, valve) in &mut project.network.valves {
        if let Some(old) = stored.valves.get(id) {
            if !old.number.trim().is_empty() {
                valve.number = old.number.clone();
            }
        }
    }
}

/// A physical pipe split copies the stamp: both new halves carry the old
/// number in `nr`. Restore the run base and give the new half a sub-number.
fn restore_split_bases(
    project: &mut Project,
    stored: &Network,
    found: &[StampedEntity],
    entity_map: &EntityMap,
) {
    let by_handle: BTreeMap<u64, &StampedEntity> = found
        .iter()
        .map(|item| (item.handle.value(), item))
        .collect();
    // (pipe, preferred sub-number, not the stamp's own pipe) per run base.
    type Candidates = Vec<(PipeId, u32, bool)>;
    let mut groups: BTreeMap<(char, u32), Candidates> = BTreeMap::new();
    for (id, raw) in &entity_map.pipe_entity {
        if stored.pipes.contains_key(id) {
            // An existing element: its stored number is authoritative, a
            // different stamp value is only a stale mirror.
            continue;
        }
        let Some(item) = by_handle.get(raw) else {
            continue;
        };
        let EntityStamp::Pipe(stamp) = &item.stamp else {
            continue;
        };
        let Some(stored_number) = stamp.extra.get(STAMP_NUMBER_KEY) else {
            continue;
        };
        let Some((prefix, stored_base)) = spri_geom::numbering::base_of(stored_number) else {
            continue;
        };
        let Some(current) = project.network.pipes.get(id) else {
            continue;
        };
        let current_base = spri_geom::numbering::base_of(&current.number)
            .map(|(_, base)| base)
            .unwrap_or(0);
        if current_base == stored_base {
            continue;
        }
        let sub = spri_geom::numbering::sub_of(stored_number).unwrap_or(0);
        groups
            .entry((prefix, stored_base))
            .or_default()
            .push((*id, sub, stamp.id != *id));
    }

    for ((prefix, base), mut candidates) in groups {
        let mut used: BTreeSet<u32> = project
            .network
            .pipes
            .values()
            .filter(|pipe| !candidates.iter().any(|(id, _, _)| *id == pipe.id))
            .filter_map(|pipe| {
                let (found_prefix, found_base) = spri_geom::numbering::base_of(&pipe.number)?;
                if found_prefix == prefix && found_base == base {
                    spri_geom::numbering::sub_of(&pipe.number)
                } else {
                    None
                }
            })
            .collect();
        // The pipe the stamp belongs to takes the stamped number first; the
        // other pieces of the same drawn line follow. Otherwise a piece could
        // take it, the owner moved one sub-number up and wrote that back, and
        // every check numbered the line one higher (copied network, Dec 2026).
        candidates.sort_by_key(|(id, sub, not_owner)| (*sub, *not_owner, *id));
        for (id, preferred, _) in candidates {
            let mut sub = preferred.max(1);
            while used.contains(&sub) {
                sub += 1;
            }
            used.insert(sub);
            if let Some(pipe) = project.network.pipes.get_mut(&id) {
                pipe.number = format!("{prefix}{base}.{sub}");
            }
        }
    }
}

/// Mirror the final numbers into every matching element stamp (`nr`).
fn write_stamp_numbers(host: &mut dyn HostApi, project: &Project, found: &[StampedEntity]) {
    for item in found {
        let mut stamp = item.stamp.clone();
        let number = match &stamp {
            EntityStamp::Pipe(value) => project
                .network
                .pipes
                .get(&value.id)
                .map(|pipe| pipe.number.clone()),
            EntityStamp::Emitter(value) => project
                .network
                .emitters
                .get(&value.id)
                .map(|emitter| emitter.number.clone()),
            EntityStamp::Valve(value) => project
                .network
                .valves
                .get(&value.id)
                .map(|valve| valve.number.clone()),
            EntityStamp::Supply(value) => project
                .network
                .supplies
                .get(&value.id)
                .map(|supply| supply.number.clone()),
            EntityStamp::Pump(value) => project
                .network
                .pumps
                .get(&value.id)
                .map(|pump| pump.number.clone()),
            EntityStamp::Area(_) | EntityStamp::Result(_) => None,
        };
        let Some(number) = number.filter(|number| !number.trim().is_empty()) else {
            continue;
        };
        let current = match &mut stamp {
            EntityStamp::Pipe(value) => value.extra.get_mut(STAMP_NUMBER_KEY),
            EntityStamp::Emitter(value) => value.extra.get_mut(STAMP_NUMBER_KEY),
            EntityStamp::Valve(value) => value.extra.get_mut(STAMP_NUMBER_KEY),
            EntityStamp::Supply(value) => value.extra.get_mut(STAMP_NUMBER_KEY),
            EntityStamp::Pump(value) => value.extra.get_mut(STAMP_NUMBER_KEY),
            EntityStamp::Area(_) | EntityStamp::Result(_) => None,
        };
        if current.as_deref().map(String::as_str) == Some(number.as_str()) {
            continue;
        }
        match &mut stamp {
            EntityStamp::Pipe(value) => {
                value
                    .extra
                    .insert(STAMP_NUMBER_KEY.to_string(), number.clone());
            }
            EntityStamp::Emitter(value) => {
                value
                    .extra
                    .insert(STAMP_NUMBER_KEY.to_string(), number.clone());
            }
            EntityStamp::Valve(value) => {
                value
                    .extra
                    .insert(STAMP_NUMBER_KEY.to_string(), number.clone());
            }
            EntityStamp::Supply(value) => {
                value
                    .extra
                    .insert(STAMP_NUMBER_KEY.to_string(), number.clone());
            }
            EntityStamp::Pump(value) => {
                value
                    .extra
                    .insert(STAMP_NUMBER_KEY.to_string(), number.clone());
            }
            EntityStamp::Area(_) | EntityStamp::Result(_) => continue,
        }
        if let Err(error) =
            persist::write_stamp_and_record(host, item.handle, &stamp, Some(project))
        {
            host.push_info(&tf("num.numbering_stamp_not_written", &[("error", &error)]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn submitted(values: &[(&str, bool)]) -> DialogResponse {
        let mut map = std::collections::HashMap::new();
        for (id, value) in values {
            map.insert(
                (*id).to_string(),
                ocs_plugin_api::dialog::DialogValue::Bool(*value),
            );
        }
        DialogResponse::Submitted(map)
    }

    #[test]
    fn renumber_requires_confirmation() {
        let mut command = RenumberCommand::new();
        assert!(command.modal_dialog().is_some());
        assert!(matches!(
            command.on_dialog_response(submitted(&[("confirm", false)])),
            CommandStep::Cancel
        ));

        let mut command = RenumberCommand::new();
        assert!(matches!(
            command.on_dialog_response(submitted(&[("confirm", true)])),
            CommandStep::Dispatch(command) if command == "SPRI_RENUMBER_APPLY"
        ));
    }

    #[test]
    fn pieces_of_one_unrecorded_line_keep_their_numbers_check_after_check() {
        use crate::persist::{PipeStamp, StampedEntity};
        use ocs_plugin_api::host::Handle;
        use spri_model::network::Pipe;
        use spri_model::{NodeId, PipeId, PipeRole};

        // One drawn line (handle 7) split into three pipes by the topology
        // builder; none is in the project record (a pasted network). The
        // stamp carries the number the previous check wrote back.
        let node = NodeId::new();
        let ids: Vec<PipeId> = (0..3).map(|_| PipeId::new()).collect();
        // The owner sorts last by id: the piece the old order served last.
        let owner = *ids.iter().max().expect("ids");
        let mut entity_map = EntityMap::default();
        for id in &ids {
            entity_map.pipe_entity.insert(*id, 7);
        }
        let check = |stamped: &str| -> String {
            let mut project = Project::new();
            for (index, id) in ids.iter().enumerate() {
                let number = format!("R1.{}", index + 1);
                project.network.insert_pipe(Pipe::new(
                    *id,
                    &number,
                    node,
                    node,
                    PipeRole::Strangrohr,
                ));
            }
            let found = [StampedEntity {
                handle: Handle::new(7),
                stamp: EntityStamp::Pipe(PipeStamp {
                    id: owner,
                    role: Some(PipeRole::Strangrohr),
                    nominal_dn_mm: Some(25),
                    series: None,
                    geometry: None,
                    run: None,
                    extra: [(STAMP_NUMBER_KEY.to_string(), stamped.to_string())]
                        .into_iter()
                        .collect(),
                }),
            }];
            restore_split_bases(&mut project, &Network::new(), &found, &entity_map);
            project.network.pipes[&owner].number.clone()
        };
        let mut stamped = "R39.11".to_string();
        for _ in 0..4 {
            let number = check(&stamped);
            assert_eq!(
                number, "R39.11",
                "the line's own pipe keeps its stamped number"
            );
            stamped = number;
        }
    }

    #[test]
    fn split_segments_are_renumbered_along_the_run() {
        use spri_model::network::{Node, Pipe, Supply};
        use spri_model::{NodeId, PipeId, PipeRole, SupplyId, SupplyKind};

        let mut network = Network::new();
        let feed = NodeId::new();
        let middle = NodeId::new();
        let leaf = NodeId::new();
        for (id, x) in [(feed, 0.0), (middle, 5.0), (leaf, 10.0)] {
            let mut node = Node::new(id, "");
            node.position = Some([x, 0.0, 0.0]);
            network.insert_node(node);
        }
        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(spri_model::units::Pressure::from_bar(4.0));
        network.insert_supply(supply);
        // A split of `R12-1`: both halves copied the same identity.
        for (from, to) in [(feed, middle), (middle, leaf)] {
            let mut pipe = Pipe::new(PipeId::new(), "R12", from, to, PipeRole::Strangrohr);
            pipe.sub_number = "1".to_string();
            network.insert_pipe(pipe);
        }
        assert!(!network.duplicate_pipe_sub_numbers().is_empty());

        renumber_split_segments(&mut network);

        let by_from = |node: NodeId| {
            network
                .pipes
                .values()
                .find(|pipe| pipe.from == node)
                .expect("pipe")
                .sub_number
                .clone()
        };
        assert_eq!(by_from(feed), "1", "the upstream half keeps 1");
        assert_eq!(by_from(middle), "2", "the split half becomes 2");
        assert!(
            network.duplicate_pipe_sub_numbers().is_empty(),
            "the check must not report a duplicate after the split"
        );
    }

    #[test]
    fn unique_sub_numbers_and_typed_text_are_left_alone() {
        use spri_model::network::{Node, Pipe, Supply};
        use spri_model::{NodeId, PipeId, PipeRole, SupplyId, SupplyKind};

        let mut network = Network::new();
        let feed = NodeId::new();
        let middle = NodeId::new();
        let leaf = NodeId::new();
        for (id, x) in [(feed, 0.0), (middle, 5.0), (leaf, 10.0)] {
            let mut node = Node::new(id, "");
            node.position = Some([x, 0.0, 0.0]);
            network.insert_node(node);
        }
        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(spri_model::units::Pressure::from_bar(4.0));
        network.insert_supply(supply);
        let mut first = Pipe::new(PipeId::new(), "R7", feed, middle, PipeRole::Strangrohr);
        first.sub_number = "4".to_string();
        network.insert_pipe(first);
        let mut second = Pipe::new(PipeId::new(), "R7", middle, leaf, PipeRole::Strangrohr);
        second.sub_number = "S2".to_string();
        network.insert_pipe(second);

        renumber_split_segments(&mut network);

        let mut subs: Vec<String> = network
            .pipes
            .values()
            .map(|pipe| pipe.sub_number.clone())
            .collect();
        subs.sort();
        assert_eq!(subs, vec!["4", "S2"], "typed text is not renumbered");
    }
}
