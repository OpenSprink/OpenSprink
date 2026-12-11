//! Hydrants / hose connections as fixed hydraulic demands (Hydrant).
//!
//! A hydrant is an [`EntityStamp::Emitter`] whose `extra` map carries
//! `ekind=hydrant` (the record's top-level `kind` token is reserved for the
//! stamp type), the required flow in `flow` (l/min) and the optional `label`.
//! The drawing command places the hydrant symbol of the NFPA set on a pipe
//! (`snap_onto_pipe`), splitting the pipe at the pick like a sprinkler.
//!
//! The calculation gather turns the stamp into
//! [`EmitterKind::Hydrant`](spri_model::EmitterKind::Hydrant) with its flow as
//! a fixed node demand.
//! An inactive hydrant (`active=0`) stays in the model with a zero demand, so
//! it is still visible in the drawing and panel but adds nothing to the
//! calculation.
//!
//! # Units
//! The dialog, stamp and messages use **l/min**; the model stores m³/s.
//!
//! # Symbol
//! `spri-symbols` has no `SymbolRole::Hydrant` yet, so the feature looks up
//! [`NFPA_HYDRANT_SYMBOL`] directly and builds the insert block
//! [`HYDRANT_BLOCK`] on demand (same library geometry and scale convention as
//! `setup::bootstrap`). Once a role exists, bootstrap can own the block and
//! this module only has to place it.

use crate::i18n::{t, tf};
use crate::units::{unit_label, Quantity};
use std::collections::{BTreeMap, HashMap};

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{CommandStep, EntityType, HostApi, InteractiveCommand, TableOperation};
use spri_model::{EmitterId, EmitterKind, Flow, Network, Project};
use spri_symbols::Library;

use crate::features::{Feature, Group, Tool};
use crate::persist::{self, EmitterStamp, EntityStamp};

/// Symbol (NFPA set) for a hydrant with one hose outlet.
pub const NFPA_HYDRANT_SYMBOL: &str = "nfpa_16_hydrant";

/// Block built on demand for the NFPA hydrant symbol.
pub const HYDRANT_BLOCK: &str = "SPRI_SYM_NFPA_HYDRANT";

/// Drawing layer of the hydrant symbol (existing non-sprinkler symbol layer).
pub const HYDRANT_LAYER: &str = "SPRI-VALVE";

/// Default required flow of a hydrant in l/min (`Durchflussmenge` = 400).
pub const DEFAULT_FLOW_LPM: f64 = 400.0;

/// Default label (`Bezeichnung`) of a new hydrant.
pub const DEFAULT_LABEL: &str = "Hydrant";

/// Values edited by the hydrant dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct HydrantParams {
    /// Required flow (Durchflussmenge) in l/min.
    pub flow_lpm: f64,
    /// Active in the calculation (`in Wirkfläche aktiviert`).
    pub active: bool,
    /// Optional design-area presentation number (Wirkflächennummer).
    pub design_area: Option<String>,
    /// Presentation number (`H1`, max + 1 for a new hydrant).
    pub number: String,
    /// Human label (Bezeichnung).
    pub label: String,
}

impl Default for HydrantParams {
    fn default() -> Self {
        Self {
            flow_lpm: DEFAULT_FLOW_LPM,
            active: true,
            design_area: None,
            number: "H1".to_string(),
            label: DEFAULT_LABEL.to_string(),
        }
    }
}

impl HydrantParams {
    /// Stamp fields (`ekind`, `flow` l/min, `label`).
    ///
    /// `ekind` rather than `kind`: the XDATA record uses `kind` for the stamp
    /// type (`emitter`), and a second `kind` token would overwrite it.
    pub fn to_extra(&self) -> BTreeMap<String, String> {
        let mut extra = BTreeMap::new();
        extra.insert("ekind".to_string(), "hydrant".to_string());
        extra.insert("flow".to_string(), format!("{:.6}", self.flow_lpm));
        extra.insert("number".to_string(), self.number.clone());
        extra.insert("label".to_string(), self.label.clone());
        extra
    }

    /// Check the required flow against the rule the dialog enforces.
    ///
    /// Single validation rule for a hydrant: the dialog
    /// ([`hydrant_params_from_values`]) and the internal
    /// `SPRI_HYDRANT_APPLY` decoder both call it.
    pub fn validate(&self) -> Result<(), HydrantError> {
        if !self.flow_lpm.is_finite() || self.flow_lpm < 0.0 {
            return Err(HydrantError::InvalidFlow);
        }
        Ok(())
    }

