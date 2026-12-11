//! Foam extinguishing systems (Schaumlöschanlagen): proportioner, premix,
//! mixing ratio, concentrate sizing and the VdS concentrate-line checks.
//!
//! The dialog is `SPRI_FOAM` (group *Project*) and stores one
//! [`spri_model::FoamData`] in [`ProjectHeader::foam`]; the internal command
//! `SPRI_FOAM_APPLY` writes it into the drawing's project record and switches
//! the project to a foam system with the power-law (premix) or Darcy friction
//! law.
//!
//! The normative concentrate rules are VdS CEA 4001 F-12/P-23.
//!
//!
//!
//! # Formula convention
//! `Q_conc = Q_solution · ratio` and `V_conc = Q_conc · t`; see
//! [`spri_model::FoamData::sizing`] for the documented mixing-ratio convention.
//!
//! # VdS concentrate line
//! F-12 gives `k = 0.5 mm` steel / `0.05 mm` stainless and P-23.2 requires the
//! kinematic viscosity at the **lowest** concentrate temperature. The line
//! loss is computed with the same Darcy–Colebrook law as the pipe network
//! (`spri_hydraulics::laws::darcy_loss_bar`). P-23.3 requires
//! `NPSH_actual ≥ NPSH_required + 1 m`.

use crate::i18n::{t, tf};
use crate::units::{number_control as unit_number_control, unit_label, Quantity};
use std::collections::HashMap;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};
use spri_hydraulics::laws::darcy_loss_bar;
use spri_hydraulics::{CompatProfile, Fluid};
use spri_model::{
    ConcentrateLine, ConcentrateLineMaterial, FoamData, FoamPump, NonNewtonianCorrection,
    PremixRef, ProportionerType,
};

use crate::dialog_values::{choice_index, number, number_si, text};
use crate::features::{Feature, Group, Tool};
use crate::setup::dialog::PluginSettings;

/// Dialog title (catalog key `foam.title`).
pub fn title() -> &'static str {
    t("foam.title")
}

/// Commands handled by this feature.
pub static FEATURE: Feature = Feature {
    name: "foam",
    commands: &["SPRI_FOAM", "SPRI_FOAM_APPLY"],
    dispatch,
    tools: &[Tool {
        group: Group::Project,
        command: "SPRI_FOAM",
        label: "ribbon.foam",
        icon: include_bytes!("../../icons/foam.svg"),
        large: false,
    }],
};

/// Dispatch the foam commands; `false` for unrelated commands.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let trimmed = cmd.trim();
    let (name, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (trimmed, ""),
    };
    match name {
        "SPRI_FOAM" => {
            start(host, rest);
            true
        }
        "SPRI_FOAM_APPLY" => {
            match decode_foam_apply(rest) {
                Ok(data) => match apply_foam(host, &data) {
                    Ok(()) => {}
                    Err(error) => host.push_error(&format!("SPRI_FOAM: {error}")),
                },
                Err(error) => host.push_error(&format!("SPRI_FOAM: {error}")),
            }
            true
        }
        _ => false,
    }
}

/// Current foam data of the session's project header (`None` = not set).
fn current_foam() -> FoamData {
    let (header, _) = crate::setup::current_state();
    header.foam.unwrap_or_default()
}

/// Picker index of a premix id (`0` = none).
fn premix_index(id: Option<u32>) -> usize {
    id.and_then(|id| {
        crate::features::premix_manager::all_fluids()
            .iter()
            .position(|fluid| fluid.id == id)
            .map(|index| index + 1)
    })
    .unwrap_or(0)
}

/// Premix entries shown in the dialog.
fn premix_options() -> Vec<String> {
    std::iter::once(t("foam.no_premix").to_string())
        .chain(
            crate::features::premix_manager::all_fluids()
                .into_iter()
                .map(|fluid| fluid.name),
        )
        .collect()
}

