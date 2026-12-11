//! Calculate every design area (`SPRI_CALC_ALL`, "calculate all areas").
//!
//! Each design area is solved in the inverse mode (every sprinkler of the area at its required
//! flow, [`spri_calc::scenario::required_supply_solution`]), the same answer the report's design
//! point gives. The window lists the required supply pressure and flow of every area, marks the
//! decisive one (highest pressure) and makes a chosen area current and calculates it.

use std::collections::BTreeSet;

use ocs_plugin_api::dialog::{
    DialogActionResponse, DialogControl, DialogDef, DialogEvent, DialogResponse, DialogRow,
    DialogValue, TextStyle,
};
use ocs_plugin_api::host::{BuiltinPlugin, CommandStep, HostApi, InteractiveCommand};
use spri_model::{EmitterId, Project};

use super::{Feature, Group, Tool};
use crate::i18n::{t, tf};
use crate::units::Quantity;

/// Feature registration.
pub static FEATURE: Feature = Feature {
    name: "calc_all",
    commands: &["SPRI_CALC_ALL", "SPRI_CALC_ALL_USE"],
    dispatch,
    tools: &[Tool {
        group: Group::Calculate,
        command: "SPRI_CALC_ALL",
        label: "ribbon.calc_all",
        icon: include_bytes!("../../icons/calc_all.svg"),
        large: false,
    }],
};

fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let (name, rest) = match cmd.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (cmd.trim(), ""),
    };
    match name {
        "SPRI_CALC_ALL" => run(host, (!rest.is_empty()).then_some(rest)),
        "SPRI_CALC_ALL_USE" => {
            let plugin = crate::SpriPlugin::new();
            if plugin.dispatch(host, &format!("SPRI_DESIGNAREA_SET {rest}")) {
                plugin.dispatch(host, "SPRI_CALC");
            }
        }
        _ => return false,
    }
    true
}

/// One area's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct AreaRow {
    /// Area number.
    pub number: String,
    /// Area name.
    pub label: String,
    /// Sprinklers taking part.
    pub members: usize,
    /// Required supply pressure, bar, and total flow, l/min; `Err` with the reason.
    pub answer: Result<(f64, f64), String>,
}

/// Solve every design area of `project` (of `group` when given); `inactive` sprinklers never
/// flow.
pub fn evaluate(
    project: &Project,
    inactive: &BTreeSet<EmitterId>,
    group: Option<&str>,
) -> Vec<AreaRow> {
    let options = crate::calc::calc_options_live(project);
    project
        .design_areas
        .iter()
        .filter(|area| group.map_or(true, |group| area.group.trim() == group.trim()))
        .map(|area| {
            let members: BTreeSet<EmitterId> = area
                .members
                .iter()
                .copied()
                .filter(|id| project.network.emitters.contains_key(id) && !inactive.contains(id))
                .collect();
            let answer = if members.is_empty() {
                Err(t("calcall.no_sprinklers").to_string())
            } else {
                match spri_calc::scenario::required_supply_solution(
                    project,
                    &options,
                    Some(&members),
                ) {
                    Ok(Some(solution)) => Ok((
                        solution
                            .supply_pressure
                            .map(|pressure| pressure.bar())
                            .unwrap_or(f64::NAN),
                        solution.results.summary.total_supply.l_min(),
                    )),
                    Ok(None) => Err(t("calcall.no_requirement").to_string()),
                    Err(error) => Err(error.to_string()),
                }
            };
            AreaRow {
                number: area.number.clone(),
                label: area.label.clone(),
                members: members.len(),
                answer,
            }
        })
        .collect()
}

