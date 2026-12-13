//! Sprinkler, supply and valve placement.
//!
//! Design §2.4–§2.6 (Sprinkler / Einspeisung / Ventil). A sprinkler pick snaps
//! to the nearest pipe within [`SNAP_TOLERANCE_M`]; a pick in the middle of a
//! pipe splits it into two stamped halves with fresh [`PipeId`]s, exactly as
//! one hydraulic segment per `LINE` requires.

use crate::i18n::{t, tf};
use std::collections::{BTreeMap, HashMap};

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::acadrust::entities::{Insert, Text};
use ocs_plugin_api::host::{
    CommandStep, EntityType, Handle, HostApi, InteractiveCommand, PreviewWire,
};
use spri_model::{EmitterId, PipeId, PipeRole, SupplyId, ValveId, ValveKind};
use spri_symbols::{library_for_standard, Library, SymbolRole};

use super::pipes::{add_stamped_pipe_line, encode_point, parse_point, sanitize, vector};
use super::supply::{self, PumpChoice, SupplyParams};
use super::DrawError;
use crate::dialog_values::{choice_index, flag, number, number_si};
use crate::persist::{
    load_project, read_stamp, write_stamp, EmitterStamp, EntityStamp, PipeStamp, SupplyStamp,
    ValveStamp,
};
use crate::setup::block_name;
use crate::units::{number_control as unit_number_control, unit_label, Quantity, Units};

/// Snap tolerance for a sprinkler/supply pick onto a pipe, in metres.
pub const SNAP_TOLERANCE_M: f64 = 0.25;

/// Values of the sprinkler dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct SprinklerParams {
    /// Discharge coefficient K in l/min·bar⁻ⁿ (`k=80` default).
    pub k_factor_lpm_bar_n: f64,
    /// Exponent n of `Q = K·pⁿ` (default 0.5).
    pub exponent: f64,
    /// Minimum operating pressure in bar.
    pub min_pressure_bar: f64,
    /// Sprinkler type/orientation (`upright`, `pendant`, `sidewall`).
    pub type_name: String,
    /// Active in the current calculation.
    pub active: bool,
    /// Undrawn arm-over connection equivalent length in metres
    /// (Anschlussrohr-Äquivalentlänge); 0 = no connection.
    pub arm_over_length_m: f64,
    /// Nominal DN of the undrawn arm-over pipe in millimetres.
    pub arm_over_dn_mm: i32,
    /// Elbows in the arm-over (priced with the project's elbow equivalent length).
    pub arm_over_elbows: u32,
    /// Pipe standard (series id) of the arm-over; empty = the project default table.
    pub arm_over_series: String,
    /// Head elevation relative to the pipe in metres: negative = drop (pendent), positive =
    /// rise (upright), 0 = the head sits on the pipe. A drop/rise is drawn as its own pipe.
    pub drop_m: f64,
    /// Nominal DN of the drawn drop/rise pipe in millimetres.
    pub drop_dn_mm: i32,
    /// Flexible hose model (catalogue id, `spri_catalog::flex_hoses`); empty = none.
    pub flex_model: String,
    /// Flexible hose length in mm (one of the model's lengths); 0 = not chosen yet.
    pub flex_length_mm: u32,
    /// Coverage/protection area per sprinkler in m² (Schutzfläche);
    /// `None` = not recorded.
    pub coverage_area_m2: Option<f64>,
    /// Discharge density of this sprinkler in mm/min (Wasserbeaufschlagung);
    /// `None` = inherit the design-area/project density.
    pub density_mm_min: Option<f64>,
    /// Free comment (`Kommentar`).
    pub comment: String,
    /// Symbol display number in the top view (`Symboldarstellung Draufsicht`, 1 = the
    /// default symbol). Kept with the sprinkler; the plugin draws one symbol per type.
    pub symbol_display: u32,
}

/// Stamp key of the sprinkler comment.
pub const EXTRA_COMMENT: &str = "srem";
/// Stamp key of the symbol display number (absent = 1).
pub const EXTRA_SYMBOL_DISPLAY: &str = "symdisp";

impl Default for SprinklerParams {
    fn default() -> Self {
        Self {
            k_factor_lpm_bar_n: 80.0,
            exponent: 0.5,
            min_pressure_bar: 0.5,
            type_name: "pendant".to_string(),
            active: true,
            arm_over_length_m: 0.0,
            arm_over_dn_mm: 25,
            arm_over_elbows: 0,
            arm_over_series: String::new(),
            drop_m: 0.0,
            drop_dn_mm: 25,
            flex_model: String::new(),
            flex_length_mm: 0,
            coverage_area_m2: None,
            density_mm_min: None,
            comment: String::new(),
            symbol_display: 1,
        }
    }
}

/// Validation error of the sprinkler values shared by the dialog and the
/// internal `SPRI_SPRINKLER_APPLY` decoder.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SprinklerError {
    /// K factor is non-finite or not positive.
    #[error("{}", crate::i18n::tf("symbols.k_factor_must_be_finite_positive", &[("unit", &crate::units::current().k_factor_unit())]))]
    KFactor,
    /// The discharge exponent is non-finite or outside `(0, 1]`.
    #[error("{}", crate::i18n::tf("symbols.discharge_exponent_must_be_finite", &[]))]
    Exponent,
    /// Minimum operating pressure is non-finite or negative.
    #[error("{}", crate::i18n::tf("symbols.minimum_pressure_must_be_finite", &[("unit", &crate::units::current_unit(Quantity::Pressure))]))]
    MinPressure,
    /// Arm-over equivalent length is non-finite or negative.
    #[error("{}", crate::i18n::tf("symbols.arm_over_length_must_be_finite", &[("unit", &crate::units::current_unit(Quantity::Length))]))]
    ArmOverLength,
    /// Arm-over nominal diameter is not positive.
    #[error("{}", crate::i18n::tf("symbols.arm_over_dn_must_be_positive", &[("unit", &crate::units::current_unit(Quantity::Diameter))]))]
    ArmOverDn,
    /// Coverage area is non-finite or not positive.
    #[error("{}", crate::i18n::tf("symbols.coverage_area_must_be_finite", &[("unit", &crate::units::current_unit(Quantity::Area))]))]
    CoverageArea,
    /// Discharge density is non-finite or not positive.
    #[error("{}", crate::i18n::tf("symbols.density_must_be_finite", &[("unit", &crate::units::current_unit(Quantity::Density))]))]
    Density,
}

impl SprinklerParams {
    /// Check every numeric value against the rules the sprinkler dialog
    /// enforces (and the model expects).
    ///
    /// Single validation rule for a sprinkler: the dialog's value mapping
    /// ([`sprinkler_params_from_values`]) and the internal
    /// `SPRI_SPRINKLER_APPLY` decoder both call it.
    pub fn validate(&self) -> Result<(), SprinklerError> {
        if !self.k_factor_lpm_bar_n.is_finite() || self.k_factor_lpm_bar_n <= 0.0 {
            return Err(SprinklerError::KFactor);
        }
        // `Q = K·pⁿ` with the dialog's exponent range `(0, 1]`
        // (`spri-model/src/validation.rs`).
        if !self.exponent.is_finite() || self.exponent <= 0.0 || self.exponent > 1.0 {
            return Err(SprinklerError::Exponent);
        }
        if !self.min_pressure_bar.is_finite() || self.min_pressure_bar < 0.0 {
            return Err(SprinklerError::MinPressure);
        }
        if !self.arm_over_length_m.is_finite() || self.arm_over_length_m < 0.0 {
            return Err(SprinklerError::ArmOverLength);
        }
        if self.arm_over_dn_mm <= 0 {
            return Err(SprinklerError::ArmOverDn);
        }
        if let Some(area) = self.coverage_area_m2 {
            if !area.is_finite() || area <= 0.0 {
                return Err(SprinklerError::CoverageArea);
            }
        }
        if let Some(density) = self.density_mm_min {
            if !density.is_finite() || density <= 0.0 {
                return Err(SprinklerError::Density);
            }
        }
        Ok(())
    }
}

/// Sprinkler type choices in dialog order.
pub const SPRINKLER_TYPES: [&str; 3] = ["upright", "pendant", "sidewall"];

/// Display label of a sprinkler type name (`upright`, `pendant`, `sidewall`);
/// unknown names are shown as they are.
pub fn sprinkler_type_label(type_name: &str) -> &str {
    match type_name {
        "upright" => t("symbols.type.upright"),
        "pendant" => t("symbols.type.pendant"),
        "sidewall" => t("symbols.type.sidewall"),
        other => other,
    }
}

/// Nozzle choices in dialog order (label = catalog key): standard sprinkler (free exponent) and the
/// Lechler low-pressure nozzle with its fixed exponent `n = 0.4`.
pub const NOZZLE_CHOICES: [&str; 2] = ["symbols.nozzle.standard", "symbols.nozzle.lechler"];

/// Exponent of the Lechler nozzle.
pub const LECHLER_EXPONENT: f64 = 0.4;

/// Dialog index of the Lechler nozzle in [`NOZZLE_CHOICES`].
fn nozzle_choice_index(exponent: f64) -> usize {
    if (exponent - LECHLER_EXPONENT).abs() < 1e-9 {
        1
    } else {
        0
    }
}

/// Build the sprinkler dialog from the last-used values, in the session's
/// display units.
pub fn sprinkler_dialog(current: &SprinklerParams) -> DialogDef {
    sprinkler_dialog_in(crate::units::current(), current)
}

/// [`sprinkler_dialog`] with an optional validation message shown again in
/// the re-opened dialog.
pub fn sprinkler_dialog_with_error(current: &SprinklerParams, error: Option<&str>) -> DialogDef {
    sprinkler_dialog_in_with_error(crate::units::current(), current, error)
}

/// [`sprinkler_dialog`] in explicit display `units` (the model stays SI).
pub fn sprinkler_dialog_in(units: Units, current: &SprinklerParams) -> DialogDef {
    sprinkler_dialog_in_with_error(units, current, None)
}

