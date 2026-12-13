//! Number search (`ksuchen`).
//!
//! The prompt is `Knoten-, Rohr- oder Strangrohrnummer eingeben:`;
//! every hit is selected (a node with all it connects); nothing is zoomed. The search reads
//! the gathered model (the one drawing → model path, [`crate::calc::gather`])
//! and never re-numbers anything.

use crate::i18n::{t, tf};
use ocs_plugin_api::host::{
    CommandStep, Handle, HostApi, InteractiveCommand, InteractiveInputKind,
};
use spri_geom::EntityMap;
use spri_model::Project;

use crate::features::{Feature, Group, Tool};

/// The feature registration consumed by [`crate::features::FEATURES`].
pub static FEATURE: Feature = Feature {
    name: "find",
    commands: &["SPRI_FIND"],
    dispatch,
    tools: &[Tool {
        group: Group::Calculate,
        command: "SPRI_FIND",
        label: "ribbon.find",
        icon: include_bytes!("../../icons/check.svg"),
        large: false,
    }],
};

/// What kind of element a number search found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoundKind {
    /// A network node (`N12`).
    Node,
    /// A pipe/branch (`R12-1`, `R12`, `V3`).
    Pipe,
    /// A sprinkler/hydrant (`S7`).
    Emitter,
    /// A valve.
    Valve,
    /// A water supply (`E0`, `Z1`).
    Supply,
}

impl FoundKind {
    fn label(self) -> &'static str {
        match self {
            Self::Node => t("find.node"),
            Self::Pipe => t("find.pipe"),
            Self::Emitter => t("find.emitter"),
            Self::Valve => t("find.valve"),
            Self::Supply => t("find.supply"),
        }
    }
}

/// One search hit: the presentation number, model point and CAD handles.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// Element kind.
    pub kind: FoundKind,
    /// Presentation number (or label) as searched.
    pub number: String,
    /// World point (metres), listed with the hit.
    pub point: [f64; 3],
    /// CAD entity handles to select.
    pub handles: Vec<u64>,
}

/// Hits listed in the command history at most; the rest are still selected.
const MAX_LISTED: usize = 12;

/// Dispatch `SPRI_FIND <number>`; without a number (the ribbon button) ask for one.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut parts = cmd.split_whitespace();
    if parts.next() != Some("SPRI_FIND") {
        return false;
    }
    let query = parts.collect::<Vec<_>>().join(" ");
    if query.trim().is_empty() {
        crate::interactive::start(host, Box::new(FindPrompt));
    } else {
        run(host, &query);
    }
    true
}

/// The number prompt of the ribbon button: one line of text, Enter on an empty line ends.
pub struct FindPrompt;

impl InteractiveCommand for FindPrompt {
    fn prompt(&self) -> String {
        t("find.prompt").to_string()
    }