    /// Build the per-entity stamp for a new hydrant.
    pub fn to_stamp(&self) -> EmitterStamp {
        EmitterStamp {
            id: EmitterId::new(),
            // A fixed demand does not use a K-factor or minimum pressure.
            k_factor_lpm_bar_n: None,
            min_pressure_bar: None,
            active: Some(self.active),
            design_area_number: self.design_area.clone(),
            extra: self.to_extra(),
        }
    }
}

/// Validation error of a submitted hydrant dialog.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum HydrantError {
    /// The flow is missing, non-finite or negative.
    #[error("{}", crate::i18n::tf("hyd.flow_rate_must_be_a", &[("unit", &crate::units::current_unit(crate::units::Quantity::Flow))]))]
    InvalidFlow,
}

use crate::dialog_values::{choice_index, flag, number_si, text};

/// Build the hydrant dialog for the current values and available design areas.
pub fn hydrant_dialog(current: &HydrantParams, areas: &[String], error: Option<&str>) -> DialogDef {
    let units = crate::units::current();
    let mut dialog = DialogDef::new("Hydrant").width(480.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    let mut area_options = vec![t("hyd.none").to_string()];
    area_options.extend(areas.iter().cloned());
    let area_index = current
        .design_area
        .as_ref()
        .and_then(|number| areas.iter().position(|area| area == number))
        .map(|index| index + 1)
        .unwrap_or(0);
    dialog = dialog
        .with_control(DialogControl::Number {
            id: "flow".to_string(),
            label: unit_label("hyd.flow_rate_l_min", units, Quantity::Flow),
            default: units.to_display(Quantity::Flow, current.flow_lpm),
            min: units.to_display_opt(Quantity::Flow, Some(0.0)),
            max: units.to_display_opt(Quantity::Flow, None),
            step: Some(10.0),
        })
        .with_control(DialogControl::Checkbox {
            id: "active".to_string(),
            label: t("hyd.active_in_the_calculation").to_string(),
            default: current.active,
        })
        .with_control(DialogControl::Choice {
            id: "area".to_string(),
            label: t("hyd.design_area").to_string(),
            options: area_options,
            default_index: area_index,
        })
        .with_control(DialogControl::Text {
            id: "number".to_string(),
            label: t("hyd.number").to_string(),
            default: current.number.clone(),
        })
        .with_control(DialogControl::Text {
            id: "label".to_string(),
            label: t("hyd.label").to_string(),
            default: current.label.clone(),
        });
    dialog
}

/// Apply a submitted hydrant dialog to `current`; missing fields keep values.
pub fn hydrant_params_from_values(
    values: &HashMap<String, DialogValue>,
    current: &HydrantParams,
    areas: &[String],
) -> Result<HydrantParams, HydrantError> {
    let units = crate::units::current();
    let flow_lpm = number_si(values, "flow", units, Quantity::Flow).unwrap_or(current.flow_lpm);
    let design_area = match choice_index(values, "area") {
        Some(0) => None,
        Some(index) => areas.get(index - 1).cloned(),
        None => current.design_area.clone(),
    };
    let label = text(values, "label")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_LABEL.to_string());
    let number = text(values, "number")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| current.number.clone());
    let params = HydrantParams {
        flow_lpm,
        active: flag(values, "active").unwrap_or(current.active),
        design_area,
        number,
        label,
    };
    params.validate()?;
    Ok(params)
}

/// Encode `SPRI_HYDRANT_APPLY` (`flow|active|area|label|point`).
pub fn encode_hydrant_apply(params: &HydrantParams, point: [f64; 3]) -> String {
    format!(
        "SPRI_HYDRANT_APPLY {}|{}|{}|{}|{}|{}",
        params.flow_lpm,
        u8::from(params.active),
        sanitize_field(params.design_area.as_deref().unwrap_or("")),
        sanitize_field(&params.number),
        sanitize_field(&params.label),
        crate::draw::pipes::encode_point(point)
    )
}