/// [`sprinkler_dialog_in`] with an optional validation message.
pub fn sprinkler_dialog_in_with_error(
    units: Units,
    current: &SprinklerParams,
    error: Option<&str>,
) -> DialogDef {
    let mut dialog = DialogDef::new(t("symbols.title"))
        .width(420.0)
        .with_control(DialogControl::Number {
            id: "k".to_string(),
            label: tf(
                "symbols.k_factor_l_min_bar",
                &[("unit", &units.k_factor_unit())],
            ),
            default: units.k_factor_to_display(current.exponent, current.k_factor_lpm_bar_n),
            min: Some(0.0),
            max: None,
            step: Some(0.1),
        })
        .with_control(DialogControl::Choice {
            id: "nozzle".to_string(),
            label: t("symbols.nozzle_d_se_lechler_n").to_string(),
            options: NOZZLE_CHOICES
                .iter()
                .map(|value| t(value).to_string())
                .collect(),
            default_index: nozzle_choice_index(current.exponent),
        })
        .with_control(DialogControl::Number {
            id: "n".to_string(),
            label: t("symbols.discharge_exponent_n_d_senexponent").to_string(),
            default: current.exponent,
            min: Some(0.1),
            max: Some(1.0),
            step: Some(0.01),
        })
        .with_control(unit_number_control(
            units,
            Quantity::Pressure,
            "pmin",
            unit_label("symbols.minimum_pressure_bar", units, Quantity::Pressure),
            current.min_pressure_bar,
            Some(0.0),
        ))
        .with_control(DialogControl::Choice {
            id: "type".to_string(),
            label: t("symbols.type").to_string(),
            options: SPRINKLER_TYPES
                .iter()
                .map(|value| sprinkler_type_label(value).to_string())
                .collect(),
            default_index: SPRINKLER_TYPES
                .iter()
                .position(|value| *value == current.type_name)
                .unwrap_or(1),
        })
        .with_control(DialogControl::Checkbox {
            id: "active".to_string(),
            label: t("symbols.active_in_the_calculation").to_string(),
            default: current.active,
        })
        .with_control(unit_number_control(
            units,
            Quantity::Length,
            "arm",
            unit_label(
                "symbols.arm_over_equivalent_length_m",
                units,
                Quantity::Length,
            ),
            current.arm_over_length_m,
            Some(0.0),
        ))
        .with_control(crate::dialog_values::dn_choice(
            "arm_dn",
            t("symbols.armover_pipe_size").to_string(),
            units,
            current.arm_over_dn_mm,
        ))
        .with_control(DialogControl::Number {
            id: "arm_elbows".to_string(),
            label: t("symbols.armover_elbows").to_string(),
            default: f64::from(current.arm_over_elbows),
            min: Some(0.0),
            max: Some(20.0),
            step: Some(1.0),
        })
        .with_control(super::pipes::arm_series_control(
            "arm_series",
            t("symbols.armover_series").to_string(),
            &current.arm_over_series,
        ))
        .with_control(unit_number_control(
            units,
            Quantity::Length,
            "drop",
            unit_label("symbols.drop_rise", units, Quantity::Length),
            current.drop_m,
            None,
        ))
        .with_control(crate::dialog_values::dn_choice(
            "drop_dn",
            t("symbols.drop_rise_size").to_string(),
            units,
            current.drop_dn_mm,
        ))
        .with_row(flex_row(current))
        .with_control(unit_number_control(
            units,
            Quantity::Area,
            "area",
            unit_label("symbols.coverage_area_m_0_not", units, Quantity::Area),
            current.coverage_area_m2.unwrap_or(0.0),
            Some(0.0),
        ))
        .with_control(unit_number_control(
            units,
            Quantity::Density,
            "density",
            unit_label("symbols.density_mm_min_0_inherit", units, Quantity::Density),
            current.density_mm_min.unwrap_or(0.0),
            Some(0.0),
        ))
        .with_control(DialogControl::Text {
            id: "comment".to_string(),
            label: t("symbols.comment").to_string(),
            default: current.comment.clone(),
        })
        .with_control(DialogControl::Number {
            id: "symdisp".to_string(),
            label: t("symbols.symbol_display").to_string(),
            default: f64::from(current.symbol_display),
            min: Some(1.0),
            max: None,
            step: Some(1.0),
        });
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog
}

/// Flexible hose: model dropdown (all catalogue models) and the chosen model's lengths.
fn flex_row(current: &SprinklerParams) -> ocs_plugin_api::dialog::DialogRow {
    let models = spri_catalog::flex_hoses::flex_hoses();
    let mut options = vec![t("symbols.flex_none").to_string()];
    options.extend(
        models
            .iter()
            .map(|model| format!("{} {}", model.manufacturer, model.name)),
    );
    let model_index = models
        .iter()
        .position(|model| model.id == current.flex_model)
        .map_or(0, |index| index + 1);
    let lengths: Vec<u32> = spri_catalog::flex_hoses::flex_hose(&current.flex_model)
        .map(|model| {
            model
                .lengths
                .iter()
                .map(|length| length.length_mm)
                .collect()
        })
        .unwrap_or_default();
    let length_options = if lengths.is_empty() {
        vec!["—".to_string()]
    } else {
        lengths.iter().map(|mm| format!("{mm} mm")).collect()
    };
    let length_index = lengths
        .iter()
        .position(|mm| *mm == current.flex_length_mm)
        .unwrap_or(0);
    ocs_plugin_api::dialog::DialogRow::new(vec![
        DialogControl::Choice {
            id: "flex".to_string(),
            label: t("symbols.flex_hose").to_string(),
            options,
            default_index: model_index,
        },
        DialogControl::Choice {
            id: "flex_len".to_string(),
            label: t("symbols.flex_length").to_string(),
            options: length_options,
            default_index: length_index,
        },
    ])
}

/// The flexible hose from the dialog: a new model resets the length to 0 ("choose"), so the
/// dialog is shown again with that model's lengths.
fn flex_from_values(
    values: &HashMap<String, DialogValue>,
    current: &SprinklerParams,
) -> (String, u32) {
    let models = spri_catalog::flex_hoses::flex_hoses();
    let model = match choice_index(values, "flex") {
        Some(0) => String::new(),
        Some(index) => models
            .get(index - 1)
            .map(|model| model.id.clone())
            .unwrap_or_else(|| current.flex_model.clone()),
        None => current.flex_model.clone(),
    };
    if model.is_empty() {
        return (model, 0);
    }
    if model != current.flex_model {
        return (model, 0);
    }
    let lengths: Vec<u32> = spri_catalog::flex_hoses::flex_hose(&model)
        .map(|entry| {
            entry
                .lengths
                .iter()
                .map(|length| length.length_mm)
                .collect()
        })
        .unwrap_or_default();
    let length = choice_index(values, "flex_len")
        .and_then(|index| lengths.get(index).copied())
        .unwrap_or(current.flex_length_mm);
    (model, length)
}

/// The message that re-opens the dialog when a hose model was picked without a length.
pub fn flex_length_missing(params: &SprinklerParams) -> Option<String> {
    (!params.flex_model.is_empty() && params.flex_length_mm == 0).then(|| {
        let name = spri_catalog::flex_hoses::flex_hose(&params.flex_model)
            .map(|model| format!("{} {}", model.manufacturer, model.name))
            .unwrap_or_default();
        tf("symbols.flex_choose_length", &[("model", &name)])
    })
}

/// Apply a submitted sprinkler dialog to `current`; missing fields keep values.
/// Numbers are read in the session's display units and stored as SI.
pub fn sprinkler_params_from_values(
    values: &HashMap<String, DialogValue>,
    current: &SprinklerParams,
) -> Result<SprinklerParams, SprinklerError> {
    sprinkler_params_from_values_in(crate::units::current(), values, current)
}

/// [`sprinkler_params_from_values`] for a dialog shown in explicit `units`.
pub fn sprinkler_params_from_values_in(
    units: Units,
    values: &HashMap<String, DialogValue>,
    current: &SprinklerParams,
) -> Result<SprinklerParams, SprinklerError> {
    let type_name = choice_index(values, "type")
        .and_then(|index| SPRINKLER_TYPES.get(index).copied())
        .unwrap_or(current.type_name.as_str())
        .to_string();
    // Nozzle choice pins the Lechler exponent; the number field carries the
    // free exponent otherwise.
    let exponent = if choice_index(values, "nozzle").is_some_and(|index| index == 1) {
        LECHLER_EXPONENT
    } else {
        number(values, "n")
            .filter(|value| value.is_finite() && *value > 0.0 && *value <= 1.0)
            .unwrap_or(current.exponent)
    };
    // 0 (or an empty field) means "inherit".
    let density_mm_min = match number_si(values, "density", units, Quantity::Density) {
        Some(value) if value.is_finite() && value > 0.0 => Some(value),
        Some(_) => None,
        None => current.density_mm_min,
    };
    let flex = flex_from_values(values, current);
    let params = SprinklerParams {
        k_factor_lpm_bar_n: number(values, "k")
            .map(|value| units.k_factor_from_display(exponent, value))
            .unwrap_or(current.k_factor_lpm_bar_n),
        exponent,
        min_pressure_bar: number_si(values, "pmin", units, Quantity::Pressure)
            .unwrap_or(current.min_pressure_bar),
        type_name,
        active: flag(values, "active").unwrap_or(current.active),
        arm_over_length_m: number_si(values, "arm", units, Quantity::Length)
            .unwrap_or(current.arm_over_length_m),
        arm_over_dn_mm: crate::dialog_values::dn_value(values, "arm_dn", units)
            .unwrap_or(current.arm_over_dn_mm),
        arm_over_elbows: number(values, "arm_elbows")
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value.round() as u32)
            .unwrap_or(current.arm_over_elbows),
        arm_over_series: super::pipes::arm_series_value(values, "arm_series")
            .unwrap_or_else(|| current.arm_over_series.clone()),
        drop_m: number_si(values, "drop", units, Quantity::Length)
            .filter(|value| value.is_finite())
            .unwrap_or(current.drop_m),
        drop_dn_mm: crate::dialog_values::dn_value(values, "drop_dn", units)
            .unwrap_or(current.drop_dn_mm),
        flex_model: flex.0,
        flex_length_mm: flex.1,
        coverage_area_m2: number_si(values, "area", units, Quantity::Area)
            .filter(|value| value.is_finite() && *value > 0.0)
            .or(current.coverage_area_m2),
        density_mm_min,
        comment: crate::dialog_values::text(values, "comment")
            .map(|text| text.trim().to_string())
            .unwrap_or_else(|| current.comment.clone()),
        symbol_display: number(values, "symdisp")
            .filter(|value| value.is_finite() && *value >= 1.0)
            .map(|value| value.round() as u32)
            .unwrap_or(current.symbol_display),
    };
    params.validate()?;
    Ok(params)
}

/// Interactive sprinkler command: collects points, finishes with
/// `SPRI_SPRINKLER_APPLY`.
pub struct SprinklerCommand {
    params: SprinklerParams,
    points: Vec<[f64; 3]>,
    /// The settings dialog is still pending.
    dialog_pending: bool,
    /// Validation message shown again in a re-opened dialog.
    error: Option<String>,
}

impl SprinklerCommand {
    /// New command for `params`, picking immediately (no dialog).
    pub fn new(params: SprinklerParams) -> Self {
        Self {
            params,
            points: Vec::new(),
            dialog_pending: false,
            error: None,
        }
    }

    /// New command that shows its settings dialog before picking.
    pub fn new_with_dialog(params: SprinklerParams) -> Self {
        Self {
            params,
            points: Vec::new(),
            dialog_pending: true,
            error: None,
        }
    }
}