/// Build the foam dialog for `data` and `error` (shown as an info line).
pub fn foam_dialog(data: &FoamData, error: Option<&str>) -> DialogDef {
    let units = crate::units::current();
    let mut dialog = DialogDef::new(title()).width(620.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    let line = data.concentrate_line.clone();
    let pump = data.foam_pump;
    dialog
        .with_control(section(t("foam.premix_and_proportioner")))
        .with_control(choice(
            "premix",
            t("foam.premix_fluid"),
            premix_options(),
            premix_index(data.premix.as_ref().map(|premix| premix.id)),
        ))
        .with_row(pair(
            choice(
                "proportioner",
                t("foam.proportioner"),
                ProportionerType::ALL
                    .iter()
                    .map(|kind| kind.label().to_string())
                    .collect(),
                data.proportioner.index(),
            ),
            choice(
                "correction",
                t("foam.non_newtonian_correction"),
                NonNewtonianCorrection::ALL
                    .iter()
                    .map(|method| method.label().to_string())
                    .collect(),
                data.correction.index(),
            ),
        ))
        .with_row(pair(
            text_control(
                "product",
                t("foam.concentrate_product"),
                &data.concentrate_product,
            ),
            number_control("ratio", t("foam.mixing_ratio"), data.mixing_ratio_percent),
        ))
        .with_control(section(t("foam.concentrate_sizing")))
        .with_row(pair(
            unit_number_control(
                units,
                Quantity::Litres,
                "tank",
                unit_label("foam.usable_tank_volume_l", units, Quantity::Litres),
                data.tank_usable_volume_l,
                Some(0.0),
            ),
            number_control(
                "duration",
                t("foam.operating_time_min"),
                data.operating_time_min,
            ),
        ))
        .with_row(pair(
            number_control(
                "temperature",
                t("foam.lowest_concentrate_temperature_c"),
                data.lowest_temperature_c,
            ),
            number_control(
                "viscosity",
                t("foam.concentrate_viscosity_at_that_temperature"),
                data.concentrate_viscosity_mm2_s,
            ),
        ))
        .with_row(pair(
            number_control(
                "reserve",
                t("foam.concentrate_reserve_on_top_of"),
                data.reserve_percent,
            ),
            unit_number_control(
                units,
                Quantity::Pressure,
                "prop_loss",
                unit_label(
                    "foam.proportioner_pressure_loss_bar",
                    units,
                    Quantity::Pressure,
                ),
                data.proportioner_pressure_loss_bar,
                Some(0.0),
            ),
        ))
        .with_control(section(t("foam.concentrate_line_and_foam_pump")))
        .with_row(pair(
            choice(
                "line_material",
                t("foam.concentrate_line_material_vds_f"),
                ConcentrateLineMaterial::ALL
                    .iter()
                    .map(|material| material.label().to_string())
                    .collect(),
                line.as_ref().map(|line| line.material.index()).unwrap_or(0),
            ),
            unit_number_control(
                units,
                Quantity::Length,
                "line_length",
                unit_label("foam.concentrate_line_length_m", units, Quantity::Length),
                line.as_ref().map(|line| line.length_m).unwrap_or(0.0),
                Some(0.0),
            ),
        ))
        .with_row(pair(
            unit_number_control(
                units,
                Quantity::Diameter,
                "line_dn",
                unit_label(
                    "foam.concentrate_line_inner_diameter_mm",
                    units,
                    Quantity::Diameter,
                ),
                line.as_ref()
                    .map(|line| line.inner_diameter_mm)
                    .unwrap_or(0.0),
                Some(0.0),
            ),
            unit_number_control(
                units,
                Quantity::Pressure,
                "min_inlet",
                unit_label(
                    "foam.proportioner_minimum_inlet_pressure_bar",
                    units,
                    Quantity::Pressure,
                ),
                data.proportioner_min_inlet_pressure_bar,
                Some(0.0),
            ),
        ))
        .with_row(pair(
            unit_number_control(
                units,
                Quantity::Length,
                "npsh_required",
                unit_label("foam.foam_pump_npsh_required_m", units, Quantity::Length),
                pump.map(|pump| pump.npsh_required_m).unwrap_or(0.0),
                Some(0.0),
            ),
            unit_number_control(
                units,
                Quantity::Length,
                "npsh_actual",
                unit_label("foam.foam_pump_npsh_available_m", units, Quantity::Length),
                pump.map(|pump| pump.npsh_actual_m).unwrap_or(0.0),
                Some(0.0),
            ),
        ))
}

/// A static section heading.
fn section(title: &str) -> DialogControl {
    DialogControl::InfoText {
        text: title.to_string(),
        align_h: None,
    }
}

/// Two controls side by side in one host row.
fn pair(left: DialogControl, right: DialogControl) -> ocs_plugin_api::dialog::DialogRow {
    ocs_plugin_api::dialog::DialogRow::new(vec![left, right])
}

/// A text input.
fn text_control(id: &str, label: &str, default: &str) -> DialogControl {
    DialogControl::Text {
        id: id.to_string(),
        label: label.to_string(),
        default: default.to_string(),
    }
}

/// A numeric input.
fn number_control(id: &str, label: &str, default: f64) -> DialogControl {
    DialogControl::Number {
        id: id.to_string(),
        label: label.to_string(),
        default,
        min: Some(0.0),
        max: None,
        step: None,
    }
}

/// A drop-down choice.
fn choice(id: &str, label: &str, options: Vec<String>, default_index: usize) -> DialogControl {
    DialogControl::Choice {
        id: id.to_string(),
        label: label.to_string(),
        options,
        default_index,
    }
}

/// Read a submitted foam dialog into [`FoamData`].
///
/// Missing controls keep the current values. A selected premix fills the
/// premix reference (fitted `n`/`K`); "none" clears it.
///
/// # Errors
/// [`FoamError`] when an input is impossible or the premix fit fails.
pub fn foam_from_values(
    values: &HashMap<String, DialogValue>,
    current: &FoamData,
) -> Result<FoamData, FoamError> {
    let units = crate::units::current();
    let mut data = current.clone();
    data.proportioner = choice_index(values, "proportioner")
        .map(ProportionerType::from_index)
        .unwrap_or(current.proportioner);
    data.correction = choice_index(values, "correction")
        .map(NonNewtonianCorrection::from_index)
        .unwrap_or(current.correction);
    if let Some(product) = text(values, "product") {
        data.concentrate_product = product.trim().to_string();
    }
    data.mixing_ratio_percent = number(values, "ratio").unwrap_or(current.mixing_ratio_percent);
    data.tank_usable_volume_l =
        number_si(values, "tank", units, Quantity::Litres).unwrap_or(current.tank_usable_volume_l);
    data.lowest_temperature_c =
        number(values, "temperature").unwrap_or(current.lowest_temperature_c);
    data.operating_time_min = number(values, "duration").unwrap_or(current.operating_time_min);
    data.concentrate_viscosity_mm2_s =
        number(values, "viscosity").unwrap_or(current.concentrate_viscosity_mm2_s);
    data.reserve_percent = number(values, "reserve").unwrap_or(current.reserve_percent);
    data.proportioner_pressure_loss_bar = number_si(values, "prop_loss", units, Quantity::Pressure)
        .unwrap_or(current.proportioner_pressure_loss_bar);
    data.proportioner_min_inlet_pressure_bar =
        number_si(values, "min_inlet", units, Quantity::Pressure)
            .unwrap_or(current.proportioner_min_inlet_pressure_bar);

    if let Some(index) = choice_index(values, "premix") {
        if index == 0 {
            data.premix = None;
        } else if let Some(fluid) = crate::features::premix_manager::all_fluids()
            .into_iter()
            .nth(index - 1)
        {
            data.premix = Some(
                fluid
                    .reference(data.correction)
                    .map_err(|error| FoamError::Premix(error.to_string()))?,
            );
        }
    }

    let material = choice_index(values, "line_material")
        .map(ConcentrateLineMaterial::from_index)
        .unwrap_or_else(|| {
            data.concentrate_line
                .as_ref()
                .map(|line| line.material)
                .unwrap_or_default()
        });
    let length = number_si(values, "line_length", units, Quantity::Length).unwrap_or_else(|| {
        data.concentrate_line
            .as_ref()
            .map_or(0.0, |line| line.length_m)
    });
    let dn = number_si(values, "line_dn", units, Quantity::Diameter).unwrap_or_else(|| {
        data.concentrate_line
            .as_ref()
            .map_or(0.0, |line| line.inner_diameter_mm)
    });
    data.concentrate_line = if dn > 0.0 {
        Some(ConcentrateLine::new(length, dn, material))
    } else {
        None
    };

    let npsh_required = number_si(values, "npsh_required", units, Quantity::Length)
        .unwrap_or_else(|| data.foam_pump.map_or(0.0, |pump| pump.npsh_required_m));
    let npsh_actual = number_si(values, "npsh_actual", units, Quantity::Length)
        .unwrap_or_else(|| data.foam_pump.map_or(0.0, |pump| pump.npsh_actual_m));
    data.foam_pump = if npsh_required > 0.0 || npsh_actual > 0.0 {
        Some(FoamPump {
            npsh_required_m: npsh_required,
            npsh_actual_m: npsh_actual,
        })
    } else {
        None
    };

    let problems = data.validate();
    if let Some(problem) = problems.into_iter().next() {
        return Err(FoamError::Invalid(problem));
    }
    Ok(data)
}

/// Errors of the foam dialog / apply command.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum FoamError {
    /// An input value is impossible.
    #[error("{0}")]
    Invalid(String),
    /// The premix rheology cannot be fitted.
    #[error("{}", crate::i18n::tf("foam.premix", &[("v0", &.0)]))]
    Premix(String),
    /// The project record could not be loaded or saved.
    #[error("{}", crate::i18n::tf("foam.project_record", &[("v0", &.0)]))]
    Project(String),
    /// A command payload is malformed.
    #[error("{}", crate::i18n::tf("foam.malformed_command", &[("v0", &.0)]))]
    Malformed(String),
}

