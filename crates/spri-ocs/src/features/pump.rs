//! Pump object in the drawing and the calculation (Pumpe).
//!
//! `SPRI_PUMP` places a pump **element** (not only a supply curve) on a pipe:
//! the pick snaps to the nearest pipe and a mid-pipe pick splits it, so the
//! pump sits on a hydraulic node between two pipes. The pump data is stored on
//! the `INSERT` as an [`EntityStamp::Pump`] record; [`apply_to_project`] turns
//! that record into the model's [`spri_model::Pump`] on the node the topology
//! builder attached to the symbol. The builder treats the pump insert as a
//! plain inline symbol (no supply is created). `spri-calc` then builds a
//! `LinkLaw::Pump` link in the direction away from the supply, like an inline
//! check valve.
//!
//! Requirements: the pump object, its curve and speed (editable on the
//! placed pump), and works together with a tank/main supply. Units in the
//! dialog and stamp: flow **l/min**, head **bar**, speed relative to nominal
//! (`1.0` = 100 %).

use crate::i18n::{t, tf};
use crate::units::{unit_label, Quantity};
use std::collections::BTreeMap;

use ocs_plugin_api::dialog::{
    DialogActionResponse, DialogControl, DialogDef, DialogEvent, DialogResponse, DialogRow,
    DialogValue,
};
use ocs_plugin_api::host::{CommandStep, EntityType, HostApi, InteractiveCommand, PreviewWire};
use spri_geom::EntityMap;
use spri_model::{CurvePoint, Flow, Length, Project, Pump, PumpId, HEAD_BAR_PER_M};
use spri_symbols::SymbolRole;

use crate::dialog_values::{choice_index, number};
use crate::draw::pipes::encode_point;
pub use crate::draw::supply::PumpChoice as PublicPumpChoice;
use crate::draw::supply::{self, PumpChoice, SupplyError};
use crate::draw::symbols::{insert_scale, new_insert, project_library};
use crate::draw::DrawError;
use crate::features::{Feature, Group, Tool};
use crate::persist::{read_stamp, write_stamp, EntityStamp, PumpStamp, StampedEntity};

/// The feature registration consumed by [`crate::features::FEATURES`].
pub static FEATURE: Feature = Feature {
    name: "pump",
    commands: &["SPRI_PUMP", "SPRI_PUMP_APPLY"],
    dispatch,
    tools: &[Tool {
        group: Group::Draw,
        command: "SPRI_PUMP",
        label: "ribbon.pump",
        icon: include_bytes!("../../icons/pump.svg"),
        large: false,
    }],
};

/// Pump data edited in the placement dialog (flow l/min, head bar, speed).
#[derive(Debug, Clone, PartialEq)]
pub struct PumpParams {
    /// Catalog id (`PUMPKENN.dat` `ID`), empty for a manual curve.
    pub pump_id: String,
    /// Catalog name, empty for a manual curve.
    pub pump_name: String,
    /// Relative speed (`1.0` = nominal / 100 %).
    pub speed: f64,
    /// Base curve points `(Q l/min, H bar)`, ascending in Q.
    pub curve_lpm_bar: Vec<(f64, f64)>,
}

impl Default for PumpParams {
    fn default() -> Self {
        Self {
            pump_id: String::new(),
            pump_name: String::new(),
            speed: 1.0,
            curve_lpm_bar: supply::default_manual_curve(),
        }
    }
}

impl PumpParams {
    /// Human label for the command line and the model's `Pump::label`.
    pub fn label(&self) -> String {
        let units = crate::units::current();
        let device = if !self.pump_name.trim().is_empty() {
            self.pump_name.clone()
        } else if !self.pump_id.trim().is_empty() {
            format!("ID {}", self.pump_id)
        } else {
            t("pump.manual_curve").to_string()
        };
        tf(
            "pump.pump_l_min_at_bar",
            &[
                ("device", &device),
                (
                    "flow",
                    &units.format(
                        Quantity::Flow,
                        self.curve_lpm_bar
                            .last()
                            .map(|(flow, _)| *flow)
                            .unwrap_or(0.0),
                        0,
                    ),
                ),
                (
                    "head",
                    &units.format(
                        Quantity::Pressure,
                        self.curve_lpm_bar
                            .first()
                            .map(|(_, head)| *head)
                            .unwrap_or(0.0),
                        2,
                    ),
                ),
                ("speed", &format!("{:.2}", self.speed)),
            ],
        )
    }
}

/// Validation error of a submitted pump dialog.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PumpError {
    /// Curve entry failed (point count/order, empty catalog curve).
    #[error("{0}")]
    Curve(#[from] SupplyError),
    /// Speed outside the sensible range.
    #[error("{}", crate::i18n::tf("pump.speed_must_be_finite_and", &[]))]
    Speed,
}

/// Build the pump dialog for the current values and catalog pumps.
///
/// `group` is the pump group currently shown; the host has no change
/// callbacks, so a different group or pump takes effect when the user presses
/// OK (the command then re-opens the dialog with that pump's curve).
pub fn pump_dialog(
    current: &PumpParams,
    pumps: &[PumpChoice],
    group: &str,
    error: Option<&str>,
) -> DialogDef {
    pump_dialog_with_duty(current, pumps, group, error, None, None)
}

/// The Q–H chart of the pump as used (speed-scaled), its nominal curve when the speed differs,
/// and the point the design needs: the design flow at the head the pump must add.
fn curve_chart(
    current: &PumpParams,
    duty_flow_l_min: Option<f64>,
    required_head_bar: Option<f64>,
) -> DialogControl {
    use crate::features::curve_svg::{pump_chart_control, PumpChart};
    let speed = current.speed.max(0.1);
    let scaled: Vec<(f64, f64)> = current
        .curve_lpm_bar
        .iter()
        .map(|(flow, head)| (flow * speed, head * speed * speed))
        .collect();
    let off_nominal = (speed - 1.0).abs() > 1e-9;
    let duty = duty_flow_l_min
        .filter(|flow| *flow > 0.0)
        .zip(required_head_bar.filter(|head| head.is_finite() && *head >= 0.0));
    pump_chart_control(
        "curve",
        crate::units::current(),
        &PumpChart {
            curve: &scaled,
            nominal: off_nominal.then_some(current.curve_lpm_bar.as_slice()),
            duty,
            system: None,
            rated: None,
        },
    )
}

/// The group actually shown for `group` (falls back to the catalog default).
fn active_group(pumps: &[PumpChoice], group: &str) -> String {
    if supply::pump_groups(pumps)
        .iter()
        .any(|existing| existing == group)
    {
        group.to_string()
    } else {
        supply::default_pump_group(pumps, "", "").unwrap_or_default()
    }
}

/// Index in the pump choice (0 = manual curve, `n` = n-th pump of the group).
fn pump_choice_index(current: &PumpParams, group_pumps: &[PumpChoice]) -> usize {
    group_pumps
        .iter()
        .position(|pump| pump.id == current.pump_id && pump.name == current.pump_name)
        .map_or(0, |index| index + 1)
}

