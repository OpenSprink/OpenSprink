//! Options of the model → solver conversion ([`CalcOptions`]).

use spri_hydraulics::CompatProfile;
use spri_model::{FrictionMethod, ValveKind};

/// Settings of [`crate::build_hyd_network`] / [`crate::solve_project`].
///
/// Everything here is a *calculation* choice, not project data: the project
/// carries the network, the catalog carries the numbers, and these options
/// pick the compatibility profile and the spec rules that are keyed by them.
#[derive(Debug, Clone, PartialEq)]
pub struct CalcOptions {
    /// Compatibility profile (constants, rounding).
    pub profile: CompatProfile,
    /// Which AEQUIVAL valve column `V` (Ventil) fitting counts are priced
    /// with — the system type (Anlagenart): wet/tandem → `N_`,
    /// dry/accel/preaction → `R_`, deluge → `P_`.
    pub valve_kind: ValveKind,
    /// Apply `k_C = (C/120)^1.85` to fitting equivalent lengths
    /// (`L = L_geom + (Σ count·eq)·k_C + Sonderlänge`).
    ///
    /// The compatibility default is `true` — the engine computes
    /// `pow(C/120, 1.85)` in Hazen–Williams mode and `1.0` in Darcy mode.
    /// For a project whose pipes
    /// all carry `C = 120` the factor is exactly
    /// `1.0`, so it changes nothing there.
    pub apply_c_correction: bool,
    /// Pipe standard that resolves a pipe's series/variant table (settings or
    /// run snapshot). `None` = the project header mirror (unsolved
    /// fallback).
    pub standard: Option<String>,
    /// Friction method the run used for the `k_C` correction. `None` = the
    /// project header.
    pub friction_method: Option<FrictionMethod>,
    /// Project-wide Hazen–Williams C default the run used. `None` = the
    /// project header.
    pub c_value_default: Option<f64>,
}

impl Default for CalcOptions {
    fn default() -> Self {
        CalcOptions {
            profile: CompatProfile::default(),
            valve_kind: ValveKind::WetAlarm,
            apply_c_correction: true,
            standard: None,
            friction_method: None,
            c_value_default: None,
        }
    }
}

impl CalcOptions {
    /// Options for one compatibility profile with otherwise default rules.
    pub fn with_profile(profile: CompatProfile) -> Self {
        CalcOptions {
            profile,
            ..Self::default()
        }
    }
}

/// The AEQUIVAL valve column for a calculator `anlagenart`.
///
/// `anlagenart` is the calculator's **0-based** system type (`Sprink.dat` line
/// 27 field 1 minus 1: the extended reader keeps `0..7`, the older
/// reader clamps to `0..5`). The table lives in
/// [`spri_model::valve_kind_from_anlagenart`] so the `DAT` importer and the
/// calculation use the same mapping: `0/4 → N_` (wet,
/// tandem), `1/2/3 → R_` (dry, dry+schnellöffner, pre-action), `5 → P_`
/// (deluge), `6 →` no column (hydrant) and `7 → P_` (foam, the asymmetric
/// branch).
pub fn valve_kind_from_anlagenart(anlagenart: i32) -> ValveKind {
    spri_model::valve_kind_from_anlagenart(anlagenart)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anlagenart_mapping_matches_the_reader_and_consumer() {
        // 0-based, 0..7, with the reader switch.
        assert_eq!(valve_kind_from_anlagenart(0), ValveKind::WetAlarm);
        assert_eq!(valve_kind_from_anlagenart(1), ValveKind::DryAlarm);
        assert_eq!(valve_kind_from_anlagenart(2), ValveKind::DryAlarm);
        assert_eq!(valve_kind_from_anlagenart(3), ValveKind::DryAlarm);
        assert_eq!(valve_kind_from_anlagenart(4), ValveKind::WetAlarm); // tandem
        assert_eq!(valve_kind_from_anlagenart(5), ValveKind::Deluge);
        // Hydrant: no column, never clamped to the deluge column.
        assert_eq!(valve_kind_from_anlagenart(6), ValveKind::NoColumn);
        // Foam keeps the asymmetric `P_` branch.
        assert_eq!(valve_kind_from_anlagenart(7), ValveKind::Deluge);
        // Out-of-range values clamp like the reader does.
        assert_eq!(valve_kind_from_anlagenart(-1), ValveKind::WetAlarm);
        assert_eq!(valve_kind_from_anlagenart(99), ValveKind::WetAlarm);
    }

    #[test]
    fn default_options_are_spri_calc_2009_with_c_correction() {
        let options = CalcOptions::default();
        assert_eq!(options.profile, CompatProfile::Classic2009);
        assert_eq!(options.valve_kind, ValveKind::WetAlarm);
        assert!(options.apply_c_correction);
    }
}
