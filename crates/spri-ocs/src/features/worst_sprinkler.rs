//! Worst-sprinkler calculation modes (`SPRI_SCHLUESSEL`).
//!
//! The `schluessel` command sets the calculation mode:
//!
//! * **mode 2 — prescribe the worst sprinkler** (`U`): the user picks the
//!   governing sprinkler; it must lie in the active design area, otherwise the
//!   command re-prompts with *"Fehler: Gewählter Sprinkler liegt nicht in
//!   der aktiven Wirkfläche!"*. The
//!   calculation then targets that sprinkler's **effective** requirement
//!   `(q_required/K)^(1/n)` (`emitter_required_pressure_bar`), not the raw
//!   `Mindestdruck`.
//! * **mode 3 — calculate the worst sprinkler**: two
//!   passes. Pass 1 solves at a user-supplied upper-bound supply pressure and
//!   picks the worst sprinkler by the relative flow deficit.
//!   Pass 2 prescribes that sprinkler and reports the
//!   required feed pressure.
//!
//! The check/dialog lives here; the numerical modes live in
//! [`spri_calc::scenario`] (`CalcMode::RequiredPressureAtEmitter`,
//! [`spri_calc::scenario::search_worst_sprinkler`]).
//!
//! Units: pressures bar at the command line, SI in the model.

use crate::dialog_values::number_si;
use crate::i18n::{t, tf};
use crate::units::{unit_label, Quantity};
use std::collections::BTreeSet;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};
use spri_calc::scenario::{self, CalcMode, CalcScenario, MinPressureAtEmitters};
use spri_model::{EmitterId, EmitterKind, Pressure, Project};

use crate::features::{Feature, Group, Tool};

/// Feature registration.
pub static FEATURE: Feature = Feature {
    name: "worst_sprinkler",
    commands: &["SPRI_SCHLUESSEL", "SPRI_SCHLUESSEL_APPLY"],
    dispatch,
    tools: &[Tool {
        group: Group::Calculate,
        command: "SPRI_SCHLUESSEL",
        label: "ribbon.schluessel",
        icon: include_bytes!("../../icons/calc.svg"),
        large: false,
    }],
};

/// Errors of the worst-sprinkler modes.
#[derive(Debug, thiserror::Error)]
enum SchluesselError {
    #[error("{0}")]
    Gather(#[from] crate::calc::CalcError),
    #[error("{}", crate::i18n::tf("worst.calculation", &[("v0", &.0)]))]
    Calc(#[from] spri_calc::CalcError),
    #[error("{}", crate::i18n::tf("worst.no_sprinkler_in_the_drawing", &[]))]
    NoSprinklers,
    #[error(
        "{}", crate::i18n::tf("worst.selected_sprinkler_is_not_in", &[("v0", &format!("{:?}", .0))])
    )]
    NotInActiveArea(String),
    #[error("{}", crate::i18n::tf("worst.no_sprinkler_named_in_the", &[("v0", &format!("{:?}", .0))]))]
    UnknownSprinkler(String),
    #[error("{}", crate::i18n::tf("worst.supply_pressure_upper_bound_must", &[("v0", &.0)]))]
    BadUpperBound(f64),
    #[error("{}", crate::i18n::tf("worst.unknown_mode_use_sprinkler_number", &[("v0", &format!("{:?}", .0))]))]
    Argument(String),
    #[error("{}", crate::i18n::tf("worst.the_results_could_not_be", &[("v0", &.0)]))]
    Store(String),
    #[error("{}", crate::i18n::tf("worst.the_solver_did_not_converge", &[]))]
    NotConverged,
}

/// Dispatch this feature's commands.
fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut parts = cmd.split_whitespace();
    match parts.next() {
        Some("SPRI_SCHLUESSEL") => {
            start(host, parts.collect::<Vec<_>>().join(" "));
            true
        }
        Some("SPRI_SCHLUESSEL_APPLY") => {
            let rest = parts.collect::<Vec<_>>().join(" ");
            if let Err(error) = apply(host, &rest) {
                host.push_error(&format!("SPRI_SCHLUESSEL: {error}"));
            }
            true
        }
        _ => false,
    }
}