/// Build the pump dialog with the project's calculated design flow for the
/// duty point. One dialog: group, pump, the selected pump's Q/H table
/// (read-only for a catalog pump, editable for a manual curve), duty point and
/// speed.
pub fn pump_dialog_with_duty(
    current: &PumpParams,
    pumps: &[PumpChoice],
    group: &str,
    error: Option<&str>,
    duty_flow_l_min: Option<f64>,
    required_head_bar: Option<f64>,
) -> DialogDef {
    let units = crate::units::current();
    let mut dialog = DialogDef::new(t("pump.pump")).width(660.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    let groups = supply::pump_groups(pumps);
    let active_group = active_group(pumps, group);
    let group_pumps = supply::pumps_in_group(pumps, &active_group);
    let pump_index = pump_choice_index(current, &group_pumps);
    if groups.len() > 1 {
        let default_group = groups
            .iter()
            .position(|existing| existing == &active_group)
            .unwrap_or(0);
        dialog = dialog.with_control(DialogControl::Choice {
            id: "pump_group".to_string(),
            label: t("pump.pump_group_manufacturer").to_string(),
            options: groups,
            default_index: default_group,
        });
    }
    let mut options = vec![t("pump.manual_curve_q_h_points").to_string()];
    options.extend(group_pumps.iter().map(PumpChoice::label));
    dialog = dialog.with_control(DialogControl::Choice {
        id: "pump".to_string(),
        label: t("pump.pump_from_catalog").to_string(),
        options,
        default_index: pump_index,
    });
    let manual = pump_index == 0;
    // A catalog curve is shown speed-scaled (Q·n, H·n²), exactly as the model
    // uses it; the manual table is the base curve the user edits.
    let speed = current.speed.max(0.1);
    let rows = current
        .curve_lpm_bar
        .iter()
        .map(|(flow, head)| {
            let (flow, head) = if manual {
                (*flow, *head)
            } else {
                (flow * speed, head * speed * speed)
            };
            vec![
                units.format_value(Quantity::Flow, flow, 1),
                units.format_value(Quantity::Pressure, head, 2),
            ]
        })
        .collect();
    dialog = dialog.with_control(curve_chart(current, duty_flow_l_min, required_head_bar));
    dialog = dialog.with_control(DialogControl::Table {
        id: "points".to_string(),
        label: Some(tf(
            "pump.pump_curve_q_l_min",
            &[
                ("flow_unit", &units.unit(Quantity::Flow)),
                ("pressure_unit", &units.unit(Quantity::Pressure)),
            ],
        )),
        headers: vec![
            unit_label("pump.q_l_min", units, Quantity::Flow),
            unit_label("pump.h_bar", units, Quantity::Pressure),
        ],
        rows,
        allow_add: manual,
        allow_delete: manual,
    });
    dialog = dialog.with_row(DialogRow::new(vec![DialogControl::Button {
        id: "redraw".to_string(),
        label: t("pump.update_curve").to_string(),
        action: None,
        align_h: None,
        width: None,
    }]));
    if let Some(duty) = duty_flow_l_min.filter(|flow| *flow > 0.0) {
        let head = supply::curve_pressure_bar(&current.curve_lpm_bar, duty / speed)
            .map(|head| head * speed * speed);
        if let Some(head) = head {
            dialog = dialog.with_control(DialogControl::InfoText {
                text: tf(
                    "pump.duty_point_q_h",
                    &[
                        ("flow", &units.format(Quantity::Flow, duty, 0)),
                        ("head", &units.format(Quantity::Pressure, head, 2)),
                    ],
                ),
                align_h: None,
            });
        }
    }
    dialog
        .with_control(DialogControl::Number {
            id: "speed".to_string(),
            label: t("pump.relative_speed").to_string(),
            default: current.speed,
            min: Some(0.1),
            max: Some(5.0),
            step: Some(0.05),
        })
        .with_control(DialogControl::InfoText {
            text: t("pump.ok_shows_then_adds").to_string(),
            align_h: None,
        })
}

/// Apply a submitted pump dialog.
pub fn pump_params_from_values(
    values: &std::collections::HashMap<String, DialogValue>,
    current: &PumpParams,
    pumps: &[PumpChoice],
) -> Result<PumpParams, PumpError> {
    let choice = choice_index(values, "pump").unwrap_or(0);
    let (pump_id, pump_name, curve_lpm_bar) = if choice == 0 {
        (
            String::new(),
            String::new(),
            supply::parse_table(values.get("points"))?,
        )
    } else {
        let pump = pumps.get(choice - 1).ok_or(SupplyError::EmptyPumpCurve)?;
        if pump.points_lpm_bar.len() < 2 {
            return Err(SupplyError::EmptyPumpCurve.into());
        }
        (
            pump.id.clone(),
            pump.name.clone(),
            pump.points_lpm_bar.clone(),
        )
    };
    let speed = number(values, "speed").unwrap_or(current.speed);
    if !speed.is_finite() || !(0.1..=5.0).contains(&speed) {
        return Err(PumpError::Speed);
    }
    Ok(PumpParams {
        pump_id,
        pump_name,
        speed,
        curve_lpm_bar,
    })
}

/// Interactive pump command: one dialog (OK on a changed group/pump shows its
/// curve, OK on the shown pump adds it), then one pick on a pipe.
pub struct PumpCommand {
    params: PumpParams,
    pumps: Vec<PumpChoice>,
    /// Pump group currently shown in the dialog.
    group: Option<String>,
    /// Design flow of the last calculation, for the duty point.
    duty_flow_l_min: Option<f64>,
    /// Head the pump must add at the design flow (`P_hydr` minus the supply
    /// alone), for A4/A6.
    required_head_bar: Option<f64>,
    /// Matching catalog curves sorted by pressure at the duty flow.
    ///
    matching: Vec<MatchingPump>,
    /// Operating point/reserve text shown in the dialog when results exist (A5).
    report_text: Option<String>,
    dialog_pending: bool,
    error: Option<String>,
}

impl PumpCommand {
    /// New command that shows the pump dialog before picking.
    pub fn new(params: PumpParams, pumps: Vec<PumpChoice>) -> Self {
        let group = supply::default_pump_group(&pumps, &params.pump_id, &params.pump_name);
        Self {
            params,
            pumps,
            group,
            duty_flow_l_min: None,
            required_head_bar: None,
            matching: Vec::new(),
            report_text: None,
            dialog_pending: true,
            error: None,
        }
    }

    fn shown_group(&self) -> String {
        active_group(&self.pumps, self.group.as_deref().unwrap_or(""))
    }

    /// Show `pump` (catalog) or the manual curve in the re-opened dialog.
    fn show(&mut self, pump: Option<&PumpChoice>) {
        self.params = match pump {
            Some(pump) => PumpParams {
                pump_id: pump.id.clone(),
                pump_name: pump.name.clone(),
                speed: self.params.speed,
                curve_lpm_bar: pump.points_lpm_bar.clone(),
            },
            None => PumpParams {
                pump_id: String::new(),
                pump_name: String::new(),
                speed: self.params.speed,
                curve_lpm_bar: PumpParams::default().curve_lpm_bar,
            },
        };
        self.error = None;
        self.dialog_pending = true;
    }

    /// Show the group, pump or matching pump the dialog values pick, if it differs from the
    /// shown one. Returns whether the shown pump changed.
    fn follow_choices(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> bool {
        if let Some(speed) = number(values, "speed").filter(|speed| speed.is_finite()) {
            self.params.speed = speed;
        }
        if let Some(index) = choice_index(values, "matching").filter(|index| *index > 0) {
            if let Some(matching) = self.matching.get(index - 1).cloned() {
                let already = matching.pump.id == self.params.pump_id
                    && matching.pump.name == self.params.pump_name;
                if !already {
                    self.group = Some(matching.pump.group.clone());
                    self.show(Some(&matching.pump));
                    return true;
                }
            }
        }
        // Another group: show its first pump.
        if let Some(group) = supply::pump_group_from_values(values, &self.pumps) {
            if group != self.shown_group() {
                let first = supply::pumps_in_group(&self.pumps, &group).first().cloned();
                self.group = Some(group);
                self.show(first.as_ref());
                return true;
            }
        }
        // Another pump in the shown group: show its curve.
        let group_pumps = supply::pumps_in_group(&self.pumps, &self.shown_group());
        let chosen = choice_index(values, "pump").unwrap_or(0);
        if chosen != pump_choice_index(&self.params, &group_pumps) {
            let pump = chosen
                .checked_sub(1)
                .and_then(|index| group_pumps.get(index));
            self.show(pump);
            return true;
        }
        false
    }

    /// A choice change or the Update curve button in the open dialog: show the picked pump, or
    /// redraw the typed manual curve and speed.
    fn dialog_event(&mut self, event: &DialogEvent) -> bool {
        let values = &event.current_values;
        match event.control_id.as_str() {
            "pump_group" | "pump" | "matching" | "redraw" => {
                if !self.follow_choices(values) && self.params.pump_id.is_empty() {
                    // A manual curve: take the typed points when they form a valid curve.
                    match supply::parse_table(values.get("points")) {
                        Ok(points) => {
                            self.params.curve_lpm_bar = points;
                            self.error = None;
                        }
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn submitted(&mut self, values: &std::collections::HashMap<String, DialogValue>) {
        if self.follow_choices(values) {
            return;
        }
        // The shown pump confirmed: validate and close for the pick.
        let group_pumps = supply::pumps_in_group(&self.pumps, &self.shown_group());
        match pump_params_from_values(values, &self.params, &group_pumps) {
            Ok(params) => {
                self.params = params;
                self.error = None;
                self.dialog_pending = false;
            }
            Err(error) => {
                self.error = Some(error.to_string());
                self.dialog_pending = true;
            }
        }
    }

    /// The duty-point messages for a catalog pump that does not
    /// reach the design point. A warning only: the pump can still be added and
    /// the report then shows the negative reserve.
    fn duty_warning(&self, params: &PumpParams) -> Option<String> {
        let flow = self.duty_flow_l_min?;
        let required = self.required_head_bar?;
        if params.pump_id.is_empty() || params.pump_name.is_empty() {
            return None;
        }
        let speed = params.speed.max(0.1);
        let head = supply::curve_pressure_bar(&params.curve_lpm_bar, flow / speed)
            .map(|head| head * speed * speed);
        match head {
            None => Some(t("pump.curve_does_not_cover_design_flow").to_string()),
            Some(head) if head + 1e-9 < required => Some(tf(
                "pump.no_intersection_head_below_required",
                &[
                    (
                        "head",
                        &crate::units::current().format(crate::units::Quantity::Pressure, head, 2),
                    ),
                    (
                        "required",
                        &crate::units::current().format(
                            crate::units::Quantity::Pressure,
                            required,
                            2,
                        ),
                    ),
                ],
            )),
            Some(_) => None,
        }
    }
}

impl InteractiveCommand for PumpCommand {
    fn prompt(&self) -> String {
        if self.dialog_pending {
            t("pump.close_the_dialog_first").to_string()
        } else {
            t("pump.select_the_pump_location_on").to_string()
        }
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        // No point while the dialog is open: dispatching from `on_point` would
        // leave the open dialog orphaned on screen (PUMP-UI defect 2).
        if let Some(step) = crate::draw::point_while_dialog(self.dialog_pending) {
            return step;
        }
        crate::command_line::dispatch(format!(
            "SPRI_PUMP_APPLY {}|{}",
            encode_pump_params(&self.params),
            encode_point(pt)
        ))
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        vec![PreviewWire::Circle {
            center: pt,
            radius: 0.35,
            color: None,
        }]
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        if !self.dialog_pending {
            return None;
        }
        let mut dialog = pump_dialog_with_duty(
            &self.params,
            &self.pumps,
            &self.shown_group(),
            self.error.as_deref(),
            self.duty_flow_l_min,
            self.required_head_bar,
        );
        if let Some(warning) = self.duty_warning(&self.params) {
            dialog = dialog.with_control(DialogControl::InfoText {
                text: warning,
                align_h: None,
            });
        }
        if let Some(text) = &self.report_text {
            dialog = dialog.with_control(DialogControl::InfoText {
                text: text.clone(),
                align_h: None,
            });
        }
        if !self.matching.is_empty() {
            if let Some(flow) = self.duty_flow_l_min {
                dialog = dialog.with_control(matching_table(&self.matching, flow));
            }
            let mut options = vec![t("pump.no_matching_selection").to_string()];
            options.extend(self.matching.iter().map(MatchingPump::label));
            dialog = dialog.with_control(DialogControl::Choice {
                id: "matching".to_string(),
                label: t("pump.matching_pumps").to_string(),
                options,
                default_index: 0,
            });
        }
        Some(dialog)
    }

    fn on_dialog_action(&mut self, event: DialogEvent) -> DialogActionResponse {
        if self.dialog_event(&event) {
            match self.modal_dialog() {
                Some(dialog) => DialogActionResponse::ReplaceDialog(Box::new(dialog)),
                None => DialogActionResponse::None,
            }
        } else {
            DialogActionResponse::None
        }
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        match response {
            DialogResponse::Cancelled => {
                self.dialog_pending = false;
                CommandStep::Cancel
            }
            DialogResponse::Submitted(values) => {
                self.submitted(&values);
                CommandStep::NeedPoint
            }
        }
    }
}

/// A choice change or Update curve in a pump dialog shown outside [`PumpCommand`] (the
/// element edit dialog): the parameters and pump group the rebuilt dialog shows, or `None`
/// when nothing changes.
pub(crate) fn pump_dialog_event(
    event: &DialogEvent,
    params: &PumpParams,
    pumps: &[PumpChoice],
    group: &str,
) -> Option<(PumpParams, String)> {
    let mut command = PumpCommand::new(params.clone(), pumps.to_vec());
    command.group = Some(group.to_string());
    command
        .dialog_event(event)
        .then(|| (command.params.clone(), command.shown_group()))
}

/// Encode pump parameters for the internal `SPRI_PUMP_APPLY` command.
pub fn encode_pump_params(params: &PumpParams) -> String {
    let curve = params
        .curve_lpm_bar
        .iter()
        .map(|(flow, head)| format!("{flow}:{head}"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{}|{}|{}|{}",
        sanitize_text(&params.pump_id),
        sanitize_text(&params.pump_name),
        params.speed,
        curve
    )
}

/// Replace only the command payload separator; catalog names keep spaces.
fn sanitize_text(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '|' | '\n' | '\t' => '_',
            other => other,
        })
        .collect()
}

/// Decode pump parameters (without the point).
pub fn decode_pump_params(text: &str) -> Result<PumpParams, DrawError> {
    let mut fields = text.splitn(4, '|');
    let pump_id = fields.next().unwrap_or_default().to_string();
    let pump_name = fields.next().unwrap_or_default().to_string();
    let speed = fields
        .next()
        .ok_or_else(|| DrawError::MalformedCommand(t("pump.pump_speed").to_string()))?
        .parse::<f64>()
        .map_err(|_| DrawError::MalformedCommand(t("pump.pump_speed").to_string()))?;
    if !speed.is_finite() || speed <= 0.0 {
        return Err(DrawError::MalformedCommand(
            t("pump.pump_speed").to_string(),
        ));
    }
    let curve_text = fields.next().unwrap_or("");
    let mut curve_lpm_bar = Vec::new();
    for point in curve_text.split(',').filter(|point| !point.is_empty()) {
        let (flow, head) = point.split_once(':').ok_or_else(|| {
            DrawError::MalformedCommand(tf(
                "pump.pump_point",
                &[("point", &format!("{:?}", point))],
            ))
        })?;
        let flow = flow.parse::<f64>().map_err(|_| {
            DrawError::MalformedCommand(tf("pump.pump_flow", &[("flow", &format!("{:?}", flow))]))
        })?;
        let head = head.parse::<f64>().map_err(|_| {
            DrawError::MalformedCommand(tf("pump.pump_head", &[("head", &format!("{:?}", head))]))
        })?;
        if !flow.is_finite() || !head.is_finite() {
            return Err(DrawError::MalformedCommand(tf(
                "pump.pump_point",
                &[("point", &format!("{:?}", point))],
            )));
        }
        curve_lpm_bar.push((flow, head));
    }
    if curve_lpm_bar.len() < 2 {
        return Err(DrawError::MalformedCommand(
            t("pump.pump_curve_needs_at_least").to_string(),
        ));
    }
    Ok(PumpParams {
        pump_id,
        pump_name,
        speed,
        curve_lpm_bar,
    })
}

/// Decode `params|point` for `SPRI_PUMP_APPLY`.
pub fn decode_pump_apply(payload: &str) -> Result<(PumpParams, [f64; 3]), DrawError> {
    let (params, point) = payload
        .rsplit_once('|')
        .ok_or_else(|| DrawError::MalformedCommand(payload.to_string()))?;
    let params = decode_pump_params(params)?;
    let point = crate::draw::pipes::parse_point(point)?;
    Ok((params, point))
}

/// Dispatch this feature's commands.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let (name, rest) = match cmd.trim().split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (cmd.trim(), ""),
    };
    match name {
        "SPRI_PUMP" => {
            start(host, rest);
            true
        }
        "SPRI_PUMP_APPLY" => {
            let result = apply(host, rest);
            if let Err(error) = result {
                host.push_error(&format!("SPRI_PUMP: {error}"));
            }
            true
        }
        _ => false,
    }
}

/// One catalog curve in the "suitable pumps" list (`Passende Kennlinie`).
///
/// The eligibility check decides from the curve end and the system (resistance) line
/// through the duty point, and shows the signed pressure margin `Abstand`.
///
#[derive(Debug, Clone, PartialEq)]
struct MatchingPump {
    /// Catalog curve.
    pump: PumpChoice,
    /// Curve pressure at the duty flow, bar.
    pressure_bar: f64,
    /// Signed distance to the duty point `pressure_bar − required_bar`, bar.
    margin_bar: f64,
    /// Last curve point's flow (`Ende der Pumpenkennlinie`), l/min.
    end_flow_l_min: f64,
}

impl MatchingPump {
    /// Short label for the selection choice (the table carries the columns).
    fn label(&self) -> String {
        self.pump.label()
    }
}

/// Acceptance tolerance of the pressure margin at the duty point, bar.
///
/// The pass test is `Abstand = p_curve(Q_ref) − a ≥ −tol`.
/// The tolerance is 3.0 % of `a`, not an absolute bar value, so
/// this constant is 0.
///
const ABSTAND_TOLERANCE_BAR: f64 = 0.0;
/// Tolerance of the list's system-line crossing test, bar.
/// Catalog eligibility is a clean on/below test.
const LIST_CROSSING_TOLERANCE_BAR: f64 = 0.0;

/// A6: catalog curves eligible for the duty point `(flow_l_min, required_bar)`,
/// using the duty-point predicate:
///
/// * `Q_ref ≤ Q_end` — the curve reaches the duty flow (error 1);
/// * the curve crosses the system line through the duty point with the run's
///   friction exponent — [`spri_hydraulics::curve_crosses_system_line`]
///   (error 2);
/// * `Abstand = p_curve(Q_ref) − a ≥ −tol` — the curve is not too weak at the
///   duty flow (error 3).
///
/// Sorted by the curve pressure at the duty flow, ascending (manual
/// "nach dem Druck aufsteigend"), tie by catalog
/// id. The signed [`MatchingPump::margin_bar`] is the shown `Abstand`.
/// The ids and margins (bar) of the catalogue pumps that reach the duty point `flow_l_min` /
/// `required_bar`, in [`matching_pumps`] order (the catalogue's duty-point search).
pub(crate) fn matching_ids(
    pumps: &[PumpChoice],
    flow_l_min: f64,
    required_bar: f64,
) -> Vec<(String, f64)> {
    matching_pumps(pumps, flow_l_min, required_bar, 1.85)
        .into_iter()
        .map(|matching| (matching.pump.id, matching.margin_bar))
        .collect()
}

fn matching_pumps(
    pumps: &[PumpChoice],
    flow_l_min: f64,
    required_bar: f64,
    exponent: f64,
) -> Vec<MatchingPump> {
    if !flow_l_min.is_finite() || flow_l_min <= 0.0 || !required_bar.is_finite() {
        return Vec::new();
    }
    let mut matching: Vec<MatchingPump> = pumps
        .iter()
        .filter_map(|pump| {
            let curve = spri_hydraulics::PumpCurve::new(pump.points_lpm_bar.clone()).ok()?;
            let &(end_flow_l_min, _) = curve.points().last()?;
            // Error 1: the curve must reach the duty flow.
            if flow_l_min > end_flow_l_min {
                return None;
            }
            // Error 2: the curve must cross the system line through the duty
            // point, with the run's friction exponent (not a literal 1.85).
            if !spri_hydraulics::curve_crosses_system_line(
                &curve,
                flow_l_min,
                required_bar,
                exponent,
                LIST_CROSSING_TOLERANCE_BAR,
            ) {
                return None;
            }
            let head = curve.head_bar(flow_l_min);
            let margin_bar = head - required_bar;
            // Error 3: a curve below the duty point by more than `tol` is not
            // eligible.
            (margin_bar >= -ABSTAND_TOLERANCE_BAR).then(|| MatchingPump {
                pump: pump.clone(),
                pressure_bar: head,
                margin_bar,
                end_flow_l_min,
            })
        })
        .collect();
    matching.sort_by(|a, b| {
        a.pressure_bar
            .total_cmp(&b.pressure_bar)
            .then_with(|| a.pump.id.cmp(&b.pump.id))
    });
    matching
}

/// Read-only matching list with one row per eligible curve, in the column order:
/// `Index`, `Nr.`,
/// `Name`, `Menge` (duty flow), `Druck` at that flow, signed `Abstand`,
/// `Ende` (curve end flow).
///
/// Every eligible curve is listed. Open CAD Studio does not scroll plugin
/// dialogs and `DialogControl` has
/// no height cap, so the table can grow with the result set; the selection
/// choice below it offers the same curves.
fn matching_table(matching: &[MatchingPump], flow_l_min: f64) -> DialogControl {
    let units = crate::units::current();
    let headers = vec![
        t("pump.col.index").to_string(),
        t("pump.col.number").to_string(),
        t("pump.col.name").to_string(),
        unit_label("pump.col.flow", units, Quantity::Flow),
        unit_label("pump.col.pressure", units, Quantity::Pressure),
        unit_label("pump.col.distance", units, Quantity::Pressure),
        unit_label("pump.col.curve_end", units, Quantity::Flow),
    ];
    let rows = matching
        .iter()
        .enumerate()
        .map(|(index, matching)| {
            vec![
                (index + 1).to_string(),
                matching.pump.id.clone(),
                matching.pump.name.clone(),
                units.format_value(Quantity::Flow, flow_l_min, 0),
                units.format_value(Quantity::Pressure, matching.pressure_bar, 2),
                units.format_value(Quantity::Pressure, matching.margin_bar, 2),
                units.format_value(Quantity::Flow, matching.end_flow_l_min, 0),
            ]
        })
        .collect();
    DialogControl::Table {
        id: "matching_list".to_string(),
        label: Some(tf(
            "pump.matching_pumps_by_pressure",
            &[("total", &matching.len().to_string())],
        )),
        headers,
        rows,
        allow_add: false,
        allow_delete: false,
    }
}

fn start(host: &mut dyn HostApi, _rest: &str) {
    if let Err(error) = crate::setup::bootstrap(host) {
        host.push_error(&tf("pump.setup_failed", &[("error", &error)]));
        return;
    }
    let params = PumpParams::default();
    let pumps = supply::load_pump_choices(Some(host));
    let loaded = crate::persist::load_project(host).ok().flatten();
    // The same diagram as panel and report (one model, `calc::supply_figures`).
    let duty = loaded.as_ref().and_then(|project| {
        let results = project.results.as_ref()?;
        let diagram = crate::calc::supply_figures(project, results).diagram?;
        Some((diagram.design, diagram))
    });
    let duty_flow_l_min = duty
        .as_ref()
        .and_then(|(design, _)| design.map(|(flow, _)| flow))
        .filter(|flow| flow.is_finite() && *flow > 0.0)
        .or_else(|| {
            loaded
                .as_ref()
                .and_then(|project| project.results.as_ref())
                .map(|results| results.summary.total_supply.l_min())
        });
    let required_head_bar =
        loaded
            .as_ref()
            .zip(duty.as_ref())
            .and_then(|(project, (design, _))| {
                crate::calc::export::required_pump_head_bar(project, (*design)?)
            });
    let report_text = duty.as_ref().and_then(|(design, diagram)| {
        let (flow, pressure) = design.as_ref().copied()?;
        let units = crate::units::current();
        Some(tf(
            "pump.reserve_and_operating_point",
            &[
                (
                    "flow",
                    &units.format(crate::units::Quantity::Flow, diagram.operating.0, 0),
                ),
                (
                    "pressure",
                    &units.format(crate::units::Quantity::Pressure, diagram.operating.1, 2),
                ),
                (
                    "q_hydr",
                    &units.format(crate::units::Quantity::Flow, flow, 0),
                ),
                (
                    "p_hydr",
                    &units.format(crate::units::Quantity::Pressure, pressure, 2),
                ),
                (
                    "pressure_reserve",
                    &diagram
                        .pressure_reserve_bar()
                        .map(|value| units.format(crate::units::Quantity::Pressure, value, 2))
                        .unwrap_or_else(|| "-".to_string()),
                ),
                (
                    "flow_reserve",
                    &diagram
                        .flow_reserve_l_min()
                        .map(|value| units.format(crate::units::Quantity::Flow, value, 0))
                        .unwrap_or_else(|| "-".to_string()),
                ),
            ],
        ))
    });
    let matching = match (duty_flow_l_min, required_head_bar) {
        (Some(flow), Some(required)) => {
            let exponent = loaded
                .as_ref()
                .map_or(1.85, crate::calc::export::demand_exponent);
            matching_pumps(&pumps, flow, required, exponent)
        }
        _ => Vec::new(),
    };
    let mut command = PumpCommand::new(params, pumps);
    command.duty_flow_l_min = duty_flow_l_min;
    command.required_head_bar = required_head_bar;
    command.matching = matching;
    command.report_text = report_text;
    crate::interactive::start(host, Box::new(command));
}

fn apply(host: &mut dyn HostApi, payload: &str) -> Result<(), DrawError> {
    let (params, point) = decode_pump_apply(payload)?;
    apply_pump(host, &params, point)
}

/// Place one pump `INSERT` with a first-class [`EntityStamp::Pump`].
pub fn apply_pump(
    host: &mut dyn HostApi,
    params: &PumpParams,
    point: [f64; 3],
) -> Result<(), DrawError> {
    let library = project_library(host);
    let scale = insert_scale(library) * crate::drawing_units::units_per_metre(host);
    crate::undo::begin(host, t("pump.pump_2"));
    let result = crate::draw::symbols::snap_onto_pipe_axis(host, point, "SPRI_PUMP").and_then(
        |(location, rotation, axis)| {
            let block = crate::draw::symbols::body_block(host, SymbolRole::Pump, axis)?;
            let insert = new_insert(&block, "SPRI-VALVE", location, rotation, scale);
            let handle = host.add_entity(EntityType::Insert(insert));
            if handle.is_null() {
                return Err(DrawError::HostRefused {
                    operation: "add_entity",
                });
            }
            let mut extra = BTreeMap::new();
            extra.insert("pump".to_string(), truncate(&params.pump_id, 80));
            extra.insert("pname".to_string(), truncate(&params.pump_name, 120));
            extra.insert("speed".to_string(), format!("{:.6}", params.speed));
            extra.insert("plabel".to_string(), truncate(&params.label(), 180));
            supply::write_curve(&mut extra, &params.curve_lpm_bar);
            write_stamp(
                host,
                handle,
                &EntityStamp::Pump(PumpStamp {
                    id: PumpId::new(),
                    extra,
                }),
            )
            .map_err(DrawError::from)
        },
    );
    crate::undo::end(host);
    result?;
    host.push_info(&tf("pump.placed", &[("label", &params.label())]));
    Ok(())
}

/// Pump parameters stored on a placed pump stamp (edit path).
pub fn params_from_stamp(stamp: &PumpStamp) -> Option<PumpParams> {
    let curve_lpm_bar = supply::read_curve(&stamp.extra)?;
    let speed = stamp
        .extra
        .get("speed")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|speed| speed.is_finite() && *speed > 0.0)
        .unwrap_or(1.0);
    Some(PumpParams {
        pump_id: stamp.extra.get("pump").cloned().unwrap_or_default(),
        pump_name: stamp.extra.get("pname").cloned().unwrap_or_default(),
        speed,
        curve_lpm_bar,
    })
}

/// Rewrite the pump data on already placed pump `INSERT`s.
pub fn edit_pumps(
    host: &mut dyn HostApi,
    handles: &[ocs_plugin_api::host::Handle],
    params: &PumpParams,
) -> Result<usize, DrawError> {
    let mut edited = 0usize;
    for &handle in handles {
        let Ok(Some(EntityStamp::Pump(mut stamp))) = read_stamp(host, handle) else {
            continue;
        };
        stamp
            .extra
            .insert("pump".to_string(), truncate(&params.pump_id, 80));
        stamp
            .extra
            .insert("pname".to_string(), truncate(&params.pump_name, 120));
        stamp
            .extra
            .insert("speed".to_string(), format!("{:.6}", params.speed));
        stamp
            .extra
            .insert("plabel".to_string(), truncate(&params.label(), 180));
        supply::write_curve(&mut stamp.extra, &params.curve_lpm_bar);
        write_stamp(host, handle, &EntityStamp::Pump(stamp))?;
        edited += 1;
    }
    Ok(edited)
}

/// Convert pump stamps into [`Project::network.pumps`].
///
/// The topology builder attaches the pump `INSERT` to its node as a plain
/// inline symbol and creates no supply, so this only installs the model pump
/// with the node from the entity map. Call it from the calculation gather step
/// after the network is built.
pub fn apply_to_project(
    host: &mut dyn HostApi,
    project: &mut Project,
    found: &[StampedEntity],
    entity_map: &EntityMap,
) {
    for item in found {
        let EntityStamp::Pump(stamp) = &item.stamp else {
            continue;
        };
        let Some(points) = supply::read_curve(&stamp.extra) else {
            host.push_info(&tf(
                "pump.pump_stamp_on_handle_has",
                &[("handle", &item.handle)],
            ));
            continue;
        };
        let mut curve = Vec::with_capacity(points.len());
        for (flow_lpm, head_bar) in points {
            if !flow_lpm.is_finite() || !head_bar.is_finite() || flow_lpm < 0.0 {
                continue;
            }
            curve.push(CurvePoint {
                flow: Flow::from_l_min(flow_lpm),
                head_m: Length::from_m(head_bar / HEAD_BAR_PER_M),
            });
        }
        if curve.len() < 2 {
            host.push_info(&tf(
                "pump.pump_stamp_on_handle_has_2",
                &[("handle", &item.handle)],
            ));
            continue;
        }
        let speed = stamp
            .extra
            .get("speed")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|speed| speed.is_finite() && *speed > 0.0)
            .unwrap_or(1.0);
        let number = stamp
            .extra
            .get("pnum")
            .filter(|number| !number.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| format!("P{}", project.network.pumps.len() + 1));
        let mut pump = Pump::new(stamp.id, number);
        pump.label = stamp.extra.get("plabel").cloned().unwrap_or_default();
        pump.node = entity_map.symbol_node.get(&item.handle.value()).copied();
        pump.curve = curve;
        pump.speed = speed;
        pump.catalog_ref = stamp
            .extra
            .get("pump")
            .filter(|id| !id.trim().is_empty())
            .cloned();
        project.network.insert_pump(pump);
    }
}

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_pump_curve_is_a_read_only_table_with_the_duty_point() {
        use ocs_plugin_api::dialog::DialogControl;
        let catalog = PumpChoice {
            id: "P-7".to_string(),
            name: "Demo pump".to_string(),
            group: "G1".to_string(),
            points_lpm_bar: vec![(0.0, 6.0), (1000.0, 5.0), (2000.0, 2.0)],
        };
        let params = PumpParams {
            pump_id: "P-7".to_string(),
            pump_name: "Demo pump".to_string(),
            curve_lpm_bar: catalog.points_lpm_bar.clone(),
            ..PumpParams::default()
        };
        let dialog = pump_dialog_with_duty(&params, &[catalog], "G1", None, Some(1000.0), None);
        let controls: Vec<_> = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .collect();
        let table = controls
            .iter()
            .find_map(|control| match control {
                DialogControl::Table {
                    rows, allow_add, ..
                } => Some((rows.len(), *allow_add)),
                _ => None,
            })
            .expect("catalog curve table");
        assert_eq!(table, (3, false), "catalog curve: 3 read-only rows");
        let duty = controls
            .iter()
            .find_map(|control| match control {
                DialogControl::InfoText { text, .. } if text.contains("1000") => Some(text),
                _ => None,
            })
            .expect("duty point");
        assert!(duty.contains("5.00"), "duty head missing: {duty}");

        // Manual curve still offers the editable table.
        let manual = pump_dialog(&PumpParams::default(), &[], "", None);
        assert!(manual.rows.iter().any(|row| row
            .controls
            .iter()
            .any(|control| matches!(control, DialogControl::Table { .. }))));
    }

    #[test]
    fn pump_params_roundtrip() {
        let params = PumpParams {
            pump_id: "P-42".to_string(),
            pump_name: "Test pump".to_string(),
            speed: 1.2,
            curve_lpm_bar: vec![(0.0, 6.0), (1000.0, 4.0), (2000.0, 1.5)],
        };
        let encoded = encode_pump_params(&params);
        let decoded = decode_pump_params(&encoded).expect("roundtrip");
        assert_eq!(decoded, params);
    }

    #[test]
    fn payload_point_uses_last_pipe() {
        let params = PumpParams::default();
        let payload = format!("{}|12.5,3.0,4.0", encode_pump_params(&params));
        let (decoded, point) = decode_pump_apply(&payload).expect("decode");
        assert_eq!(decoded, params);
        assert_eq!(point, [12.5, 3.0, 4.0]);
    }

    #[test]
    fn speed_is_validated() {
        let mut values = std::collections::HashMap::new();
        values.insert(
            "pump".to_string(),
            DialogValue::Choice {
                index: 0,
                text: String::new(),
            },
        );
        values.insert(
            "points".to_string(),
            DialogValue::Table(vec![
                vec!["0".to_string(), "6".to_string()],
                vec!["1000".to_string(), "3".to_string()],
                vec!["2000".to_string(), "1".to_string()],
            ]),
        );
        values.insert("speed".to_string(), DialogValue::Number(0.0));
        let error =
            pump_params_from_values(&values, &PumpParams::default(), &[]).expect_err("zero speed");
        assert_eq!(error, PumpError::Speed);
    }
}

#[cfg(test)]
mod bugs04_tests {
    use super::*;
    use ocs_plugin_api::dialog::DialogControl;

    fn choice(id: &str, head: f64) -> PumpChoice {
        PumpChoice {
            id: id.to_string(),
            name: id.to_string(),
            group: "G".to_string(),
            points_lpm_bar: vec![(0.0, head), (2000.0, head)],
        }
    }

    fn curve_choice(id: &str, points: &[(f64, f64)]) -> PumpChoice {
        PumpChoice {
            id: id.to_string(),
            name: id.to_string(),
            group: "G".to_string(),
            points_lpm_bar: points.to_vec(),
        }
    }

    #[test]
    fn matching_pumps_are_filtered_and_sorted_by_pressure_at_the_duty_flow() {
        // Crossing curves: A falls faster but still has the lower pressure at
        // the 1000 l/min duty flow, so pressure order is A then B.
        let pumps = vec![
            curve_choice("B", &[(0.0, 3.0), (1000.0, 2.8), (2000.0, 2.7)]),
            curve_choice("A", &[(0.0, 8.0), (1000.0, 2.0), (2000.0, 0.0)]),
            curve_choice("too_low", &[(0.0, 1.0), (1000.0, 0.5), (2000.0, 0.0)]),
        ];
        let matching = matching_pumps(&pumps, 1000.0, 1.0, 1.85);
        assert_eq!(
            matching
                .iter()
                .map(|matching| matching.pump.id.as_str())
                .collect::<Vec<_>>(),
            ["A", "B"],
            "default order is the curve pressure at the duty flow ascending"
        );
        assert!((matching[0].pressure_bar - 2.0).abs() < 1e-9);
        assert!((matching[0].margin_bar - 1.0).abs() < 1e-9);
        assert!((matching[1].pressure_bar - 2.8).abs() < 1e-9);
        assert!((matching[1].margin_bar - 1.8).abs() < 1e-9);
    }

    #[test]
    fn matching_pumps_rejects_a_curve_that_ends_before_the_duty_flow() {
        // The curve reaches only 900 l/min; evaluating it at 1000 l/min would
        // extrapolate, so the explicit `Q_ref <= Q_end` check is what rejects it.
        let pumps = vec![curve_choice("short", &[(0.0, 5.0), (900.0, 4.5)])];
        assert!(
            matching_pumps(&pumps, 1000.0, 1.0, 1.85).is_empty(),
            "a curve ending before the duty flow is not eligible"
        );
    }

    #[test]
    fn matching_pumps_rejects_a_curve_that_never_crosses_the_system_line() {
        // At the duty flow the curve is above the demand (2.0 >= 1.0), but its
        // end lies above the system line a·(Q_end/Q_ref)^1.85 ≈ 1.19 bar, so it
        // never crosses the demand line inside its own range.
        let pumps = vec![curve_choice(
            "never_crosses",
            &[(0.0, 10.0), (1000.0, 2.0), (1100.0, 1.9)],
        )];
        assert!(
            matching_pumps(&pumps, 1000.0, 1.0, 1.85).is_empty(),
            "a curve ending above the system line is not eligible"
        );
    }

    #[test]
    fn matching_pumps_keeps_a_curve_whose_end_lies_on_the_system_line() {
        // p_end = 1.0·(2000/1000)^1.85 ≈ 3.606 is the boundary; touching it is
        // eligible (the calculator fails only on `p_end > thr`).
        let pumps = vec![curve_choice(
            "on_line",
            &[(0.0, 5.0), (1000.0, 4.0), (2000.0, 2.0f64.powf(1.85))],
        )];
        let matching = matching_pumps(&pumps, 1000.0, 1.0, 1.85);
        assert_eq!(
            matching.len(),
            1,
            "curve end on the system line is eligible"
        );
    }

    #[test]
    fn matching_pumps_rejects_a_curve_too_far_below_the_duty_point() {
        // End tests pass (0 bar at 2000 l/min), but Abstand = 0.4 − 1.0 = −0.6
        // is below −tol (tol = 0), so the curve is too weak at the duty flow.
        let pumps = vec![curve_choice(
            "too_weak",
            &[(0.0, 2.0), (1000.0, 0.4), (2000.0, 0.0)],
        )];
        assert!(
            matching_pumps(&pumps, 1000.0, 1.0, 1.85).is_empty(),
            "negative Abstand beyond the tolerance is not eligible"
        );
    }

    #[test]
    fn matching_pumps_sorting_ties_break_by_id() {
        let pumps = vec![choice("P2", 4.0), choice("P1", 4.0)];
        let matching = matching_pumps(&pumps, 1000.0, 3.0, 1.85);
        assert_eq!(
            matching
                .iter()
                .map(|matching| matching.pump.id.as_str())
                .collect::<Vec<_>>(),
            ["P1", "P2"]
        );
    }

    fn matching_table_of(
        dialog: &ocs_plugin_api::dialog::DialogDef,
    ) -> (Vec<String>, Vec<Vec<String>>) {
        dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .find_map(|control| match control {
                DialogControl::Table {
                    id,
                    headers,
                    rows,
                    allow_add,
                    allow_delete,
                    ..
                } if id == "matching_list" => {
                    assert!(!allow_add && !allow_delete, "read-only list");
                    Some((headers.clone(), rows.clone()))
                }
                _ => None,
            })
            .expect("matching list table")
    }

    #[test]
    fn matching_list_shows_the_catalog_columns_in_order() {
        let pumps = vec![
            curve_choice("B", &[(0.0, 3.0), (1000.0, 2.8), (1800.0, 2.7)]),
            curve_choice("A", &[(0.0, 8.0), (1000.0, 2.0), (1500.0, 0.0)]),
        ];
        let mut command = PumpCommand::new(PumpParams::default(), pumps);
        command.duty_flow_l_min = Some(1000.0);
        command.required_head_bar = Some(1.0);
        command.matching = matching_pumps(&command.pumps, 1000.0, 1.0, 1.85);
        let dialog = command.modal_dialog().expect("dialog");
        let (headers, rows) = matching_table_of(&dialog);
        //
        assert_eq!(headers.len(), 7);
        assert_eq!(headers[0], "Index");
        assert_eq!(headers[1], "No.");
        assert_eq!(headers[2], "Name");
        assert!(headers[3].contains("l/min"), "flow unit: {headers:?}");
        assert!(headers[4].contains("bar"), "pressure unit: {headers:?}");
        assert!(headers[5].contains("bar"), "distance unit: {headers:?}");
        assert!(headers[6].contains("l/min"), "curve-end unit: {headers:?}");
        assert_eq!(rows.len(), 2, "one row per matching curve");
        // Row A: index, number, name, Menge, Druck, Abstand, Ende.
        assert_eq!(rows[0][0], "1");
        assert_eq!(rows[0][1], "A");
        assert_eq!(rows[0][2], "A");
        assert_eq!(rows[0][3], "1000");
        assert_eq!(rows[0][4], "2.00");
        assert_eq!(rows[0][5], "1.00");
        assert_eq!(rows[0][6], "1500");
        assert_eq!(rows[1][0], "2");
        assert_eq!(rows[1][4], "2.80");
        assert_eq!(rows[1][5], "1.80");
        assert_eq!(rows[1][6], "1800");
    }

    #[test]
    fn matching_list_prints_a_signed_abstand_with_two_decimals() {
        let entry = MatchingPump {
            pump: curve_choice("weak", &[(0.0, 2.0), (2000.0, 0.0)]),
            pressure_bar: 0.5,
            margin_bar: -0.5,
            end_flow_l_min: 2000.0,
        };
        let (_, rows) = match matching_table(&[entry], 1000.0) {
            DialogControl::Table { headers, rows, .. } => (headers, rows),
            other => panic!("expected table, got {other:?}"),
        };
        assert_eq!(rows[0][5], "-0.50", "negative Abstand keeps its sign");
    }

    #[test]
    fn matching_list_lists_every_eligible_curve() {
        let pumps: Vec<PumpChoice> = (0..8)
            .map(|index| {
                curve_choice(
                    &format!("P{index}"),
                    &[
                        (0.0, 5.0 + index as f64),
                        (1000.0, 3.0 + index as f64),
                        (2000.0, 0.0),
                    ],
                )
            })
            .collect();
        let mut command = PumpCommand::new(PumpParams::default(), pumps);
        command.duty_flow_l_min = Some(1000.0);
        command.required_head_bar = Some(1.0);
        command.matching = matching_pumps(&command.pumps, 1000.0, 1.0, 1.85);
        assert_eq!(command.matching.len(), 8, "all curves are eligible");
        let dialog = command.modal_dialog().expect("dialog");
        let controls: Vec<&DialogControl> = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .collect();
        let table = controls
            .iter()
            .find_map(|control| match control {
                DialogControl::Table {
                    id, label, rows, ..
                } if id == "matching_list" => Some((label.clone().unwrap_or_default(), rows.len())),
                _ => None,
            })
            .expect("matching list");
        assert_eq!(table.1, 8, "no row cap: every eligible curve is listed");
        assert!(table.0.contains('8'), "{}", table.0);
        let options = controls
            .iter()
            .find_map(|control| match control {
                DialogControl::Choice { id, options, .. } if id == "matching" => {
                    Some(options.len())
                }
                _ => None,
            })
            .expect("matching choice");
        assert_eq!(options, 9, "the choice lists all 8 curves + none");
    }

    #[test]
    fn pump_dialog_shows_matching_choice_and_reserve_text() {
        let pumps = vec![choice("P1", 4.0)];
        let mut command = PumpCommand::new(PumpParams::default(), pumps.clone());
        command.matching = matching_pumps(&pumps, 1000.0, 3.0, 1.85);
        command.report_text = Some("reserve text".to_string());
        let dialog = command.modal_dialog().expect("dialog");
        let ids: Vec<&str> = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .filter_map(|control| match control {
                DialogControl::Choice { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert!(ids.contains(&"matching"));
        assert!(dialog.rows.iter().flat_map(|row| row.controls.iter()).any(
            |control| matches!(control, DialogControl::InfoText { text, .. } if text == "reserve text")
        ));
    }

    #[test]
    fn pump_below_the_required_head_warns_but_is_added() {
        let pumps = vec![choice("weak", 1.0)];
        let mut command = PumpCommand::new(PumpParams::default(), pumps);
        command.duty_flow_l_min = Some(1000.0);
        command.required_head_bar = Some(3.0);
        let params = PumpParams {
            pump_id: "weak".to_string(),
            pump_name: "weak".to_string(),
            curve_lpm_bar: vec![(0.0, 1.0), (2000.0, 0.0)],
            ..PumpParams::default()
        };
        let warning = command.duty_warning(&params).expect("warning");
        command.params = params;
        let dialog = command.modal_dialog().expect("dialog");
        assert!(dialog.rows.iter().flat_map(|row| row.controls.iter()).any(
            |control| matches!(control, DialogControl::InfoText { text, .. } if *text == warning)
        ));
    }

    #[test]
    fn picking_a_pump_shows_its_curve_at_once_and_ok_then_adds_it() {
        let pumps = vec![
            curve_choice("1", &[(0.0, 8.0), (1000.0, 7.0), (2000.0, 5.0)]),
            curve_choice("2", &[(0.0, 10.0), (1000.0, 9.0), (2000.0, 6.0)]),
        ];
        let mut command = PumpCommand::new(PumpParams::default(), pumps);
        let svg_of = |dialog: &DialogDef| {
            dialog
                .rows
                .iter()
                .flat_map(|row| &row.controls)
                .find_map(|control| match control {
                    DialogControl::Svg { svg, .. } => Some(svg.clone()),
                    _ => None,
                })
                .expect("curve chart")
        };
        let before = svg_of(&command.modal_dialog().expect("dialog"));
        let mut values = std::collections::HashMap::new();
        values.insert(
            "pump".to_string(),
            DialogValue::Choice {
                index: 2,
                text: String::new(),
            },
        );
        values.insert("speed".to_string(), DialogValue::Number(1.0));
        let response = command.on_dialog_action(DialogEvent {
            control_id: "pump".to_string(),
            action: "change".to_string(),
            value: None,
            current_values: values.clone(),
        });
        let DialogActionResponse::ReplaceDialog(dialog) = response else {
            panic!("the dialog is rebuilt for the picked pump");
        };
        assert_eq!(command.params.pump_id, "2");
        assert_ne!(svg_of(&dialog), before, "the chart shows the new curve");
        // OK with the shown pump closes the dialog for the pick.
        assert!(matches!(
            command.on_dialog_response(DialogResponse::Submitted(values)),
            CommandStep::NeedPoint
        ));
        assert!(!command.dialog_pending);
        assert_eq!(command.params.curve_lpm_bar[0], (0.0, 10.0));
    }

    #[test]
    fn the_edit_dialog_event_follows_the_group_and_its_pumps() {
        let mut second = curve_choice("9", &[(0.0, 12.0), (1000.0, 11.0), (2000.0, 9.0)]);
        second.group = "H".to_string();
        let pumps = vec![
            curve_choice("1", &[(0.0, 8.0), (1000.0, 7.0), (2000.0, 5.0)]),
            second,
        ];
        let params = PumpParams::default();
        let mut values = std::collections::HashMap::new();
        values.insert(
            "pump_group".to_string(),
            DialogValue::Choice {
                index: 1,
                text: "H".to_string(),
            },
        );
        let event = DialogEvent {
            control_id: "pump_group".to_string(),
            action: "change".to_string(),
            value: None,
            current_values: values,
        };
        let (next, group) = pump_dialog_event(&event, &params, &pumps, "G").expect("changed");
        assert_eq!(group, "H");
        assert_eq!(next.pump_id, "9", "the group's first pump is shown");
    }
}