/// Index of the decisive area: the highest required supply pressure.
pub fn decisive(rows: &[AreaRow]) -> Option<usize> {
    rows.iter()
        .enumerate()
        .filter_map(|(index, row)| row.answer.as_ref().ok().map(|(p, _)| (index, *p)))
        .filter(|(_, pressure)| pressure.is_finite())
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

fn run(host: &mut dyn HostApi, group: Option<&str>) {
    let gathered = match crate::calc::gather(host) {
        Ok(gathered) => gathered,
        Err(error) => {
            host.push_error(&format!("SPRI_CALC_ALL: {error}"));
            return;
        }
    };
    let digest = crate::features::check_digest::build(&gathered);
    if !digest.errors.is_empty() {
        crate::features::check_digest::print(host, &digest);
        host.push_error(t("calc.topology_errors_no_results_written"));
        return;
    }
    if gathered.project.design_areas.is_empty() {
        host.push_info(t("calcall.no_areas"));
        return;
    }
    let rows = evaluate(&gathered.project, &gathered.inactive_emitters, group);
    if rows.is_empty() {
        host.push_info(&tf(
            "calcall.no_group_areas",
            &[("group", &group.unwrap_or(""))],
        ));
        return;
    }
    for row in &rows {
        host.push_info(&row_line(row));
    }
    crate::interactive::start(host, Box::new(CalcAllWindow::new(rows)));
}

fn row_line(row: &AreaRow) -> String {
    let units = crate::units::current();
    match &row.answer {
        Ok((pressure, flow)) => tf(
            "calcall.line",
            &[
                ("number", &row.number),
                ("count", &row.members),
                ("pressure", &units.format(Quantity::Pressure, *pressure, 3)),
                ("flow", &units.format(Quantity::Flow, *flow, 1)),
            ],
        ),
        Err(reason) => tf(
            "calcall.line_error",
            &[("number", &row.number), ("reason", reason)],
        ),
    }
}

/// The result window of `SPRI_CALC_ALL`.
pub struct CalcAllWindow {
    rows: Vec<AreaRow>,
    chosen: Option<usize>,
    open: bool,
}

impl CalcAllWindow {
    /// The window over evaluated `rows`.
    pub fn new(rows: Vec<AreaRow>) -> Self {
        Self {
            rows,
            chosen: None,
            open: true,
        }
    }

    fn dialog(&self) -> DialogDef {
        let units = crate::units::current();
        let decisive = decisive(&self.rows);
        let mut dialog = DialogDef::new(t("calcall.title"))
            .width(720.0)
            .submit_label(t("calcall.close"))
            .cancel_label("");
        if let Some(index) = decisive {
            dialog = dialog.with_control(DialogControl::StyledText {
                text: tf("calcall.decisive", &[("number", &self.rows[index].number)]),
                style: TextStyle::Strong,
                align_h: None,
            });
        }
        dialog = dialog.with_control(DialogControl::Table {
            id: "areas".to_string(),
            label: None,
            headers: vec![
                t("calcall.col_area").to_string(),
                t("calcall.col_sprinklers").to_string(),
                crate::units::unit_label("calcall.col_pressure", units, Quantity::Pressure),
                crate::units::unit_label("calcall.col_flow", units, Quantity::Flow),
            ],
            rows: self
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let name = if row.label.trim().is_empty() {
                        row.number.clone()
                    } else {
                        format!("{} · {}", row.number, row.label)
                    };
                    let name = if Some(index) == decisive {
                        format!("▶ {name}")
                    } else {
                        name
                    };
                    match &row.answer {
                        Ok((pressure, flow)) => vec![
                            name,
                            row.members.to_string(),
                            units.format_value(Quantity::Pressure, *pressure, 3),
                            units.format_value(Quantity::Flow, *flow, 1),
                        ],
                        Err(reason) => {
                            vec![name, row.members.to_string(), reason.clone(), String::new()]
                        }
                    }
                })
                .collect(),
            allow_add: false,
            allow_delete: false,
        });
        dialog = dialog.with_control(DialogControl::Choice {
            id: "area".to_string(),
            label: t("calcall.choose").to_string(),
            options: self.rows.iter().map(|row| row.number.clone()).collect(),
            default_index: decisive.unwrap_or(0),
        });
        dialog
            .with_row(DialogRow::new(vec![DialogControl::Button {
                id: "use".to_string(),
                label: t("calcall.use").to_string(),
                action: None,
                align_h: None,
                width: None,
            }]))
            .with_control(DialogControl::InfoText {
                text: t("calcall.hint").to_string(),
                align_h: None,
            })
    }
}

impl InteractiveCommand for CalcAllWindow {
    fn prompt(&self) -> String {
        t("calcall.title").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        // The dialog closes the command; an Enter from the command line (OCS presses one after
        // a line with arguments) must not end it.
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.open.then(|| self.dialog())
    }

    fn on_dialog_action(&mut self, event: DialogEvent) -> DialogActionResponse {
        if event.control_id != "use" {
            return DialogActionResponse::None;
        }
        self.chosen = match event.current_values.get("area") {
            Some(DialogValue::Choice { index, .. }) => Some(*index),
            _ => decisive(&self.rows),
        };
        DialogActionResponse::Submit
    }

    fn on_dialog_response(&mut self, _response: DialogResponse) -> CommandStep {
        self.open = false;
        match self.chosen.take().and_then(|index| self.rows.get(index)) {
            Some(row) => crate::command_line::dispatch(format!("SPRI_CALC_ALL_USE {}", row.number)),
            None => CommandStep::Done,
        }
    }
}