/// Decode the internal hydrant apply command.
pub fn decode_hydrant_apply(
    payload: &str,
) -> Result<(HydrantParams, [f64; 3]), crate::draw::DrawError> {
    let fields: Vec<&str> = payload.split('|').collect();
    // Five fields are the old payload without the presentation number.
    if fields.len() != 5 && fields.len() != 6 {
        return Err(crate::draw::DrawError::MalformedCommand(
            payload.to_string(),
        ));
    }
    let flow_lpm = fields[0].parse::<f64>().map_err(|_| {
        crate::draw::DrawError::MalformedCommand(tf(
            "hyd.hydrant_flow",
            &[("value", &format!("{:?}", fields[0]))],
        ))
    })?;
    let active = fields[1] != "0";
    let design_area = (!fields[2].is_empty()).then(|| fields[2].to_string());
    let (number, label, point) = if fields.len() == 6 {
        (
            if fields[3].is_empty() {
                "H1".to_string()
            } else {
                fields[3].to_string()
            },
            if fields[4].is_empty() {
                DEFAULT_LABEL.to_string()
            } else {
                fields[4].to_string()
            },
            crate::draw::pipes::parse_point(fields[5])?,
        )
    } else {
        (
            "H1".to_string(),
            if fields[3].is_empty() {
                DEFAULT_LABEL.to_string()
            } else {
                fields[3].to_string()
            },
            crate::draw::pipes::parse_point(fields[4])?,
        )
    };
    let params = HydrantParams {
        flow_lpm,
        active,
        design_area,
        number,
        label,
    };
    params
        .validate()
        .map_err(|error| crate::draw::DrawError::MalformedCommand(error.to_string()))?;
    Ok((params, point))
}

/// Replace separators that would break the internal command string.
fn sanitize_field(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '|' | '\n' | '\r' | '\t' => '_',
            other => other,
        })
        .collect()
}

/// Interactive command: dialog (when started without arguments), then one pick.
pub struct HydrantCommand {
    params: HydrantParams,
    areas: Vec<String>,
    dialog_pending: bool,
    error: Option<String>,
}

impl HydrantCommand {
    /// New command for `params`; picks immediately.
    pub fn new(params: HydrantParams, areas: Vec<String>) -> Self {
        Self {
            params,
            areas,
            dialog_pending: false,
            error: None,
        }
    }

    /// New command that shows its settings dialog before picking.
    pub fn new_with_dialog(params: HydrantParams, areas: Vec<String>) -> Self {
        Self {
            params,
            areas,
            dialog_pending: true,
            error: None,
        }
    }
}