    fn input_kind(&self) -> InteractiveInputKind {
        InteractiveInputKind::FreeText
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_text_input(&mut self, text: &str) -> CommandStep {
        let text = text.trim();
        if text.is_empty() {
            return CommandStep::Cancel;
        }
        crate::command_line::dispatch(format!("SPRI_FIND {text}"))
    }
}

/// Search and select; no hit is not an error. Nothing is zoomed: a bare
/// number hits several kinds at once, and a window around all of them landed
/// on an unrelated spot (reported Dec 2026). A node selects what it connects.
pub fn run(host: &mut dyn HostApi, query: &str) {
    if query.trim().is_empty() {
        host.push_info(t("find.usage"));
        return;
    }
    let gathered = match crate::calc::gather(host) {
        Ok(gathered) => gathered,
        Err(error) => {
            host.push_error(&tf("find.cannot_gather", &[("error", &error)]));
            return;
        }
    };
    let hits = find_all(&gathered.project, &gathered.entity_map, query);
    if hits.is_empty() {
        host.push_info(&tf("find.not_found", &[("number", &query)]));
        return;
    }
    let mut raw: Vec<u64> = hits
        .iter()
        .flat_map(|hit| hit.handles.iter().copied())
        .collect();
    raw.sort_unstable();
    raw.dedup();
    let handles: Vec<Handle> = raw.into_iter().map(Handle::new).collect();
    if let Err(error) = host.set_selection(&handles) {
        host.push_info(&tf("find.cannot_select", &[("error", &error)]));
    }
    for found in hits.iter().take(MAX_LISTED) {
        host.push_info(&tf(
            "find.found",
            &[
                ("kind", &found.kind.label()),
                ("number", &found.number),
                ("x", &format!("{:.2}", found.point[0])),
                ("y", &format!("{:.2}", found.point[1])),
            ],
        ));
    }
    if hits.len() > MAX_LISTED {
        host.push_info(&tf(
            "find.more",
            &[("count", &(hits.len() - MAX_LISTED).to_string())],
        ));
    }
    host.push_info(&tf(
        "find.selected",
        &[("count", &handles.len().to_string())],
    ));
}

/// The first element whose number matches `query` (see [`find_all`]).
pub fn find(project: &Project, entity_map: &EntityMap, query: &str) -> Option<Found> {
    find_all(project, entity_map, query).into_iter().next()
}

/// Every element whose presentation number or label matches `query`.
///
/// Accepted forms: the full number (`N12`, `R12`, `S7`, `V3`), the legacy
/// `type + number - sub` form (`R12-1`), and the bare number (`12`), which
/// matches every kind with that number. `.` and `/` in stored numbers are
/// treated like `-`. Order: pipes, sprinklers, valves, supplies, nodes.
pub fn find_all(project: &Project, entity_map: &EntityMap, query: &str) -> Vec<Found> {
    let wanted = normalise(query);
    let mut hits = Vec::new();
    if wanted.is_empty() {
        return hits;
    }
    let position = |node: &spri_model::NodeId| {
        project
            .network
            .nodes
            .get(node)
            .and_then(|node| node.position)
    };
    for pipe in project.network.pipes.values() {
        if !pipe_matches(pipe, &wanted) {
            continue;
        }
        let Some(point) = position(&pipe.from) else {
            continue;
        };
        hits.push(Found {
            kind: FoundKind::Pipe,
            number: pipe.number.clone(),
            point,
            handles: entity_map
                .pipe_entity
                .get(&pipe.id)
                .copied()
                .into_iter()
                .collect(),
        });
    }
    for emitter in project.network.emitters.values() {
        if !(matches(&emitter.number, &wanted) || matches(&emitter.label, &wanted)) {
            continue;
        }
        let Some(point) = position(&emitter.node) else {
            continue;
        };
        hits.push(Found {
            kind: FoundKind::Emitter,
            number: shown_number(&emitter.number, &emitter.label),
            point,
            handles: entity_map
                .emitter_entity
                .get(&emitter.id)
                .copied()
                .into_iter()
                .collect(),
        });
    }
    for valve in project.network.valves.values() {
        if !(matches(&valve.number, &wanted) || matches(&valve.label, &wanted)) {
            continue;
        }
        let Some(point) = valve
            .from
            .as_ref()
            .and_then(position)
            .or_else(|| valve.to.as_ref().and_then(position))
        else {
            continue;
        };
        hits.push(Found {
            kind: FoundKind::Valve,
            number: shown_number(&valve.number, &valve.label),
            point,
            handles: entity_map
                .valve_entity
                .get(&valve.id)
                .copied()
                .into_iter()
                .collect(),
        });
    }
    for supply in project.network.supplies.values() {
        if !(matches(&supply.number, &wanted) || matches(&supply.label, &wanted)) {
            continue;
        }
        let Some(point) = position(&supply.node) else {
            continue;
        };
        hits.push(Found {
            kind: FoundKind::Supply,
            number: shown_number(&supply.number, &supply.label),
            point,
            handles: entity_map
                .supply_entity
                .get(&supply.id)
                .copied()
                .into_iter()
                .collect(),
        });
    }
    for node in project.network.nodes.values() {
        if !matches(&node.number, &wanted) {
            continue;
        }
        let Some(point) = node.position else { continue };
        hits.push(Found {
            kind: FoundKind::Node,
            number: node.number.clone(),
            point,
            handles: connected_handles(project, entity_map, &node.id),
        });
    }
    hits
}

/// The node's own entities plus every pipe, sprinkler, valve and supply on it.
/// A node is mostly only a pipe end, so selecting its own entities alone
/// often selected nothing.
pub fn connected_handles(
    project: &Project,
    entity_map: &EntityMap,
    node: &spri_model::NodeId,
) -> Vec<u64> {
    let network = &project.network;
    let mut handles: Vec<u64> = entity_map
        .node_entities
        .get(node)
        .cloned()
        .unwrap_or_default();
    for pipe in network.pipes.values() {
        if &pipe.from == node || &pipe.to == node {
            handles.extend(entity_map.pipe_entity.get(&pipe.id));
        }
    }
    for emitter in network.emitters.values().filter(|e| &e.node == node) {
        handles.extend(entity_map.emitter_entity.get(&emitter.id));
    }
    for valve in network.valves.values() {
        if valve.from.as_ref() == Some(node) || valve.to.as_ref() == Some(node) {
            handles.extend(entity_map.valve_entity.get(&valve.id));
        }
    }
    for supply in network.supplies.values().filter(|s| &s.node == node) {
        handles.extend(entity_map.supply_entity.get(&supply.id));
    }
    handles.sort_unstable();
    handles.dedup();
    handles
}

fn shown_number(number: &str, label: &str) -> String {
    if number.trim().is_empty() {
        label.to_string()
    } else {
        number.to_string()
    }
}

/// `stored` matches `wanted` (already normalised) as written, or, when `wanted` starts
/// with a digit, without the stored number's letter prefix (`12` finds `N12`, `S12`).
fn matches(stored: &str, wanted: &str) -> bool {
    let stored = normalise(stored);
    if stored.is_empty() {
        return false;
    }
    if stored == wanted {
        return true;
    }
    wanted.starts_with(|c: char| c.is_ascii_digit())
        && stored.trim_start_matches(|c: char| c.is_ascii_alphabetic()) == wanted
}

fn pipe_matches(pipe: &spri_model::Pipe, wanted: &str) -> bool {
    if matches(&pipe.number, wanted) || matches(&pipe.label, wanted) {
        return true;
    }
    if !pipe.sub_number.trim().is_empty() {
        let full = format!("{}-{}", pipe.number, pipe.sub_number);
        return matches(&full, wanted);
    }
    false
}

/// Uppercase, remove spaces, and treat `.`/`/` like `-`.
fn normalise(value: &str) -> String {
    value
        .trim()
        .to_ascii_uppercase()
        .replace([' ', '.', '/'], "-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_model::{Length, Node, NodeId, Pipe, PipeId, PipeRole};

    fn project_with_numbered_pipe() -> Project {
        let mut project = Project::new();
        let from = NodeId::new();
        let to = NodeId::new();
        let mut a = Node::new(from, "N12");
        a.position = Some([1.0, 2.0, 4.0]);
        let mut b = Node::new(to, "N13");
        b.position = Some([9.0, 2.0, 4.0]);
        project.network.insert_node(a);
        project.network.insert_node(b);
        let mut pipe = Pipe::new(PipeId::new(), "R12", from, to, PipeRole::Strangrohr);
        pipe.sub_number = "1".to_string();
        pipe.length = Length::from_m(8.0);
        project.network.insert_pipe(pipe);
        project
    }

    #[test]
    fn finds_pipe_and_original_r12_1_form() {
        let project = project_with_numbered_pipe();
        let map = EntityMap::default();
        let by_plain = find(&project, &map, "r12").expect("pipe by number");
        assert_eq!(by_plain.kind, FoundKind::Pipe);
        assert_eq!(by_plain.point, [1.0, 2.0, 4.0]);
        let by_sub_number = find(&project, &map, "R12-1").expect("sub-number form");
        assert_eq!(by_sub_number.number, "R12");
        assert!(find(&project, &map, "R99").is_none());
    }

    #[test]
    fn a_node_selects_everything_connected_to_it() {
        let project = project_with_numbered_pipe();
        let pipe = *project.network.pipes.keys().next().expect("pipe");
        let n13 = project
            .network
            .nodes
            .values()
            .find(|n| n.number == "N13")
            .expect("N13")
            .id;
        let mut map = EntityMap::default();
        // A split LINE: the node is not one of its drawn ends.
        map.pipe_entity.insert(pipe, 0x2A);
        let node = find(&project, &map, "N13").expect("node");
        assert_eq!(node.kind, FoundKind::Node);
        assert_eq!(node.handles, [0x2A]);
        map.node_entities.insert(n13, vec![0x2A, 0x30]);
        assert_eq!(
            find(&project, &map, "N13").expect("node").handles,
            [0x2A, 0x30]
        );
    }

    #[test]
    fn a_bare_number_finds_every_kind_with_that_number() {
        let project = project_with_numbered_pipe();
        let map = EntityMap::default();
        let hits = find_all(&project, &map, "12");
        let kinds: Vec<_> = hits.iter().map(|hit| hit.kind).collect();
        assert_eq!(kinds, [FoundKind::Pipe, FoundKind::Node]);
        assert_eq!(find_all(&project, &map, "12-1").len(), 1);
        assert!(find_all(&project, &map, "N99").is_empty());
    }

    #[test]
    fn the_ribbon_button_asks_for_the_number() {
        let mut prompt = FindPrompt;
        assert_eq!(prompt.input_kind(), InteractiveInputKind::FreeText);
        assert!(matches!(prompt.on_text_input("  "), CommandStep::Cancel));
        match prompt.on_text_input("r12-1") {
            CommandStep::Dispatch(line) => {
                assert_eq!(crate::command_line::decode(&line), "SPRI_FIND r12-1");
            }
            _ => panic!("expected a dispatch"),
        }
    }
}
