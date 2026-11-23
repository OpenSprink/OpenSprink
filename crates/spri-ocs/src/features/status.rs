//! Status line of the selected element.
//!
//! The status line shows `Q : 0.0 [l/min] ; P = 0.00 [bar]` for the
//! selected pipe or sprinkler. OCS plugins have no status-bar API, so
//! `SPRI_STATUS` prints the same line on the command line and the dock panel
//! keeps the last line. Both read the stored results only ([`Project::results`]).

use crate::i18n::{t, tf};
use crate::units::Quantity;
use ocs_plugin_api::host::{Handle, HostApi};
use spri_model::{EmitterId, PipeId, Project, Results};

use crate::features::{Feature, Group, Tool};

/// The feature registration consumed by [`crate::features::FEATURES`].
pub static FEATURE: Feature = Feature {
    name: "status",
    commands: &["SPRI_STATUS"],
    dispatch,
    tools: &[Tool {
        group: Group::Calculate,
        command: "SPRI_STATUS",
        label: "ribbon.status",
        icon: include_bytes!("../../icons/results.svg"),
        large: false,
    }],
};

/// Dispatch this feature's commands.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let name = cmd.split_whitespace().next().unwrap_or("");
    if name != "SPRI_STATUS" {
        return false;
    }
    show(host);
    true
}

/// Print the Q/P status line(s) of the selected element(s).
pub fn show(host: &mut dyn HostApi) {
    let Some(project) = crate::persist::load_project(host).ok().flatten() else {
        host.push_info(t("status.no_results"));
        return;
    };
    if project.results.is_none() {
        host.push_info(t("status.no_results"));
        return;
    }
    let selection = host.selection();
    if selection.is_empty() {
        host.push_info(t("status.select_element"));
        return;
    }
    let lines = status_lines(host, &project, &selection);
    if lines.is_empty() {
        host.push_info(t("status.no_element"));
        return;
    }
    for line in &lines {
        host.push_info(line);
    }
    crate::panel::set_status(lines);
    crate::panel::refresh(host, Some(&project));
}

/// The status lines of the selected entities, from stored results (empty when
/// nothing selected is a solved pipe/sprinkler).
pub fn status_lines(host: &dyn HostApi, project: &Project, selection: &[Handle]) -> Vec<String> {
    let mut lines = Vec::new();
    for handle in selection {
        let Ok(Some(stamp)) = crate::persist::read_stamp(host, *handle) else {
            continue;
        };
        let Some(id) = stamp.id() else {
            continue;
        };
        if let Some(line) = pipe_status_line(project, &PipeId::from_uuid(id)) {
            lines.push(line);
        } else if let Some(line) = emitter_status_line(project, &EmitterId::from_uuid(id)) {
            lines.push(line);
        }
    }
    lines
}

/// `Q`/`P` line of one pipe, from stored results (`P` = pressure at its start
/// node, as in the status line).
pub fn pipe_status_line(project: &Project, id: &PipeId) -> Option<String> {
    let results: &Results = project.results.as_ref()?;
    let pipe = project.network.pipes.get(id)?;
    let result = results.pipe.get(id)?;
    // A pipe on a floating island has no result: print
    // "not connected" instead of a fabricated 0.00 bar.
    let connected = results
        .node
        .get(&pipe.from)
        .is_some_and(|node| node.connected);
    let pressure = results
        .node
        .get(&pipe.from)
        .filter(|node| node.connected)
        .map(|node| node.pressure.bar());
    let name = if pipe.number.is_empty() {
        pipe.label.clone()
    } else {
        pipe.number.clone()
    };
    Some(status_line(
        &name,
        connected.then_some(result.flow.l_min()),
        pressure,
    ))
}

/// `Q`/`P` line of one emitter, from stored results.
pub fn emitter_status_line(project: &Project, id: &EmitterId) -> Option<String> {
    let results = project.results.as_ref()?;
    let emitter = project.network.emitters.get(id)?;
    let result = results.emitter.get(id)?;
    let connected = results
        .node
        .get(&emitter.node)
        .is_some_and(|node| node.connected);
    let name = if emitter.number.is_empty() {
        emitter.label.clone()
    } else {
        emitter.number.clone()
    };
    Some(status_line(
        &name,
        connected.then_some(result.flow.l_min()),
        connected.then_some(result.pressure.bar()),
    ))
}

fn status_line(name: &str, flow_l_min: Option<f64>, pressure_bar: Option<f64>) -> String {
    let units = crate::units::current();
    let not_connected = t("status.not_connected").to_string();
    let q = flow_l_min
        .map(|flow| units.format(Quantity::Flow, flow, 1))
        .unwrap_or_else(|| not_connected.clone());
    let p = pressure_bar
        .map(|pressure| units.format(Quantity::Pressure, pressure, 2))
        .unwrap_or(not_connected);
    tf("status.line", &[("name", &name), ("q", &q), ("p", &p)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_model::{Flow, Length, Node, NodeId, Pipe, PipeResult, Pressure, Project, Results};

    #[test]
    fn status_line_formats_q_and_p_from_stored_results() {
        let pipe_id = PipeId::new();
        let from = NodeId::new();
        let to = NodeId::new();
        let mut project = Project::new();
        let mut pipe = Pipe::new(pipe_id, "R1.2", from, to, spri_model::PipeRole::Strangrohr);
        pipe.length = Length::from_m(10.0);
        project.network.insert_node(Node::new(from, "N1"));
        project.network.insert_node(Node::new(to, "N2"));
        project.network.insert_pipe(pipe);
        let mut results = Results::default();
        results.pipe.insert(
            pipe_id,
            PipeResult {
                flow: Flow::from_l_min(120.0),
                velocity_m_s: 1.5,
                friction_loss: Pressure::zero(),
                static_loss: Pressure::zero(),
                total_loss: Pressure::zero(),
            },
        );
        results.node.insert(
            from,
            spri_model::NodeResult {
                pressure: Pressure::from_bar(2.5),
                velocity_pressure: None,
                head_m: None,
                connected: true,
            },
        );
        project.results = Some(results);

        let line = pipe_status_line(&project, &pipe_id).expect("line");
        assert!(line.contains("R1.2"), "{line}");
        assert!(line.contains("Q = 120.0 l/min"), "{line}");
        assert!(line.contains("P = 2.50 bar"), "{line}");
        assert!(pipe_status_line(&project, &PipeId::new()).is_none());
    }
}
