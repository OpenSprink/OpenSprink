//! Pipe volume and total length of a selection (`SPRI_PIPE_VOLUME`, "Rohrinhalt").
//!
//! Pick pipes (click or window) and press Enter, or press Enter at once for the whole network.
//! The pipes are read through the calculation's own drawing → model path ([`crate::calc::gather`])
//! and the inner diameter through the calculation's one diameter resolution, so the volume is
//! the water the calculation's pipes hold. The result is listed per nominal size.

use std::collections::{BTreeMap, BTreeSet};

use ocs_plugin_api::host::{CommandStep, Handle, HostApi, InteractiveCommand};

use super::{Feature, Group, Tool};
use crate::i18n::{t, tf};
use crate::units::Quantity;

/// Feature registration.
pub static FEATURE: Feature = Feature {
    name: "pipe_volume",
    commands: &["SPRI_PIPE_VOLUME", "SPRI_PIPE_VOLUME_APPLY"],
    dispatch,
    tools: &[Tool {
        group: Group::Calculate,
        command: "SPRI_PIPE_VOLUME",
        label: "ribbon.pipe_volume",
        icon: include_bytes!("../../icons/pipe_volume.svg"),
        large: false,
    }],
};

fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let (name, rest) = match cmd.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (cmd.trim(), ""),
    };
    match name {
        "SPRI_PIPE_VOLUME" => {
            crate::interactive::start(host, Box::new(PickCommand { picked: Vec::new() }))
        }
        "SPRI_PIPE_VOLUME_APPLY" => apply(host, rest),
        _ => return false,
    }
    true
}

/// Collects picks until Enter; Enter without picks measures the whole network.
struct PickCommand {
    picked: Vec<u64>,
}

impl InteractiveCommand for PickCommand {
    fn prompt(&self) -> String {
        tf("pvol.prompt", &[("count", &self.picked.len())])
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn accepts_drag_selection(&self) -> bool {
        true
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        for handle in handles {
            let value = handle.value();
            if !self.picked.contains(&value) {
                self.picked.push(value);
            }
        }
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        let list = if self.picked.is_empty() {
            "ALL".to_string()
        } else {
            self.picked
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(",")
        };
        crate::command_line::dispatch(format!("SPRI_PIPE_VOLUME_APPLY {list}"))
    }
}

/// Length and volume of a set of pipes, per nominal size.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct VolumeReport {
    /// DN → (pipe count, length m, volume m³).
    pub by_dn: BTreeMap<i32, (usize, f64, f64)>,
    /// Pipes without a resolvable inner diameter (counted in the length only).
    pub without_diameter: usize,
}

impl VolumeReport {
    /// Total length, m.
    pub fn length_m(&self) -> f64 {
        self.by_dn
            .values()
            .fold(0.0, |total, (_, length, _)| total + length)
    }

    /// Total volume, m³.
    pub fn volume_m3(&self) -> f64 {
        self.by_dn
            .values()
            .fold(0.0, |total, (_, _, volume)| total + volume)
    }

    /// Number of pipes.
    pub fn count(&self) -> usize {
        self.by_dn.values().map(|(count, _, _)| count).sum()
    }
}

/// The report for `pipes` of `project` (all pipes when `pipes` is `None`).
pub fn measure(
    project: &spri_model::Project,
    pipes: Option<&BTreeSet<spri_model::PipeId>>,
) -> VolumeReport {
    let mut report = VolumeReport::default();
    let standard = crate::setup::command::settings_of(project).standard.label();
    for pipe in project.network.pipes.values() {
        if pipes.is_some_and(|wanted| !wanted.contains(&pipe.id)) {
            continue;
        }
        let length = pipe.length.m();
        if !length.is_finite() {
            continue;
        }
        let diameter_m = spri_calc::pipe_inner_diameter_mm(standard, &project.tables, pipe)
            .map(|mm| mm / 1000.0)
            .filter(|d| d.is_finite() && *d > 0.0);
        let volume = match diameter_m {
            Some(d) => std::f64::consts::FRAC_PI_4 * d * d * length,
            None => {
                report.without_diameter += 1;
                0.0
            }
        };
        let entry = report.by_dn.entry(pipe.nominal_dn).or_default();
        entry.0 += 1;
        entry.1 += length;
        entry.2 += volume;
    }
    report
}