impl InteractiveCommand for SprinklerCommand {
    fn prompt(&self) -> String {
        t("symbols.specify_sprinkler_location_on_a").to_string()
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if let Some(step) = crate::draw::point_while_dialog(self.dialog_pending) {
            return step;
        }
        self.points.push(pt);
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        if self.points.is_empty() {
            return CommandStep::Cancel;
        }
        crate::command_line::dispatch(encode_sprinkler_apply(&self.params, &self.points))
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        vec![PreviewWire::Circle {
            center: pt,
            radius: 0.3,
            color: None,
        }]
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.dialog_pending
            .then(|| sprinkler_dialog_with_error(&self.params, self.error.as_deref()))
    }

    fn on_dialog_action(
        &mut self,
        event: ocs_plugin_api::dialog::DialogEvent,
    ) -> ocs_plugin_api::dialog::DialogActionResponse {
        use ocs_plugin_api::dialog::DialogActionResponse;
        let Some(next) = sprinkler_dialog_event(&event, &self.params) else {
            return DialogActionResponse::None;
        };
        self.params = next;
        self.error = None;
        DialogActionResponse::ReplaceDialog(Box::new(sprinkler_dialog(&self.params)))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        match response {
            DialogResponse::Cancelled => {
                self.dialog_pending = false;
                CommandStep::Cancel
            }
            DialogResponse::Submitted(values) => {
                match sprinkler_params_from_values(&values, &self.params) {
                    Ok(params) => {
                        // A hose model was picked: show its lengths before placing.
                        self.error = flex_length_missing(&params);
                        self.dialog_pending = self.error.is_some();
                        self.params = params;
                        CommandStep::NeedPoint
                    }
                    Err(error) => {
                        // Keep the dialog pending so the host re-opens it with
                        // the error line.
                        self.error = Some(error.to_string());
                        CommandStep::NeedPoint
                    }
                }
            }
        }
    }
}

/// Encode the internal sprinkler apply command.
pub fn encode_sprinkler_apply(params: &SprinklerParams, points: &[[f64; 3]]) -> String {
    let mut text = format!(
        "SPRI_SPRINKLER_APPLY {}|{}|{}|{}|{}|{}|{}|{}|{}",
        params.k_factor_lpm_bar_n,
        params.exponent,
        params.min_pressure_bar,
        u8::from(params.active),
        sanitize(&params.type_name),
        params.arm_over_length_m,
        params.arm_over_dn_mm,
        params.coverage_area_m2.unwrap_or(0.0),
        params.density_mm_min.unwrap_or(0.0)
    );
    // Keyed fields: no number or point starts with `c=`/`sd=`, so these are unambiguous after
    // the numeric fields (a comment may hold commas).
    if params.symbol_display != 1 {
        text.push_str(&format!("|sd={}", params.symbol_display));
    }
    if params.arm_over_elbows > 0 {
        text.push_str(&format!("|ae={}", params.arm_over_elbows));
    }
    if !params.arm_over_series.trim().is_empty() {
        text.push_str(&format!("|as={}", sanitize(&params.arm_over_series)));
    }
    if params.drop_m.abs() > 1e-9 {
        text.push_str(&format!("|dz={}|ddn={}", params.drop_m, params.drop_dn_mm));
    }
    if !params.flex_model.is_empty() && params.flex_length_mm > 0 {
        text.push_str(&format!(
            "|fx={}|fl={}",
            sanitize(&params.flex_model),
            params.flex_length_mm
        ));
    }
    let comment = params.comment.replace(['|', '\n', '\r', '\t'], " ");
    if !comment.trim().is_empty() {
        text.push_str(&format!("|c={}", comment.trim()));
    }
    for point in points {
        text.push('|');
        text.push_str(&encode_point(*point));
    }
    text
}

/// Decode the internal sprinkler apply command.
pub fn decode_sprinkler_apply(
    payload: &str,
) -> Result<(SprinklerParams, Vec<[f64; 3]>), DrawError> {
    let mut fields = payload.split('|');
    let k = parse_field(&mut fields, "K")?;
    let exponent = parse_field(&mut fields, "exponent")?;
    let pmin = parse_field(&mut fields, t("symbols.min_pressure"))?;
    let active = fields
        .next()
        .ok_or_else(|| DrawError::MalformedCommand("active".to_string()))?
        != "0";
    let type_name = fields.next().unwrap_or("pendant").to_string();
    let mut remaining: Vec<&str> = fields.collect();
    // The stamp appends `arm|arm_dn` after the type and a coverage
    // area after that. Older payloads (and a type followed directly by points)
    // simply have fewer numeric fields; the first point always contains
    // commas, so this is unambiguous.
    let mut arm_over_length_m = 0.0;
    let mut arm_over_dn_mm = 25;
    let mut coverage_area_m2 = None;
    let mut density_mm_min = None;
    let mut consumed = 0usize;
    if let (Some(length), Some(dn)) = (remaining.first(), remaining.get(1)) {
        if let (Ok(length), Ok(dn)) = (length.parse::<f64>(), dn.parse::<i32>()) {
            if length.is_finite() && length >= 0.0 && dn > 0 {
                arm_over_length_m = length;
                arm_over_dn_mm = dn;
                consumed = 2;
                if let Some(area) = remaining
                    .get(2)
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite() && *value >= 0.0)
                {
                    coverage_area_m2 = (area > 0.0).then_some(area);
                    consumed = 3;
                    if let Some(density) = remaining
                        .get(3)
                        .and_then(|value| value.parse::<f64>().ok())
                        .filter(|value| value.is_finite() && *value >= 0.0)
                    {
                        density_mm_min = (density > 0.0).then_some(density);
                        consumed = 4;
                    }
                }
            }
        }
    }
    remaining.drain(0..consumed);
    let mut comment = String::new();
    let mut symbol_display = 1u32;
    let mut arm_over_elbows = 0u32;
    let mut arm_over_series = String::new();
    let mut drop_m = 0.0;
    let mut drop_dn_mm = 25;
    let mut flex_model = String::new();
    let mut flex_length_mm = 0u32;
    let mut points = Vec::new();
    for field in remaining {
        if let Some(value) = field.strip_prefix("c=") {
            comment = value.to_string();
        } else if let Some(value) = field.strip_prefix("ae=") {
            arm_over_elbows = value.parse::<u32>().unwrap_or(0);
        } else if let Some(value) = field.strip_prefix("as=") {
            arm_over_series = value.to_string();
        } else if let Some(value) = field.strip_prefix("dz=") {
            drop_m = value
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .unwrap_or(0.0);
        } else if let Some(value) = field.strip_prefix("fx=") {
            flex_model = value.to_string();
        } else if let Some(value) = field.strip_prefix("fl=") {
            flex_length_mm = value.parse::<u32>().unwrap_or(0);
        } else if let Some(value) = field.strip_prefix("ddn=") {
            drop_dn_mm = value.parse::<i32>().ok().filter(|v| *v > 0).unwrap_or(25);
        } else if let Some(value) = field.strip_prefix("sd=") {
            symbol_display = value.parse::<u32>().ok().filter(|n| *n >= 1).unwrap_or(1);
        } else {
            points.push(parse_point(field)?);
        }
    }
    if points.is_empty() {
        return Err(DrawError::MalformedCommand(
            t("symbols.no_sprinkler_point").to_string(),
        ));
    }
    let params = SprinklerParams {
        k_factor_lpm_bar_n: k,
        exponent,
        min_pressure_bar: pmin,
        type_name,
        active,
        arm_over_length_m,
        arm_over_dn_mm,
        arm_over_elbows,
        arm_over_series,
        drop_m,
        drop_dn_mm,
        flex_model,
        flex_length_mm,
        coverage_area_m2,
        density_mm_min,
        comment,
        symbol_display,
    };
    params
        .validate()
        .map_err(|error| DrawError::MalformedCommand(error.to_string()))?;
    Ok((params, points))
}

fn parse_field<'a>(
    fields: &mut impl Iterator<Item = &'a str>,
    name: &'static str,
) -> Result<f64, DrawError> {
    fields
        .next()
        .ok_or_else(|| DrawError::MalformedCommand(name.to_string()))?
        .parse::<f64>()
        .map_err(|_| DrawError::MalformedCommand(name.to_string()))
}

/// One snapped pipe and the projection of the pick point.
pub(crate) struct PipeHit {
    /// The pipe `LINE`.
    pub handle: Handle,
    /// Its stamp.
    pub stamp: PipeStamp,
    /// Start point.
    pub start: [f64; 3],
    /// End point.
    pub end: [f64; 3],
    /// Projection parameter, clamped to `0..=1`.
    pub t: f64,
    /// Distance from the pick point to the projection, metres.
    pub distance: f64,
}

/// Find the nearest stamped pipe within [`SNAP_TOLERANCE_M`].
pub(crate) fn find_pipe_at(host: &dyn HostApi, point: [f64; 3]) -> Option<PipeHit> {
    // Geometry first, the stamp only for lines within reach: on a large drawing this runs
    // once per placed sprinkler, so reading every entity's record would dominate.
    let tolerance = SNAP_TOLERANCE_M * crate::drawing_units::units_per_metre(host);
    let mut best: Option<PipeHit> = None;
    for entity in host.document().entities() {
        let EntityType::Line(line) = entity else {
            continue;
        };
        let handle = entity.common().handle;
        let start = [line.start.x, line.start.y, line.start.z];
        let end = [line.end.x, line.end.y, line.end.z];
        let direction = [end[0] - start[0], end[1] - start[1], end[2] - start[2]];
        let length_sq =
            direction[0] * direction[0] + direction[1] * direction[1] + direction[2] * direction[2];
        if length_sq <= f64::EPSILON {
            continue;
        }
        let offset = [
            point[0] - start[0],
            point[1] - start[1],
            point[2] - start[2],
        ];
        let t = (offset[0] * direction[0] + offset[1] * direction[1] + offset[2] * direction[2])
            / length_sq;
        let t_clamped = t.clamp(0.0, 1.0);
        let projected = [
            start[0] + direction[0] * t_clamped,
            start[1] + direction[1] * t_clamped,
            start[2] + direction[2] * t_clamped,
        ];
        let distance = distance(point, projected);
        if distance > tolerance {
            continue;
        }
        let closer = match best.as_ref() {
            None => true,
            Some(hit) => distance < hit.distance,
        };
        if !closer {
            continue;
        }
        let Ok(Some(EntityStamp::Pipe(stamp))) = read_stamp(host, handle) else {
            continue;
        };
        best = Some(PipeHit {
            handle,
            stamp,
            start,
            end,
            t: t_clamped,
            distance,
        });
    }
    best
}