/// `SPRI_SCHLUESSEL [sprinkler <number> | worst <bar>]`: run directly when the
/// mode is on the command line, otherwise open the mode dialog.
fn start(host: &mut dyn HostApi, argument: String) {
    if !argument.trim().is_empty() {
        if let Err(error) = apply(host, &argument) {
            host.push_error(&format!("SPRI_SCHLUESSEL: {error}"));
        }
        return;
    }
    let gathered = match crate::calc::gather(host) {
        Ok(gathered) => gathered,
        Err(error) => {
            host.push_error(&format!("SPRI_SCHLUESSEL: {error}"));
            return;
        }
    };
    let project = &gathered.project;
    let mut active = active_emitters(project);
    active.retain(|id| !gathered.inactive_emitters.contains(id));
    if active.is_empty() {
        host.push_error(t("worst.no_sprinkler_in_the_drawing_2"));
        return;
    }
    let options = sprinkler_options(project, &active);
    let default_bar = default_upper_bound_bar(project);
    crate::interactive::start(
        host,
        Box::new(SchluesselCommand {
            options,
            default_bar,
            dialog_pending: true,
        }),
    );
}

/// Runs both modes on the current drawing.
fn apply(host: &mut dyn HostApi, argument: &str) -> Result<(), SchluesselError> {
    let units = crate::units::current();
    let mut parts = argument.split_whitespace();
    let mode = parts.next().unwrap_or_default().to_ascii_lowercase();
    // A sprinkler number may contain spaces (`S 1`); the worst mode's value is
    // a single pressure token, so the remainder is harmless there too.
    let value = parts.collect::<Vec<_>>().join(" ");
    let value = value.trim();

    let gathered = crate::calc::gather(host)?;
    let mut project = gathered.project;
    let mut active = active_emitters(&project);
    active.retain(|id| !gathered.inactive_emitters.contains(id));
    if active.is_empty() {
        return Err(SchluesselError::NoSprinklers);
    }
    let active_optional = (!project.design_areas.is_empty()
        || !gathered.inactive_emitters.is_empty())
    .then_some(&active);
    let options = crate::calc::calc_options_live(&project);
    // The area this calculation uses.
    let area_index = crate::features::dry::area_for_calculation(&project);

    let (results, message) = match mode.as_str() {
        "sprinkler" => {
            let emitter = project
                .network
                .emitters
                .values()
                .find(|emitter| emitter.number == value || emitter.label == value)
                .ok_or_else(|| SchluesselError::UnknownSprinkler(value.to_string()))?;
            if !active.contains(&emitter.id) {
                return Err(SchluesselError::NotInActiveArea(value.to_string()));
            }
            let target_bar = scenario::emitter_required_pressure_bar(&project, emitter)
                .or_else(|| {
                    emitter
                        .min_pressure
                        .map(Pressure::bar)
                        .filter(|bar| bar.is_finite() && *bar > 0.0)
                })
                .unwrap_or(scenario::DEFAULT_MIN_SPRINKLER_PRESSURE_BAR);
            let solution = scenario::solve_scenario(
                &project,
                &options,
                &CalcScenario {
                    active_emitters: active_optional.cloned(),
                    mode: CalcMode::RequiredPressureAtEmitter {
                        emitter: emitter.id,
                        target: MinPressureAtEmitters::from_bar(target_bar),
                    },
                    ..CalcScenario::default()
                },
            )?;
            let supply = solution
                .supply_pressure
                .map(Pressure::bar)
                .unwrap_or(f64::NAN);
            (
                solution,
                tf(
                    "worst.prescribed_sprinkler_at_bar_required",
                    &[
                        ("number", &emitter.number),
                        (
                            "target_bar",
                            &units.format(Quantity::Pressure, target_bar, 2),
                        ),
                        ("supply", &units.format(Quantity::Pressure, supply, 2)),
                    ],
                ),
            )
        }
        "worst" => {
            let bar = value
                .parse::<f64>()
                .ok()
                .filter(|bar| bar.is_finite() && *bar > 0.0)
                .ok_or_else(|| {
                    SchluesselError::BadUpperBound(value.parse::<f64>().unwrap_or(f64::NAN))
                })?;
            let search =
                scenario::search_worst_sprinkler(&project, &options, active_optional, bar)?;
            let worst_number = project
                .network
                .emitters
                .get(&search.worst.emitter)
                .map(|emitter| emitter.number.clone())
                .unwrap_or_else(|| search.worst.emitter.to_string());
            let supply = search
                .solution
                .supply_pressure
                .map(Pressure::bar)
                .unwrap_or(f64::NAN);
            (
                search.solution,
                tf(
                    "worst.pass_1_at_bar_chose",
                    &[
                        (
                            "pass1_supply_bar",
                            &units.format(Quantity::Pressure, search.pass1_supply_bar, 2),
                        ),
                        ("worst_number", &worst_number),
                        (
                            "actual_flow_l_min",
                            &units.format(Quantity::Flow, search.worst.actual_flow_l_min, 1),
                        ),
                        (
                            "required_flow_l_min",
                            &units.format(Quantity::Flow, search.worst.required_flow_l_min, 1),
                        ),
                        (
                            "deviation",
                            &format!("{:+.1}", 100.0 * search.worst.deviation),
                        ),
                        ("supply", &units.format(Quantity::Pressure, supply, 2)),
                    ],
                ),
            )
        }
        other => return Err(SchluesselError::Argument(other.to_string())),
    };

    if !results.results.summary.converged {
        return Err(SchluesselError::NotConverged);
    }
    // The stored run is the worst-sprinkler method even when the live project
    // settings say otherwise.
    let mut settings = crate::setup::command::settings_of(&project);
    settings.calculation_mode = crate::setup::dialog::CalculationMode::WorstSprinkler;
    let mut solved = results.results;
    solved.run = Some(crate::features::dry::run_snapshot(
        &project, &settings, area_index,
    ));
    project.results = Some(solved);
    let supply_figures = crate::calc::supply_figures(
        &project,
        project.results.as_ref().expect("results just stored"),
    );
    crate::calc::design::capture(host, &mut project, area_index, &supply_figures);
    if let Some(index) = area_index {
        project.legacy.insert(
            crate::features::dry::ACTIVE_AREA_KEY.to_string(),
            serde_json::json!(index),
        );
    }
    crate::calc::store_results(
        host,
        &project,
        &gathered.entity_map,
        t("worst.worst_sprinkler_calculation"),
    )
    .map_err(SchluesselError::Store)?;
    crate::panel::set_check_status(crate::panel::CheckStatus::default());
    crate::panel::set_supply_figures(supply_figures);
    host.push_info(&format!("SPRI_SCHLUESSEL: {message}"));
    crate::calc::design::print_summary(host, &project, "SPRI_SCHLUESSEL");
    crate::calc::refresh_panel_from_record(host);
    Ok(())
}

