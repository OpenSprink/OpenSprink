//! Number search with zoom (`ksuchen`).
//!
//! The prompt is `Knoten-, Rohr- oder Strangrohrnummer eingeben:`;
//! a hit is selected and a ±0.5 m window around it is zoomed. The search reads
//! the gathered model (the one drawing → model path, [`crate::calc::gather`])
//! and never re-numbers anything.

use crate::i18n::{t, tf};
use ocs_plugin_api::host::{CommandRequest, Handle, HostApi};
use spri_geom::EntityMap;
use spri_model::Project;

use crate::features::{Feature, Group, Tool};

/// Half-width of the zoom window around a found element, metres.
pub const ZOOM_HALF_WIDTH_M: f64 = 0.5;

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
}

impl FoundKind {
    fn label(self) -> &'static str {
        match self {
            Self::Node => t("find.node"),
            Self::Pipe => t("find.pipe"),
            Self::Emitter => t("find.emitter"),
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
    /// World point (metres) used for the zoom window.
    pub point: [f64; 3],
    /// CAD entity handles to select.
    pub handles: Vec<u64>,
}

/// Dispatch `SPRI_FIND <number>`.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut parts = cmd.split_whitespace();
    if parts.next() != Some("SPRI_FIND") {
        return false;
    }
    let query = parts.collect::<Vec<_>>().join(" ");
    run(host, &query);
    true
}

/// Search and zoom; no hit is not an error.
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
    let Some(found) = find(&gathered.project, &gathered.entity_map, query) else {
        host.push_info(&tf("find.not_found", &[("number", &query)]));
        return;
    };
    let handles: Vec<Handle> = found.handles.iter().map(|h| Handle::new(*h)).collect();
    if let Err(error) = host.set_selection(&handles) {
        host.push_info(&tf("find.cannot_select", &[("error", &error)]));
    }
    host.push_info(&tf(
        "find.found",
        &[
            ("kind", &found.kind.label()),
            ("number", &found.number),
            ("x", &format!("{:.2}", found.point[0])),
            ("y", &format!("{:.2}", found.point[1])),
        ],
    ));
    let (min, max) = zoom_window(found.point);
    // The model is in metres; the zoom window is in drawing units.
    let upm = crate::drawing_units::units_per_metre(host);
    let (min, max) = ([min[0] * upm, min[1] * upm], [max[0] * upm, max[1] * upm]);
    let line = format!(
        "ZOOM W {:.3},{:.3} {:.3},{:.3}",
        min[0], min[1], max[0], max[1]
    );
    match host.run_command(CommandRequest::RunQuiet { line }) {
        Ok(_) => host.push_info(&tf("find.zoomed", &[("number", &found.number)])),
        Err(error) => host.push_info(&tf("find.no_zoom", &[("error", &error)])),
    }
}

/// The ±0.5 m zoom window around `point` (XY only).
pub fn zoom_window(point: [f64; 3]) -> ([f64; 2], [f64; 2]) {
    (
        [point[0] - ZOOM_HALF_WIDTH_M, point[1] - ZOOM_HALF_WIDTH_M],
        [point[0] + ZOOM_HALF_WIDTH_M, point[1] + ZOOM_HALF_WIDTH_M],
    )
}

/// Find the first element whose presentation number matches `query`.
///
/// Accepted forms: node number (`N12`), pipe number (`R12`, `V3`) and the
/// legacy `type + number - sub` form (`R12-1`); `.` and `/` in stored pipe
/// numbers are treated like `-`.
pub fn find(project: &Project, entity_map: &EntityMap, query: &str) -> Option<Found> {
    let wanted = normalise(query);
    if wanted.is_empty() {
        return None;
    }
    for pipe in project.network.pipes.values() {
        if pipe_matches(pipe, &wanted) {
            let point = project
                .network
                .nodes
                .get(&pipe.from)
                .and_then(|node| node.position)?;
            let mut handles = Vec::new();
            if let Some(handle) = entity_map.pipe_entity.get(&pipe.id) {
                handles.push(*handle);
            }
            return Some(Found {
                kind: FoundKind::Pipe,
                number: pipe.number.clone(),
                point,
                handles,
            });
        }
    }
    for emitter in project.network.emitters.values() {
        if normalise(&emitter.number) == wanted || normalise(&emitter.label) == wanted {
            let point = project
                .network
                .nodes
                .get(&emitter.node)
                .and_then(|node| node.position)?;
            let mut handles = Vec::new();
            if let Some(handle) = entity_map.emitter_entity.get(&emitter.id) {
                handles.push(*handle);
            }
            return Some(Found {
                kind: FoundKind::Emitter,
                number: if emitter.number.is_empty() {
                    emitter.label.clone()
                } else {
                    emitter.number.clone()
                },
                point,
                handles,
            });
        }
    }
    for node in project.network.nodes.values() {
        if normalise(&node.number) == wanted {
            let point = node.position?;
            return Some(Found {
                kind: FoundKind::Node,
                number: node.number.clone(),
                point,
                handles: entity_map
                    .node_entities
                    .get(&node.id)
                    .cloned()
                    .unwrap_or_default(),
            });
        }
    }
    None
}

fn pipe_matches(pipe: &spri_model::Pipe, wanted: &str) -> bool {
    let number = normalise(&pipe.number);
    if number == wanted || normalise(&pipe.label) == wanted {
        return true;
    }
    if !pipe.sub_number.trim().is_empty() {
        return format!("{number}-{}", normalise(&pipe.sub_number)) == wanted;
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
    fn finds_node_numbers_and_builds_the_half_metre_window() {
        let project = project_with_numbered_pipe();
        let map = EntityMap::default();
        let node = find(&project, &map, "N13").expect("node");
        assert_eq!(node.kind, FoundKind::Node);
        let (min, max) = zoom_window(node.point);
        assert_eq!(min, [8.5, 1.5]);
        assert_eq!(max, [9.5, 2.5]);
    }
}