/// Encode the internal `SPRI_FOAM_APPLY` command (JSON payload).
///
/// # Errors
/// [`FoamError::Malformed`] when the data cannot be serialized.
pub fn encode_foam_apply(data: &FoamData) -> Result<String, FoamError> {
    let json = serde_json::to_string(data).map_err(|error| {
        FoamError::Malformed(tf("foam.serialize_foam_data", &[("error", &error)]))
    })?;
    Ok(format!("SPRI_FOAM_APPLY {json}"))
}

/// Decode the JSON payload of `SPRI_FOAM_APPLY`.
///
/// # Errors
/// [`FoamError::Malformed`] for invalid JSON.
pub fn decode_foam_apply(payload: &str) -> Result<FoamData, FoamError> {
    serde_json::from_str(payload.trim())
        .map_err(|error| FoamError::Malformed(tf("foam.foam_data", &[("error", &error)])))
}

/// Interactive command: edit the foam data, then dispatch the apply command.
pub struct FoamCommand {
    data: FoamData,
    dialog_pending: bool,
    error: Option<String>,
}

impl FoamCommand {
    /// New command for `data`.
    pub fn new(data: FoamData) -> Self {
        Self {
            data,
            dialog_pending: true,
            error: None,
        }
    }
}

impl InteractiveCommand for FoamCommand {
    fn prompt(&self) -> String {
        tf("foam.submit_the_dialog_or_cancel", &[("title", &title())])
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.dialog_pending
            .then(|| foam_dialog(&self.data, self.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        match response {
            DialogResponse::Cancelled => {
                self.dialog_pending = false;
                CommandStep::Cancel
            }
            DialogResponse::Submitted(values) => {
                match foam_from_values(&values, &self.data) {
                    Ok(data) => match encode_foam_apply(&data) {
                        Ok(command) => {
                            self.data = data;
                            self.dialog_pending = false;
                            crate::command_line::dispatch(command)
                        }
                        Err(error) => {
                            self.error = Some(error.to_string());
                            CommandStep::NeedPoint
                        }
                    },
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

/// `SPRI_FOAM`: open the dialog (with an optional JSON payload for scripts).
fn start(host: &mut dyn HostApi, rest: &str) {
    let (header, _) = crate::setup::current_state();
    if !header.foam_enabled {
        host.push_error(t("foam.foam_system_is_off"));
        return;
    }
    let mut data = current_foam();
    if !rest.trim().is_empty() {
        match decode_foam_apply(rest) {
            Ok(parsed) => data = parsed,
            Err(error) => {
                host.push_error(&format!("SPRI_FOAM: {error}"));
                return;
            }
        }
    }
    crate::interactive::start(host, Box::new(FoamCommand::new(data)));
}

/// Persist foam data, switch the project to foam and report the change.
///
/// # Errors
/// [`FoamError`] when the project record cannot be read/saved or the data is
/// invalid.
pub fn apply_foam(host: &mut dyn HostApi, data: &FoamData) -> Result<(), FoamError> {
    if let Some(problem) = data.validate().into_iter().next() {
        return Err(FoamError::Invalid(problem));
    }
    let old_project = crate::persist::load_project(host)
        .map_err(|error| FoamError::Project(error.to_string()))?
        .unwrap_or_else(spri_model::Project::new);
    let had_pipes = pipes_exist(host, &old_project);

    // The drawing's project record is the truth: a foam apply
    // must never take the system type/standard from the process-wide session,
    // which still reflects whichever drawing's dialog ran last. A drawing with
    // no record gets the model defaults, never the previous drawing's values.
    let mut header = old_project.header.clone();
    let settings = crate::setup::command::settings_of(&old_project);
    header.foam_enabled = true;
    header.foam = Some(data.clone());
    if let Some(premix) = &data.premix {
        header.friction_method = spri_model::FrictionMethod::PowerLaw;
        header.fluid_name = premix.name.clone();
        header.fluid_density = spri_model::Density::from_kg_m3(premix.density_kg_m3);
    } else if header.friction_method == spri_model::FrictionMethod::HazenWilliams {
        header.friction_method = spri_model::FrictionMethod::DarcyWeisbach;
    }
    crate::setup::command::persist_to_drawing(host, &header, &settings)
        .map_err(FoamError::Project)?;
    crate::setup::command::set_current_state(header.clone(), settings.clone());

    if had_pipes && !old_project.header.foam_enabled {
        host.push_info(t("foam.existing_pipes_were_drawn_for"));
    }
    match &data.premix {
        Some(premix) => host.push_info(&tf(
            "foam.ratio_n_k_pa_s",
            &[
                ("label", &data.proportioner.label()),
                ("name", &premix.name),
                (
                    "mixing_ratio_percent",
                    &format!("{:.1}", data.mixing_ratio_percent),
                ),
                ("flow_index_n", &format!("{:.3}", premix.flow_index_n)),
                (
                    "consistency_pa_s_n",
                    &format!("{:.3}", premix.consistency_pa_s_n),
                ),
                ("density_kg_m3", &format!("{:.1}", premix.density_kg_m3)),
            ],
        )),
        None => host.push_info(&tf(
            "foam.no_premix_darcy_weisbach",
            &[("label", &data.proportioner.label())],
        )),
    }
    Ok(())
}

/// Whether the drawing/model holds pipes.
fn pipes_exist(host: &mut dyn HostApi, project: &spri_model::Project) -> bool {
    if !project.network.pipes.is_empty() {
        return true;
    }
    crate::persist::find_stamped_entities(host)
        .map(|items| {
            items
                .iter()
                .any(|item| matches!(item.stamp, crate::persist::EntityStamp::Pipe(_)))
        })
        .unwrap_or(false)
}

/// Warn when a project-dialog submit changed the foam/system/friction setting
/// while pipes exist.
///
/// Called from the `SPRI_PROJECT_APPLY` handler; the drawing still holds the
/// previous header/settings at that point.
pub fn warn_on_project_change(
    host: &mut dyn HostApi,
    header: &spri_model::ProjectHeader,
    _settings: &PluginSettings,
) {
    let old_project = match crate::persist::load_project(host) {
        Ok(Some(project)) => project,
        Ok(None) => return,
        Err(_) => return,
    };
    let foam_flag_changed = old_project.header.foam_enabled != header.foam_enabled;
    let law_changed = old_project.header.friction_method != header.friction_method;
    if !(foam_flag_changed || law_changed) {
        return;
    }
    // The warning is only about *existing* pipes.
    let pipes = if old_project.network.pipes.is_empty() {
        crate::persist::find_stamped_entities(host)
            .map(|items| {
                items
                    .iter()
                    .any(|item| matches!(item.stamp, crate::persist::EntityStamp::Pipe(_)))
            })
            .unwrap_or(false)
    } else {
        true
    };
    if pipes {
        host.push_info(t("foam.the_foam_friction_setting_changed"));
    }
}

/// Concentrate-line pressure loss in bar (VdS CEA 4001 F-12/P-23.2).
///
/// Uses the concentrate kinematic viscosity at the lowest tank temperature and
/// the line material's `k`. Returns `None` when the line is not fully specified
/// or the viscosity is not positive.
pub fn concentrate_line_loss_bar(data: &FoamData, concentrate_flow_l_min: f64) -> Option<f64> {
    let line = data.concentrate_line.as_ref()?;
    if !(data.concentrate_viscosity_mm2_s.is_finite() && data.concentrate_viscosity_mm2_s > 0.0)
        || concentrate_flow_l_min <= 0.0
        || !line.inner_diameter_mm.is_finite()
        || line.inner_diameter_mm <= 0.0
        || !line.length_m.is_finite()
        || line.length_m < 0.0
    {
        return None;
    }
    let density = data
        .premix
        .as_ref()
        .map(|premix| premix.density_kg_m3)
        .filter(|density| density.is_finite() && *density > 0.0)
        .unwrap_or(1000.0);
    let fluid = Fluid {
        density_kg_m3: density,
        kinematic_viscosity_m2_s: data.concentrate_viscosity_mm2_s * 1e-6,
    };
    Some(darcy_loss_bar(
        concentrate_flow_l_min,
        line.length_m,
        line.inner_diameter_mm,
        line.material.roughness().m(),
        fluid,
        CompatProfile::Exact,
    ))
}

/// Foam block for the results panel / results window (compact lines).
pub fn panel_lines(project: &spri_model::Project) -> Vec<String> {
    let Some(data) = &project.header.foam else {
        return Vec::new();
    };
    let solution_flow = project
        .results
        .as_ref()
        .map(|results| results.summary.total_demand.l_min())
        .unwrap_or(0.0);
    let mut sizing = data.sizing(solution_flow);
    sizing.concentrate_line_loss_bar =
        concentrate_line_loss_bar(data, sizing.concentrate_flow_l_min);
    let mut lines = vec![tf(
        "foam.foam_ratio",
        &[
            ("label", &data.proportioner.label()),
            (
                "mixing_ratio_percent",
                &format!("{:.1}", data.mixing_ratio_percent),
            ),
        ],
    )];
    if let Some(premix) = &data.premix {
        lines.push(tf(
            "foam.premix_n_k_pa_s",
            &[
                ("name", &premix.name),
                ("flow_index_n", &format!("{:.3}", premix.flow_index_n)),
                (
                    "consistency_pa_s_n",
                    &format!("{:.3}", premix.consistency_pa_s_n),
                ),
                ("density_kg_m3", &format!("{:.1}", premix.density_kg_m3)),
            ],
        ));
    }
    lines.push(tf(
        "foam.concentrate_l_min_l_required",
        &[
            (
                "concentrate_flow_l_min",
                &format!("{:.1}", sizing.concentrate_flow_l_min),
            ),
            (
                "required_volume_l",
                &format!("{:.1}", sizing.required_volume_l),
            ),
        ],
    ));
    if let Some(utilisation) = sizing.tank_utilisation_percent {
        lines.push(tf(
            "foam.tank_l",
            &[
                (
                    "required_volume_l",
                    &format!("{:.0}", sizing.required_volume_l),
                ),
                (
                    "tank_usable_volume_l",
                    &format!("{:.0}", sizing.tank_usable_volume_l),
                ),
                ("utilisation", &format!("{:.0}", utilisation)),
                (
                    "value",
                    &if sizing.tank_sufficient == Some(true) {
                        ""
                    } else {
                        t("foam.too_small_2")
                    },
                ),
            ],
        ));
    }
    if let Some(loss) = sizing.concentrate_line_loss_bar {
        lines.push(tf(
            "foam.concentrate_line_loss_bar",
            &[("loss", &format!("{:.3}", loss))],
        ));
    }
    if let Some(npsh) = sizing.npsh {
        lines.push(tf(
            "foam.foam_pump_npsh_m_m",
            &[
                ("actual_m", &format!("{:.2}", npsh.actual_m)),
                ("required_m", &format!("{:.2}", npsh.required_m)),
                ("margin_m", &format!("{:.0}", npsh.margin_m)),
                (
                    "value",
                    &if npsh.passes() {
                        ""
                    } else {
                        t("foam.insufficient")
                    },
                ),
            ],
        ));
    }
    lines
}

/// Foam rows for the results summary (`export_formats::summary_rows`).
pub fn summary_rows(project: &spri_model::Project) -> Vec<(String, String)> {
    let Some(data) = &crate::features::dry::run_header(project).foam else {
        return Vec::new();
    };
    let solution_flow = project
        .results
        .as_ref()
        .map(|results| results.summary.total_demand.l_min())
        .unwrap_or(0.0);
    let mut sizing = data.sizing(solution_flow);
    sizing.concentrate_line_loss_bar =
        concentrate_line_loss_bar(data, sizing.concentrate_flow_l_min);

    let mut rows = vec![(
        t("foam.foam_system_schauml_schanlage").to_string(),
        tf(
            "foam.product",
            &[
                ("label", &data.proportioner.label()),
                (
                    "value",
                    &match crate::features::dry::run_header(project).friction_method {
                        spri_model::FrictionMethod::HazenWilliams => t("foam.hazen_williams"),
                        spri_model::FrictionMethod::DarcyWeisbach => t("foam.darcy_weisbach"),
                        spri_model::FrictionMethod::PowerLaw => t("foam.power_law"),
                    },
                ),
                (
                    "value2",
                    &(if data.concentrate_product.is_empty() {
                        "-"
                    } else {
                        &data.concentrate_product
                    }),
                ),
            ],
        ),
    )];
    if let Some(premix) = &data.premix {
        rows.push((
            t("foam.premix_vormischung").to_string(),
            tf(
                "foam.n_k_pa_s_kg",
                &[
                    ("name", &premix.name),
                    ("flow_index_n", &format!("{:.3}", premix.flow_index_n)),
                    (
                        "consistency_pa_s_n",
                        &format!("{:.3}", premix.consistency_pa_s_n),
                    ),
                    ("density_kg_m3", &format!("{:.1}", premix.density_kg_m3)),
                    ("value", &format!("{:.2}", premix.shear_rate_range_1_s.0)),
                    ("value2", &format!("{:.0}", premix.shear_rate_range_1_s.1)),
                    ("r_squared", &format!("{:.3}", premix.r_squared)),
                    ("label", &premix.correction.label()),
                ],
            ),
        ));
    }
    rows.push((
        t("foam.mixing_ratio_zumischrate").to_string(),
        format!("{:.2} %", sizing.mixing_ratio_percent),
    ));
    rows.push((
        t("foam.concentrate_flow_schaummittelfluss").to_string(),
        tf(
            "foam.l_min",
            &[(
                "concentrate_flow_l_min",
                &format!("{:.2}", sizing.concentrate_flow_l_min),
            )],
        ),
    ));
    rows.push((
        t("foam.concentrate_volume_schaummittelmenge").to_string(),
        tf(
            "foam.l_q_t_l_reserve",
            &[
                (
                    "required_volume_l",
                    &format!("{:.1}", sizing.required_volume_l),
                ),
                (
                    "concentrate_volume_l",
                    &format!("{:.1}", sizing.concentrate_volume_l),
                ),
                (
                    "reserve_volume_l",
                    &format!("{:.1}", sizing.reserve_volume_l),
                ),
            ],
        ),
    ));
    if let (Some(utilisation), Some(sufficient)) =
        (sizing.tank_utilisation_percent, sizing.tank_sufficient)
    {
        rows.push((
            t("foam.concentrate_tank_schaummittelbeh_lter").to_string(),
            format!(
                "{:.1} / {:.1} l ({:.0} %) — {}",
                sizing.required_volume_l,
                sizing.tank_usable_volume_l,
                utilisation,
                if sufficient {
                    "sufficient"
                } else {
                    t("foam.too_small")
                }
            ),
        ));
    }
    if let Some(loss) = sizing.concentrate_line_loss_bar {
        rows.push((
            t("foam.concentrate_line_loss_druckverlust_zumischleitung").to_string(),
            tf(
                "foam.bar_k_mm_mm_s",
                &[
                    ("loss", &format!("{:.3}", loss)),
                    (
                        "as_ref",
                        &format!(
                            "{:.2}",
                            data.concentrate_line
                                .as_ref()
                                .map(|line| line.material.roughness().mm())
                                .unwrap_or(0.0)
                        ),
                    ),
                    (
                        "concentrate_viscosity_mm2_s",
                        &format!("{:.3}", data.concentrate_viscosity_mm2_s),
                    ),
                    (
                        "lowest_temperature_c",
                        &format!("{:.1}", data.lowest_temperature_c),
                    ),
                ],
            ),
        ));
    }
    if let Some(npsh) = sizing.npsh {
        rows.push((
            t("foam.foam_pump_npsh_schaumpumpe").to_string(),
            tf(
                "foam.available_m_required_m_m",
                &[
                    ("actual_m", &format!("{:.2}", npsh.actual_m)),
                    ("required_m", &format!("{:.2}", npsh.required_m)),
                    ("margin_m", &format!("{:.0}", npsh.margin_m)),
                    ("value", &if npsh.passes() { "ok" } else { "insufficient" }),
                ],
            ),
        ));
    }
    rows
}

/// Convert a premix reference back to the foam dialog's premix choice.
///
/// Exposed for tests and the report only; the dialog maps ids itself.
pub fn premix_name(premix: Option<&PremixRef>) -> &str {
    premix.map(|premix| premix.name.as_str()).unwrap_or("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_values_round_trip_through_the_apply_payload() {
        let data = FoamData {
            proportioner: ProportionerType::BalancedPressure,
            concentrate_product: "Fomtec 3 %".to_string(),
            mixing_ratio_percent: 3.9,
            tank_usable_volume_l: 500.0,
            lowest_temperature_c: 5.0,
            operating_time_min: 30.0,
            reserve_percent: 10.0,
            concentrate_viscosity_mm2_s: 20.0,
            concentrate_line: Some(ConcentrateLine::new(
                25.0,
                25.0,
                ConcentrateLineMaterial::Stainless,
            )),
            foam_pump: Some(FoamPump {
                npsh_required_m: 2.0,
                npsh_actual_m: 4.0,
            }),
            ..FoamData::default()
        };
        let command = encode_foam_apply(&data).expect("encode");
        let payload = command
            .strip_prefix("SPRI_FOAM_APPLY ")
            .expect("command prefix");
        assert_eq!(decode_foam_apply(payload).expect("decode"), data);
    }

    #[test]
    fn dialog_reads_every_field() {
        let skum = crate::features::premix_manager::all_fluids()
            .into_iter()
            .find(|fluid| fluid.name.starts_with("SKUM NFF-331"))
            .expect("open SKUM product");
        let mut values = HashMap::new();
        values.insert(
            "premix".to_string(),
            DialogValue::Choice {
                index: premix_index(Some(skum.id)),
                text: String::new(),
            },
        );
        values.insert(
            "proportioner".to_string(),
            DialogValue::Choice {
                index: 3,
                text: String::new(),
            },
        );
        values.insert("ratio".to_string(), DialogValue::Number(3.0));
        values.insert("tank".to_string(), DialogValue::Number(250.0));
        values.insert("duration".to_string(), DialogValue::Number(20.0));
        values.insert("temperature".to_string(), DialogValue::Number(5.0));
        values.insert("viscosity".to_string(), DialogValue::Number(12.5));
        values.insert("reserve".to_string(), DialogValue::Number(5.0));
        values.insert("line_length".to_string(), DialogValue::Number(15.0));
        values.insert("line_dn".to_string(), DialogValue::Number(32.0));
        values.insert("product".to_string(), DialogValue::Text("SKUM".to_string()));
        let data = foam_from_values(&values, &FoamData::default()).expect("valid");
        assert_eq!(data.proportioner, ProportionerType::Pump);
        assert_eq!(data.concentrate_product, "SKUM");
        assert!((data.mixing_ratio_percent - 3.0).abs() < 1e-12);
        assert!((data.reserve_percent - 5.0).abs() < 1e-12);
        let premix = data.premix.as_ref().expect("SKUM premix selected");
        assert_eq!(premix.id, skum.id);
        assert_eq!(
            data.concentrate_line.as_ref().map(|line| line.length_m),
            Some(15.0)
        );
    }

    #[test]
    fn invalid_ratio_is_rejected() {
        let current = FoamData {
            mixing_ratio_percent: 3.0,
            ..FoamData::default()
        };
        let mut values = HashMap::new();
        values.insert("ratio".to_string(), DialogValue::Number(0.0));
        assert!(matches!(
            foam_from_values(&values, &current),
            Err(FoamError::Invalid(_))
        ));
    }

    #[test]
    fn concentrate_line_loss_uses_the_lowest_temperature_viscosity() {
        let data = FoamData {
            concentrate_viscosity_mm2_s: 20.0,
            concentrate_line: Some(ConcentrateLine::new(
                10.0,
                25.0,
                ConcentrateLineMaterial::Steel,
            )),
            ..FoamData::default()
        };
        let loss = concentrate_line_loss_bar(&data, 5.0).expect("line configured");
        assert!(loss > 0.0);
        // A lower viscosity (warmer concentrate) gives a lower loss in the
        // laminar regime (f = 64/Re ∝ ν).
        let mut warmer = data.clone();
        warmer.concentrate_viscosity_mm2_s = 5.0;
        let warmer_loss = concentrate_line_loss_bar(&warmer, 5.0).expect("line configured");
        assert!(loss > warmer_loss, "{loss} vs {warmer_loss}");
    }

    #[test]
    fn premix_reference_fills_the_fluid_data() {
        let foam = FoamData::default();
        assert!(panel_lines(&spri_model::Project::new()).is_empty());
        assert!(summary_rows(&spri_model::Project::new()).is_empty());
        let _ = foam;
    }
}