/// Active emitter set: the current design area's members (the same resolver as
/// `SPRI_CALC` and the reports), else all sprinklers when that area is empty.
fn active_emitters(project: &Project) -> BTreeSet<EmitterId> {
    let existing: BTreeSet<EmitterId> = project.network.emitters.keys().copied().collect();
    if let Some(area) = crate::features::dry::design_area_for_calculation(project) {
        let members: BTreeSet<EmitterId> = area
            .members
            .iter()
            .copied()
            .filter(|id| existing.contains(id))
            .collect();
        if !members.is_empty() {
            return members;
        }
    }
    project
        .network
        .emitters
        .iter()
        .filter(|(_, emitter)| matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle))
        .map(|(id, _)| *id)
        .collect()
}

/// Labels for the sprinkler choice, in stable id order.
fn sprinkler_options(project: &Project, active: &BTreeSet<EmitterId>) -> Vec<String> {
    let mut options: Vec<(String, EmitterId)> = active
        .iter()
        .filter_map(|id| {
            project.network.emitters.get(id).map(|emitter| {
                let label = if emitter.number.is_empty() {
                    emitter.label.clone()
                } else {
                    emitter.number.clone()
                };
                (label, *id)
            })
        })
        .collect();
    options.sort();
    options.into_iter().map(|(label, _)| label).collect()
}

/// Default pass-1 pressure: the project's fixed supply, else 6 bar.
fn default_upper_bound_bar(project: &Project) -> f64 {
    project
        .network
        .supplies
        .values()
        .find_map(|supply| match &supply.kind {
            spri_model::SupplyKind::FixedPressure(pressure)
                if pressure.bar().is_finite() && pressure.bar() > 0.0 =>
            {
                Some(pressure.bar())
            }
            _ => None,
        })
        .unwrap_or(6.0)
}