/// Euclidean distance between two points.
fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Library selected by the project's stored design standard.
///
/// VdS/CEA projects use the standard symbols; NFPA and FM projects use the
/// NFPA set. A drawing without a project record falls back to the NFPA library.
pub(crate) fn project_library(host: &dyn HostApi) -> Library {
    match load_project(host) {
        Ok(Some(project)) => library_for_standard(&project.header.standard),
        _ => library_for_standard(""),
    }
}

/// Symbol role for the sprinkler dialog's type name.
pub(crate) fn sprinkler_role(type_name: &str) -> SymbolRole {
    match type_name.trim().to_ascii_lowercase().as_str() {
        "upright" | "stehend" => SymbolRole::SprinklerUpright,
        "sidewall" | "seitenwand" => SymbolRole::SprinklerSidewall,
        _ => SymbolRole::SprinklerPendent,
    }
}

/// Symbol role for a [`ValveKind`].
pub(crate) fn valve_role(kind: ValveKind) -> SymbolRole {
    match kind {
        ValveKind::WetAlarm => SymbolRole::WetAlarmValve,
        ValveKind::DryAlarm => SymbolRole::DryAlarmValve,
        ValveKind::Deluge => SymbolRole::DelugeValve,
        ValveKind::Check => SymbolRole::CheckValve,
        // `Schieber`; the libraries have no separate globe symbol, so a globe
        // valve uses the gate symbol.
        ValveKind::Gate | ValveKind::Globe => SymbolRole::GateValve,
        ValveKind::Butterfly => SymbolRole::ButterflyValve,
        // System-only value (hydrant); no valve object carries it.
        ValveKind::NoColumn => SymbolRole::GateValve,
    }
}

/// Rotation so the symbol's +x axis follows the pipe (radians, 0 without a
/// pipe).
fn pipe_rotation(hit: Option<&PipeHit>) -> f64 {
    hit.map(|hit| (hit.end[1] - hit.start[1]).atan2(hit.end[0] - hit.start[0]))
        .unwrap_or(0.0)
}

// Plan-symbol size and insert scale come from `spri-symbols`, which also
// sizes the 3-D head bodies: both must use the same scale.
pub(crate) use spri_symbols::insert_scale;

/// Block name and insert scale for `role` in the project's library.
pub(crate) fn block_and_scale(host: &dyn HostApi, role: SymbolRole) -> (String, f64) {
    let library = project_library(host);
    (
        block_name(library, role),
        insert_scale(library) * crate::drawing_units::units_per_metre(host),
    )
}

/// New block reference at `point` with the symbol's rotation and scale.
pub(crate) fn new_insert(
    block: &str,
    layer: &str,
    point: [f64; 3],
    rotation: f64,
    scale: f64,
) -> Insert {
    let mut insert = Insert::new(block, vector(point));
    insert.common.layer = layer.to_string();
    insert.rotation = rotation;
    insert.set_x_scale(scale);
    insert.set_y_scale(scale);
    insert
}

/// Place sprinklers at the collected points, splitting pipes on the way.
pub fn apply_sprinklers(
    host: &mut dyn HostApi,
    params: &SprinklerParams,
    points: &[[f64; 3]],
) -> Result<usize, DrawError> {
    place_sprinklers(host, params, points, true)
}

/// [`apply_sprinklers`] for a caller that holds one undo group around the whole batch
/// (`SPRI_BLOCKS_TO_SPRINKLERS`: one Undo removes the whole conversion).
pub(crate) fn apply_sprinklers_in_open_group(
    host: &mut dyn HostApi,
    params: &SprinklerParams,
    points: &[[f64; 3]],
) -> Result<usize, DrawError> {
    place_sprinklers(host, params, points, false)
}

fn place_sprinklers(
    host: &mut dyn HostApi,
    params: &SprinklerParams,
    points: &[[f64; 3]],
    group_each: bool,
) -> Result<usize, DrawError> {
    let library = project_library(host);
    let role = sprinkler_role(&params.type_name);
    let block = block_name(library, role);
    let scale = insert_scale(library) * crate::drawing_units::units_per_metre(host);
    let mut placed = 0usize;
    for &point in points {
        if group_each {
            crate::undo::begin(host, t("symbols.sprinkler"));
        }
        let result = place_one(host, params, point, &block, scale);
        if group_each {
            crate::undo::end(host);
        }
        result?;
        placed += 1;
    }
    let units = crate::units::current();
    super::placement_info(
        host,
        &tf(
            "symbols.sprinkler_s_placed_k_pmin",
            &[
                ("placed", &placed),
                (
                    "k_factor_lpm_bar_n",
                    &format!(
                        "{:.1} {}",
                        units.k_factor_to_display(params.exponent, params.k_factor_lpm_bar_n),
                        units.k_factor_unit()
                    ),
                ),
                (
                    "min_pressure_bar",
                    &units.format(Quantity::Pressure, params.min_pressure_bar, 2),
                ),
                ("type_name", &sprinkler_type_label(&params.type_name)),
            ],
        ),
    );
    Ok(placed)
}

/// Snap a symbol pick onto the nearest pipe: a pick near a pipe end snaps to
/// that end; a pick in the middle splits the pipe into two stamped halves
/// with fresh [`PipeId`]s, so the symbol sits on a hydraulic node (one
/// segment per `LINE`). Returns the location and the rotation that aligns the
/// symbol's +x axis with the pipe (0 when no pipe is near).
pub(crate) fn snap_onto_pipe(
    host: &mut dyn HostApi,
    point: [f64; 3],
    command: &str,
) -> Result<([f64; 3], f64), DrawError> {
    snap_onto_pipe_axis(host, point, command).map(|(location, rotation, _)| (location, rotation))
}

/// The pipe a symbol sits on, for its 3-D body: nominal size and whether it runs vertically.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PipeAxis {
    /// Nominal size of the pipe, mm.
    pub dn: i32,
    /// The pipe runs (nearly) vertically: the body stands along `z`.
    pub vertical: bool,
}

/// `hit`'s pipe axis (DN from its stamp, vertical when the rise is over 90 % of its length).
fn pipe_axis(hit: &PipeHit) -> Option<PipeAxis> {
    let dn = hit.stamp.nominal_dn_mm.filter(|dn| *dn > 0)?;
    let d = [
        hit.end[0] - hit.start[0],
        hit.end[1] - hit.start[1],
        hit.end[2] - hit.start[2],
    ];
    let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    Some(PipeAxis {
        dn,
        vertical: length > 1e-9 && d[2].abs() > 0.9 * length,
    })
}

/// [`snap_onto_pipe`] that also returns the pipe's axis. On a vertical pipe the rotation is 0
/// (the body block stands along `z`; the plan symbol stays readable in plan).
pub(crate) fn snap_onto_pipe_axis(
    host: &mut dyn HostApi,
    point: [f64; 3],
    command: &str,
) -> Result<([f64; 3], f64, Option<PipeAxis>), DrawError> {
    let Some(hit) = crate::profile::timed("find_pipe_at", || find_pipe_at(host, point)) else {
        super::placement_info(
            host,
            &tf("symbols.not_on_a_pipe_placed", &[("command", &command)]),
        );
        return Ok((point, 0.0, None));
    };
    let axis = pipe_axis(&hit);
    let rotation = if axis.is_some_and(|axis| axis.vertical) {
        0.0
    } else {
        pipe_rotation(Some(&hit))
    };
    if hit.t <= 1e-6 || hit.t >= 1.0 - 1e-6 {
        super::placement_info(
            host,
            &tf("symbols.snapped_to_a_pipe_end", &[("command", &command)]),
        );
        let location = if hit.t <= 1e-6 { hit.start } else { hit.end };
        return Ok((location, rotation, axis));
    }
    let location = [
        hit.start[0] + (hit.end[0] - hit.start[0]) * hit.t,
        hit.start[1] + (hit.end[1] - hit.start[1]) * hit.t,
        hit.start[2] + (hit.end[2] - hit.start[2]) * hit.t,
    ];
    if !host.remove_entity(hit.handle) {
        return Err(DrawError::HostRefused {
            operation: "remove_entity",
        });
    }
    let first = PipeStamp {
        id: PipeId::new(),
        ..hit.stamp.clone()
    };
    let second = PipeStamp {
        id: PipeId::new(),
        ..hit.stamp.clone()
    };
    add_stamped_pipe_line(host, hit.start, location, first)?;
    add_stamped_pipe_line(host, location, hit.end, second)?;
    super::placement_info(host, &tf("symbols.pipe_split", &[("command", &command)]));
    Ok((location, rotation, axis))
}

/// The block for `role` on `axis`: the per-DN body block (real-size 3-D body, standing on a
/// vertical pipe), created on first use; the plain role block without a pipe.
pub(crate) fn body_block(
    host: &mut dyn HostApi,
    role: SymbolRole,
    axis: Option<PipeAxis>,
) -> Result<String, DrawError> {
    let library = project_library(host);
    match axis {
        Some(axis) => {
            crate::setup::bootstrap::ensure_body_block(host, library, role, axis.dn, axis.vertical)
                .map_err(|error| DrawError::MalformedCommand(error.to_string()))
        }
        None => Ok(block_name(library, role)),
    }
}

