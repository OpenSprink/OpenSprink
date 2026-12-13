//! `SPRI_PROJECT`: project header + plugin settings dialog.
//!
//! The dialog edits a [`ProjectHeader`] and a small plugin-only
//! [`PluginSettings`]. All validation lives in [`validate`] and
//! [`parse_submitted`] so it is testable without a host. Persisting the result
//! into the drawing's NOD record is the caller's job.

use crate::dialog_values::{choice_index as choice, flag, number, number_si, text};
use crate::features::company_catalog::{self, Company};
use crate::i18n::{t, tf};
use crate::units::{number_control as unit_number_control, unit_label, Quantity};
use std::collections::HashMap;
use std::fmt;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogRow, DialogValue};
use spri_model::units::{Density, Length, Viscosity};
use spri_model::{
    AreaFavourability, FrictionMethod, NonNewtonianCorrection, PremixRef, ProjectHeader,
};

/// Applied design standard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Standard {
    /// VdS CEA 4001 (Germany).
    #[default]
    Vds,
    /// NFPA 13 (US).
    Nfpa,
    /// FM Global Data Sheet 3-0 (FM).
    Fm,
}

impl Standard {
    /// All selectable standards, in dialog order.
    pub const ALL: [Standard; 3] = [Standard::Vds, Standard::Nfpa, Standard::Fm];

    /// Display label as stored in [`ProjectHeader::standard`].
    pub fn label(self) -> &'static str {
        match self {
            Standard::Vds => "VdS CEA 4001",
            Standard::Nfpa => "NFPA 13",
            Standard::Fm => "FM DS 3-0",
        }
    }

    /// Position in [`Standard::ALL`], for the dialog's choice default.
    pub fn index(self) -> usize {
        match self {
            Standard::Vds => 0,
            Standard::Nfpa => 1,
            Standard::Fm => 2,
        }
    }

    /// Standard from a choice index; unknown indices fall back to VdS.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }

    /// Standard from its stored label; unknown text falls back to VdS.
    pub fn from_label(label: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|standard| standard.label() == label)
            .unwrap_or_default()
    }

    /// Typed standards crate view of this selection.
    pub fn design_standard(self) -> spri_design::Standard {
        match self {
            Standard::Vds => spri_design::Standard::VdsCea4001,
            Standard::Nfpa => spri_design::Standard::Nfpa13_2025,
            Standard::Fm => spri_design::Standard::FmDs3_0,
        }
    }

    /// Hazard/occupancy classes of this standard in table order.
    pub fn hazard_classes(self) -> Vec<&'static str> {
        spri_design::basis::hazard_classes(self.design_standard())
    }

    /// Default velocity warning threshold in m/s (`0.0` = warning off).
    ///
    /// * VdS CEA 4001 F-03: 10 m/s for ordinary pipes (6 m/s valves, 20 m/s
    ///   throttling, 2.5 m/s suction).
    /// * NFPA 13 27.2.1.4: no velocity limit.
    /// * FM DS 3-0 Table 2-1-3-5: the table is keyed to 10 ft/s = 3.048 m/s,
    ///   used here as an
    ///   advisory threshold only.
    pub fn default_velocity_limit_m_s(self) -> f64 {
        self.design_standard().velocity_limit_m_s().unwrap_or(0.0)
    }

    /// Short explanation shown next to the velocity field.
    pub fn velocity_note(self) -> &'static str {
        match self {
            Standard::Vds => t("dialog.vds_f_03_advisory_10"),
            Standard::Nfpa => t("dialog.nfpa_13_27_2_1"),
            Standard::Fm => t("dialog.fm_ds_3_0_table"),
        }
    }
}

impl fmt::Display for Standard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// System type (Anlagenart). Wet, foam, dry, deluge and pre-action systems are
/// all selectable; the system type drives the valve column and the dry/deluge
/// checks in [`crate::features::dry`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SystemType {
    /// Wet system (Nassanlage).
    #[default]
    Wet,
    /// Dry system (Trockenanlage).
    Dry,
    /// Deluge system (Sprühflutanlage).
    Deluge,
    /// Pre-action / dry-pilot system (vorgesteuerte Trockenanlage).
    PreAction,
    /// Tail-end system (Tandemanlage): dry pilot line feeding a wet system.
    /// Priced with the wet valve column.
    TailEnd,
    /// Hydrant system (Hydrantenanlage, `Anlagenart` 6). Its `Ventil` counter
    /// is priced at 0 m and its fixed pressure is the hydrant pressure.
    Hydrant,
    /// Older foam system type (Schaumlöschanlage). Kept only so old project
    /// records still deserialize; it is no longer selectable — foam is now
    /// orthogonal to the system type and controlled by
    /// [`ProjectHeader::foam_enabled`].
    Foam,
}

impl SystemType {
    /// All selectable system types, in dialog order (no foam;
    /// dry + accelerator is `Dry` with [`PluginSettings::dry_accelerator`]).
    pub const ALL: [SystemType; 6] = [
        SystemType::Wet,
        SystemType::Dry,
        SystemType::PreAction,
        SystemType::TailEnd,
        SystemType::Deluge,
        SystemType::Hydrant,
    ];

    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            SystemType::Wet => t("dialog.wet"),
            SystemType::Dry => t("dialog.dry"),
            SystemType::Deluge => t("dialog.deluge"),
            SystemType::PreAction => t("dialog.dry_pilot"),
            SystemType::TailEnd => t("dialog.tail_end"),
            SystemType::Hydrant => t("dialog.hydrant"),
            SystemType::Foam => t("dialog.foam"),
        }
    }

    /// Position in [`SystemType::ALL`].
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|kind| *kind == self)
            .unwrap_or_default()
    }

    /// System from a choice index; unknown indices fall back to wet.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }

    /// Calculator `Anlagenart` (0-based) this system type corresponds to.
    /// A dry system with the accelerator flag is
    /// the same type (`1`) as a plain dry system; the quick opener is the
    /// separate `dry_accelerator` setting, not a system type.
    pub fn anlagenart(self) -> i32 {
        match self {
            SystemType::Wet => 0,
            SystemType::Dry => 1,
            SystemType::PreAction => 3,
            SystemType::TailEnd => 4,
            SystemType::Deluge => 5,
            SystemType::Hydrant => 6,
            // Older foam system type (`Anlagenart` 7).
            SystemType::Foam => 7,
        }
    }

    /// AEQUIVAL valve column priced for this system: wet and
    /// tandem → `N_`, dry and pre-action → `R_`, deluge → `P_`, hydrant →
    /// no column (the `Ventil` counter is 0 m). Foam
    /// is priced like a deluge system (open nozzles). The table itself is
    /// [`spri_model::valve_kind_from_anlagenart`], shared with the `DAT`
    /// importer and `spri-calc`.
    pub fn valve_kind(self) -> spri_model::ValveKind {
        spri_model::valve_kind_from_anlagenart(self.anlagenart())
    }
}

impl fmt::Display for SystemType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Display unit system (Anzeigeeinheiten). Internally the model is always SI;
/// this is a presentation choice only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Units {
    /// Metric display (SI inputs, m / bar / l/min / mm/min).
    #[default]
    Metric,
    /// US customary display (ft / psi / gpm).
    Us,
}

impl Units {
    /// All unit systems, in dialog order.
    pub const ALL: [Units; 2] = [Units::Metric, Units::Us];

    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            Units::Metric => t("dialog.units_metric"),
            Units::Us => t("dialog.units_us"),
        }
    }

    /// Position in [`Units::ALL`].
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|units| *units == self)
            .unwrap_or_default()
    }

    /// Units from a choice index; unknown indices fall back to metric.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

/// Calculation method of the project (Berechnungsart).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CalculationMode {
    /// One pass at the given supply, with the design area prescribed
    /// (`Vorgabe`, the default).
    #[default]
    Prescribed,
    /// Two passes: solve at an upper-bound supply, pick the worst sprinkler,
    /// then prescribe that head and report the required supply pressure
    /// (`ungünstigster Sprinkler`, worst sprinkler).
    WorstSprinkler,
}

impl CalculationMode {
    /// Both modes, in dialog order.
    pub const ALL: [CalculationMode; 2] =
        [CalculationMode::Prescribed, CalculationMode::WorstSprinkler];

    /// Catalog key of the display label.
    pub fn label_key(self) -> &'static str {
        match self {
            CalculationMode::Prescribed => "dialog.calculation_prescribed",
            CalculationMode::WorstSprinkler => "dialog.calculation_worst_sprinkler",
        }
    }

    /// Position in [`CalculationMode::ALL`].
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|mode| *mode == self)
            .unwrap_or_default()
    }

    /// Mode from a choice index; unknown indices fall back to prescribed.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

/// Lowest supervisory air pressure the dialog accepts, bar gauge.
pub const DRY_AIR_MIN_BAR: f64 = 0.1;
/// Highest supervisory air pressure the dialog accepts, bar gauge.
pub const DRY_AIR_MAX_BAR: f64 = 10.0;

/// Plugin-only settings that do not belong in [`ProjectHeader`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PluginSettings {
    /// Selected standard; its label is copied into `ProjectHeader::standard`.
    pub standard: Standard,
    /// System type (Anlagenart). Drives the valve column and the dry/deluge
    /// checks; non-wet types are calculated, not refused.
    pub system: SystemType,
    /// Dry pipe valve model: trip ratio and minimum air pressure for the
    /// water-delivery-time calculation.
    pub dry_valve: crate::features::dry_valves::DryValve,
    /// Supervisory air pressure = the valve's minimum for the static water
    /// pressure; `false` uses [`Self::dry_air_gauge_bar`].
    pub dry_air_auto: bool,
    /// Supervisory air or nitrogen pressure entered by the user, bar gauge
    /// (used when [`Self::dry_air_auto`] is off).
    pub dry_air_gauge_bar: f64,
    /// Dry/pre-action valve has an accelerator or quick-exhaust
    /// (Schnellöffner/Schnellentlüfter). Trips the valve per
    /// [`Self::dry_accelerator_method`] and raises the VdS volume guidance
    /// from 1.5 to 4.0 m³.
    pub dry_accelerator: bool,
    /// How the accelerator trips the valve.
    pub dry_accelerator_method: crate::features::dry_valves::AcceleratorMethod,
    /// Air pressure drop that trips the accelerator, bar.
    pub dry_accelerator_drop_bar: f64,
    /// Mechanical delay after that drop, s.
    pub dry_accelerator_delay_s: f64,
    /// Fixed accelerator trip time after the heads open, s.
    pub dry_accelerator_time_s: f64,
    /// Display units.
    pub units: Units,
    /// Velocity warning threshold in m/s; `0.0` disables the warning. This is
    /// never a solver input.
    pub velocity_limit_m_s: f64,
    /// When true, `velocity_limit_m_s` is recomputed from the selected
    /// standard on every dialog submit.
    pub velocity_limit_from_standard: bool,
    /// Plot scale denominator `n` of the project setting "plot scale 1:n".
    /// `100` means 1:100.
    pub plot_scale: u32,
    /// Label text height on paper in millimetres; the model height is
    /// `text_height_mm / 1000 × plot_scale` metres.
    pub text_height_mm: f64,
    /// Show node numbers (`N12`, Knotennummern) in the drawing.
    pub label_node_numbers: bool,
    /// Show sprinkler numbers (`S7`, Sprinklernummern) in the drawing.
    pub label_sprinkler_numbers: bool,
    /// Show the nominal diameter (`DN 50`) in the pipe label.
    pub label_pipe_dn: bool,
    /// Show the pipe flow (`l/min`) in the pipe label.
    pub label_pipe_flow: bool,
    /// Show the pipe velocity (`m/s`) in the pipe label.
    pub label_pipe_velocity: bool,
    /// Show the pipe length (`m`) in the pipe label.
    pub label_pipe_length: bool,
    /// Show pressure/flow at every sprinkler.
    pub label_sprinkler_pressure: bool,
    /// Draw the spray/coverage circle per sprinkler.
    pub label_coverage: bool,
    /// Price the tee at a sprinkler that sits directly in a branch line
    /// (`Preis am Sprinkler`).
    /// `SprinklerTee::Never` is the default: NFPA 13 28.2.4.8.1(5)/(11) and
    /// VdS G.1.4 do not price a straight-through tee at the head.
    pub price_sprinkler_fitting: spri_geom::SprinklerTee,
    /// Project calculation method (`Berechnungsart`).
    pub calculation_mode: CalculationMode,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            standard: Standard::Vds,
            system: SystemType::Wet,
            dry_valve: crate::features::dry_valves::DryValve::Generic,
            dry_air_auto: true,
            dry_air_gauge_bar: 2.0,
            dry_accelerator: false,
            dry_accelerator_method: crate::features::dry_valves::AcceleratorMethod::PressureDrop,
            dry_accelerator_drop_bar: crate::features::dry_valves::DEFAULT_ACCELERATOR_DROP_BAR,
            dry_accelerator_delay_s: crate::features::dry_valves::DEFAULT_ACCELERATOR_DELAY_S,
            dry_accelerator_time_s: crate::features::dry_valves::DEFAULT_ACCELERATOR_TIME_S,
            units: Units::Metric,
            velocity_limit_m_s: Standard::Vds.default_velocity_limit_m_s(),
            velocity_limit_from_standard: true,
            plot_scale: 100,
            text_height_mm: 2.0,
            label_node_numbers: true,
            label_sprinkler_numbers: true,
            label_pipe_dn: true,
            label_pipe_flow: true,
            label_pipe_velocity: true,
            label_pipe_length: true,
            label_sprinkler_pressure: true,
            label_coverage: false,
            price_sprinkler_fitting: spri_geom::SprinklerTee::Never,
            calculation_mode: CalculationMode::Prescribed,
        }
    }
}

impl PluginSettings {
    /// Recompute the velocity warning from the standard when the "use standard
    /// default" flag is set.
    pub fn effective_velocity_limit_m_s(&self) -> f64 {
        if self.velocity_limit_from_standard {
            self.standard.default_velocity_limit_m_s()
        } else {
            self.velocity_limit_m_s
        }
    }

    /// Label text height in model metres.
    ///
    /// A paper height scaled by the plot-scale denominator, i.e. `w = (m/100) × TextHoehe × k`.
    /// The drawing unit is metre,
    /// so `k = 1`; `2.0 mm` at 1:100 gives the historical `0.2 m`.
    pub fn label_height_m(&self) -> f64 {
        self.text_height_mm / 1000.0 * f64::from(self.plot_scale.max(1))
    }