impl InteractiveCommand for HydrantCommand {
    fn prompt(&self) -> String {
        t("hyd.select_hydrant_location_on_a").to_string()
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if let Some(step) = crate::draw::point_while_dialog(self.dialog_pending) {
            return step;
        }
        crate::command_line::dispatch(encode_hydrant_apply(&self.params, pt))
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.dialog_pending
            .then(|| hydrant_dialog(&self.params, &self.areas, self.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        match response {
            DialogResponse::Cancelled => {
                self.dialog_pending = false;
                CommandStep::Cancel
            }
            DialogResponse::Submitted(values) => {
                match hydrant_params_from_values(&values, &self.params, &self.areas) {
                    Ok(params) => {
                        self.params = params;
                        self.error = None;
                        self.dialog_pending = false;
                        CommandStep::NeedPoint
                    }
                    Err(error) => {
                        // Keep the dialog pending so the host re-opens it with
                        // the error line (same pattern as `draw::supply`).
                        self.error = Some(error.to_string());
                        CommandStep::NeedPoint
                    }
                }
            }
        }
    }
}

/// Commands and ribbon tool contributed by this feature.
pub static FEATURE: Feature = Feature {
    name: "hydrant",
    commands: &["SPRI_HYDRANT", "SPRI_HYDRANT_APPLY"],
    dispatch,
    tools: &[Tool {
        group: Group::Draw,
        command: "SPRI_HYDRANT",
        label: "ribbon.hydrant",
        icon: include_bytes!("../../icons/hydrant.svg"),
        large: false,
    }],
};

/// Dispatch the hydrant commands; returns `false` for unrelated commands.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let trimmed = cmd.trim();
    let (name, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (trimmed, ""),
    };
    match name {
        "SPRI_HYDRANT" => {
            start(host, rest);
            true
        }
        "SPRI_HYDRANT_APPLY" => {
            match decode_hydrant_apply(rest) {
                Ok((params, point)) => match apply_hydrant(host, &params, point) {
                    Ok(()) => remember_params(&params),
                    Err(error) => host.push_error(&format!("SPRI_HYDRANT: {error}")),
                },
                Err(error) => host.push_error(&format!("SPRI_HYDRANT: {error}")),
            }
            true
        }
        _ => false,
    }
}

fn ensure_setup(host: &mut dyn HostApi) -> bool {
    match crate::setup::bootstrap(host) {
        Ok(_) => true,
        Err(error) => {
            host.push_error(&format!("SPRI_SETUP: {error}"));
            false
        }
    }
}

/// Design-area numbers, the current/active area number and the next free
/// hydrant number from the stored project.
fn hydrant_context(host: &dyn HostApi) -> (Vec<String>, Option<String>, String, Option<f64>) {
    let Ok(Some(project)) = persist::load_project(host) else {
        return (Vec::new(), None, HydrantParams::default().number, None);
    };
    let areas: Vec<String> = project
        .design_areas
        .iter()
        .map(|area| area.number.clone())
        .collect();
    let current = crate::features::dry::area_for_calculation_number(&project)
        .or_else(|| areas.first().cloned());
    // The project-level default demand (`Wassermenge für Hydrant`) is the
    // header value; a per-element Fördermenge still wins once the user edits it.
    let header_flow = (project.header.hydrant_water_l_min.is_finite()
        && project.header.hydrant_water_l_min > 0.0)
        .then_some(project.header.hydrant_water_l_min);
    (areas, current, next_hydrant_number(&project), header_flow)
}

/// `H<n>` with `n` one above the largest hydrant number in the model
/// (the new number is max + 1).
pub(crate) fn next_hydrant_number(project: &Project) -> String {
    let maximum = project
        .network
        .emitters
        .values()
        .filter(|emitter| emitter.kind == EmitterKind::Hydrant)
        .filter_map(|emitter| {
            emitter
                .number
                .trim_start_matches(|character: char| !character.is_ascii_digit())
                .parse::<u32>()
                .ok()
        })
        .max()
        .unwrap_or(0);
    format!("H{}", maximum + 1)
}

fn start(host: &mut dyn HostApi, rest: &str) {
    if !ensure_setup(host) {
        return;
    }
    let had_args = !rest.trim().is_empty();
    let mut params = last_params();
    if had_args {
        match parse_args(rest, &params) {
            Ok(parsed) => {
                params = parsed;
                remember_params(&params);
            }
            Err(error) => {
                host.push_error(&format!("SPRI_HYDRANT: {error}"));
                return;
            }
        }
    }
    let (areas, current_area, next_number, header_flow) = hydrant_context(host);
    if !had_args {
        // A new hydrant joins the current design area and
        // gets the next free number; both stay visible/editable in the dialog.
        params.design_area = current_area.or(params.design_area);
        params.number = next_number;
        // E5: the project's `Wassermenge für Hydrant` is the default when the
        // element still carries the built-in default flow.
        if let Some(flow_lpm) = header_flow {
            if (params.flow_lpm - DEFAULT_FLOW_LPM).abs() < 1e-9 {
                params.flow_lpm = flow_lpm;
            }
        }
    }
    let command = if had_args {
        HydrantCommand::new(params, areas)
    } else {
        HydrantCommand::new_with_dialog(params, areas)
    };
    crate::interactive::start(host, Box::new(command));
}

/// Parse `SPRI_HYDRANT [flow] [active|inactive] [area|-] [label…]`.
///
/// The positional order is fixed so the command is scriptable; the dialog is
/// the normal entry point from the ribbon.
fn parse_args(rest: &str, base: &HydrantParams) -> Result<HydrantParams, String> {
    let mut tokens = rest.split_whitespace();
    let mut params = base.clone();
    if let Some(token) = tokens.next() {
        params.flow_lpm = token.parse::<f64>().map_err(|_| {
            tf(
                "hyd.invalid_flow_l_min",
                &[("token", &format!("{:?}", token))],
            )
        })?;
        if !params.flow_lpm.is_finite() || params.flow_lpm < 0.0 {
            return Err(t("hyd.flow_must_be_a_finite").to_string());
        }
    }
    if let Some(token) = tokens.clone().next() {
        match token.to_ascii_lowercase().as_str() {
            "active" | "on" | "1" => {
                params.active = true;
                tokens.next();
            }
            "inactive" | "off" | "0" => {
                params.active = false;
                tokens.next();
            }
            _ => {}
        }
    }
    if let Some(token) = tokens.clone().next() {
        if token == "-" || token.eq_ignore_ascii_case("none") {
            params.design_area = None;
            tokens.next();
        } else if token.chars().all(|character| character.is_ascii_digit()) {
            params.design_area = Some(token.to_string());
            tokens.next();
        }
    }
    let label = tokens.collect::<Vec<_>>().join(" ");
    if !label.is_empty() {
        params.label = label;
    }
    Ok(params)
}

fn state() -> &'static std::sync::Mutex<HydrantParams> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static HYDRANT: &'static std::sync::Mutex<HydrantParams> =
            Box::leak(Box::new(std::sync::Mutex::new(HydrantParams::default())));
    }
    HYDRANT.with(|cell| *cell)
}