fn place_one(
    host: &mut dyn HostApi,
    params: &SprinklerParams,
    point: [f64; 3],
    block: &str,
    scale: f64,
) -> Result<(), DrawError> {
    // The pipe's standard, for a drawn drop/rise (read before the pipe is split).
    let series = (params.drop_m.abs() > 1e-9)
        .then(|| find_pipe_at(host, point).and_then(|hit| hit.stamp.series))
        .flatten();
    let (branch, rotation) = crate::profile::timed("snap_onto_pipe", || {
        snap_onto_pipe(host, point, "SPRI_SPRINKLER")
    })?;
    // A drop (pendent) or rise (upright): the head sits off the pipe, joined by its own pipe,
    // so the elevation difference is in the network (static head and friction).
    let location = if params.drop_m.abs() > 1e-9 {
        let head = [
            branch[0],
            branch[1],
            branch[2] + params.drop_m * crate::drawing_units::units_per_metre(host),
        ];
        let pipe_stamp = PipeStamp {
            id: PipeId::new(),
            role: Some(PipeRole::FallSteigrohr),
            nominal_dn_mm: Some(params.drop_dn_mm),
            series: Some(series.unwrap_or_else(|| "DIN".to_string())),
            geometry: Some(spri_model::GeometrySource::Stored),
            run: None,
            extra: BTreeMap::new(),
        };
        add_stamped_pipe_line(host, branch, head, pipe_stamp)?;
        head
    } else {
        branch
    };

    let insert = new_insert(block, "SPRI-SPRINKLER", location, rotation, scale);
    let handle =
        crate::profile::timed("add_insert", || host.add_entity(EntityType::Insert(insert)));
    if handle.is_null() {
        return Err(DrawError::HostRefused {
            operation: "add_entity",
        });
    }

    let mut extra = BTreeMap::new();
    extra.insert("n".to_string(), format!("{}", params.exponent));
    extra.insert("type".to_string(), sanitize(&params.type_name));
    extra.insert("arm".to_string(), format!("{}", params.arm_over_length_m));
    extra.insert("armdn".to_string(), format!("{}", params.arm_over_dn_mm));
    if params.arm_over_elbows > 0 {
        extra.insert("armelb".to_string(), params.arm_over_elbows.to_string());
    }
    if !params.arm_over_series.trim().is_empty() {
        extra.insert("armser".to_string(), sanitize(&params.arm_over_series));
    }
    if params.drop_m.abs() > 1e-9 {
        extra.insert("drop".to_string(), format!("{:.6}", params.drop_m));
    }
    if !params.flex_model.is_empty() && params.flex_length_mm > 0 {
        extra.insert("flex".to_string(), sanitize(&params.flex_model));
        extra.insert("flexlen".to_string(), params.flex_length_mm.to_string());
    }
    if let Some(area) = params
        .coverage_area_m2
        .filter(|value| value.is_finite() && *value > 0.0)
    {
        extra.insert(
            crate::persist::EXTRA_COVERAGE.to_string(),
            format!("{area}"),
        );
    }
    if let Some(density) = params
        .density_mm_min
        .filter(|value| value.is_finite() && *value > 0.0)
    {
        extra.insert("dens".to_string(), format!("{density}"));
    }
    if !params.comment.trim().is_empty() {
        extra.insert(EXTRA_COMMENT.to_string(), params.comment.trim().to_string());
    }
    if params.symbol_display != 1 {
        extra.insert(
            EXTRA_SYMBOL_DISPLAY.to_string(),
            params.symbol_display.to_string(),
        );
    }
    let stamp = EmitterStamp {
        id: EmitterId::new(),
        k_factor_lpm_bar_n: Some(params.k_factor_lpm_bar_n),
        min_pressure_bar: Some(params.min_pressure_bar),
        active: Some(params.active),
        design_area_number: None,
        extra,
    };
    crate::profile::timed("write_stamp", || {
        write_stamp(host, handle, &EntityStamp::Emitter(stamp))
    })?;
    Ok(())
}

/// Apply `SPRI_SUPPLY`: one `INSERT` + a supply stamp.
///
/// The parameters live in the stamp's extra map (see [`super::supply`]); the
/// model's [`spri_model::SupplyKind`] is rebuilt from it by the calculation's
/// gather step, so a curve supply survives a save/reload without a separate
/// project edit.
pub fn apply_supply(
    host: &mut dyn HostApi,
    params: &SupplyParams,
    point: [f64; 3],
) -> Result<(), DrawError> {
    let library = project_library(host);
    let role = SymbolRole::Supply;
    let scale = insert_scale(library) * crate::drawing_units::units_per_metre(host);
    let hit = find_pipe_at(host, point);
    let axis = hit.as_ref().and_then(pipe_axis);
    let rotation = if axis.is_some_and(|axis| axis.vertical) {
        0.0
    } else {
        pipe_rotation(hit.as_ref())
    };
    let block = body_block(host, role, axis)?;
    crate::undo::begin(host, t("symbols.supply"));
    let result = add_symbol(
        host,
        &block,
        "SPRI-SUPPLY",
        point,
        rotation,
        scale,
        EntityStamp::Supply(SupplyStamp {
            id: SupplyId::new(),
            kind: Some(params.kind_token()),
            extra: params.to_extra(),
        }),
    );
    crate::undo::end(host);
    result?;
    super::placement_info(host, &tf("symbols.text", &[("label", &params.label())]));
    Ok(())
}

/// Valve kind token (`gate`, `globe`, `butterfly`, `check`, `wet`, `dry`,
/// `deluge`).
pub fn parse_valve_kind(token: &str) -> Option<ValveKind> {
    match token.trim().to_ascii_lowercase().as_str() {
        "gate" | "schieber" => Some(ValveKind::Gate),
        "globe" | "ventil" => Some(ValveKind::Globe),
        "butterfly" | "absperrklappe" => Some(ValveKind::Butterfly),
        // An older `klappe` token meant the non-return valve before butterfly valves
        // existed; keep that meaning for old payloads.
        "check" | "klappe" | "rueckschlag" | "rückschlag" => Some(ValveKind::Check),
        "wet" | "nass" | "wetalarm" | "nav" => Some(ValveKind::WetAlarm),
        "dry" | "trocken" | "dryalarm" | "tav" => Some(ValveKind::DryAlarm),
        "deluge" | "sprueh" | "sprüh" => Some(ValveKind::Deluge),
        _ => None,
    }
}

/// Valve kind token as used by the internal apply command.
pub fn valve_kind_token(kind: ValveKind) -> &'static str {
    match kind {
        ValveKind::Gate => "gate",
        ValveKind::Globe => "globe",
        ValveKind::Butterfly => "butterfly",
        ValveKind::Check => "check",
        ValveKind::WetAlarm => "wet",
        ValveKind::DryAlarm => "dry",
        ValveKind::Deluge => "deluge",
        // System-only value; it is never placed on a valve object.
        ValveKind::NoColumn => "none",
    }
}

/// Dialog label of a valve kind.
pub fn valve_kind_label(kind: ValveKind) -> &'static str {
    match kind {
        ValveKind::Gate => t("symbols.valve.gate"),
        ValveKind::Globe => t("symbols.valve.globe"),
        ValveKind::Butterfly => t("symbols.valve.butterfly"),
        ValveKind::Check => t("symbols.valve.check"),
        ValveKind::WetAlarm => t("symbols.valve.nav"),
        ValveKind::DryAlarm => t("symbols.valve.tav"),
        ValveKind::Deluge => t("symbols.valve.deluge"),
        ValveKind::NoColumn => t("symbols.valve.none"),
    }
}

/// Values of the valve dialog (`Armatur`).
#[derive(Debug, Clone, PartialEq)]
pub struct ValveParams {
    /// Valve kind (ArmaturTyp).
    pub kind: ValveKind,
    /// Manual equivalent length in metres (`AequiLaenge`).
    pub equivalent_length_m: f64,
    /// Take the equivalent length from the table (`AequiAuto`).
    pub use_table: bool,
    /// Label drawn/printed (`AequiBeschriftung`).
    pub label: String,
    /// Manufacturer product priced with "from table" (`manufacturer — name`,
    /// [`spri_catalog::open_valves::product_key`]); empty = the table's
    /// conservative default.
    pub product: String,
}

impl Default for ValveParams {
    fn default() -> Self {
        Self {
            kind: ValveKind::Gate,
            equivalent_length_m: 0.0,
            use_table: true,
            label: String::new(),
            product: String::new(),
        }
    }
}

/// Validation error of the valve values shared by the dialog and the
/// internal `SPRI_VALVE_APPLY` decoder.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ValveError {
    /// The equivalent length is non-finite or negative.
    #[error("{}", crate::i18n::tf("symbols.equivalent_length_must_be_finite", &[("unit", &crate::units::current_unit(Quantity::Length))]))]
    InvalidEquivalentLength,
}

/// Dialog values behind a valve apply payload (a bare kind token from the old
/// scripted form, or the full `kind|aequi_m|use_table|label`).
fn valve_params_from_payload(payload: &str) -> ValveParams {
    let fields: Vec<&str> = payload.split('|').collect();
    let kind =
        parse_valve_kind(fields.first().copied().unwrap_or_default()).unwrap_or(ValveKind::Gate);
    if fields.len() < 4 {
        return ValveParams {
            kind,
            ..ValveParams::default()
        };
    }
    ValveParams {
        kind,
        equivalent_length_m: fields[1].parse::<f64>().unwrap_or(0.0),
        use_table: fields[2] != "0",
        label: fields[3].to_string(),
        product: fields
            .get(4)
            .map(|value| value.to_string())
            .unwrap_or_default(),
    }
}

/// Internal apply-command prefix for a valve:
/// `kind|aequi_m|use_table|label|product`.
pub fn encode_valve_params(params: &ValveParams) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        valve_kind_token(params.kind),
        params.equivalent_length_m,
        u8::from(params.use_table),
        // Keep spaces: the label is drawn/printed as text, only the command
        // separators must go.
        params.label.replace(['|', '\t', '\n', '\r'], "_"),
        params.product.replace(['|', '\t', '\n', '\r'], "_")
    )
}

impl ValveParams {
    /// Check the equivalent length against the one rule every caller uses:
    /// finite and ≥ 0 (m).
    ///
    /// The dialog's `aequi` number control has `min = 0` and the host clamps a
    /// submitted number to that minimum, so the dialog itself cannot produce a
    /// negative value; the `SPRI_VALVE_APPLY` decoder rejects one instead of
    /// silently clamping it.
    pub fn validate(&self) -> Result<(), ValveError> {
        if !self.equivalent_length_m.is_finite() || self.equivalent_length_m < 0.0 {
            return Err(ValveError::InvalidEquivalentLength);
        }
        Ok(())
    }

    /// Stamp/apply fields (`aequi` m, `aequi_auto`, `label`).
    pub fn to_extra(&self) -> BTreeMap<String, String> {
        let mut extra = BTreeMap::new();
        extra.insert(
            "aequi".to_string(),
            format!("{:.6}", self.equivalent_length_m),
        );
        extra.insert(
            "aequi_auto".to_string(),
            if self.use_table { "1" } else { "0" }.to_string(),
        );
        if !self.label.trim().is_empty() {
            extra.insert("label".to_string(), self.label.clone());
        }
        if !self.product.trim().is_empty() {
            extra.insert(
                VALVE_PRODUCT_KEY.to_string(),
                self.product.trim().to_string(),
            );
        }
        extra
    }
}

/// Stamp key of the chosen manufacturer valve ([`ValveParams::product`]).
pub(crate) const VALVE_PRODUCT_KEY: &str = "vprod";

/// The manufacturer data kind of a valve kind; `None` for kinds without published valves
/// (gate, globe, butterfly).
fn open_valve_kind(kind: ValveKind) -> Option<spri_catalog::open_valves::OpenValveKind> {
    use spri_catalog::open_valves::OpenValveKind as Open;
    match kind {
        ValveKind::WetAlarm => Some(Open::WetAlarm),
        ValveKind::DryAlarm => Some(Open::DryAlarm),
        ValveKind::Deluge => Some(Open::Deluge),
        ValveKind::Check => Some(Open::Check),
        _ => None,
    }
}

/// The product choices of the valve dialog for `kind`: the conservative table default,
/// then the published manufacturer valves of that kind only.
fn valve_product_options(kind: ValveKind) -> Vec<String> {
    let wanted = open_valve_kind(kind);
    std::iter::once(t("symbols.valve_product_default").to_string())
        .chain(
            spri_catalog::open_valves::open_valve_products()
                .into_iter()
                .filter(|(_, product_kind)| Some(*product_kind) == wanted)
                .map(|(key, _)| key),
        )
        .collect()
}