    /// All per-label switches in one value (used by "all on"/"all off").
    pub fn set_all_labels(&mut self, on: bool) {
        self.label_node_numbers = on;
        self.label_sprinkler_numbers = on;
        self.label_pipe_dn = on;
        self.label_pipe_flow = on;
        self.label_pipe_velocity = on;
        self.label_pipe_length = on;
        self.label_sprinkler_pressure = on;
        self.label_coverage = on;
    }
}

/// One validation failure, with a message suitable for the command line.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ValidationError {
    /// C-factor must be strictly positive.
    #[error("{}", crate::i18n::tf("dialog.c_factor_c_wert_must", &[("value", &.value)]))]
    CFactor {
        /// Rejected value.
        value: f64,
    },
    /// Design density must be strictly positive.
    #[error(
        "{}", crate::i18n::tf("dialog.design_density_mindest_wasserbeaufschlagung_must", &[("value", &crate::units::shown(crate::units::Quantity::Density, *.value)), ("limit", &crate::units::shown(crate::units::Quantity::Density, 0.0))])
    )]
    DesignDensity {
        /// Rejected value in mm/min.
        value: f64,
    },
    /// Design area must be strictly positive.
    #[error("{}", crate::i18n::tf("dialog.design_area_wirkfl_che_must", &[("value", &crate::units::shown(crate::units::Quantity::Area, *.value)), ("limit", &crate::units::shown(crate::units::Quantity::Area, 0.0))]))]
    DesignArea {
        /// Rejected value in m².
        value: f64,
    },
    /// Duration must be strictly positive.
    #[error("{}", crate::i18n::tf("dialog.discharge_duration_auslegungsdauer_must_be", &[("value", &.value)]))]
    DesignDuration {
        /// Rejected value in minutes.
        value: f64,
    },
    /// Hose allowance must not be negative.
    #[error("{}", crate::i18n::tf("dialog.hose_allowance_schlauchwasser_must_not", &[("value", &crate::units::shown(crate::units::Quantity::Flow, *.value))]))]
    HoseAllowance {
        /// Rejected value in l/min.
        value: f64,
    },
    /// Fluid density must be strictly positive.
    #[error("{}", crate::i18n::tf("dialog.fluid_density_dichte_must_be", &[("value", &.value)]))]
    FluidDensity {
        /// Rejected value in kg/m³.
        value: f64,
    },
    /// Fluid viscosity must be strictly positive.
    #[error("{}", crate::i18n::tf("dialog.fluid_viscosity_viskosit_t_must", &[("value", &.value)]))]
    FluidViscosity {
        /// Rejected value in mm²/s.
        value: f64,
    },
    /// Hazard class is required.
    #[error("{}", crate::i18n::tf("dialog.hazard_class_must_not_be", &[]))]
    HazardClassEmpty,
    /// Hazard class belongs to another standard's table.
    #[error(
        "{}", crate::i18n::tf("dialog.hazard_class_belongs_to_another", &[("hazard_class", &format!("{:?}", .hazard_class)), ("standard", &.standard)])
    )]
    HazardClassForStandard {
        /// Rejected class text.
        hazard_class: String,
        /// Selected standard label.
        standard: &'static str,
    },
    /// Pipe standard is required.
    #[error("{}", crate::i18n::tf("dialog.pipe_standard_must_not_be", &[]))]
    PipeStandardEmpty,
    /// Fluid name is required.
    #[error("{}", crate::i18n::tf("dialog.fluid_name_must_not_be", &[]))]
    FluidNameEmpty,
    /// Velocity threshold must not be negative.
    #[error("{}", crate::i18n::tf("dialog.velocity_warning_limit_must_not", &[("value", &crate::units::shown(crate::units::Quantity::Velocity, *.value))]))]
    VelocityNegative {
        /// Rejected value in m/s.
        value: f64,
    },
    /// Velocity threshold above a sane upper bound.
    #[error("{}", crate::i18n::tf("dialog.velocity_warning_limit_m_s", &[("value", &crate::units::shown(crate::units::Quantity::Velocity, *.value)), ("limit", &crate::units::shown(crate::units::Quantity::Velocity, 100.0))]))]
    VelocityTooHigh {
        /// Rejected value in m/s.
        value: f64,
    },
    /// Dry/pre-action air pressure must be a sane gauge pressure.
    #[error("{}", crate::i18n::tf("dialog.dry_system_air_pressure_vordruck", &[("value", &crate::units::shown(crate::units::Quantity::Pressure, *.value)), ("min", &crate::units::shown(crate::units::Quantity::Pressure, DRY_AIR_MIN_BAR)), ("max", &crate::units::shown(crate::units::Quantity::Pressure, DRY_AIR_MAX_BAR))]))]
    DryAirPressure {
        /// Rejected value in bar gauge.
        value: f64,
    },
    /// Accelerator pressure drop, delay or time out of range.
    #[error("{}", crate::i18n::tf("dialog.dry_accelerator_values", &[]))]
    DryAccelerator,
    /// Power-law calculation selected without a premix fluid.
    #[error(
        "{}", crate::i18n::tf("dialog.power_law_calculation_needs_a", &[])
    )]
    PowerLawWithoutPremix,
    /// A foam sizing input is impossible.
    #[error("{}", crate::i18n::tf("dialog.foam_data_error", &[("detail", &.0)]))]
    FoamData(String),
    /// Plot scale must be a sane positive denominator.
    #[error("{}", crate::i18n::tf("dialog.plot_scale_1_n_must", &[("value", &.value)]))]
    PlotScale {
        /// Rejected denominator.
        value: u32,
    },
    /// Paper text height must be positive.
    #[error("{}", crate::i18n::tf("dialog.label_text_height_textgr_e", &[("value", &.value)]))]
    TextHeight {
        /// Rejected height in millimetres.
        value: f64,
    },
}