fn last_params() -> HydrantParams {
    state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn remember_params(params: &HydrantParams) {
    *state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = params.clone();
}

/// Place one hydrant at `point`: snap/split the pipe, insert the symbol, stamp it.
pub fn apply_hydrant(
    host: &mut dyn HostApi,
    params: &HydrantParams,
    point: [f64; 3],
) -> Result<(), crate::draw::DrawError> {
    let units = crate::units::current();
    ensure_hydrant_block(host)?;
    let scale =
        spri_symbols::insert_scale(Library::Nfpa) * crate::drawing_units::units_per_metre(host);
    crate::undo::begin(host, t("hyd.hydrant"));
    let result = crate::draw::symbols::snap_onto_pipe(host, point, "SPRI_HYDRANT").and_then(
        |(location, rotation)| {
            let insert = crate::draw::symbols::new_insert(
                HYDRANT_BLOCK,
                HYDRANT_LAYER,
                location,
                rotation,
                scale,
            );
            let handle = host.add_entity(EntityType::Insert(insert));
            if handle.is_null() {
                return Err(crate::draw::DrawError::HostRefused {
                    operation: "add_entity",
                });
            }
            crate::persist::write_stamp(host, handle, &EntityStamp::Emitter(params.to_stamp()))?;
            Ok(())
        },
    );
    crate::undo::end(host);
    result?;
    host.push_info(&tf(
        "hyd.at_l_min",
        &[
            ("label", &params.label),
            (
                "flow_lpm",
                &units.format(Quantity::Flow, params.flow_lpm, 0),
            ),
            ("value", &if params.active { "" } else { t("hyd.inactive") }),
        ],
    ));
    Ok(())
}

/// Create [`HYDRANT_BLOCK`] from the NFPA-set symbol if the drawing lacks it.
fn ensure_hydrant_block(host: &mut dyn HostApi) -> Result<(), crate::draw::DrawError> {
    if host.document().block_records.get(HYDRANT_BLOCK).is_some() {
        return Ok(());
    }
    let symbol = spri_symbols::get(Library::Nfpa, NFPA_HYDRANT_SYMBOL).ok_or_else(|| {
        crate::draw::DrawError::InvalidValue {
            field: "NFPA hydrant symbol",
            value: NFPA_HYDRANT_SYMBOL.to_string(),
        }
    })?;
    let entities = crate::setup::bootstrap::symbol_entities(symbol, HYDRANT_LAYER);
    if entities.is_empty() {
        return Err(crate::draw::DrawError::InvalidValue {
            field: "NFPA hydrant symbol geometry",
            value: NFPA_HYDRANT_SYMBOL.to_string(),
        });
    }
    let mut handles = Vec::with_capacity(entities.len());
    for entity in entities {
        let handle = host.add_entity(entity);
        if handle.is_null() {
            return Err(crate::draw::DrawError::HostRefused {
                operation: "add_entity",
            });
        }
        handles.push(handle);
    }
    host.table_operation(TableOperation::BlockCreate {
        name: HYDRANT_BLOCK.to_string(),
        entities: handles,
        base_point: [symbol.attach[0], symbol.attach[1], 0.0],
        erase_originals: true,
        description: Some(format!("{} (Hydrant)", symbol.description)),
    })
    .map_err(|message| crate::draw::DrawError::InvalidValue {
        field: "hydrant block",
        value: message,
    })?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Calculation gather
// ---------------------------------------------------------------------------

/// Turn hydrant stamps into fixed demands in the freshly built network.
///
/// Called once from the gather step in `calc/mod.rs`. Stamps without
/// `ekind=hydrant` are ignored, so ordinary sprinklers are untouched.
pub(crate) fn apply_to_network(network: &mut Network, found: &[persist::StampedEntity]) {
    for item in found {
        let EntityStamp::Emitter(stamp) = &item.stamp else {
            continue;
        };
        if stamp.extra.get("ekind").map(String::as_str) != Some("hydrant") {
            continue;
        }
        let Some(emitter) = network.emitters.get_mut(&stamp.id) else {
            continue;
        };
        let flow_lpm = stamp
            .extra
            .get("flow")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
            .unwrap_or(0.0);
        emitter.kind = EmitterKind::Hydrant;
        // The prescribed flow is exactly the fixed point of the
        // K-rescale loop (K ← K·|q_req|/|q_act| until
        // |q_req − q_act| ≤ tolerance): a node withdrawal delivers q_req on
        // every solve, with the pressure adjusting instead of the flow.
        emitter.min_flow = if stamp.active.unwrap_or(true) {
            Flow::from_l_min(flow_lpm)
        } else {
            Flow::zero()
        };
        if let Some(number) = stamp
            .extra
            .get("number")
            .filter(|number| !number.trim().is_empty())
        {
            emitter.number = number.clone();
        }
        if let Some(label) = stamp
            .extra
            .get("label")
            .filter(|label| !label.trim().is_empty())
        {
            emitter.label = label.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_hydrant_number_is_max_plus_one() {
        let mut project = Project::new();
        assert_eq!(next_hydrant_number(&project), "H1");
        for number in ["H2", "H7"] {
            project.network.insert_emitter(spri_model::Emitter::new(
                EmitterId::new(),
                number,
                EmitterKind::Hydrant,
                spri_model::NodeId::new(),
            ));
        }
        assert_eq!(next_hydrant_number(&project), "H8");
    }

    #[test]
    fn command_payload_round_trips_flow_area_label_and_number() {
        let params = HydrantParams {
            flow_lpm: 400.0,
            active: false,
            design_area: Some("2".to_string()),
            number: "H7".to_string(),
            label: "Hydrant yard".to_string(),
        };
        let text = encode_hydrant_apply(&params, [1.5, 2.0, 3.0]);
        let payload = text
            .strip_prefix("SPRI_HYDRANT_APPLY ")
            .expect("command prefix");
        let (back, point) = decode_hydrant_apply(payload).expect("decode");
        assert_eq!(back, params);
        assert_eq!(point, [1.5, 2.0, 3.0]);
    }

    #[test]
    fn dialog_reads_flow_active_area_and_label() {
        let current = HydrantParams::default();
        let areas = vec!["1".to_string(), "2".to_string()];
        let mut values = HashMap::new();
        values.insert("flow".to_string(), DialogValue::Number(250.0));
        values.insert("active".to_string(), DialogValue::Bool(false));
        values.insert(
            "area".to_string(),
            DialogValue::Choice {
                index: 2,
                text: "2".to_string(),
            },
        );
        values.insert("number".to_string(), DialogValue::Text("H3".to_string()));
        values.insert(
            "label".to_string(),
            DialogValue::Text("Yard hydrant".to_string()),
        );
        let params = hydrant_params_from_values(&values, &current, &areas).expect("valid");
        assert_eq!(
            params,
            HydrantParams {
                flow_lpm: 250.0,
                active: false,
                design_area: Some("2".to_string()),
                number: "H3".to_string(),
                label: "Yard hydrant".to_string(),
            }
        );
    }

    #[test]
    fn choosing_none_clears_the_design_area() {
        let current = HydrantParams {
            design_area: Some("1".to_string()),
            ..HydrantParams::default()
        };
        let mut values = HashMap::new();
        values.insert(
            "area".to_string(),
            DialogValue::Choice {
                index: 0,
                text: "none".to_string(),
            },
        );
        let params =
            hydrant_params_from_values(&values, &current, &["1".to_string()]).expect("valid");
        assert_eq!(params.design_area, None);
    }

    #[test]
    fn negative_flow_is_rejected() {
        let current = HydrantParams::default();
        let mut values = HashMap::new();
        values.insert("flow".to_string(), DialogValue::Number(-1.0));
        assert_eq!(
            hydrant_params_from_values(&values, &current, &[]),
            Err(HydrantError::InvalidFlow)
        );
    }
}