/// A changed valve kind in the open valve dialog: the parameters to show again, with the
/// product list of the new kind (a product of another kind falls back to the table default).
pub fn valve_dialog_event(
    event: &ocs_plugin_api::dialog::DialogEvent,
    current: &ValveParams,
) -> Option<ValveParams> {
    if event.control_id != "kind" || event.action != "change" {
        return None;
    }
    let kind = choice_index(&event.current_values, "kind")
        .and_then(|index| ValveKind::ALL.get(index).copied())?;
    let mut values = event.current_values.clone();
    values.remove("product");
    let mut next = valve_params_from_values(&values, current).unwrap_or_else(|_| current.clone());
    next.kind = kind;
    if !valve_product_options(kind)
        .iter()
        .skip(1)
        .any(|option| *option == next.product)
    {
        next.product = String::new();
    }
    Some(next)
}

/// A changed flexible hose model in the open sprinkler dialog: the parameters to show again,
/// with the new model's lengths in the length list.
pub fn sprinkler_dialog_event(
    event: &ocs_plugin_api::dialog::DialogEvent,
    current: &SprinklerParams,
) -> Option<SprinklerParams> {
    if event.control_id != "flex" || event.action != "change" {
        return None;
    }
    let (model, _) = flex_from_values(&event.current_values, current);
    let mut values = event.current_values.clone();
    values.remove("flex");
    values.remove("flex_len");
    let mut next =
        sprinkler_params_from_values(&values, current).unwrap_or_else(|_| current.clone());
    if model != current.flex_model {
        next.flex_length_mm = 0;
    }
    next.flex_model = model;
    Some(next)
}

/// Build the valve dialog (`Armatur`).
pub fn valve_dialog_params(current: &ValveParams) -> DialogDef {
    valve_dialog_params_with_error(current, None)
}

/// [`valve_dialog_params`] with an optional validation message shown again in
/// the re-opened dialog.
pub fn valve_dialog_params_with_error(current: &ValveParams, error: Option<&str>) -> DialogDef {
    let units = crate::units::current();
    let default_index = ValveKind::ALL
        .iter()
        .position(|kind| *kind == current.kind)
        .unwrap_or(0);
    let mut dialog = DialogDef::new(t("symbols.valve_2"))
        .width(460.0)
        .with_control(DialogControl::Choice {
            id: "kind".to_string(),
            label: t("symbols.valve_kind").to_string(),
            options: ValveKind::ALL
                .iter()
                .map(|kind| valve_kind_label(*kind).to_string())
                .collect(),
            default_index,
        })
        .with_control(unit_number_control(
            units,
            Quantity::Length,
            "aequi",
            unit_label("symbols.equivalent_length_m", units, Quantity::Length),
            current.equivalent_length_m,
            Some(0.0),
        ))
        .with_control(DialogControl::Checkbox {
            id: "aequi_auto".to_string(),
            label: t("symbols.equivalent_length_from_table").to_string(),
            default: current.use_table,
        })
        .with_control({
            let options = valve_product_options(current.kind);
            let default_index = options
                .iter()
                .position(|option| *option == current.product)
                .unwrap_or(0);
            DialogControl::Choice {
                id: "product".to_string(),
                label: t("symbols.valve_product").to_string(),
                options,
                default_index,
            }
        })
        .with_control(DialogControl::Text {
            id: "label".to_string(),
            label: t("symbols.label_drawn").to_string(),
            default: current.label.clone(),
        });
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog
}

/// Read a submitted valve dialog; missing fields keep `current`.
pub fn valve_params_from_values(
    values: &HashMap<String, DialogValue>,
    current: &ValveParams,
) -> Result<ValveParams, ValveError> {
    let units = crate::units::current();
    let kind = choice_index(values, "kind")
        .and_then(|index| ValveKind::ALL.get(index).copied())
        .unwrap_or(current.kind);
    let equivalent_length_m =
        number_si(values, "aequi", units, Quantity::Length).unwrap_or(current.equivalent_length_m);
    let use_table = flag(values, "aequi_auto").unwrap_or(current.use_table);
    let label = crate::dialog_values::text(values, "label")
        .map(|value| value.trim().to_string())
        .unwrap_or_else(|| current.label.clone());
    let product = match choice_index(values, "product") {
        Some(0) => String::new(),
        Some(index) => valve_product_options(kind)
            .get(index)
            .cloned()
            .unwrap_or_else(|| current.product.clone()),
        None => current.product.clone(),
    };
    let params = ValveParams {
        kind,
        equivalent_length_m,
        use_table,
        label,
        product,
    };
    params.validate()?;
    Ok(params)
}

/// Apply `SPRI_VALVE` with the default equivalent-length settings (test and
/// compatibility helper; the command path passes [`ValveParams`]).
#[cfg(test)]
pub fn apply_valve(
    host: &mut dyn HostApi,
    kind: ValveKind,
    point: [f64; 3],
) -> Result<(), DrawError> {
    apply_valve_params(
        host,
        &ValveParams {
            kind,
            ..ValveParams::default()
        },
        point,
    )
}

/// Apply a valve with its dialog values (kind, equivalent length, label).
pub fn apply_valve_params(
    host: &mut dyn HostApi,
    params: &ValveParams,
    point: [f64; 3],
) -> Result<(), DrawError> {
    let library = project_library(host);
    let role = valve_role(params.kind);
    let scale = insert_scale(library) * crate::drawing_units::units_per_metre(host);
    crate::undo::begin(host, t("symbols.valve"));
    // A valve must sit on a node between two pipes (the calculation prices it
    // inline), so a pick in the middle of a pipe splits it like a sprinkler.
    let result =
        snap_onto_pipe_axis(host, point, "SPRI_VALVE").and_then(|(location, rotation, axis)| {
            let block = body_block(host, role, axis)?;
            add_symbol(
                host,
                &block,
                "SPRI-VALVE",
                location,
                rotation,
                scale,
                EntityStamp::Valve(ValveStamp {
                    id: ValveId::new(),
                    kind: Some(params.kind),
                    extra: params.to_extra(),
                }),
            )?;
            // Beschriftung (`AequiBeschriftung`): an annotation above the symbol.
            if !params.label.trim().is_empty() {
                let mut label = Text::with_value(
                    &params.label,
                    vector([location[0], location[1] + scale * 0.6, location[2]]),
                );
                label.common.layer = "SPRI-VALVE".to_string();
                label.height = 0.2 * crate::drawing_units::units_per_metre(host);
                label.rotation = rotation;
                if host.add_entity(EntityType::Text(label)).is_null() {
                    return Err(DrawError::HostRefused {
                        operation: "add_entity",
                    });
                }
            }
            Ok(())
        });
    crate::undo::end(host);
    result?;
    super::placement_info(
        host,
        &tf(
            "symbols.valve_placed",
            &[("value", &valve_kind_label(params.kind))],
        ),
    );
    Ok(())
}

/// Carry the valve stamp's dialog values (equivalent length, table toggle,
/// label) onto the freshly gathered model.
///
/// Called from the gather step in `calc/mod.rs`; stamps without these keys are
/// old drawings and keep the table default.
pub(crate) fn apply_valve_stamps(
    network: &mut spri_model::Network,
    found: &[crate::persist::StampedEntity],
) {
    for item in found {
        let EntityStamp::Valve(stamp) = &item.stamp else {
            continue;
        };
        let Some(valve) = network.valves.get_mut(&stamp.id) else {
            continue;
        };
        if let Some(length) = stamp
            .extra
            .get("aequi")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
        {
            valve.equivalent_length_m = Some(spri_model::Length::from_m(length));
        }
        valve.use_table = stamp
            .extra
            .get("aequi_auto")
            .map(|value| value != "0")
            .unwrap_or(true);
        if let Some(label) = stamp.extra.get("label") {
            // An empty value clears a label the user removed in Properties.
            valve.label = label.clone();
        }
        valve.catalog_ref = stamp
            .extra
            .get(VALVE_PRODUCT_KEY)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
    }
}

fn add_symbol(
    host: &mut dyn HostApi,
    block: &str,
    layer: &str,
    point: [f64; 3],
    rotation: f64,
    scale: f64,
    stamp: EntityStamp,
) -> Result<(), DrawError> {
    let insert = new_insert(block, layer, point, rotation, scale);
    let handle = host.add_entity(EntityType::Insert(insert));
    if handle.is_null() {
        return Err(DrawError::HostRefused {
            operation: "add_entity",
        });
    }
    write_stamp(host, handle, &stamp)?;
    Ok(())
}

/// Which settings dialog a single-point symbol command shows first.
#[derive(Debug, Clone, PartialEq)]
pub enum SymbolSettings {
    /// Supply parameters and the catalog pumps available for the dialog.
    Supply {
        /// Current/last-used supply parameters.
        params: SupplyParams,
        /// Pumps offered by the catalog (empty = manual curve only).
        pumps: Vec<PumpChoice>,
    },
    /// Valve kind (Ventilart).
    Valve,
}

/// Interactive single-point symbol command (supply, valve).
pub struct PointSymbolCommand {
    dispatch_name: &'static str,
    payload: String,
    prompt: &'static str,
    settings: Option<SymbolSettings>,
    /// Pump group currently shown in the supply dialog's two-step choice.
    supply_group: Option<String>,
    /// Validation message shown again in a re-opened supply dialog.
    error: Option<String>,
}

impl PointSymbolCommand {
    /// New command; `payload` is the command-specific prefix.
    pub fn new(dispatch_name: &'static str, payload: String, prompt: &'static str) -> Self {
        Self {
            dispatch_name,
            payload,
            prompt,
            settings: None,
            supply_group: None,
            error: None,
        }
    }

    /// Show the given settings dialog before the point pick.
    pub fn with_settings(mut self, settings: SymbolSettings) -> Self {
        self.settings = Some(settings);
        self
    }
}

impl InteractiveCommand for PointSymbolCommand {
    fn prompt(&self) -> String {
        self.prompt.to_string()
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        crate::command_line::dispatch(format!(
            "{} {}|{}",
            self.dispatch_name,
            self.payload,
            encode_point(pt)
        ))
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        vec![PreviewWire::Circle {
            center: pt,
            radius: 0.3,
            color: None,
        }]
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        match self.settings.as_ref()? {
            SymbolSettings::Supply { params, pumps } => {
                let group = self
                    .supply_group
                    .clone()
                    .or_else(|| default_supply_group(params, pumps))
                    .unwrap_or_default();
                Some(supply::supply_dialog(
                    params,
                    pumps,
                    &group,
                    self.error.as_deref(),
                ))
            }
            SymbolSettings::Valve => Some(valve_dialog_params_with_error(
                &valve_params_from_payload(&self.payload),
                self.error.as_deref(),
            )),
        }
    }