/// Validate the edited project header and plugin settings.
///
/// Returns **all** problems instead of the first one, so the command line can
/// list them together.
pub fn validate(
    header: &ProjectHeader,
    settings: &PluginSettings,
) -> Result<(), Vec<ValidationError>> {
    let mut errors = Vec::new();
    if !header.c_value_default.is_finite() || header.c_value_default <= 0.0 {
        errors.push(ValidationError::CFactor {
            value: header.c_value_default,
        });
    }
    // Design density, area and duration of 0 mean "not set": an imported drawing without a
    // hazard class has none, and the calculation then skips the standard check. Refusing them
    // made the whole project window unsavable for such a drawing (Dec 2026).
    if !header.design_density_mm_min.is_finite() || header.design_density_mm_min < 0.0 {
        errors.push(ValidationError::DesignDensity {
            value: header.design_density_mm_min,
        });
    }
    if !header.design_area_m2.is_finite() || header.design_area_m2 < 0.0 {
        errors.push(ValidationError::DesignArea {
            value: header.design_area_m2,
        });
    }
    if !header.design_duration_min.is_finite() || header.design_duration_min < 0.0 {
        errors.push(ValidationError::DesignDuration {
            value: header.design_duration_min,
        });
    }
    if !header.hose_allowance_l_min.is_finite() || header.hose_allowance_l_min < 0.0 {
        errors.push(ValidationError::HoseAllowance {
            value: header.hose_allowance_l_min,
        });
    }
    if !header.fluid_density.kg_m3().is_finite() || header.fluid_density.kg_m3() <= 0.0 {
        errors.push(ValidationError::FluidDensity {
            value: header.fluid_density.kg_m3(),
        });
    }
    if !header.fluid_viscosity.mm2_s().is_finite() || header.fluid_viscosity.mm2_s() <= 0.0 {
        errors.push(ValidationError::FluidViscosity {
            value: header.fluid_viscosity.mm2_s(),
        });
    }
    if header.hazard_class.trim().is_empty() {
        // Optional on save: an empty hazard keeps the default.
    } else {
        let key = hazard_key(&header.hazard_class);
        let in_selected = settings
            .standard
            .hazard_classes()
            .iter()
            .any(|class| hazard_key(class) == key);
        let in_other = Standard::ALL
            .into_iter()
            .filter(|standard| *standard != settings.standard)
            .any(|standard| {
                standard
                    .hazard_classes()
                    .iter()
                    .any(|class| hazard_key(class) == key)
            });
        if !in_selected && in_other {
            errors.push(ValidationError::HazardClassForStandard {
                hazard_class: header.hazard_class.clone(),
                standard: settings.standard.label(),
            });
        }
    }
    // Pipe standard/fluid are defaulted in `apply_submitted`; an empty row
    // must not block saving.
    let velocity = settings.effective_velocity_limit_m_s();
    if !velocity.is_finite() || velocity < 0.0 {
        errors.push(ValidationError::VelocityNegative { value: velocity });
    } else if velocity > 100.0 {
        errors.push(ValidationError::VelocityTooHigh { value: velocity });
    }
    if !settings.dry_air_gauge_bar.is_finite()
        || !(DRY_AIR_MIN_BAR..=DRY_AIR_MAX_BAR).contains(&settings.dry_air_gauge_bar)
    {
        errors.push(ValidationError::DryAirPressure {
            value: settings.dry_air_gauge_bar,
        });
    }
    let in_range =
        |value: f64, low: f64, high: f64| value.is_finite() && (low..=high).contains(&value);
    if !(in_range(settings.dry_accelerator_drop_bar, 0.001, 5.0)
        && in_range(settings.dry_accelerator_delay_s, 0.0, 600.0)
        && in_range(settings.dry_accelerator_time_s, 0.0, 600.0))
    {
        errors.push(ValidationError::DryAccelerator);
    }
    if !(1..=10_000).contains(&settings.plot_scale) {
        errors.push(ValidationError::PlotScale {
            value: settings.plot_scale,
        });
    }
    if header.friction_method == FrictionMethod::PowerLaw
        && header
            .foam
            .as_ref()
            .and_then(|foam| foam.premix.as_ref())
            .is_none()
    {
        errors.push(ValidationError::PowerLawWithoutPremix);
    }
    if let Some(foam) = &header.foam {
        for problem in foam.validate() {
            errors.push(ValidationError::FoamData(problem));
        }
    }
    if !settings.text_height_mm.is_finite() || settings.text_height_mm <= 0.0 {
        errors.push(ValidationError::TextHeight {
            value: settings.text_height_mm,
        });
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Merge a submitted dialog map into a copy of the current header/settings,
/// without validating it. Missing controls keep their current value.
fn apply_submitted(
    values: &HashMap<String, DialogValue>,
    current: &ProjectHeader,
    settings: &PluginSettings,
) -> (ProjectHeader, PluginSettings) {
    let mut header = current.clone();
    let mut next = settings.clone();
    // The dialog was shown in the units active before this submit.
    let units = settings.units;

    if let Some(value) = text(values, "project_number") {
        header.project_number = value;
    }
    if let Some(value) = text(values, "operator") {
        header.operator = value;
    }
    if let Some(value) = text(values, "street") {
        header.street = value;
    }
    if let Some(value) = text(values, "city") {
        header.city = value;
    }
    if let Some(value) = text(values, "object_name") {
        header.object_name = value;
    }
    if let Some(value) = text(values, "building_name") {
        header.building_name = value;
    }
    if let Some(value) = text(values, "date") {
        header.date = value;
    }
    if let Some(value) = text(values, "clerk") {
        header.clerk = value;
    }
    if let Some(index) = choice(values, "hazard_class") {
        if let Some((_, class)) = hazard_choices(&current.hazard_class).get(index) {
            header.hazard_class = class.clone();
        }
    } else if let Some(value) = text(values, "hazard_class") {
        // Legacy text payloads/tests still work.
        header.hazard_class = value;
    }
    if let Some(index) = choice(values, "pipe_standard") {
        let standard = choice(values, "standard")
            .and_then(|index| Standard::ALL.get(index).copied())
            .unwrap_or(settings.standard);
        if let Some(label) = pipe_standard_options(standard).get(index) {
            header.pipe_standard = label.clone();
        }
    } else if let Some(value) = text(values, "pipe_standard") {
        // Legacy text payloads/tests still work.
        if !value.trim().is_empty() {
            header.pipe_standard = value;
        }
    }
    if let Some(value) = text(values, "storage_type") {
        header.storage_type = value;
    }
    if let Some(value) = text(values, "storage_class") {
        header.storage_class = value;
    }
    if let Some(value) = number_si(values, "storage_ceiling_height_m", units, Quantity::Length) {
        header.storage_ceiling_height_m = value.max(0.0);
    }
    if let Some(value) = number_si(values, "storage_height_m", units, Quantity::Length) {
        header.storage_height_m = value.max(0.0);
    }
    if let Some(value) = text(values, "fluid_name") {
        header.fluid_name = value;
    }
    if let Some(value) = number(values, "c_value_default") {
        header.c_value_default = value;
    }
    if let Some(value) = number_si(values, "design_density_mm_min", units, Quantity::Density) {
        header.design_density_mm_min = value;
    }
    if let Some(value) = number_si(values, "design_area_m2", units, Quantity::Area) {
        header.design_area_m2 = value;
    }
    if let Some(value) = number(values, "design_duration_min") {
        header.design_duration_min = value;
    }
    if let Some(value) = number_si(values, "hose_allowance_l_min", units, Quantity::Flow) {
        header.hose_allowance_l_min = value;
    }
    if let Some(value) = number(values, "fluid_density_kg_m3") {
        header.fluid_density = Density::from_kg_m3(value);
    }
    if let Some(value) = number(values, "fluid_viscosity_mm2_s") {
        // The field shows the viscosity rounded; an unchanged field keeps the exact value.
        if value != shown_viscosity(header.fluid_viscosity.mm2_s()) {
            header.fluid_viscosity = Viscosity::from_mm2_s(value);
        }
    }
    if let Some(index) = choice(values, "friction_method") {
        if let Some((method, _)) = FRICTION_METHODS.get(index) {
            header.friction_method = *method;
        }
    }
    if let Some(value) = number_si(values, "default_roughness_mm", units, Quantity::Diameter) {
        header.default_roughness = (value > 0.0).then(|| Length::from_mm(value));
    }
    if let Some(value) = number_si(
        values,
        "reducer_equivalent_length_m",
        units,
        Quantity::Length,
    ) {
        header.reducer_equivalent_length_m = value.max(0.0);
    }
    // A preset overrides the typed density/viscosity; "Custom" keeps them.
    if let Some(preset) = choice(values, "fluid_preset").and_then(|index| FLUID_PRESETS.get(index))
    {
        header.fluid_name = preset.name.to_string();
        header.fluid_density = Density::from_kg_m3(preset.density_kg_m3);
        header.fluid_viscosity = Viscosity::from_mm2_s(preset.viscosity_mm2_s);
    }
    // A premix selection fills the fluid record and selects the power law;
    // "none" clears it but keeps the fluid data.
    if let Some(index) = choice(values, "premix") {
        let correction = header
            .foam
            .as_ref()
            .map(|foam| foam.correction)
            .unwrap_or_default();
        if let Some(fluid) = premix_for_choice(index) {
            header.fluid_name = fluid.name.clone();
            header.fluid_density = Density::from_kg_m3(fluid.density_kg_m3);
            if let Some(reference) = premix_reference(&fluid, correction) {
                let foam = header
                    .foam
                    .get_or_insert_with(spri_model::FoamData::default);
                foam.premix = Some(reference);
                foam.correction = correction;
                header.friction_method = FrictionMethod::PowerLaw;
                // Foam is orthogonal to wet/dry/....
                header.foam_enabled = true;
            }
        } else if let Some(foam) = &mut header.foam {
            foam.premix = None;
        }
    }

    if let Some(index) = choice(values, "standard") {
        next.standard = Standard::from_index(index);
    }
    if let Some(index) = choice(values, "system") {
        next.system = SystemType::from_index(index);
    }
    if let Some(enabled) = flag(values, "foam_enabled") {
        header.foam_enabled = enabled;
        // Foam off: the foam-selected friction law (power-law premix, or
        // Darcy for a non-premix foam fluid) is no longer applicable. Fall
        // back to the water law instead of calculating with stale foam data.
        if !enabled
            && current.foam_enabled
            && matches!(
                header.friction_method,
                FrictionMethod::PowerLaw | FrictionMethod::DarcyWeisbach
            )
        {
            header.friction_method = FrictionMethod::HazenWilliams;
        }
    }
    if let Some(index) = choice(values, "calculation_mode") {
        next.calculation_mode = CalculationMode::from_index(index);
    }
    // Migrate an older "foam" system type to the orthogonal checkbox.
    if next.system == SystemType::Foam {
        next.system = SystemType::Wet;
        header.foam_enabled = true;
    }
    // A foam system calculates with Darcy–Weisbach (a plain foam fluid) or the
    // power-law premix; never silently stay on Hazen–Williams.
    if header.foam_enabled || next.system == SystemType::Foam {
        let has_premix = header
            .foam
            .as_ref()
            .and_then(|foam| foam.premix.as_ref())
            .is_some();
        if has_premix {
            header.friction_method = FrictionMethod::PowerLaw;
        } else if header.friction_method == FrictionMethod::HazenWilliams {
            header.friction_method = FrictionMethod::DarcyWeisbach;
        }
    }
    apply_dry_values(values, units, &mut next);
    if let Some(index) = choice(values, "units") {
        next.units = Units::from_index(index);
    }
    // The pure dialog keeps only the choice; the final OK
    // (`setup::command::persist_to_drawing`) copies the table into the
    // project. 0 = keep the current table.
    if let Some(index) = choice(values, "equivalent_table") {
        crate::features::aequival_manager::set_pending_project_table(index);
    }
    if let Some(index) = choice(values, "price_sprinkler_fitting") {
        next.price_sprinkler_fitting = spri_geom::SprinklerTee::from_index(index);
    }
    if let Some(value) = flag(values, "velocity_limit_from_standard") {
        next.velocity_limit_from_standard = value;
    }
    if let Some(value) = number_si(values, "velocity_limit_m_s", units, Quantity::Velocity) {
        next.velocity_limit_m_s = value;
    }
    // The standard label is the project's own record; keep it in sync.
    header.standard = next.standard.label().to_string();

    // Changing the hazard class fills the design criteria from the
    // standard's table. A second submit with the same class keeps the user's
    // edits.
    if header.hazard_class != current.hazard_class {
        if let Some(basis) = hazard_table_basis(&next, &header.hazard_class) {
            if let Some(value) = basis.design_density_mm_min {
                header.design_density_mm_min = value;
            }
            if let Some(value) = basis.design_area_m2 {
                header.design_area_m2 = value;
            }
            if let Some(value) = basis.duration_min {
                header.design_duration_min = value;
            }
            if let Some(value) = basis.hose_allowance_l_min {
                header.hose_allowance_l_min = value;
            }
        }
    }

    if header.pipe_standard.trim().is_empty() {
        header.pipe_standard = "DIN 2448/2458".to_string();
    }
    if header.fluid_name.trim().is_empty() {
        header.fluid_name = "Water".to_string();
    }
    if header.hazard_class.trim().is_empty() {
        header.hazard_class = "OH1".to_string();
    }
    (header, next)
}

/// Apply a complete submitted dialog map to a copy of the current
/// header/settings.
///
/// Pure: no host access, so the tests can drive every branch directly. Missing
/// controls keep their current value.
///
/// # Errors
/// [`ValidationError`]s from [`validate`] when the result is not acceptable.
pub fn parse_submitted(
    values: &HashMap<String, DialogValue>,
    current: &ProjectHeader,
    settings: &PluginSettings,
) -> Result<(ProjectHeader, PluginSettings), Vec<ValidationError>> {
    let (header, next) = apply_submitted(values, current, settings);
    validate(&header, &next)?;
    Ok((header, next))
}

/// Apply step 1 (project data) of the two-step dialog.
///
/// The design-basis fields are not on this dialog and may still hold their
/// untouched defaults, so only the errors this step can introduce are
/// returned; step 2 runs the full [`validate`].
///
/// # Errors
/// Header errors from [`validate`] (hazard class, pipe standard, system type).
pub fn parse_header_submitted(
    values: &HashMap<String, DialogValue>,
    current: &ProjectHeader,
    settings: &PluginSettings,
) -> Result<(ProjectHeader, PluginSettings), Vec<ValidationError>> {
    let (header, next) = apply_submitted(values, current, settings);
    let errors: Vec<ValidationError> = match validate(&header, &next) {
        Ok(()) => Vec::new(),
        Err(errors) => errors
            .into_iter()
            .filter(|error| {
                matches!(
                    error,
                    ValidationError::HazardClassEmpty
                        | ValidationError::HazardClassForStandard { .. }
                        | ValidationError::PipeStandardEmpty
                        | ValidationError::DryAirPressure { .. }
                        | ValidationError::DryAccelerator
                )
            })
            .collect(),
    };
    if errors.is_empty() {
        Ok((header, next))
    } else {
        Err(errors)
    }
}

/// Width of both project dialogs in logical pixels. The host splits a row
/// between two controls, so this fits two readable columns.
const PROJECT_DIALOG_WIDTH: f32 = 620.0;

/// A static section heading (`InfoText`), the only non-interactive control the
/// host renders in a row.
/// The viscosity as the dialog shows it: six significant digits (the default water
/// viscosity is 1.5658004880130292 mm²/s).
fn shown_viscosity(mm2_s: f64) -> f64 {
    if !mm2_s.is_finite() || mm2_s == 0.0 {
        return mm2_s;
    }
    let digits = 5 - mm2_s.abs().log10().floor() as i32;
    let scale = 10f64.powi(digits);
    (mm2_s * scale).round() / scale
}

fn section(text: &str) -> DialogControl {
    DialogControl::InfoText {
        text: text.to_string(),
        align_h: None,
    }
}

/// A text input control.
fn text_control(id: &str, label: &str, default: &str) -> DialogControl {
    DialogControl::Text {
        id: id.to_string(),
        label: label.to_string(),
        default: default.to_string(),
    }
}

/// A numeric input control.
fn number_control(id: &str, label: &str, default: f64, min: Option<f64>) -> DialogControl {
    DialogControl::Number {
        id: id.to_string(),
        label: label.to_string(),
        default,
        min,
        max: None,
        step: None,
    }
}

/// A drop-down choice control.
fn choice_control(
    id: &str,
    label: &str,
    options: Vec<String>,
    default_index: usize,
) -> DialogControl {
    DialogControl::Choice {
        id: id.to_string(),
        label: label.to_string(),
        options,
        default_index,
    }
}

/// Catalog key of a [`spri_geom::SprinklerTee`] option label.
fn sprinkler_tee_label_key(setting: spri_geom::SprinklerTee) -> &'static str {
    match setting {
        spri_geom::SprinklerTee::Never => "dialog.sprinkler_tee_never",
        spri_geom::SprinklerTee::Always => "dialog.sprinkler_tee_always",
        spri_geom::SprinklerTee::AlsoZeroLength => "dialog.sprinkler_tee_also_zero_length",
    }
}

/// Friction laws offered in the design-basis dialog (label = catalog key).
pub const FRICTION_METHODS: [(FrictionMethod, &str); 3] = [
    (FrictionMethod::HazenWilliams, "dialog.hazen_williams"),
    (FrictionMethod::DarcyWeisbach, "dialog.darcy_weisbach"),
    (
        FrictionMethod::PowerLaw,
        "dialog.power_law_premix_foam_schaummittel",
    ),
];

/// A fluid with tabulated properties.
pub struct FluidPreset {
    /// Display name, also stored as `ProjectHeader::fluid_name`.
    pub name: &'static str,
    /// Density ρ in kg/m³.
    pub density_kg_m3: f64,
    /// Kinematic viscosity ν in mm²/s.
    pub viscosity_mm2_s: f64,
}

/// Water presets. The first is the default water record
/// (ρ = 1000 kg/m³, ν = 1.5658 mm²/s, about 4 °C); the
/// others are standard water properties (ν: 10 °C 1.306, 20 °C 1.004 mm²/s).
pub const FLUID_PRESETS: [FluidPreset; 3] = [
    FluidPreset {
        name: "Water (default, approx. 4 °C)",
        density_kg_m3: 1000.0,
        viscosity_mm2_s: 1.565_800_488_013_029_2,
    },
    FluidPreset {
        name: "Water 10 °C",
        density_kg_m3: 999.7,
        viscosity_mm2_s: 1.306,
    },
    FluidPreset {
        name: "Water 20 °C",
        density_kg_m3: 998.2,
        viscosity_mm2_s: 1.004,
    },
];

/// Label of the "type your own values" fluid entry (last in the choice).
pub fn custom_fluid_label() -> &'static str {
    t("dialog.custom_fluid")
}

/// Label of the "no premix" entry in the premix picker.
pub fn no_premix_label() -> &'static str {
    t("dialog.no_premix")
}

/// Options of the premix picker: "none", the 23 shipped fluids, then the user's own
/// (`SPRI_PREMIX`).
pub fn premix_options() -> Vec<String> {
    std::iter::once(no_premix_label().to_string())
        .chain(
            crate::features::premix_manager::all_fluids()
                .into_iter()
                .map(|fluid| fluid.name),
        )
        .collect()
}

/// Picker index of the project's selected premix (`0` = none).
fn premix_choice_index(header: &ProjectHeader) -> usize {
    let Some(selected) = header.foam.as_ref().and_then(|foam| foam.premix.as_ref()) else {
        return 0;
    };
    crate::features::premix_manager::all_fluids()
        .iter()
        .position(|fluid| fluid.id == selected.id)
        .map(|index| index + 1)
        .unwrap_or(0)
}

/// Premix fluid for a picker index (`0` = none).
fn premix_for_choice(index: usize) -> Option<spri_model::PremixFluid> {
    if index == 0 {
        return None;
    }
    crate::features::premix_manager::all_fluids()
        .into_iter()
        .nth(index - 1)
}

/// Build the project reference for the selected premix with `correction`.
fn premix_reference(
    fluid: &spri_model::PremixFluid,
    correction: NonNewtonianCorrection,
) -> Option<PremixRef> {
    fluid.reference(correction).ok()
}

/// Index of the preset matching the header's fluid, else the custom entry.
fn fluid_preset_index(header: &ProjectHeader) -> usize {
    FLUID_PRESETS
        .iter()
        .position(|preset| {
            (preset.density_kg_m3 - header.fluid_density.kg_m3()).abs() < 1e-9
                && (preset.viscosity_mm2_s - header.fluid_viscosity.mm2_s()).abs() < 1e-9
        })
        .unwrap_or(FLUID_PRESETS.len())
}

/// Two controls side by side in one host row.
fn pair(left: DialogControl, right: DialogControl) -> DialogRow {
    DialogRow::new(vec![left, right])
}

/// Pipe-standard labels offered for a project standard.
fn pipe_standard_options(standard: Standard) -> Vec<String> {
    spri_catalog::pipe_standards(standard.label())
        .into_iter()
        .map(|standard| standard.label.to_string())
        .collect()
}

/// Catalog variant id a new pipe starts with: the first variant of the
/// project's selected pipe standard (`ProjectHeader::pipe_standard`).
///
/// This is the one source for the default series: the pipe
/// stamp stores the id, never the dialog label. `None` when the stored
/// standard is not in the catalog; the apply path then reports it rather than
/// silently using a different table.
pub fn default_pipe_series_id(header: &ProjectHeader) -> Option<String> {
    spri_catalog::pipe_standard_variants(&header.standard, &header.pipe_standard)
        .first()
        .map(|variant| variant.id.to_string())
}

/// Dialog index of the stored pipe standard.
fn pipe_standard_index(current: &str, standard: Standard) -> usize {
    pipe_standard_options(standard)
        .iter()
        .position(|label| label.eq_ignore_ascii_case(current.trim()))
        .unwrap_or(0)
}