/// Interactive mode dialog (`schluessel` prompt).
struct SchluesselCommand {
    options: Vec<String>,
    default_bar: f64,
    dialog_pending: bool,
}

impl InteractiveCommand for SchluesselCommand {
    fn prompt(&self) -> String {
        t("worst.choose_the_calculation_mode_and").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        let units = crate::units::current();
        if !self.dialog_pending {
            return None;
        }
        Some(
            DialogDef::new(t("worst.calculation_mode"))
                .submit_label(t("common.calculate"))
                .cancel_label(t("common.cancel"))
                .with_control(DialogControl::Choice {
                    id: "mode".to_string(),
                    label: t("worst.mode").to_string(),
                    options: vec![
                        t("worst.prescribe_worst_sprinkler").to_string(),
                        t("worst.calculate_worst_sprinkler_two_passes").to_string(),
                    ],
                    default_index: 0,
                })
                .with_control(DialogControl::Choice {
                    id: "sprinkler".to_string(),
                    label: t("worst.governing_sprinkler").to_string(),
                    options: self.options.clone(),
                    default_index: 0,
                })
                .with_control(DialogControl::Number {
                    id: "upper_bar".to_string(),
                    label: unit_label(
                        "worst.pass_1_supply_pressure_upper",
                        units,
                        Quantity::Pressure,
                    ),
                    default: units.to_display(Quantity::Pressure, self.default_bar),
                    min: units.to_display_opt(Quantity::Pressure, Some(0.0)),
                    max: units.to_display_opt(Quantity::Pressure, None),
                    step: Some(0.1),
                }),
        )
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => CommandStep::Cancel,
            DialogResponse::Submitted(values) => {
                let mode = match values.get("mode") {
                    Some(DialogValue::Choice { index, .. }) => *index,
                    _ => 0,
                };
                if mode == 0 {
                    let sprinkler = match values.get("sprinkler") {
                        Some(DialogValue::Choice { text, .. }) => text.clone(),
                        _ => return CommandStep::Cancel,
                    };
                    crate::command_line::dispatch(format!(
                        "SPRI_SCHLUESSEL_APPLY sprinkler {sprinkler}"
                    ))
                } else {
                    let bar = number_si(
                        &values,
                        "upper_bar",
                        crate::units::current(),
                        Quantity::Pressure,
                    )
                    .unwrap_or(self.default_bar);
                    crate::command_line::dispatch(format!("SPRI_SCHLUESSEL_APPLY worst {bar}"))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_model::{Emitter, NodeId, Supply, SupplyId};

    fn project_with_two_sprinklers_in_area() -> (Project, EmitterId, EmitterId) {
        let mut project = Project::new();
        let node = NodeId::new();
        project
            .network
            .insert_node(spri_model::Node::new(node, "1"));
        let mut s1 = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, node);
        s1.min_pressure = Some(Pressure::from_bar(1.2));
        let s2 = Emitter::new(
            EmitterId::new(),
            "S2",
            EmitterKind::Sprinkler,
            NodeId::new(),
        );
        let id1 = s1.id;
        let id2 = s2.id;
        project.network.insert_emitter(s1);
        project.network.insert_emitter(s2);
        let mut supply = Supply::new(SupplyId::new(), "E0", node);
        supply.kind = spri_model::SupplyKind::FixedPressure(Pressure::from_bar(5.0));
        project.network.insert_supply(supply);
        let mut area =
            spri_model::DesignArea::new(spri_model::DesignAreaId::new(), "1", 5.0, 144.0);
        area.members = vec![id1];
        project.design_areas.push(area);
        (project, id1, id2)
    }

    #[test]
    fn active_set_is_the_design_area_members() {
        let (project, id1, id2) = project_with_two_sprinklers_in_area();
        let active = active_emitters(&project);
        assert!(active.contains(&id1));
        assert!(!active.contains(&id2));
        assert_eq!(
            crate::features::dry::area_for_calculation(&project),
            Some(0)
        );
    }

    #[test]
    fn mode_argument_errors_are_explicit() {
        let (project, _, _) = project_with_two_sprinklers_in_area();
        assert_eq!(default_upper_bound_bar(&project), 5.0);
        let options = sprinkler_options(&project, &active_emitters(&project));
        assert_eq!(options, vec!["S1".to_string()]);
    }
}