fn apply(host: &mut dyn HostApi, payload: &str) {
    let gathered = match crate::calc::gather(host) {
        Ok(gathered) => gathered,
        Err(error) => {
            host.push_error(&format!("SPRI_PIPE_VOLUME: {error}"));
            return;
        }
    };
    let selection = if payload.trim() == "ALL" || payload.trim().is_empty() {
        None
    } else {
        let mut pipes = BTreeSet::new();
        for token in payload.split(',') {
            if let Ok(handle) = token.trim().parse::<u64>() {
                if let Some(ids) = gathered.entity_map.pipes_of_entity.get(&handle) {
                    pipes.extend(ids.iter().copied());
                }
            }
        }
        if pipes.is_empty() {
            host.push_info(t("pvol.no_pipes"));
            return;
        }
        Some(pipes)
    };
    let report = measure(&gathered.project, selection.as_ref());
    let units = crate::units::current();
    host.push_info(&tf(
        "pvol.total",
        &[
            ("count", &report.count()),
            (
                "length",
                &units.format(Quantity::Length, report.length_m(), 2),
            ),
            (
                "volume",
                &units.format(Quantity::Litres, report.volume_m3() * 1000.0, 1),
            ),
        ],
    ));
    for (dn, (count, length, volume)) in &report.by_dn {
        host.push_output(&tf(
            "pvol.line",
            &[
                ("dn", dn),
                ("count", count),
                ("length", &units.format(Quantity::Length, *length, 2)),
                (
                    "volume",
                    &units.format(Quantity::Litres, volume * 1000.0, 1),
                ),
            ],
        ));
    }
    if report.without_diameter > 0 {
        host.push_info(&tf(
            "pvol.without_diameter",
            &[("count", &report.without_diameter)],
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_model::network::{Node, Pipe, PipeRole};
    use spri_model::units::Length;
    use spri_model::{NodeId, PipeId, Project};

    #[test]
    fn volume_is_the_sum_of_pi_d2_l_per_size() {
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        project.header.standard = "VdS CEA 4001".to_string();
        let a = NodeId::new();
        let b = NodeId::new();
        project.network.insert_node(Node::new(a, "1"));
        project.network.insert_node(Node::new(b, "2"));
        let mut ids = BTreeSet::new();
        for (dn, length) in [(50, 10.0), (50, 5.0), (80, 2.0)] {
            let mut pipe = Pipe::new(PipeId::new(), "P", a, b, PipeRole::Strangrohr);
            pipe.nominal_dn = dn;
            pipe.length = Length::from_m(length);
            if dn == 50 {
                ids.insert(pipe.id);
            }
            project.network.insert_pipe(pipe);
        }
        let all = measure(&project, None);
        assert_eq!(all.count(), 3);
        assert!((all.length_m() - 17.0).abs() < 1e-9);
        let (count, length, volume) = all.by_dn[&50];
        assert_eq!(count, 2);
        assert!((length - 15.0).abs() < 1e-9);
        let d = spri_calc::pipe_inner_diameter_mm(
            &project.header.standard,
            &project.tables,
            project
                .network
                .pipes
                .values()
                .find(|p| p.nominal_dn == 50)
                .unwrap(),
        )
        .unwrap()
            / 1000.0;
        assert!((volume - std::f64::consts::FRAC_PI_4 * d * d * 15.0).abs() < 1e-12);
        let selected = measure(&project, Some(&ids));
        assert_eq!(selected.count(), 2);
        assert!(!selected.by_dn.contains_key(&80));
    }
}