    fn on_dialog_action(
        &mut self,
        event: ocs_plugin_api::dialog::DialogEvent,
    ) -> ocs_plugin_api::dialog::DialogActionResponse {
        use ocs_plugin_api::dialog::DialogActionResponse;
        if let Some(SymbolSettings::Valve) = &self.settings {
            let current = valve_params_from_payload(&self.payload);
            let Some(next) = valve_dialog_event(&event, &current) else {
                return DialogActionResponse::None;
            };
            self.payload = encode_valve_params(&next);
            self.error = None;
            return DialogActionResponse::ReplaceDialog(Box::new(valve_dialog_params(&next)));
        }
        let Some(SymbolSettings::Supply { params, pumps }) = &self.settings else {
            return DialogActionResponse::None;
        };
        let group = self
            .supply_group
            .clone()
            .or_else(|| default_supply_group(params, pumps))
            .unwrap_or_default();
        let Some((next, group)) = supply::supply_dialog_event(&event, params, pumps, &group) else {
            return DialogActionResponse::None;
        };
        let pumps = pumps.clone();
        self.settings = Some(SymbolSettings::Supply {
            params: next,
            pumps,
        });
        self.supply_group = Some(group);
        self.error = None;
        match self.modal_dialog() {
            Some(dialog) => DialogActionResponse::ReplaceDialog(Box::new(dialog)),
            None => DialogActionResponse::None,
        }
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        if response == DialogResponse::Cancelled {
            self.settings = None;
            return CommandStep::Cancel;
        }
        let DialogResponse::Submitted(values) = response else {
            return CommandStep::NeedPoint;
        };
        match self.settings.take() {
            Some(SymbolSettings::Supply { params, pumps }) => {
                // Kind choice first: a changed kind re-opens the dialog with
                // only that kind's fields (the host dialogs do not scroll).
                let submitted_kind =
                    choice_index(&values, "kind").unwrap_or_else(|| params.kind_index());
                if submitted_kind != params.kind_index() {
                    self.settings = Some(SymbolSettings::Supply {
                        params: SupplyParams::for_kind(submitted_kind, &params),
                        pumps,
                    });
                    self.error = None;
                    return CommandStep::NeedPoint;
                }
                let active = self
                    .supply_group
                    .clone()
                    .or_else(|| default_supply_group(&params, &pumps))
                    .unwrap_or_default();
                // First step: a different pump group was picked. Re-open the
                // dialog with that group's pumps instead of applying.
                if let Some(group) = supply::pump_group_from_values(&values, &pumps) {
                    if group != active {
                        self.supply_group = Some(group);
                        self.settings = Some(SymbolSettings::Supply { params, pumps });
                        return CommandStep::NeedPoint;
                    }
                }
                let group_pumps = supply::pumps_in_group(&pumps, &active);
                match supply::supply_params_from_values(&values, &params, &group_pumps) {
                    Ok(next) => {
                        self.payload = supply::encode_supply_params(&next);
                        self.error = None;
                        self.supply_group = None;
                        CommandStep::NeedPoint
                    }
                    Err(error) => {
                        self.error = Some(error.to_string());
                        self.settings = Some(SymbolSettings::Supply { params, pumps });
                        // Keeping the dialog pending makes the host re-open it
                        // with the error line (OCS closes and re-queries
                        // `modal_dialog` after every response).
                        CommandStep::NeedPoint
                    }
                }
            }
            Some(SymbolSettings::Valve) => {
                let current = valve_params_from_payload(&self.payload);
                match valve_params_from_values(&values, &current) {
                    Ok(params) => {
                        self.payload = encode_valve_params(&params);
                        self.error = None;
                        CommandStep::NeedPoint
                    }
                    Err(error) => {
                        self.error = Some(error.to_string());
                        self.settings = Some(SymbolSettings::Valve);
                        CommandStep::NeedPoint
                    }
                }
            }
            None => CommandStep::NeedPoint,
        }
    }
}

/// Pump group to show for the current supply dialog values.
fn default_supply_group(params: &SupplyParams, pumps: &[PumpChoice]) -> Option<String> {
    match params {
        SupplyParams::Pump {
            pump_id, pump_name, ..
        } => supply::default_pump_group(pumps, pump_id, pump_name),
        _ => supply::default_pump_group(pumps, "", ""),
    }
}

/// Decode `params|point` for `SPRI_SUPPLY_APPLY`.
pub fn decode_supply_apply(payload: &str) -> Result<(SupplyParams, [f64; 3]), DrawError> {
    let (params, point) = payload
        .split_once('|')
        .ok_or_else(|| DrawError::MalformedCommand(payload.to_string()))?;
    let params = supply::decode_supply_params(params).map_err(DrawError::MalformedCommand)?;
    Ok((params, parse_point(point)?))
}