/// Uppercase, alphanumeric-only hazard key (`OH 2` → `OH2`, `HC-1` → `HC1`),
/// computed the same way as `spri-design`'s matcher.
fn hazard_key(text: &str) -> String {
    text.to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// Hazard choices for the dialog: every class of every supported standard,
/// labelled with its standard. An older class that is in no table
/// is kept as the first entry so opening/submitting the dialog does not
/// silently change it.
fn hazard_choices(current: &str) -> Vec<(String, String)> {
    let mut choices = Vec::new();
    let mut found = false;
    for standard in Standard::ALL {
        for class in standard.hazard_classes() {
            if hazard_key(class) == hazard_key(current) {
                found = true;
            }
            choices.push((format!("{} · {class}", standard.label()), class.to_string()));
        }
    }
    // Storage hazard entries: documentation-only for now, no
    // automatic K/pressure/flow lookup yet. The class text is stored verbatim
    // in the project header and printed in report/results.
    for class in [
        "NFPA 13 – CMDA",
        "NFPA 13 – CMSA",
        "NFPA 13 – ESFR",
        "FM DS 8-9",
        "VdS CEA 4001 HHS4 K7",
        "VdS CEA 4001 ESFR",
    ] {
        if hazard_key(class) == hazard_key(current) {
            found = true;
        }
        choices.push((class.to_string(), class.to_string()));
    }
    if !current.trim().is_empty() && !found {
        choices.insert(
            0,
            (
                tf("dialog.current_not_in_a_table", &[("current", &current)]),
                current.to_string(),
            ),
        );
    }
    choices
}

/// Position of `current` in [`hazard_choices`].
fn hazard_choice_index(choices: &[(String, String)], current: &str) -> usize {
    choices
        .iter()
        .position(|(_, class)| hazard_key(class) == hazard_key(current))
        .unwrap_or(0)
}

/// Table defaults for a hazard class, if the class belongs to a supported
/// standard's table. Used to pre-fill density/area/duration/hose when the
/// user changes the class; explicit user edits still win on the
/// next submit because the class then no longer changes.
fn hazard_table_basis(
    settings: &PluginSettings,
    hazard_class: &str,
) -> Option<spri_design::DesignBasis> {
    let standard = Standard::ALL.into_iter().find(|standard| {
        standard
            .hazard_classes()
            .iter()
            .any(|class| hazard_key(class) == hazard_key(hazard_class))
    })?;
    let mut project = spri_model::Project::new();
    project.header.standard = standard.label().to_string();
    project.header.hazard_class = hazard_class.to_string();
    project.header.design_density_mm_min = 0.0;
    project.header.design_area_m2 = 0.0;
    project.header.design_duration_min = 0.0;
    project.header.hose_allowance_l_min = 0.0;
    if let Ok(value) = serde_json::to_value(settings) {
        project
            .legacy
            .insert(crate::setup::SETTINGS_KEY.to_string(), value);
    }
    spri_design::basis::design_basis(standard.design_standard(), &project).ok()
}

/// Build step 1 of `SPRI_PROJECT`: the project header and the standard/system
/// choice.
///
/// The form is deliberately short and two-column. The host renders a plugin
/// dialog as one unscrollable `column!`
/// (`OpenCADStudio/src/ui/window/plugin_dialog.rs`, `view`) and sizes its own
/// window from the measured content
/// (`OpenCADStudio/src/app/tool_windows.rs:849-851`); a single 30-row form was
/// taller than the screen and the empty frame was all that stayed visible. The
/// design basis is collected by [`design_basis_dialog`] as step 2.
pub fn project_dialog(current: &ProjectHeader, settings: &PluginSettings) -> DialogDef {
    let hazards = hazard_choices(&current.hazard_class);
    let hazard_index = hazard_choice_index(&hazards, &current.hazard_class);
    DialogDef::new(t("dialog.project_data"))
        .width(PROJECT_DIALOG_WIDTH)
        .submit_label(t("common.next"))
        .cancel_label(t("common.cancel"))
        .with_control(section(t("dialog.project")))
        .with_row(pair(
            text_control(
                "project_number",
                t("dialog.project_number"),
                &current.project_number,
            ),
            text_control("operator", t("dialog.operator"), &current.operator),
        ))
        .with_row(pair(
            text_control("street", t("dialog.street"), &current.street),
            text_control("city", t("dialog.city"), &current.city),
        ))
        .with_row(pair(
            text_control("object_name", t("dialog.object"), &current.object_name),
            text_control(
                "building_name",
                t("dialog.building"),
                &current.building_name,
            ),
        ))
        .with_row(pair(
            text_control("date", t("dialog.date"), &current.date),
            text_control("clerk", t("dialog.clerk"), &current.clerk),
        ))
        .with_control(section(t("dialog.standard_and_system")))
        .with_row(pair(
            choice_control(
                "standard",
                t("dialog.standard"),
                Standard::ALL
                    .iter()
                    .map(|s| s.label().to_string())
                    .collect(),
                settings.standard.index(),
            ),
            choice_control(
                "system",
                t("dialog.system"),
                SystemType::ALL
                    .iter()
                    .map(|s| s.label().to_string())
                    .collect(),
                settings.system.index(),
            ),
        ))
        .with_row(pair(
            DialogControl::Checkbox {
                id: "foam_enabled".to_string(),
                label: t("dialog.foam_system").to_string(),
                default: current.foam_enabled,
            },
            choice_control(
                "calculation_mode",
                t("dialog.calculation_method"),
                CalculationMode::ALL
                    .iter()
                    .map(|mode| t(mode.label_key()).to_string())
                    .collect(),
                settings.calculation_mode.index(),
            ),
        ))
        .with_row(pair(
            choice_control(
                "hazard_class",
                t("dialog.hazard_class"),
                hazards.into_iter().map(|(label, _)| label).collect(),
                hazard_index,
            ),
            choice_control(
                "pipe_standard",
                t("dialog.pipe_standard"),
                pipe_standard_options(settings.standard),
                pipe_standard_index(&current.pipe_standard, settings.standard),
            ),
        ))
        .with_row(pair(
            choice_control(
                "units",
                t("dialog.units"),
                Units::ALL.iter().map(|u| u.label().to_string()).collect(),
                settings.units.index(),
            ),
            choice_control(
                "equivalent_table",
                t("dialog.equivalent_table"),
                crate::features::aequival_manager::project_table_option_labels(),
                0,
            ),
        ))
}

/// Whether `hazard_class` is one of the storage hazard entries.
pub fn is_storage_hazard(hazard_class: &str) -> bool {
    [
        "NFPA 13 \u{2013} CMDA",
        "NFPA 13 \u{2013} CMSA",
        "NFPA 13 \u{2013} ESFR",
        "FM DS 8-9",
        "VdS CEA 4001 HHS4 K7",
        "VdS CEA 4001 ESFR",
    ]
    .iter()
    .any(|entry| hazard_key(entry) == hazard_key(hazard_class))
}

/// Commodity classes of a storage hazard.
pub fn storage_commodity_classes(settings: &PluginSettings) -> Vec<String> {
    let prefix = if settings.standard == Standard::Vds {
        "Klasse"
    } else {
        "Class"
    };
    [1, 2, 3, 4]
        .into_iter()
        .map(|n| format!("{prefix} {n}"))
        .chain(["CUP", "CEP", "UUP", "UEP"].map(str::to_string))
        .collect()
}

/// Storage-type list per standard.
pub fn storage_type_choices(settings: &PluginSettings) -> Vec<String> {
    match settings.standard {
        Standard::Vds => ["ST1", "ST2", "ST3", "ST4"].map(str::to_string).to_vec(),
        Standard::Nfpa | Standard::Fm => [
            "High-piled",
            "Low-piled",
            "Solid-piled",
            "Palletized",
            "Single-row rack",
            "Double-row rack",
            "Multi-row rack",
            "Back-to-back shelving",
            "Shelving",
            "Bin-box",
        ]
        .map(str::to_string)
        .to_vec(),
    }
}

/// Storage follow-up dialog, chained between the project data and the design
/// basis when a storage hazard is chosen.
///
/// The fields are documentation for now: no K-factor/pressure/flow lookup is
/// derived from them yet, but they are stored and printed in the report and
/// results window.
pub fn storage_dialog(current: &ProjectHeader, settings: &PluginSettings) -> DialogDef {
    let units = settings.units;
    let commodity = storage_commodity_classes(settings);
    let commodity_index = commodity
        .iter()
        .position(|value| value.eq_ignore_ascii_case(&current.storage_class))
        .unwrap_or(0);
    let types = storage_type_choices(settings);
    let type_index = types
        .iter()
        .position(|value| value.eq_ignore_ascii_case(&current.storage_type))
        .unwrap_or(0);
    DialogDef::new(t("dialog.storage_data"))
        .width(PROJECT_DIALOG_WIDTH)
        .submit_label(t("common.next"))
        .cancel_label(t("common.cancel"))
        .with_control(section(t("dialog.storage_hazard")))
        .with_control(choice_control(
            "storage_commodity",
            t("dialog.storage_commodity_class"),
            commodity,
            commodity_index,
        ))
        .with_control(choice_control(
            "storage_kind",
            t("dialog.storage_type"),
            types,
            type_index,
        ))
        .with_row(pair(
            unit_number_control(
                units,
                Quantity::Length,
                "storage_ceiling_height_m",
                unit_label("dialog.storage_ceiling_height_m", units, Quantity::Length),
                current.storage_ceiling_height_m,
                Some(0.0),
            ),
            unit_number_control(
                units,
                Quantity::Length,
                "storage_height_m",
                unit_label("dialog.storage_height_m", units, Quantity::Length),
                current.storage_height_m,
                Some(0.0),
            ),
        ))
}

/// Apply the storage dialog to a copy of the header/settings.
pub fn parse_storage_submitted(
    values: &HashMap<String, DialogValue>,
    current: &ProjectHeader,
    settings: &PluginSettings,
) -> (ProjectHeader, PluginSettings) {
    let mut header = current.clone();
    if let Some(index) = choice(values, "storage_commodity") {
        if let Some(value) = storage_commodity_classes(settings).get(index) {
            header.storage_class = value.clone();
        }
    }
    if let Some(index) = choice(values, "storage_kind") {
        if let Some(value) = storage_type_choices(settings).get(index) {
            header.storage_type = value.clone();
        }
    }
    if let Some(value) = number_si(
        values,
        "storage_ceiling_height_m",
        settings.units,
        Quantity::Length,
    ) {
        header.storage_ceiling_height_m = value.max(0.0);
    }
    if let Some(value) = number_si(values, "storage_height_m", settings.units, Quantity::Length) {
        header.storage_height_m = value.max(0.0);
    }
    (header, settings.clone())
}

/// Build the project-extras step of `SPRI_PROJECT` between the project data and
/// the design basis: active design area, hydrant allowance,
/// start pages and deluge data.
pub fn project_extras_dialog(current: &ProjectHeader, settings: &PluginSettings) -> DialogDef {
    let units = settings.units;
    let favourability = [
        AreaFavourability::MostFavourable,
        AreaFavourability::LeastFavourable,
    ]
    .iter()
    .map(|value| t(value.label_key()).to_string())
    .collect();
    let mut dialog = DialogDef::new(t("dialog.project_extras"))
        .width(PROJECT_DIALOG_WIDTH)
        .submit_label(t("common.next"))
        .cancel_label(t("common.cancel"))
        .with_control(section(t("dialog.design_area")))
        .with_row(pair(
            choice_control(
                "active_area_favourability",
                t("dialog.active_area"),
                favourability,
                match current.active_area_favourability {
                    AreaFavourability::MostFavourable => 0,
                    AreaFavourability::LeastFavourable => 1,
                },
            ),
            text_control(
                "active_area_number",
                t("dialog.active_area_number"),
                &current.active_area_number,
            ),
        ))
        .with_control(section(t("dialog.hydrant_allowance")))
        .with_row(pair(
            text_control(
                "hydrant_pipe_number",
                t("dialog.hydrant_pipe_number"),
                &current.hydrant_pipe_number,
            ),
            text_control(
                "hydrant_sprinkler_number",
                t("dialog.hydrant_sprinkler_number"),
                &current.hydrant_sprinkler_number,
            ),
        ))
        .with_row(pair(
            unit_number_control(
                units,
                Quantity::Flow,
                "hydrant_water_l_min",
                unit_label("dialog.hydrant_water_l_min", units, Quantity::Flow),
                current.hydrant_water_l_min,
                Some(0.0),
            ),
            number_control(
                "results_start_page",
                t("dialog.results_start_page"),
                f64::from(current.results_start_page.max(1)),
                Some(1.0),
            ),
        ))
        .with_row(pair(
            number_control(
                "pipe_list_start_page",
                t("dialog.pipe_list_start_page"),
                f64::from(current.pipe_list_start_page.max(1)),
                Some(1.0),
            ),
            text_control(
                "deluge_description",
                t("dialog.deluge_description"),
                &current.deluge_description,
            ),
        ));
    dialog = dialog.with_control(DialogControl::Checkbox {
        id: "untested_methods_accepted".to_string(),
        label: t("dialog.untested_methods_accepted").to_string(),
        default: current.untested_methods_accepted,
    });
    if settings.system == SystemType::Deluge {
        dialog = dialog.with_control(text_control(
            "deluge_size",
            t("dialog.deluge_size"),
            &current.deluge_size,
        ));
    }
    dialog
}

/// Apply the project-extras step to a copy of the header/settings.
pub fn parse_extras_submitted(
    values: &HashMap<String, DialogValue>,
    current: &ProjectHeader,
    settings: &PluginSettings,
) -> (ProjectHeader, PluginSettings) {
    let mut header = current.clone();
    if let Some(accepted) = flag(values, "untested_methods_accepted") {
        header.untested_methods_accepted = accepted;
    }
    if let Some(index) = choice(values, "active_area_favourability") {
        header.active_area_favourability = if index == 0 {
            AreaFavourability::MostFavourable
        } else {
            AreaFavourability::LeastFavourable
        };
    }
    if let Some(value) = text(values, "active_area_number") {
        header.active_area_number = value;
    }
    if let Some(value) = text(values, "hydrant_pipe_number") {
        header.hydrant_pipe_number = value;
    }
    if let Some(value) = text(values, "hydrant_sprinkler_number") {
        header.hydrant_sprinkler_number = value;
    }
    if let Some(value) = number_si(
        values,
        "hydrant_water_l_min",
        settings.units,
        Quantity::Flow,
    ) {
        header.hydrant_water_l_min = value.max(0.0);
    }
    if let Some(value) = number(values, "results_start_page") {
        header.results_start_page = start_page(value);
    }
    if let Some(value) = number(values, "pipe_list_start_page") {
        header.pipe_list_start_page = start_page(value);
    }
    if let Some(value) = text(values, "deluge_description") {
        header.deluge_description = value;
    }
    if let Some(value) = text(values, "deluge_size") {
        header.deluge_size = value;
    }
    (header, settings.clone())
}

/// Build the dry-system step of `SPRI_PROJECT` (dry and pre-action systems):
/// valve model, supervisory air pressure and accelerator for the
/// water-delivery-time calculation.
pub fn dry_dialog(_current: &ProjectHeader, settings: &PluginSettings) -> DialogDef {
    let units = settings.units;
    DialogDef::new(t("dialog.dry_system"))
        .width(PROJECT_DIALOG_WIDTH)
        .submit_label(t("common.next"))
        .cancel_label(t("common.cancel"))
        .with_control(section(t("dialog.dry_system_note")))
        .with_row(pair(
            choice_control(
                "dry_valve",
                t("dialog.dry_valve_model"),
                crate::features::dry_valves::DryValve::ALL
                    .iter()
                    .map(|valve| valve.label().to_string())
                    .collect(),
                settings.dry_valve.index(),
            ),
            DialogControl::Checkbox {
                id: "dry_air_auto".to_string(),
                label: t("dialog.dry_air_from_valve").to_string(),
                default: settings.dry_air_auto,
            },
        ))
        .with_row(pair(
            unit_number_control(
                units,
                Quantity::Pressure,
                "dry_air_gauge_bar",
                unit_label(
                    "dialog.dry_system_air_pressure_bar",
                    units,
                    Quantity::Pressure,
                ),
                settings.dry_air_gauge_bar,
                Some(DRY_AIR_MIN_BAR),
            ),
            DialogControl::Checkbox {
                id: "dry_accelerator".to_string(),
                label: t("dialog.dry_valve_with_accelerator_quick").to_string(),
                default: settings.dry_accelerator,
            },
        ))
        .with_row(pair(
            choice_control(
                "dry_accelerator_method",
                t("dialog.dry_accelerator_method"),
                crate::features::dry_valves::AcceleratorMethod::ALL
                    .iter()
                    .map(|method| method.label().to_string())
                    .collect(),
                settings.dry_accelerator_method.index(),
            ),
            number_control(
                "dry_accelerator_time_s",
                t("dialog.dry_accelerator_time_s"),
                settings.dry_accelerator_time_s,
                Some(0.0),
            ),
        ))
        .with_row(pair(
            unit_number_control(
                units,
                Quantity::Pressure,
                "dry_accelerator_drop_bar",
                unit_label("dialog.dry_accelerator_drop_bar", units, Quantity::Pressure),
                settings.dry_accelerator_drop_bar,
                Some(0.0),
            ),
            number_control(
                "dry_accelerator_delay_s",
                t("dialog.dry_accelerator_delay_s"),
                settings.dry_accelerator_delay_s,
                Some(0.0),
            ),
        ))
}

/// Copy the dry-system values of a submitted page into `next`.
fn apply_dry_values(
    values: &HashMap<String, DialogValue>,
    units: Units,
    next: &mut PluginSettings,
) {
    if let Some(index) = choice(values, "dry_valve") {
        next.dry_valve = crate::features::dry_valves::DryValve::from_index(index);
    }
    if let Some(value) = flag(values, "dry_air_auto") {
        next.dry_air_auto = value;
    }
    if let Some(value) = number_si(values, "dry_air_gauge_bar", units, Quantity::Pressure) {
        next.dry_air_gauge_bar = value;
    }
    if let Some(value) = flag(values, "dry_accelerator") {
        next.dry_accelerator = value;
    }
    if let Some(index) = choice(values, "dry_accelerator_method") {
        next.dry_accelerator_method =
            crate::features::dry_valves::AcceleratorMethod::from_index(index);
    }
    if let Some(value) = number_si(
        values,
        "dry_accelerator_drop_bar",
        units,
        Quantity::Pressure,
    ) {
        next.dry_accelerator_drop_bar = value;
    }
    if let Some(value) = number(values, "dry_accelerator_delay_s") {
        next.dry_accelerator_delay_s = value;
    }
    if let Some(value) = number(values, "dry_accelerator_time_s") {
        next.dry_accelerator_time_s = value;
    }
}

/// Apply the dry-system step; only its own values are validated.
pub fn parse_dry_submitted(
    values: &HashMap<String, DialogValue>,
    current: &ProjectHeader,
    settings: &PluginSettings,
) -> Result<(ProjectHeader, PluginSettings), Vec<ValidationError>> {
    let mut next = settings.clone();
    apply_dry_values(values, settings.units, &mut next);
    let errors: Vec<ValidationError> = validate(current, &next)
        .err()
        .unwrap_or_default()
        .into_iter()
        .filter(|error| {
            matches!(
                error,
                ValidationError::DryAirPressure { .. } | ValidationError::DryAccelerator
            )
        })
        .collect();
    if errors.is_empty() {
        Ok((current.clone(), next))
    } else {
        Err(errors)
    }
}

/// Build the cover-sheet step of `SPRI_PROJECT` after the design-area/extras
/// step: the four three-line header blocks, the project-management text
/// of the printed cover,
/// the installer/operator company pickers, floor and cover area number.
///
/// The pickers **copy** a company's lines into the project; the cover reads
/// only the project copy, never the library. The
/// günstigste/ungünstigste tick boxes print the active-area choice from the
/// extras step (one source per figure).
pub fn cover_dialog(current: &ProjectHeader, settings: &PluginSettings) -> DialogDef {
    let companies = company_catalog::load_user_catalog();
    cover_dialog_with(current, settings, &companies.companies)
}

/// [`cover_dialog`] with an explicit company library (tests avoid `$HOME`).
pub fn cover_dialog_with(
    current: &ProjectHeader,
    _settings: &PluginSettings,
    companies: &[Company],
) -> DialogDef {
    let line_label = |block: &str, n: usize| {
        tf(
            "dialog.header_line",
            &[("block", &block), ("n", &n.to_string())],
        )
    };
    let installer_label = t("dialog.installer");
    let operator_label = t("dialog.operator");
    let building_label = t("dialog.building");
    let project_number_label = t("dialog.project_number");
    let building = current.building_lines();
    let project_number = current.project_number_lines();
    let installer = current.installer_lines();
    let operator = current.operator_lines();
    let mut installer_options = vec![t("dialog.company_none").to_string()];
    installer_options.extend(companies.iter().map(Company::label));
    let mut operator_options = vec![t("dialog.company_none").to_string()];
    operator_options.extend(companies.iter().map(Company::label));

    DialogDef::new(t("dialog.cover_data"))
        .width(PROJECT_DIALOG_WIDTH)
        .submit_label(t("common.next"))
        .cancel_label(t("common.cancel"))
        .with_control(section(t("dialog.header_blocks")))
        .with_row(pair(
            text_control(
                "installer_name",
                &line_label(installer_label, 1),
                installer[0],
            ),
            text_control(
                "installer_street",
                &line_label(installer_label, 2),
                installer[1],
            ),
        ))
        .with_row(pair(
            text_control(
                "installer_city",
                &line_label(installer_label, 3),
                installer[2],
            ),
            choice_control(
                "installer_company",
                t("dialog.company_from_library"),
                installer_options,
                company_choice_index(companies, &current.installer_company_id),
            ),
        ))
        .with_row(pair(
            text_control("operator", &line_label(operator_label, 1), operator[0]),
            text_control("street", &line_label(operator_label, 2), operator[1]),
        ))
        .with_row(pair(
            text_control("city", &line_label(operator_label, 3), operator[2]),
            choice_control(
                "operator_company",
                t("dialog.company_from_library"),
                operator_options,
                company_choice_index(companies, &current.operator_company_id),
            ),
        ))
        .with_row(pair(
            text_control("building_name", &line_label(building_label, 1), building[0]),
            text_control(
                "building_line2",
                &line_label(building_label, 2),
                building[1],
            ),
        ))
        .with_row(pair(
            text_control(
                "building_line3",
                &line_label(building_label, 3),
                building[2],
            ),
            text_control(
                "project_number",
                &line_label(project_number_label, 1),
                project_number[0],
            ),
        ))
        .with_row(pair(
            text_control(
                "project_number_line2",
                &line_label(project_number_label, 2),
                project_number[1],
            ),
            text_control(
                "project_number_line3",
                &line_label(project_number_label, 3),
                project_number[2],
            ),
        ))
        .with_row(pair(
            text_control(
                "project_management",
                t("dialog.project_management"),
                &current.project_management,
            ),
            text_control(
                "report_floor",
                t("dialog.report_floor"),
                &current.report_floor,
            ),
        ))
        .with_control(text_control(
            "report_area_number",
            t("dialog.report_area_number"),
            &current.report_area_number,
        ))
}

/// Dialog index of the selected company: 0 = typed lines, `n+1` = record.
fn company_choice_index(companies: &[Company], id: &str) -> usize {
    if id.is_empty() {
        return 0;
    }
    companies
        .iter()
        .position(|company| company.id == id)
        .map_or(0, |index| index + 1)
}

/// Apply the cover-sheet step to a copy of the header.
pub fn parse_cover_submitted(
    values: &HashMap<String, DialogValue>,
    current: &ProjectHeader,
) -> ProjectHeader {
    let companies = company_catalog::load_user_catalog();
    parse_cover_submitted_with(values, current, &companies.companies)
}

/// [`parse_cover_submitted`] with an explicit company library.
///
/// A chosen company overwrites its block's lines and stores the source id/name;
/// `0` keeps the typed lines. The project copy is the cover's only source.
pub fn parse_cover_submitted_with(
    values: &HashMap<String, DialogValue>,
    current: &ProjectHeader,
    companies: &[Company],
) -> ProjectHeader {
    let mut header = current.clone();
    header.set_installer_lines(block_from_values(
        values,
        ["installer_name", "installer_street", "installer_city"],
        current.installer_lines(),
    ));
    header.set_operator_lines(block_from_values(
        values,
        ["operator", "street", "city"],
        current.operator_lines(),
    ));
    header.set_building_lines(block_from_values(
        values,
        ["building_name", "building_line2", "building_line3"],
        current.building_lines(),
    ));
    header.set_project_number_lines(block_from_values(
        values,
        [
            "project_number",
            "project_number_line2",
            "project_number_line3",
        ],
        current.project_number_lines(),
    ));
    if let Some(value) = text(values, "project_management") {
        header.project_management = value;
    }
    if let Some(value) = text(values, "report_floor") {
        header.report_floor = value;
    }
    if let Some(value) = text(values, "report_area_number") {
        header.report_area_number = value;
    }
    if let Some(index) = choice(values, "installer_company") {
        if let Some(company) = index.checked_sub(1).and_then(|i| companies.get(i)) {
            header.set_installer_lines(company.lines().map(str::to_string));
            header.installer_company_id = company.id.clone();
            header.installer_company_name = company.name.clone();
        }
    }
    if let Some(index) = choice(values, "operator_company") {
        if let Some(company) = index.checked_sub(1).and_then(|i| companies.get(i)) {
            header.set_operator_lines(company.lines().map(str::to_string));
            header.operator_company_id = company.id.clone();
            header.operator_company_name = company.name.clone();
        }
    }
    header
}

/// One three-line block from a submitted dialog: missing controls keep the
/// current lines.
fn block_from_values(
    values: &HashMap<String, DialogValue>,
    ids: [&str; 3],
    current: [&str; 3],
) -> [String; 3] {
    let mut block = current.map(str::to_string);
    for (line, id) in block.iter_mut().zip(ids) {
        if let Some(value) = text(values, id) {
            *line = value;
        }
    }
    block
}

/// A validated, rounded 1-based start page; non-finite input keeps page 1.
fn start_page(value: f64) -> i32 {
    if !value.is_finite() {
        return 1;
    }
    value.round().max(1.0) as i32
}

/// Build step 2 of `SPRI_PROJECT`: design criteria, fluid and the velocity
/// warning. Kept to nine rows for the same host-layout reason as
/// [`project_dialog`].
pub fn design_basis_dialog(current: &ProjectHeader, settings: &PluginSettings) -> DialogDef {
    let units = settings.units;
    DialogDef::new(t("dialog.design_basis"))
        .width(PROJECT_DIALOG_WIDTH)
        .submit_label(t("common.ok"))
        .cancel_label(t("common.cancel"))
        .with_row(pair(
            unit_number_control(
                units,
                Quantity::Density,
                "design_density_mm_min",
                unit_label("dialog.design_density_mm_min", units, Quantity::Density),
                current.design_density_mm_min,
                Some(0.0),
            ),
            unit_number_control(
                units,
                Quantity::Area,
                "design_area_m2",
                unit_label("dialog.design_area_m", units, Quantity::Area),
                current.design_area_m2,
                Some(0.0),
            ),
        ))
        .with_row(pair(
            number_control(
                "design_duration_min",
                t("dialog.discharge_duration_min"),
                current.design_duration_min,
                Some(0.0),
            ),
            unit_number_control(
                units,
                Quantity::Flow,
                "hose_allowance_l_min",
                unit_label("dialog.hose_allowance_l_min", units, Quantity::Flow),
                current.hose_allowance_l_min,
                Some(0.0),
            ),
        ))
        .with_row(pair(
            text_control(
                "storage_type",
                t("dialog.storage_type"),
                &current.storage_type,
            ),
            text_control(
                "storage_class",
                t("dialog.storage_class_bg"),
                &current.storage_class,
            ),
        ))
        .with_row(pair(
            choice_control(
                "friction_method",
                t("dialog.friction_law"),
                FRICTION_METHODS
                    .iter()
                    .map(|(_, label)| t(label).to_string())
                    .collect(),
                FRICTION_METHODS
                    .iter()
                    .position(|(method, _)| *method == current.friction_method)
                    .unwrap_or(0),
            ),
            number_control(
                "c_value_default",
                t("dialog.default_c_factor_hazen_williams"),
                current.c_value_default,
                Some(0.0),
            ),
        ))
        .with_row(pair(
            unit_number_control(
                units,
                Quantity::Diameter,
                "default_roughness_mm",
                unit_label("dialog.pipe_roughness_darcy_mm", units, Quantity::Diameter),
                current.effective_default_roughness().mm(),
                Some(0.0),
            ),
            choice_control(
                "fluid_preset",
                t("dialog.fluid"),
                FLUID_PRESETS
                    .iter()
                    .map(|preset| preset.name.to_string())
                    .chain(std::iter::once(custom_fluid_label().to_string()))
                    .collect(),
                fluid_preset_index(current),
            ),
        ))
        .with_row(pair(
            number_control(
                "fluid_density_kg_m3",
                t("dialog.density_custom_fluid_kg_m"),
                current.fluid_density.kg_m3(),
                Some(0.0),
            ),
            number_control(
                "fluid_viscosity_mm2_s",
                t("dialog.kinematic_viscosity_custom_fluid_mm"),
                shown_viscosity(current.fluid_viscosity.mm2_s()),
                Some(0.0),
            ),
        ))
        .with_row(pair(
            choice_control(
                "premix",
                t("dialog.foam_premix"),
                premix_options(),
                premix_choice_index(current),
            ),
            choice_control(
                "price_sprinkler_fitting",
                t("dialog.price_the_fitting_at_the_sprinkler"),
                spri_geom::SprinklerTee::ALL
                    .iter()
                    .map(|setting| t(sprinkler_tee_label_key(*setting)).to_string())
                    .collect(),
                settings.price_sprinkler_fitting.index(),
            ),
        ))
        .with_row(pair(
            DialogControl::Checkbox {
                id: "velocity_limit_from_standard".to_string(),
                label: t("dialog.use_the_standard_s_default").to_string(),
                default: settings.velocity_limit_from_standard,
            },
            unit_number_control(
                units,
                Quantity::Velocity,
                "velocity_limit_m_s",
                unit_label(
                    "dialog.velocity_warning_limit_m_s_2",
                    units,
                    Quantity::Velocity,
                ),
                settings.velocity_limit_m_s,
                Some(0.0),
            ),
        ))
        .with_row(pair(
            unit_number_control(
                units,
                Quantity::Length,
                "reducer_equivalent_length_m",
                unit_label(
                    "dialog.reducer_equivalent_length_m",
                    units,
                    Quantity::Length,
                ),
                current.reducer_equivalent_length_m,
                Some(0.0),
            ),
            unit_number_control(
                units,
                Quantity::Flow,
                "limit_flow_l_min",
                unit_label("dialog.limit_flow_l_min", units, Quantity::Flow),
                current.limit_flow_l_min,
                Some(0.0),
            ),
        ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn system_type_anlagenart_is_the_inverse_of_the_model_slug_table() {
        // One table (`spri_model::anlagenart`); the dialog's index must map
        // back to the same system type, or a DAT import would flip the type.
        let legacy_foam = [super::SystemType::Foam];
        for system in super::SystemType::ALL.into_iter().chain(legacy_foam) {
            let slug = spri_model::system_type_slug_from_anlagenart(system.anlagenart());
            let back: super::SystemType =
                serde_json::from_value(serde_json::json!(slug)).expect("known slug");
            assert_eq!(back, system, "{system:?} -> {slug}");
        }
    }

    use super::*;

    /// An imported drawing has no hazard class and no design basis (all 0): the project window
    /// must still save, or nothing typed in it is ever kept.
    #[test]
    fn an_unset_design_basis_does_not_block_saving() {
        let mut header = ProjectHeader {
            design_density_mm_min: 0.0,
            design_area_m2: 0.0,
            design_duration_min: 0.0,
            hazard_class: String::new(),
            ..ProjectHeader::default()
        };
        let errors = validate(&header, &PluginSettings::default())
            .err()
            .unwrap_or_default();
        assert!(
            !errors.iter().any(|error| matches!(
                error,
                ValidationError::DesignDensity { .. }
                    | ValidationError::DesignArea { .. }
                    | ValidationError::DesignDuration { .. }
            )),
            "{errors:?}"
        );
        header.design_area_m2 = -1.0;
        assert!(validate(&header, &PluginSettings::default()).is_err());
    }

    #[test]
    fn validation_texts_quote_limits_in_display_units() {
        // The unit follows the session units (metric in unit tests).
        let text = ValidationError::DesignArea { value: -5.0 }.to_string();
        assert!(
            text.contains("-5 m²") && text.contains("must not be negative"),
            "{text}"
        );
        let text = ValidationError::VelocityTooHigh { value: 120.0 }.to_string();
        assert!(
            text.contains("120 m/s") && text.contains("max 100 m/s"),
            "{text}"
        );
        let text = ValidationError::DryAirPressure { value: 25.0 }.to_string();
        assert!(text.contains("between 0.1 bar and 10 bar"), "{text}");
        // The same limits in US units.
        use crate::units::{shown_in, Quantity};
        assert_eq!(
            shown_in(Units::Us, Quantity::Velocity, 100.0),
            "328.084 ft/s"
        );
        assert_eq!(shown_in(Units::Us, Quantity::Pressure, 20.0), "290.075 psi");
        assert_eq!(shown_in(Units::Us, Quantity::Area, 0.0), "0 ft²");
    }

    #[test]
    fn premix_selection_reaches_the_header_as_power_law() {
        // The first foam concentrate in the picker (after "none" and water).
        let index = crate::features::premix_manager::all_fluids()
            .iter()
            .position(|fluid| fluid.id >= spri_catalog::open_premix::OPEN_PREMIX_ID_BASE)
            .expect("an open foam product")
            + 1;
        let mut values = HashMap::new();
        values.insert(
            "premix".to_string(),
            DialogValue::Choice {
                index,
                text: String::new(),
            },
        );
        values.insert("foam_enabled".to_string(), DialogValue::Bool(true));
        let (next, settings) =
            parse_submitted(&values, &header(), &PluginSettings::default()).expect("valid");
        assert_eq!(next.friction_method, FrictionMethod::PowerLaw);
        assert!(next.foam_enabled, "foam checkbox drives the foam system");
        assert_eq!(settings.system, SystemType::Wet);
        let premix = next
            .foam
            .as_ref()
            .and_then(|foam| foam.premix.as_ref())
            .expect("premix stored");
        assert!(premix.id >= spri_catalog::open_premix::OPEN_PREMIX_ID_BASE);
        assert!(premix.flow_index_n > 0.0 && premix.flow_index_n <= 1.0);
        assert_eq!(next.fluid_name, premix.name);
    }

    #[test]
    fn power_law_method_from_a_dat_file_survives_the_dialog_chain() {
        // A `Method = 2` file must keep its power-law
        // method through the project/design-basis dialogs. The header is built
        // exactly as the DAT importer builds it (typed method + a premix id).
        let mut current = header();
        current.set_dat_method(2);
        let foam_id = spri_catalog::premix::shipped_premix_fluids()
            .iter()
            .map(|fluid| fluid.id)
            .find(|id| *id >= spri_catalog::open_premix::OPEN_PREMIX_ID_BASE)
            .expect("an open foam product");
        let premix = spri_catalog::premix::premix_reference(
            foam_id,
            spri_model::NonNewtonianCorrection::None,
        )
        .expect("open premix")
        .expect("premix fit");
        current.foam_enabled = true;
        current.foam = Some(spri_model::FoamData {
            premix: Some(premix),
            ..spri_model::FoamData::default()
        });
        let settings = PluginSettings::default();

        let mut map = submitted(&current, &settings);
        map.insert(
            "friction_method".to_string(),
            DialogValue::Choice {
                index: 2,
                text: String::new(),
            },
        );
        map.insert("foam_enabled".to_string(), DialogValue::Bool(true));

        let (next, _) = parse_submitted(&map, &current, &settings).expect("dialogs accept");
        assert_eq!(next.dat_method(), 2, "power law must not collapse to 1/0");
        assert_eq!(next.friction_method, FrictionMethod::PowerLaw);
        assert!(next.foam_enabled);
    }

    #[test]
    fn empty_optional_fields_still_save_with_defaults() {
        let current = header();
        let settings = PluginSettings::default();
        let mut values = submitted(&current, &settings);
        for id in [
            "project_number",
            "operator",
            "street",
            "city",
            "object_name",
            "building_name",
            "date",
            "clerk",
            "storage_type",
            "storage_class",
            "fluid_name",
        ] {
            values.insert(id.to_string(), DialogValue::Text(String::new()));
        }
        let (next, next_settings) =
            parse_submitted(&values, &current, &settings).expect("empty optional fields save");
        assert_eq!(next.project_number, "");
        assert_eq!(next.pipe_standard, current.pipe_standard);
        assert_eq!(next.fluid_name, "Water");
        assert_eq!(next.hazard_class, "OH1");
        // Re-opening the stored values shows the same defaults.
        let dialog = project_dialog(&next, &next_settings);
        assert!(dialog.rows.iter().flat_map(|row| row.controls.iter()).any(
            |control| matches!(control, DialogControl::Choice { id, .. } if id == "pipe_standard")
        ));
    }

    #[test]
    fn storage_hazard_opens_the_storage_dialog_and_stores_its_fields() {
        assert!(is_storage_hazard("NFPA 13 \u{2013} ESFR"));
        assert!(is_storage_hazard("VdS CEA 4001 HHS4 K7"));
        assert!(!is_storage_hazard("OH1"));
        let mut current = header();
        current.hazard_class = "NFPA 13 \u{2013} CMDA".to_string();
        let settings = PluginSettings::default();
        let dialog = storage_dialog(&current, &settings);
        let ids: Vec<&str> = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .filter_map(|control| match control {
                DialogControl::Choice { id, .. }
                | DialogControl::Text { id, .. }
                | DialogControl::Number { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert!(ids.contains(&"storage_commodity"));
        assert!(ids.contains(&"storage_kind"));
        assert!(ids.contains(&"storage_ceiling_height_m"));
        assert!(ids.contains(&"storage_height_m"));

        // VdS uses ST1…ST4, NFPA/FM the storage geometry list.
        let nfpa = PluginSettings {
            standard: Standard::Nfpa,
            ..PluginSettings::default()
        };
        assert_eq!(storage_type_choices(&nfpa).len(), 10);
        let vds = PluginSettings {
            standard: Standard::Vds,
            ..PluginSettings::default()
        };
        assert_eq!(storage_type_choices(&vds), ["ST1", "ST2", "ST3", "ST4"]);

        let mut values = HashMap::new();
        values.insert(
            "storage_commodity".to_string(),
            DialogValue::Choice {
                index: 1,
                text: String::new(),
            },
        );
        values.insert(
            "storage_kind".to_string(),
            DialogValue::Choice {
                index: 2,
                text: String::new(),
            },
        );
        values.insert(
            "storage_ceiling_height_m".to_string(),
            DialogValue::Number(12.5),
        );
        values.insert("storage_height_m".to_string(), DialogValue::Number(9.0));
        let (next, _) = parse_storage_submitted(&values, &current, &nfpa);
        assert_eq!(next.storage_class, "Class 2");
        assert_eq!(next.storage_type, "Solid-piled");
        assert_eq!(next.storage_ceiling_height_m, 12.5);
        assert_eq!(next.storage_height_m, 9.0);
    }

    #[test]
    fn foam_checkbox_and_calculation_method_reach_the_project() {
        let current = header();
        let settings = PluginSettings::default();
        let mut values = submitted(&current, &settings);
        values.insert("foam_enabled".to_string(), DialogValue::Bool(true));
        values.insert(
            "calculation_mode".to_string(),
            DialogValue::Choice {
                index: CalculationMode::WorstSprinkler.index(),
                text: String::new(),
            },
        );
        let (next, next_settings) = parse_submitted(&values, &current, &settings).expect("valid");
        assert!(next.foam_enabled);
        assert_eq!(
            next_settings.calculation_mode,
            CalculationMode::WorstSprinkler
        );

        // Unchecking foam keeps the foam data but switches the power law off.
        let mut back = submitted(&next, &next_settings);
        back.insert("foam_enabled".to_string(), DialogValue::Bool(false));
        let (off, _) = parse_submitted(&back, &next, &next_settings).expect("valid");
        assert!(!off.foam_enabled);
        assert_eq!(off.friction_method, FrictionMethod::HazenWilliams);
    }

    #[test]
    fn power_law_without_premix_is_rejected() {
        let mut values = HashMap::new();
        values.insert(
            "friction_method".to_string(),
            DialogValue::Choice {
                index: 2,
                text: String::new(),
            },
        );
        let errors = parse_submitted(&values, &header(), &PluginSettings::default())
            .expect_err("needs a premix");
        assert!(errors
            .iter()
            .any(|error| matches!(error, ValidationError::PowerLawWithoutPremix)));
    }

    #[test]
    fn darcy_roughness_and_fluid_preset_reach_the_header() {
        let mut values = HashMap::new();
        values.insert(
            "friction_method".to_string(),
            DialogValue::Choice {
                index: 1,
                text: String::new(),
            },
        );
        values.insert(
            "default_roughness_mm".to_string(),
            DialogValue::Number(0.05),
        );
        values.insert(
            "fluid_preset".to_string(),
            DialogValue::Choice {
                index: 2,
                text: String::new(),
            },
        );
        // A typed viscosity is ignored when a preset is chosen.
        values.insert(
            "fluid_viscosity_mm2_s".to_string(),
            DialogValue::Number(9.9),
        );
        let (next, _) =
            parse_submitted(&values, &header(), &PluginSettings::default()).expect("valid");
        assert_eq!(next.friction_method, FrictionMethod::DarcyWeisbach);
        assert!((next.effective_default_roughness().mm() - 0.05).abs() < 1e-12);
        assert_eq!(next.fluid_name, "Water 20 °C");
        assert!((next.fluid_viscosity.mm2_s() - 1.004).abs() < 1e-12);
        assert!((next.fluid_density.kg_m3() - 998.2).abs() < 1e-12);
    }

    fn header() -> ProjectHeader {
        ProjectHeader {
            project_number: "P-42".to_string(),
            operator: "ACME".to_string(),
            object_name: "Warehouse".to_string(),
            building_name: "Hall 1".to_string(),
            date: "2026-11-09".to_string(),
            clerk: "D. Tester".to_string(),
            standard: "VdS CEA 4001".to_string(),
            hazard_class: "OH1".to_string(),
            design_density_mm_min: 5.0,
            design_area_m2: 72.0,
            design_duration_min: 60.0,
            hose_allowance_l_min: 600.0,
            c_value_default: 120.0,
            pipe_standard: "DIN 2448/2458".to_string(),
            fluid_name: "Water".to_string(),
            ..ProjectHeader::with_water_defaults()
        }
    }

    /// Build a full submitted map from a header/settings pair.
    fn submitted(
        header: &ProjectHeader,
        settings: &PluginSettings,
    ) -> HashMap<String, DialogValue> {
        let mut map = HashMap::new();
        let mut put_text = |id: &str, value: &str| {
            map.insert(id.to_string(), DialogValue::Text(value.to_string()));
        };
        put_text("project_number", &header.project_number);
        put_text("operator", &header.operator);
        put_text("street", &header.street);
        put_text("city", &header.city);
        put_text("object_name", &header.object_name);
        put_text("building_name", &header.building_name);
        put_text("date", &header.date);
        put_text("clerk", &header.clerk);
        put_text("hazard_class", &header.hazard_class);
        put_text("pipe_standard", &header.pipe_standard);
        put_text("fluid_name", &header.fluid_name);
        drop(put_text);
        map.insert(
            "c_value_default".to_string(),
            DialogValue::Number(header.c_value_default),
        );
        map.insert(
            "design_density_mm_min".to_string(),
            DialogValue::Number(header.design_density_mm_min),
        );
        map.insert(
            "design_area_m2".to_string(),
            DialogValue::Number(header.design_area_m2),
        );
        map.insert(
            "design_duration_min".to_string(),
            DialogValue::Number(header.design_duration_min),
        );
        map.insert(
            "hose_allowance_l_min".to_string(),
            DialogValue::Number(header.hose_allowance_l_min),
        );
        map.insert(
            "fluid_density_kg_m3".to_string(),
            DialogValue::Number(header.fluid_density.kg_m3()),
        );
        map.insert(
            "fluid_viscosity_mm2_s".to_string(),
            DialogValue::Number(header.fluid_viscosity.mm2_s()),
        );
        map.insert(
            "standard".to_string(),
            DialogValue::Choice {
                index: settings.standard.index(),
                text: settings.standard.label().to_string(),
            },
        );
        map.insert(
            "system".to_string(),
            DialogValue::Choice {
                index: settings.system.index(),
                text: settings.system.label().to_string(),
            },
        );
        map.insert(
            "units".to_string(),
            DialogValue::Choice {
                index: settings.units.index(),
                text: settings.units.label().to_string(),
            },
        );
        map.insert(
            "velocity_limit_from_standard".to_string(),
            DialogValue::Bool(settings.velocity_limit_from_standard),
        );
        map.insert(
            "velocity_limit_m_s".to_string(),
            DialogValue::Number(settings.velocity_limit_m_s),
        );
        map
    }

    #[test]
    fn valid_input_is_accepted_and_round_trips() {
        let current = header();
        let settings = PluginSettings::default();
        let map = submitted(&current, &settings);
        let (next_header, next_settings) =
            parse_submitted(&map, &current, &settings).expect("valid");
        assert_eq!(next_header, current);
        assert_eq!(next_settings, settings);
    }

    #[test]
    fn c_factor_must_be_positive() {
        let current = header();
        let settings = PluginSettings::default();
        let mut map = submitted(&current, &settings);
        map.insert("c_value_default".to_string(), DialogValue::Number(0.0));
        let errors = parse_submitted(&map, &current, &settings).expect_err("must fail");
        assert!(errors.contains(&ValidationError::CFactor { value: 0.0 }));
    }

    #[test]
    fn non_wet_systems_are_accepted() {
        let current = header();
        let settings = PluginSettings::default();
        let mut map = submitted(&current, &settings);
        for system in [
            SystemType::Dry,
            SystemType::Deluge,
            SystemType::PreAction,
            SystemType::Hydrant,
        ] {
            map.insert(
                "system".to_string(),
                DialogValue::Choice {
                    index: system.index(),
                    text: system.label().to_string(),
                },
            );
            let (next_header, next_settings) =
                parse_submitted(&map, &current, &settings).expect("non-wet is valid");
            assert_eq!(next_settings.system, system);
            assert_eq!(next_header.standard, settings.standard.label());
        }
    }

    #[test]
    fn pre_action_uses_the_dry_alarm_valve_column() {
        use spri_model::ValveKind;
        // `Anlagenart` 1/2/3 (dry / quick-opening / pre-action)
        // price the `TAV` → `R_` (DryAlarm) column; only 0/4 stay `N_`.
        assert_eq!(SystemType::Wet.valve_kind(), ValveKind::WetAlarm);
        assert_eq!(SystemType::TailEnd.valve_kind(), ValveKind::WetAlarm);
        assert_eq!(SystemType::Dry.valve_kind(), ValveKind::DryAlarm);
        assert_eq!(SystemType::PreAction.valve_kind(), ValveKind::DryAlarm);
        assert_eq!(SystemType::Deluge.valve_kind(), ValveKind::Deluge);
        assert_eq!(SystemType::Foam.valve_kind(), ValveKind::Deluge);
    }

    #[test]
    fn hydrant_system_has_no_valve_column_and_is_selectable() {
        use spri_model::ValveKind;
        // `Anlagenart` 6 prices the `Ventil` counter at 0.
        assert_eq!(SystemType::Hydrant.valve_kind(), ValveKind::NoColumn);
        // It is a dialog entry and round-trips through its choice index.
        assert!(SystemType::ALL.contains(&SystemType::Hydrant));
        assert_eq!(
            SystemType::from_index(SystemType::Hydrant.index()),
            SystemType::Hydrant
        );
    }

    #[test]
    fn hydrant_system_persists_and_old_records_default_to_wet() {
        let settings = PluginSettings {
            system: SystemType::Hydrant,
            ..PluginSettings::default()
        };
        let json = serde_json::to_string(&settings).expect("serialize settings");
        assert!(json.contains("\"system\":\"hydrant\""), "{json}");
        let back: PluginSettings = serde_json::from_str(&json).expect("deserialize settings");
        assert_eq!(back.system, SystemType::Hydrant);

        // A record written before the variant existed has no `system` key and
        // must keep the migration-safe wet default.
        let old = json.replace("\"system\":\"hydrant\",", "");
        let migrated: PluginSettings = serde_json::from_str(&old).expect("migrate settings");
        assert_eq!(migrated.system, SystemType::Wet);
    }

    #[test]
    fn dry_settings_round_trip_and_are_validated() {
        let current = header();
        let settings = PluginSettings::default();
        let mut map = crate::setup::command::default_values(&dry_dialog(&current, &settings));
        map.insert("dry_accelerator".to_string(), DialogValue::Bool(true));
        map.insert("dry_air_auto".to_string(), DialogValue::Bool(false));
        map.insert("dry_air_gauge_bar".to_string(), DialogValue::Number(2.5));
        map.insert(
            "dry_valve".to_string(),
            DialogValue::Choice {
                index: 2,
                text: String::new(),
            },
        );
        map.insert(
            "dry_accelerator_method".to_string(),
            DialogValue::Choice {
                index: 1,
                text: String::new(),
            },
        );
        map.insert(
            "dry_accelerator_time_s".to_string(),
            DialogValue::Number(3.0),
        );
        let (_, next) = parse_dry_submitted(&map, &current, &settings).expect("valid");
        assert!(next.dry_accelerator);
        assert!(!next.dry_air_auto);
        assert!((next.dry_air_gauge_bar - 2.5).abs() < 1e-12);
        assert_eq!(
            next.dry_valve,
            crate::features::dry_valves::DryValve::VikingG
        );
        assert_eq!(
            next.dry_accelerator_method,
            crate::features::dry_valves::AcceleratorMethod::FixedTime
        );
        assert!((next.dry_accelerator_time_s - 3.0).abs() < 1e-12);

        map.insert(
            "dry_accelerator_time_s".to_string(),
            DialogValue::Number(-1.0),
        );
        let errors = parse_dry_submitted(&map, &current, &settings).expect_err("must fail");
        assert!(errors
            .iter()
            .any(|error| matches!(error, ValidationError::DryAccelerator)));
        map.insert(
            "dry_accelerator_time_s".to_string(),
            DialogValue::Number(3.0),
        );

        map.insert("dry_air_gauge_bar".to_string(), DialogValue::Number(0.05));
        let errors = parse_dry_submitted(&map, &current, &settings).expect_err("must fail");
        assert!(errors
            .iter()
            .any(|error| matches!(error, ValidationError::DryAirPressure { .. })));
    }

    #[test]
    fn velocity_default_follows_the_standard() {
        let current = header();
        let settings = PluginSettings::default();
        let mut map = submitted(&current, &settings);

        for (standard, expected) in [
            (Standard::Vds, 10.0),
            (Standard::Nfpa, 0.0),
            // FM DS 3-0 states no velocity limit; the old
            // 3.048 m/s advisory warned where the standard check saw none.
            (Standard::Fm, 0.0),
        ] {
            map.insert(
                "standard".to_string(),
                DialogValue::Choice {
                    index: standard.index(),
                    text: standard.label().to_string(),
                },
            );
            map.insert(
                "velocity_limit_from_standard".to_string(),
                DialogValue::Bool(true),
            );
            // Keep the hazard family consistent with the standard under test.
            map.insert(
                "hazard_class".to_string(),
                DialogValue::Text(standard.hazard_classes()[0].to_string()),
            );
            let (next_header, next_settings) =
                parse_submitted(&map, &current, &settings).expect("valid");
            assert_eq!(next_header.standard, standard.label());
            assert!(
                (next_settings.effective_velocity_limit_m_s() - expected).abs() < 1e-12,
                "{standard:?}: {}",
                next_settings.effective_velocity_limit_m_s()
            );
        }
    }

    #[test]
    fn velocity_override_is_kept() {
        let current = header();
        let settings = PluginSettings::default();
        let mut map = submitted(&current, &settings);
        map.insert(
            "velocity_limit_from_standard".to_string(),
            DialogValue::Bool(false),
        );
        map.insert("velocity_limit_m_s".to_string(), DialogValue::Number(7.5));
        let (_, next_settings) = parse_submitted(&map, &current, &settings).expect("valid");
        assert!(!next_settings.velocity_limit_from_standard);
        assert!((next_settings.effective_velocity_limit_m_s() - 7.5).abs() < 1e-12);
    }

    #[test]
    fn negative_fluid_and_velocity_values_are_collected() {
        let current = header();
        let settings = PluginSettings::default();
        let mut map = submitted(&current, &settings);
        map.insert("fluid_density_kg_m3".to_string(), DialogValue::Number(-1.0));
        map.insert(
            "fluid_viscosity_mm2_s".to_string(),
            DialogValue::Number(0.0),
        );
        map.insert(
            "velocity_limit_from_standard".to_string(),
            DialogValue::Bool(false),
        );
        map.insert("velocity_limit_m_s".to_string(), DialogValue::Number(-2.0));
        let errors = parse_submitted(&map, &current, &settings).expect_err("must fail");
        assert!(errors
            .iter()
            .any(|e| matches!(e, ValidationError::FluidDensity { .. })));
        assert!(errors
            .iter()
            .any(|e| matches!(e, ValidationError::FluidViscosity { .. })));
        assert!(errors
            .iter()
            .any(|e| matches!(e, ValidationError::VelocityNegative { .. })));
        assert!(errors.len() >= 3);
    }

    #[test]
    fn missing_controls_keep_current_values() {
        let current = header();
        let settings = PluginSettings::default();
        let empty = HashMap::new();
        let (next_header, next_settings) =
            parse_submitted(&empty, &current, &settings).expect("kept values are valid");
        assert_eq!(next_header, current);
        assert_eq!(next_settings, settings);
    }

    #[test]
    fn dialog_exposes_all_required_fields() {
        let current = header();
        let settings = PluginSettings::default();
        let dialogs = [
            project_dialog(&current, &settings),
            design_basis_dialog(&current, &settings),
            dry_dialog(&current, &settings),
        ];
        let ids: Vec<&str> = dialogs
            .iter()
            .flat_map(|dialog| dialog.rows.iter())
            .flat_map(|row| row.controls.iter())
            .filter_map(|control| control.id())
            .collect();
        for required in [
            "project_number",
            "operator",
            "object_name",
            "building_name",
            "date",
            "clerk",
            "standard",
            "hazard_class",
            "pipe_standard",
            "dry_accelerator",
            "dry_valve",
            "dry_air_auto",
            "dry_air_gauge_bar",
            "dry_accelerator_method",
            "dry_accelerator_time_s",
            "dry_accelerator_drop_bar",
            "dry_accelerator_delay_s",
            "c_value_default",
            "friction_method",
            "default_roughness_mm",
            "fluid_preset",
            "units",
            "velocity_limit_m_s",
            "design_density_mm_min",
            "design_area_m2",
            "design_duration_min",
            "hose_allowance_l_min",
            "fluid_density_kg_m3",
            "fluid_viscosity_mm2_s",
        ] {
            assert!(ids.contains(&required), "missing {required}");
        }
    }

    /// Rough height of a host-rendered row: a field is a label plus input, an
    /// info line is just text. Used to keep a form inside a 720 px window.
    fn estimated_height(dialog: &DialogDef) -> f32 {
        dialog
            .rows
            .iter()
            .map(|row| {
                row.controls
                    .iter()
                    .map(|control| match control {
                        DialogControl::InfoText { .. } => 16.0,
                        DialogControl::Checkbox { .. } => 26.0,
                        _ => 42.0,
                    })
                    .fold(16.0_f32, f32::max)
                    + 10.0
            })
            .sum()
    }

    /// Assert the form only uses control kinds/values the host's plugin dialog
    /// view actually renders (`OpenCADStudio/src/ui/window/plugin_dialog.rs`)
    /// and stays short enough for the host to show in one window without a
    /// scroll area.
    fn assert_host_renderable(dialog: &DialogDef) {
        let width = dialog.width.expect("explicit width");
        assert!(
            width.is_finite() && (240.0..=760.0).contains(&width),
            "{}: width {width} is outside the host window range",
            dialog.title
        );
        assert!(
            dialog.rows.len() <= 10,
            "{}: {} rows exceed the host dialog budget",
            dialog.title,
            dialog.rows.len()
        );
        assert!(
            estimated_height(dialog) <= 640.0,
            "{}: estimated height {} exceeds a 720 px window",
            dialog.title,
            estimated_height(dialog)
        );
        let mut ids = std::collections::BTreeSet::new();
        for row in &dialog.rows {
            assert!(
                (1..=2).contains(&row.controls.len()),
                "{}: a host row carries 1 or 2 controls, got {}",
                dialog.title,
                row.controls.len()
            );
            for control in &row.controls {
                match control {
                    DialogControl::InfoText { text, align_h } => {
                        assert!(!text.trim().is_empty());
                        assert!(align_h.is_none(), "host info text is left-aligned");
                    }
                    DialogControl::Text { id, label, default } => {
                        assert!(!id.trim().is_empty());
                        assert!(!label.trim().is_empty());
                        assert!(!default.contains(['\n', '\r']));
                        assert!(ids.insert(id.as_str()), "duplicate id {id}");
                    }
                    DialogControl::Number {
                        id,
                        label,
                        default,
                        min,
                        max,
                        ..
                    } => {
                        assert!(!id.trim().is_empty());
                        assert!(!label.trim().is_empty());
                        assert!(default.is_finite(), "{id}: default {default}");
                        if let Some(min) = min {
                            assert!(*default >= *min, "{id}: default {default} < min {min}");
                        }
                        if let (Some(min), Some(max)) = (min, max) {
                            assert!(min <= max, "{id}: min {min} > max {max}");
                        }
                        assert!(ids.insert(id.as_str()), "duplicate id {id}");
                    }
                    DialogControl::Checkbox { id, label, .. } => {
                        assert!(!id.trim().is_empty());
                        assert!(!label.trim().is_empty());
                        assert!(ids.insert(id.as_str()), "duplicate id {id}");
                    }
                    DialogControl::Choice {
                        id,
                        label,
                        options,
                        default_index,
                    } => {
                        assert!(!id.trim().is_empty());
                        assert!(!label.trim().is_empty());
                        assert!(!options.is_empty(), "{id}: no options");
                        assert!(
                            *default_index < options.len(),
                            "{id}: default index {default_index} has no option"
                        );
                        assert!(options.iter().all(|option| !option.trim().is_empty()));
                        assert!(ids.insert(id.as_str()), "duplicate id {id}");
                    }
                    other => panic!(
                        "{}: the host plugin dialog view does not render {other:?}",
                        dialog.title
                    ),
                }
            }
        }
    }

    #[test]
    fn project_dialogs_stay_within_the_host_layout_budget() {
        let current = header();
        let settings = PluginSettings::default();
        assert_host_renderable(&project_dialog(&current, &settings));
        assert_host_renderable(&project_extras_dialog(&current, &settings));
        assert_host_renderable(&cover_dialog_with(&current, &settings, &[]));
        assert_host_renderable(&design_basis_dialog(&current, &settings));
        assert_host_renderable(&dry_dialog(&current, &settings));
    }

    #[test]
    fn extras_step_round_trips_area_hydrant_pages_and_deluge_data() {
        let current = header();
        let settings = PluginSettings {
            system: SystemType::Deluge,
            ..PluginSettings::default()
        };
        let dialog = project_extras_dialog(&current, &settings);
        assert_host_renderable(&dialog);

        let mut values = HashMap::new();
        values.insert(
            "active_area_favourability".to_string(),
            DialogValue::Choice {
                index: 0,
                text: String::new(),
            },
        );
        values.insert(
            "active_area_number".to_string(),
            DialogValue::Text("2".to_string()),
        );
        values.insert(
            "hydrant_pipe_number".to_string(),
            DialogValue::Text("R1".to_string()),
        );
        values.insert(
            "hydrant_sprinkler_number".to_string(),
            DialogValue::Text("S7".to_string()),
        );
        values.insert(
            "hydrant_water_l_min".to_string(),
            DialogValue::Number(400.0),
        );
        values.insert("results_start_page".to_string(), DialogValue::Number(4.0));
        values.insert("pipe_list_start_page".to_string(), DialogValue::Number(9.0));
        values.insert(
            "deluge_description".to_string(),
            DialogValue::Text("Sprühflut".to_string()),
        );
        values.insert(
            "deluge_size".to_string(),
            DialogValue::Text("DN 100".to_string()),
        );

        let (next, _) = parse_extras_submitted(&values, &current, &settings);
        assert_eq!(
            next.active_area_favourability,
            AreaFavourability::MostFavourable
        );
        assert_eq!(next.active_area_number, "2");
        assert_eq!(next.hydrant_pipe_number, "R1");
        assert_eq!(next.hydrant_sprinkler_number, "S7");
        assert_eq!(next.hydrant_water_l_min, 400.0);
        assert_eq!(next.results_start_page, 4);
        assert_eq!(next.pipe_list_start_page, 9);
        assert_eq!(next.deluge_description, "Sprühflut");
        assert_eq!(next.deluge_size, "DN 100");

        // Blank optional fields keep the previous values and never block
        // saving (the extras step has no validation).
        let (same, _) = parse_extras_submitted(&HashMap::new(), &next, &settings);
        assert_eq!(same, next);
    }

    #[test]
    fn cover_step_round_trips_the_typed_header_fields() {
        let current = header();
        let settings = PluginSettings::default();
        let dialog = cover_dialog_with(&current, &settings, &[]);
        assert_host_renderable(&dialog);

        let mut values = HashMap::new();
        for (id, value) in [
            ("installer_name", "Example Installer Ltd"),
            ("installer_street", "Installer Street 1"),
            ("installer_city", "22222 Installer City"),
            ("report_floor", "2"),
            ("report_area_number", "Halle 1"),
        ] {
            values.insert(id.to_string(), DialogValue::Text(value.to_string()));
        }
        let next = parse_cover_submitted(&values, &current);
        assert_eq!(next.installer_name, "Example Installer Ltd");
        assert_eq!(next.installer_street, "Installer Street 1");
        assert_eq!(next.installer_city, "22222 Installer City");
        assert_eq!(next.report_floor, "2");
        assert_eq!(next.report_area_number, "Halle 1");

        // Re-opening shows the stored values.
        let reopened = cover_dialog_with(&next, &settings, &[]);
        assert!(reopened
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .any(
                |control| matches!(control, DialogControl::Text { id, default, .. }
                if id == "installer_name" && default == "Example Installer Ltd")
            ));
    }

    #[test]
    fn header_blocks_edit_every_line_and_a_company_choice_copies_its_lines() {
        let current = header();
        let settings = PluginSettings::default();
        let companies = vec![
            Company::new(
                "c-0001",
                "Example Installer Ltd",
                "Installer Street 1",
                "22222 Installer City",
                crate::features::company_catalog::CompanyType::Installer,
            ),
            Company::new(
                "c-0002",
                "Example Client GmbH",
                "Client Street 2",
                "11111 Client City",
                crate::features::company_catalog::CompanyType::Operator,
            ),
        ];
        let dialog = cover_dialog_with(&current, &settings, &companies);
        assert_host_renderable(&dialog);
        let ids: Vec<&str> = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .filter_map(|control| control.id())
            .collect();
        for required in [
            "installer_name",
            "installer_street",
            "installer_city",
            "installer_company",
            "operator",
            "street",
            "city",
            "operator_company",
            "building_name",
            "building_line2",
            "building_line3",
            "project_number",
            "project_number_line2",
            "project_number_line3",
            "project_management",
            "report_floor",
            "report_area_number",
        ] {
            assert!(ids.contains(&required), "missing {required}");
        }

        // Every line of every block round-trips.
        let mut values = HashMap::new();
        for (id, value) in [
            ("installer_name", "Errichter 1"),
            ("installer_street", "Errichterstraße 2"),
            ("installer_city", "22222 Errichterstadt"),
            ("operator", "Betreiber 1"),
            ("street", "Betreiberstraße 2"),
            ("city", "11111 Betreiberstadt"),
            ("building_name", "Halle 1"),
            ("building_line2", "Ebene 2"),
            ("building_line3", "Teil C"),
            ("project_number", "P-1"),
            ("project_number_line2", "Los 2"),
            ("project_number_line3", "Abschnitt 3"),
            ("project_management", "Projektleitung"),
        ] {
            values.insert(id.to_string(), DialogValue::Text(value.to_string()));
        }
        let typed = parse_cover_submitted_with(&values, &current, &companies);
        assert_eq!(
            typed.installer_lines(),
            ["Errichter 1", "Errichterstraße 2", "22222 Errichterstadt"]
        );
        assert_eq!(
            typed.operator_lines(),
            ["Betreiber 1", "Betreiberstraße 2", "11111 Betreiberstadt"]
        );
        assert_eq!(typed.building_lines(), ["Halle 1", "Ebene 2", "Teil C"]);
        assert_eq!(
            typed.project_number_lines(),
            ["P-1", "Los 2", "Abschnitt 3"]
        );
        assert_eq!(typed.project_management, "Projektleitung");

        // A chosen company copies its lines over the typed ones and records
        // the source for a later library update.
        values.insert(
            "installer_company".to_string(),
            DialogValue::Choice {
                index: 1,
                text: String::new(),
            },
        );
        values.insert(
            "operator_company".to_string(),
            DialogValue::Choice {
                index: 2,
                text: String::new(),
            },
        );
        let copied = parse_cover_submitted_with(&values, &current, &companies);
        assert_eq!(
            copied.installer_lines(),
            [
                "Example Installer Ltd",
                "Installer Street 1",
                "22222 Installer City"
            ]
        );
        assert_eq!(
            copied.operator_lines(),
            [
                "Example Client GmbH",
                "Client Street 2",
                "11111 Client City"
            ]
        );
        assert_eq!(copied.installer_company_id, "c-0001");
        assert_eq!(copied.operator_company_name, "Example Client GmbH");
    }

    #[test]
    fn whole_project_dialog_chain_saves_with_every_optional_field_blank() {
        // Item 4: blank optional values (new cover fields included) must never
        // block a step or the final save.
        let settings = PluginSettings::default();
        let current = header();

        // Step 1: project data with all optional text/number fields blank.
        let mut step1 = submitted(&current, &settings);
        for id in [
            "project_number",
            "operator",
            "street",
            "city",
            "object_name",
            "building_name",
            "date",
            "clerk",
            "storage_type",
            "storage_class",
        ] {
            step1.insert(id.to_string(), DialogValue::Text(String::new()));
        }
        let (after_step1, after_settings) =
            parse_header_submitted(&step1, &current, &settings).expect("step 1 saves");

        // Step 2 (extras): blank active-area number, hydrant text and pages.
        let mut step2 = HashMap::new();
        for id in [
            "active_area_number",
            "hydrant_pipe_number",
            "hydrant_sprinkler_number",
        ] {
            step2.insert(id.to_string(), DialogValue::Text(String::new()));
        }
        let (after_step2, _) = parse_extras_submitted(&step2, &after_step1, &after_settings);

        // Step 3 (cover): everything blank.
        let mut step3 = HashMap::new();
        for id in [
            "installer_name",
            "installer_street",
            "installer_city",
            "report_floor",
            "report_area_number",
        ] {
            step3.insert(id.to_string(), DialogValue::Text(String::new()));
        }
        let after_step3 = parse_cover_submitted(&step3, &after_step2);
        assert!(after_step3.installer_name.is_empty());
        assert!(after_step3.report_floor.is_empty());

        // Final (design basis) step: the required calculation values stay, the
        // optional ones blank.
        let mut step4 = submitted(&after_step3, &after_settings);
        for id in ["storage_type", "storage_class"] {
            step4.insert(id.to_string(), DialogValue::Text(String::new()));
        }
        let (saved, _) = parse_submitted(&step4, &after_step3, &after_settings)
            .expect("the whole chain saves with blank optional fields");
        assert!(saved.installer_name.is_empty());
        assert!(saved.report_floor.is_empty());
        assert!(saved.hydrant_pipe_number.is_empty());
        assert_eq!(saved.project_number, "");
    }

    #[test]
    fn hazard_class_of_another_standard_is_rejected() {
        let current = ProjectHeader::with_water_defaults();
        let settings = PluginSettings {
            standard: Standard::Nfpa,
            ..PluginSettings::default()
        };
        let mut map = HashMap::new();
        map.insert(
            "hazard_class".to_string(),
            DialogValue::Text("OH1".to_string()),
        );
        map.insert(
            "pipe_standard".to_string(),
            DialogValue::Text("DIN 2448/2458".to_string()),
        );
        let errors = parse_header_submitted(&map, &current, &settings).expect_err("wrong family");
        assert!(errors
            .iter()
            .any(|error| matches!(error, ValidationError::HazardClassForStandard { .. })));
    }

    #[test]
    fn hazard_choice_uses_the_standard_table_for_the_prefill() {
        let current = ProjectHeader::with_water_defaults();
        let settings = PluginSettings {
            standard: Standard::Nfpa,
            ..PluginSettings::default()
        };
        let choices = hazard_choices(&current.hazard_class);
        let index = choices
            .iter()
            .position(|(_, class)| class == "Ordinary Group 2")
            .expect("NFPA class offered");
        let mut map = HashMap::new();
        map.insert(
            "hazard_class".to_string(),
            DialogValue::Choice {
                index,
                text: String::new(),
            },
        );
        map.insert(
            "pipe_standard".to_string(),
            DialogValue::Text("DIN 2448/2458".to_string()),
        );
        let (next, _) = parse_header_submitted(&map, &current, &settings).expect("valid class");
        assert_eq!(next.hazard_class, "Ordinary Group 2");
        assert!(next.design_density_mm_min > 0.0);
        assert!(next.design_area_m2 > 0.0);
    }

    #[test]
    fn header_step_prefills_the_design_basis_from_the_hazard_class() {
        let current = ProjectHeader::with_water_defaults();
        let settings = PluginSettings::default();
        assert_eq!(current.design_density_mm_min, 0.0);
        let mut map = HashMap::new();
        map.insert(
            "hazard_class".to_string(),
            DialogValue::Text("OH1".to_string()),
        );
        map.insert(
            "pipe_standard".to_string(),
            DialogValue::Text("DIN 2448/2458".to_string()),
        );
        let (next, _) = parse_header_submitted(&map, &current, &settings).expect("header is valid");
        assert_eq!(next.hazard_class, "OH1");
        // changing the class fills the design basis from the VdS
        // table, so the submission is complete without retyping the numbers.
        let (prefilled, _) =
            parse_submitted(&map, &current, &settings).expect("prefilled design basis");
        assert!(prefilled.design_density_mm_min > 0.0);
        assert!(prefilled.design_area_m2 > 0.0);
        assert!(prefilled.design_duration_min > 0.0);
    }

    #[test]
    fn storage_fields_reach_the_project_header() {
        let current = header();
        let mut map = HashMap::new();
        map.insert(
            "storage_type".to_string(),
            DialogValue::Text("Hochregal".to_string()),
        );
        map.insert(
            "storage_class".to_string(),
            DialogValue::Text("BG 4.X".to_string()),
        );
        let (next, _) = parse_header_submitted(&map, &current, &PluginSettings::default())
            .expect("storage values are valid");
        assert_eq!(next.storage_type, "Hochregal");
        assert_eq!(next.storage_class, "BG 4.X");
    }

    #[test]
    fn velocity_limits_come_from_the_design_standard() {
        // One limits table (`spri_design::Standard`) for the calc warning and
        // the standard check.
        assert_eq!(Standard::Vds.default_velocity_limit_m_s(), 10.0);
        assert_eq!(Standard::Nfpa.default_velocity_limit_m_s(), 0.0);
        assert_eq!(Standard::Fm.default_velocity_limit_m_s(), 0.0);
    }

    #[test]
    fn header_step_accepts_a_non_wet_system() {
        let current = header();
        let settings = PluginSettings::default();
        let mut map = HashMap::new();
        map.insert(
            "system".to_string(),
            DialogValue::Choice {
                index: SystemType::Dry.index(),
                text: SystemType::Dry.label().to_string(),
            },
        );
        let (_, next) =
            parse_header_submitted(&map, &current, &settings).expect("dry is accepted in step 1");
        assert_eq!(next.system, SystemType::Dry);
    }

    #[test]
    fn old_boolean_sprinkler_tee_setting_migrates() {
        // Older settings stored a bool and a `pipe_series` copy; the
        // bool keeps its meaning, the deleted copy is ignored.
        let old = r#"{"price_sprinkler_fitting": true, "pipe_series": "schedule40"}"#;
        let settings: PluginSettings = serde_json::from_str(old).expect("old settings still load");
        assert_eq!(
            settings.price_sprinkler_fitting,
            spri_geom::SprinklerTee::Always
        );
        assert_eq!(
            PluginSettings::default().price_sprinkler_fitting,
            spri_geom::SprinklerTee::Never
        );
    }
}