/// Decode `kind|point`.
pub fn decode_valve_apply(payload: &str) -> Result<(ValveParams, [f64; 3]), DrawError> {
    let fields: Vec<&str> = payload.split('|').collect();
    // `kind|point` is the old scripted form; `kind|aequi|auto|label|point` is
    // the dialog form, `kind|aequi|auto|label|product|point` with a chosen
    // manufacturer valve.
    if fields.len() == 2 {
        let kind = parse_valve_kind(fields[0]).ok_or_else(|| {
            DrawError::MalformedCommand(tf(
                "symbols.valve_kind_2",
                &[("kind", &format!("{:?}", fields[0]))],
            ))
        })?;
        let params = ValveParams {
            kind,
            ..ValveParams::default()
        };
        params
            .validate()
            .map_err(|error| DrawError::MalformedCommand(error.to_string()))?;
        return Ok((params, parse_point(fields[1])?));
    }
    if fields.len() != 5 && fields.len() != 6 {
        return Err(DrawError::MalformedCommand(payload.to_string()));
    }
    let kind = parse_valve_kind(fields[0]).ok_or_else(|| {
        DrawError::MalformedCommand(tf(
            "symbols.valve_kind_2",
            &[("kind", &format!("{:?}", fields[0]))],
        ))
    })?;
    let equivalent_length_m = fields[1].parse::<f64>().map_err(|_| {
        DrawError::MalformedCommand(tf(
            "symbols.valve_kind_2",
            &[("kind", &format!("{:?}", fields[1]))],
        ))
    })?;
    let params = ValveParams {
        kind,
        equivalent_length_m,
        use_table: fields[2] != "0",
        label: fields[3].to_string(),
        product: if fields.len() == 6 {
            fields[4].to_string()
        } else {
            String::new()
        },
    };
    params
        .validate()
        .map_err(|error| DrawError::MalformedCommand(error.to_string()))?;
    Ok((params, parse_point(fields[fields.len() - 1])?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(entries: &[(&str, DialogValue)]) -> HashMap<String, DialogValue> {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect()
    }

    fn choice(index: usize) -> DialogValue {
        DialogValue::Choice {
            index,
            text: String::new(),
        }
    }

    #[test]
    fn lechler_nozzle_forces_the_0_4_exponent() {
        let current = SprinklerParams::default();
        let submitted = values(&[("nozzle", choice(1)), ("n", DialogValue::Number(0.5))]);
        let next = sprinkler_params_from_values(&submitted, &current).expect("valid");
        assert!((next.exponent - LECHLER_EXPONENT).abs() < 1e-12);
    }

    #[test]
    fn standard_nozzle_keeps_a_custom_exponent() {
        let current = SprinklerParams::default();
        let submitted = values(&[("nozzle", choice(0)), ("n", DialogValue::Number(0.45))]);
        let next = sprinkler_params_from_values(&submitted, &current).expect("valid");
        assert!((next.exponent - 0.45).abs() < 1e-12);
    }

    #[test]
    fn out_of_range_exponent_falls_back_to_the_current_value() {
        let current = SprinklerParams {
            exponent: 0.6,
            ..SprinklerParams::default()
        };
        let submitted = values(&[("nozzle", choice(0)), ("n", DialogValue::Number(1.7))]);
        let next = sprinkler_params_from_values(&submitted, &current).expect("valid");
        assert!((next.exponent - 0.6).abs() < 1e-12);
    }

    #[test]
    fn coverage_area_and_density_round_trip_and_old_payloads_still_decode() {
        let params = SprinklerParams {
            coverage_area_m2: Some(12.0),
            density_mm_min: Some(7.5),
            ..SprinklerParams::default()
        };
        let encoded = encode_sprinkler_apply(&params, &[[1.0, 2.0, 3.0]]);
        let (decoded, _) = decode_sprinkler_apply(
            encoded
                .strip_prefix("SPRI_SPRINKLER_APPLY ")
                .expect("command prefix"),
        )
        .expect("round trip");
        assert_eq!(decoded.coverage_area_m2, Some(12.0));
        assert_eq!(decoded.density_mm_min, Some(7.5));

        // Old payload: type|arm|arm_dn|point (no area/density field).
        let (old, points) =
            decode_sprinkler_apply("80|0.5|0.5|1|pendant|0|25|1,2,3").expect("legacy payload");
        assert_eq!(old.coverage_area_m2, None);
        assert_eq!(old.density_mm_min, None);
        assert_eq!(points, vec![[1.0, 2.0, 3.0]]);

        // Payload with an area but no density (an older payload shape) still decodes.
        let (area_only, _) =
            decode_sprinkler_apply("80|0.5|0.5|1|pendant|0|25|12|1,2,3").expect("area payload");
        assert_eq!(area_only.coverage_area_m2, Some(12.0));
        assert_eq!(area_only.density_mm_min, None);
    }

    #[test]
    fn comment_and_symbol_display_round_trip_through_dialog_and_payload() {
        let mut values = HashMap::new();
        values.insert(
            "comment".to_string(),
            DialogValue::Text(" Lager, Regal 3 ".to_string()),
        );
        values.insert("symdisp".to_string(), DialogValue::Number(2.0));
        let params =
            sprinkler_params_from_values(&values, &SprinklerParams::default()).expect("values");
        assert_eq!(params.comment, "Lager, Regal 3");
        assert_eq!(params.symbol_display, 2);
        let encoded = encode_sprinkler_apply(&params, &[[1.0, 2.0, 3.0]]);
        let (decoded, points) = decode_sprinkler_apply(
            encoded
                .strip_prefix("SPRI_SPRINKLER_APPLY ")
                .expect("command prefix"),
        )
        .expect("round trip");
        assert_eq!(decoded.comment, "Lager, Regal 3");
        assert_eq!(decoded.symbol_display, 2);
        assert_eq!(points, vec![[1.0, 2.0, 3.0]]);
        let dialog = format!("{:?}", sprinkler_dialog(&params));
        assert!(dialog.contains("comment") && dialog.contains("symdisp"));
    }

    #[test]
    fn valve_dialog_round_trip_keeps_kind_aequi_toggle_and_label() {
        // Kind incl. TAV/NAV, AequiLaenge + AequiAuto,
        // AequiBeschriftung.
        let current = ValveParams::default();
        let submitted = values(&[
            ("kind", choice(5)), // TAV
            ("aequi", DialogValue::Number(2.5)),
            ("aequi_auto", DialogValue::Bool(false)),
            ("label", DialogValue::Text("Riser valve".to_string())),
        ]);
        let params = valve_params_from_values(&submitted, &current).expect("valid");
        assert_eq!(params.kind, ValveKind::DryAlarm);
        assert!((params.equivalent_length_m - 2.5).abs() < 1e-12);
        assert!(!params.use_table);
        assert_eq!(params.label, "Riser valve");

        let payload = encode_valve_params(&params);
        let (decoded, point) = decode_valve_apply(&format!("{payload}|4,5,6")).expect("decode");
        assert_eq!(decoded, params);
        assert_eq!(point, [4.0, 5.0, 6.0]);

        // The old scripted form `kind|point` still decodes.
        let (old, point) = decode_valve_apply("tav|1,2,3").expect("legacy form");
        assert_eq!(old.kind, ValveKind::DryAlarm);
        assert!(old.use_table);
        assert_eq!(point, [1.0, 2.0, 3.0]);
    }

    fn event(
        control: &str,
        current_values: HashMap<String, DialogValue>,
    ) -> ocs_plugin_api::dialog::DialogEvent {
        ocs_plugin_api::dialog::DialogEvent {
            control_id: control.to_string(),
            action: "change".to_string(),
            value: current_values.get(control).cloned(),
            current_values,
        }
    }

    #[test]
    fn the_valve_product_list_holds_only_the_chosen_kind() {
        let all = spri_catalog::open_valves::open_valve_products();
        for kind in ValveKind::ALL {
            let options = valve_product_options(kind);
            for option in options.iter().skip(1) {
                let (_, product_kind) = all.iter().find(|(key, _)| key == option).expect("known");
                assert_eq!(
                    Some(*product_kind),
                    open_valve_kind(kind),
                    "{option} under {kind:?}"
                );
            }
            let published = all
                .iter()
                .filter(|(_, product_kind)| Some(*product_kind) == open_valve_kind(kind))
                .count();
            assert_eq!(options.len(), published + 1, "{kind:?}");
        }
        assert_eq!(valve_product_options(ValveKind::Gate).len(), 1);
        assert!(valve_product_options(ValveKind::WetAlarm).len() > 1);
    }

    #[test]
    fn changing_the_valve_kind_refilters_the_products() {
        let wet = ValveKind::ALL
            .iter()
            .position(|kind| *kind == ValveKind::WetAlarm)
            .unwrap();
        let dry = ValveKind::ALL
            .iter()
            .position(|kind| *kind == ValveKind::DryAlarm)
            .unwrap();
        let current = ValveParams {
            kind: ValveKind::WetAlarm,
            product: valve_product_options(ValveKind::WetAlarm)[1].clone(),
            label: "V1".to_string(),
            ..ValveParams::default()
        };
        // Other values survive, the wet product is dropped for a dry valve.
        let next = valve_dialog_event(
            &event(
                "kind",
                values(&[
                    ("kind", choice(dry)),
                    ("product", choice(1)),
                    ("label", DialogValue::Text("V2".into())),
                ]),
            ),
            &current,
        )
        .expect("kind change");
        assert_eq!(next.kind, ValveKind::DryAlarm);
        assert!(next.product.is_empty());
        assert_eq!(next.label, "V2");
        let dialog = valve_dialog_params(&next);
        let products = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .find_map(|control| match control {
                DialogControl::Choice { id, options, .. } if id == "product" => {
                    Some(options.clone())
                }
                _ => None,
            })
            .expect("product choice");
        assert_eq!(products, valve_product_options(ValveKind::DryAlarm));
        // The same kind keeps its product.
        let same = valve_dialog_event(&event("kind", values(&[("kind", choice(wet))])), &current)
            .expect("kind change");
        assert_eq!(same.product, current.product);
        // Other controls do not rebuild the dialog.
        assert!(valve_dialog_event(&event("label", values(&[])), &current).is_none());
    }

    #[test]
    fn picking_a_hose_model_offers_its_lengths_at_once() {
        let models = spri_catalog::flex_hoses::flex_hoses();
        let model = &models[0];
        let current = SprinklerParams::default();
        let next = sprinkler_dialog_event(
            &event(
                "flex",
                values(&[("flex", choice(1)), ("flex_len", choice(0))]),
            ),
            &current,
        )
        .expect("model change");
        assert_eq!(next.flex_model, model.id);
        let dialog = sprinkler_dialog(&next);
        let lengths = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .find_map(|control| match control {
                DialogControl::Choice { id, options, .. } if id == "flex_len" => {
                    Some(options.clone())
                }
                _ => None,
            })
            .expect("length choice");
        let expected: Vec<String> = model
            .lengths
            .iter()
            .map(|l| format!("{} mm", l.length_mm))
            .collect();
        assert_eq!(lengths, expected);
        // OK with the last length takes it without another round.
        let last = model.lengths.len() - 1;
        let submitted = sprinkler_params_from_values(
            &values(&[("flex", choice(1)), ("flex_len", choice(last))]),
            &next,
        )
        .expect("valid");
        assert_eq!(submitted.flex_length_mm, model.lengths[last].length_mm);
        assert!(flex_length_missing(&submitted).is_none());
    }

    #[test]
    fn a_manufacturer_valve_round_trips_and_reaches_the_stamp() {
        let wet = ValveKind::ALL
            .iter()
            .position(|kind| *kind == ValveKind::WetAlarm)
            .expect("wet alarm valve");
        let products = valve_product_options(ValveKind::WetAlarm);
        assert!(products.len() > 1, "the open valve data offers products");
        let submitted = values(&[("kind", choice(wet)), ("product", choice(1))]);
        let params = valve_params_from_values(&submitted, &ValveParams::default()).expect("valid");
        assert_eq!(params.product, products[1]);
        let payload = encode_valve_params(&params);
        let (decoded, point) = decode_valve_apply(&format!("{payload}|1,2,3")).expect("decode");
        assert_eq!(decoded, params);
        assert_eq!(point, [1.0, 2.0, 3.0]);
        assert_eq!(params.to_extra().get(VALVE_PRODUCT_KEY), Some(&products[1]));
        // Choice 0 is the table default: no product.
        let default =
            valve_params_from_values(&values(&[("product", choice(0))]), &params).expect("valid");
        assert!(default.product.is_empty());
        assert!(!default.to_extra().contains_key(VALVE_PRODUCT_KEY));
    }

    #[test]
    fn arm_over_drop_and_flex_round_trip_through_the_payload() {
        let model = spri_catalog::flex_hoses::flex_hoses()
            .iter()
            .find(|model| {
                !model.lengths.is_empty()
                    && model
                        .id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            })
            .expect("a flex-hose model with a sanitize-safe id");
        let length = model.lengths[0].length_mm;
        let params = SprinklerParams {
            arm_over_length_m: 1.25,
            arm_over_dn_mm: 32,
            arm_over_elbows: 2,
            arm_over_series: "en10217".to_string(),
            drop_m: -0.5,
            drop_dn_mm: 25,
            flex_model: model.id.clone(),
            flex_length_mm: length,
            ..SprinklerParams::default()
        };
        let encoded = encode_sprinkler_apply(&params, &[[1.0, 2.0, 3.0]]);
        for needle in [
            "|ae=2".to_string(),
            "|as=en10217".to_string(),
            "|dz=-0.5|ddn=25".to_string(),
            format!("|fx={}|fl={length}", model.id),
        ] {
            assert!(encoded.contains(&needle), "{needle} missing in {encoded}");
        }
        let (decoded, points) = decode_sprinkler_apply(
            encoded
                .strip_prefix("SPRI_SPRINKLER_APPLY ")
                .expect("command prefix"),
        )
        .expect("round trip");
        assert_eq!(decoded, params);
        assert_eq!(points, vec![[1.0, 2.0, 3.0]]);
    }

    #[test]
    fn flex_model_change_resets_the_length_and_asks_for_one() {
        let models = spri_catalog::flex_hoses::flex_hoses();
        assert!(models.len() >= 2, "at least two hose models");
        let first = &models[0];
        let second = &models[1];
        let first_index = models
            .iter()
            .position(|model| model.id == first.id)
            .expect("first model")
            + 1;
        let second_index = models
            .iter()
            .position(|model| model.id == second.id)
            .expect("second model")
            + 1;
        let current = SprinklerParams::default();

        // Picking a model without a length keeps the length at 0 and reports it.
        let picked =
            sprinkler_params_from_values(&values(&[("flex", choice(first_index))]), &current)
                .expect("model");
        assert_eq!(picked.flex_model, first.id);
        assert_eq!(picked.flex_length_mm, 0);
        assert!(
            flex_length_missing(&picked).is_some(),
            "a new model must ask for its length"
        );

        // A length of that model clears the message.
        let chosen = sprinkler_params_from_values(
            &values(&[("flex", choice(first_index)), ("flex_len", choice(0))]),
            &picked,
        )
        .expect("length");
        assert_eq!(chosen.flex_model, first.id);
        assert_eq!(chosen.flex_length_mm, first.lengths[0].length_mm);
        assert!(flex_length_missing(&chosen).is_none());

        // Changing the model resets the length again.
        let switched =
            sprinkler_params_from_values(&values(&[("flex", choice(second_index))]), &chosen)
                .expect("model change");
        assert_eq!(switched.flex_model, second.id);
        assert_eq!(switched.flex_length_mm, 0);
        assert!(flex_length_missing(&switched).is_some());

        // "None" clears both and never asks for a length.
        let cleared =
            sprinkler_params_from_values(&values(&[("flex", choice(0))]), &switched).expect("none");
        assert!(cleared.flex_model.is_empty());
        assert_eq!(cleared.flex_length_mm, 0);
        assert!(flex_length_missing(&cleared).is_none());
    }

    #[test]
    fn sprinkler_apply_round_trip_keeps_the_exponent() {
        let params = SprinklerParams {
            exponent: LECHLER_EXPONENT,
            ..SprinklerParams::default()
        };
        let encoded = encode_sprinkler_apply(&params, &[[1.0, 2.0, 3.0]]);
        let (decoded, points) = decode_sprinkler_apply(
            encoded
                .strip_prefix("SPRI_SPRINKLER_APPLY ")
                .expect("command prefix"),
        )
        .expect("round trip");
        assert!((decoded.exponent - LECHLER_EXPONENT).abs() < 1e-12);
        assert_eq!(points, vec![[1.0, 2.0, 3.0]]);
    }
}
