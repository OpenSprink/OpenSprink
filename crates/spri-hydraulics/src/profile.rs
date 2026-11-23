//! Compatibility profiles (Kompatibilitätsprofil): the 2009 profile, the exact
//! profile, the production profile and its GGA comparison variant.
//!
//! A profile is a named bundle of constants and rounding rules, so results stay
//! comparable with stored runs made with other conventions. Every value cites
//! its public source or explains a compatibility literal.

/// Which set of constants and rounding rules the engine uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompatProfile {
    /// Reproduce the 2009-era runs: truncated HW constant, the historical
    /// velocity constant, hard-coded `0.0981` static head, WASSER.DAT output rounding
    /// (the seamless-pipe DN→ID table lives in `spri-catalog`, not in the engine).
    ///
    /// The plugin's production calculation uses the production profile;
    /// this profile remains for historical comparison runs.
    #[default]
    Classic2009,
    /// Exact physical constants: standards' SI Hazen–Williams constant 6.05·10⁵ (VdS F-01,
    /// NFPA 27.2.2.1.2), exact velocity constant 4000/(60·π), ρ-scaled static head 9.81·ρ/10⁵,
    /// double-π Darcy constant, no output rounding, no nominal-diameter table (exact inner
    /// diameters come from the catalog layer).
    Exact,
    /// The 2009 profile with the GGA/EPANET friction constant
    /// (`4.727` with exponent 1.85 ≈ 1.0134 × 6.05·10⁵; [`crate::laws::epanet_gga_loss_constant`]).
    /// Every other constant equals the 2009 profile, so a
    /// comparison against other printouts differs only in the friction law. **Comparison
    /// only**: it reproduces a conversion artefact, not a standard value; no project or dialog
    /// selects it.
    GgaComparison,
    /// The production profile: the standard Hazen–Williams constant. Constant-wise
    /// identical to the 2009 profile; it differs only in the network rule for the
    /// undrawn sprinkler connection ([`CompatProfile::emitter_connection_is_pipe`]): a
    /// zero-length connection adds no pipe and no loss.
    Production,
}

impl CompatProfile {
    /// Hazen–Williams flow-law coefficient `k_hw` such that
    /// `Q [l/min] = k_hw · C · D[mm]^2.632432… · Δp[bar]^0.540540… / L[m]^0.540540…`.
    ///
    /// * The 2009 and production profiles → the truncated literal `0.00074942`.
    /// * `Exact` → `605000^(-1/1.85) = 0.0007494226668…`, the exact −1/1.85 power of the
    ///   standards' SI constant 6.05·10⁵ (VdS F-01 / NFPA 27.2.2.1.2; the two literals differ by
    ///   ~3.6 ppm).
    pub fn hw_k_constant(self) -> f64 {
        match self {
            // `0.00074942` = 605000^(-1/1.85) truncated (3.6 ppm low).
            CompatProfile::Classic2009 | CompatProfile::Production => 0.00074942,
            CompatProfile::Exact => 605_000f64.powf(-1.0 / 1.85),
            CompatProfile::GgaComparison => {
                crate::laws::hw_flow_constant(crate::types::HwForm::GgaComparison)
            }
        }
    }

    /// Whether the undrawn sprinkler connection (Anschlussrohr) is a separate pipe element.
    ///
    /// One file format writes the connection into the pipe list as its own segment — one
    /// pipe record per `zuleitung` pair with the sprinkler's DN/C and a stored
    /// length of 0 (`RohrTyp = 6`). The solver's zero-length
    /// auto-fill then gives it `L = 2.54e-06·D^2.17`; at the hydrant example this is the printed
    /// `p_start − p_end = 0.191/0.183 bar`.
    ///
    /// The production profile keeps the connection on the emitter record (DN and inner
    /// diameter) and prints a single pressure for it, so it adds no loss.
    /// [`CompatProfile::Exact`] models a zero-length pipe as the
    /// ideal connector it is, so it does not invent a length either.
    pub fn emitter_connection_is_pipe(self) -> bool {
        match self {
            CompatProfile::Classic2009 => true,
            CompatProfile::Exact | CompatProfile::Production | CompatProfile::GgaComparison => {
                false
            }
        }
    }

    /// Standards' SI Hazen–Williams loss constant (`p = 6.05·10⁵·L·Q^1.85/(C^1.85·d^4.87)`,
    /// p bar, L m, Q l/min, d mm) — identical in both profiles (VdS F-01, NFPA 27.2.2.1.2,
    /// FM F-10 with A-01).
    pub fn hw_si_constant(self) -> f64 {
        6.05e5
    }

    /// Velocity constant `v [m/s] = |Q [l/min]| · k / D[mm]²`.
    ///
    /// * The 2009 and production profiles → `21.22065848840076`, the historical literal.
    /// * `Exact` → `4000/(60·π) = 21.22065907891938`, the exact double-precision value.
    pub fn velocity_constant(self) -> f64 {
        match self {
            CompatProfile::Classic2009
            | CompatProfile::Production
            | CompatProfile::GgaComparison => 21.22065848840076,
            CompatProfile::Exact => 4000.0 / (60.0 * std::f64::consts::PI),
        }
    }

    /// Static-head (Statikkopf) coefficient in bar per metre for a fluid of density
    /// `rho_kg_m3`: `Δp_static = k · Δz`.
    ///
    /// * The 2009 and production profiles → hard-coded `0.0981` bar/m — a common
    ///   rounded value.
    /// * `Exact` → `9.81·ρ/10⁵`. For ρ = 1000 both
    ///   are numerically identical.
    pub fn static_head_bar_per_m(self, rho_kg_m3: f64) -> f64 {
        match self {
            CompatProfile::Classic2009
            | CompatProfile::Production
            | CompatProfile::GgaComparison => 0.0981,
            CompatProfile::Exact => 9.81 * rho_kg_m3 / 100_000.0,
        }
    }

    /// Darcy–Weisbach / power-law flow-law constant `k_darcy` in the native flow form
    /// `Q [l/min] = k_darcy / √(2·L[m]·ρ[kg/m³]) · √(D[mm]⁵·Δp[bar]/f)`.
    ///
    /// * The 2009 and production profiles → `0.942477822303772` (0.3·π with **float32** π).
    /// * `Exact` → `0.9424777960769379` (0.3·π with double π). Difference 2.8e-8 relative.
    pub fn darcy_constant(self) -> f64 {
        match self {
            CompatProfile::Classic2009
            | CompatProfile::Production
            | CompatProfile::GgaComparison => 0.942477822303772,
            CompatProfile::Exact => 0.3 * std::f64::consts::PI,
        }
    }

    /// Round a pressure for `WASSER.DAT`-style output (field `%9.4f`, 4 decimals).
    /// The historical profiles round, `Exact` passes through.
    /// The solver itself always returns unrounded values; rounding belongs to the export layer.
    pub fn round_pressure_bar(self, p_bar: f64) -> f64 {
        match self {
            CompatProfile::Classic2009
            | CompatProfile::Production
            | CompatProfile::GgaComparison => (p_bar * 10_000.0).round() / 10_000.0,
            CompatProfile::Exact => p_bar,
        }
    }

    /// Round a flow for `WASSER.DAT`-style output (field `%8.1f`, 1 decimal).
    /// The historical profiles round, `Exact` passes through.
    pub fn round_flow_lpm(self, q_lpm: f64) -> f64 {
        match self {
            CompatProfile::Classic2009
            | CompatProfile::Production
            | CompatProfile::GgaComparison => (q_lpm * 10.0).round() / 10.0,
            CompatProfile::Exact => q_lpm,
        }
    }

    /// Round a velocity for `WASSER.DAT`-style output (field `%9.4f`, 4 decimals).
    /// The historical profiles round, `Exact` passes through.
    pub fn round_velocity_mps(self, v_mps: f64) -> f64 {
        match self {
            CompatProfile::Classic2009
            | CompatProfile::Production
            | CompatProfile::GgaComparison => (v_mps * 10_000.0).round() / 10_000.0,
            CompatProfile::Exact => v_mps,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emitter_connection_pipe_is_the_v5_23_network_rule() {
        // The 2009 rule writes the undrawn sprinkler connection as a zero-length pipe;
        // the production rule keeps it on the emitter and prints one pressure.
        assert!(CompatProfile::Classic2009.emitter_connection_is_pipe());
        assert!(!CompatProfile::Production.emitter_connection_is_pipe());
        assert!(!CompatProfile::GgaComparison.emitter_connection_is_pipe());
        assert!(!CompatProfile::Exact.emitter_connection_is_pipe());
    }

    #[test]
    fn hw_constants_differ_by_about_3_6_ppm() {
        // 605000^(-1/1.85) = 0.0007494226…; stored value truncated.
        let exact = CompatProfile::Exact.hw_k_constant();
        let shipped = CompatProfile::Classic2009.hw_k_constant();
        assert!(
            ((shipped / exact) - 1.0).abs() < 4e-6,
            "{shipped} vs {exact}"
        );
        assert!((exact - 0.000749422666_8).abs() < 1e-12, "{exact}");
    }

    #[test]
    fn the_two_hazen_williams_constant_definitions_agree() {
        // `CompatProfile` and `laws` are two independent
        // definitions of the same physical constant (§2.2). Keep them in sync.
        use crate::laws::{hw_flow_constant, hw_loss_constant};
        use crate::types::HwForm;

        let exact_flow = CompatProfile::Exact.hw_k_constant();
        let exact_loss = CompatProfile::Exact.hw_si_constant();
        assert!(
            (hw_flow_constant(HwForm::Vds) - exact_flow).abs() <= exact_flow * 1e-15,
            "{} vs {}",
            hw_flow_constant(HwForm::Vds),
            exact_flow
        );
        assert!(
            (hw_loss_constant(HwForm::Vds) / exact_loss - 1.0).abs() < 1e-12,
            "{} vs {}",
            hw_loss_constant(HwForm::Vds),
            exact_loss
        );
        assert_eq!(
            hw_flow_constant(HwForm::TruncatedConstant),
            CompatProfile::Classic2009.hw_k_constant()
        );
        // Inverse relation used by the solver: k_loss = k_flow^(-1.85).
        for form in [HwForm::Vds, HwForm::Nfpa, HwForm::TruncatedConstant] {
            let implied = hw_flow_constant(form).powf(-1.85);
            assert!(
                (hw_loss_constant(form) / implied - 1.0).abs() < 1e-15,
                "{form:?}"
            );
        }
    }

    #[test]
    fn velocity_constants() {
        assert_eq!(
            CompatProfile::Classic2009.velocity_constant(),
            21.22065848840076
        );
        let exact = CompatProfile::Exact.velocity_constant();
        assert!((exact - 4000.0 / (60.0 * std::f64::consts::PI)).abs() < 1e-15);
        // The two differ by 2.8e-8 relative.
        let rel = (CompatProfile::Classic2009.velocity_constant() / exact - 1.0).abs();
        assert!(rel < 3e-8, "rel = {rel:e}");
    }

    #[test]
    fn static_head_constants() {
        // Water → 0.0981 bar/m in both profiles.
        assert_eq!(
            CompatProfile::Classic2009.static_head_bar_per_m(1000.0),
            0.0981
        );
        assert!((CompatProfile::Exact.static_head_bar_per_m(1000.0) - 0.0981).abs() < 1e-15);
        // ρ-scaled in Exact (exact form), fixed in compat.
        assert!(
            (CompatProfile::Exact.static_head_bar_per_m(998.2) - 9.81 * 998.2 / 1e5).abs() < 1e-15
        );
        assert_eq!(
            CompatProfile::Classic2009.static_head_bar_per_m(998.2),
            0.0981
        );
    }

    #[test]
    fn rounding_only_in_compat_profile() {
        assert_eq!(
            CompatProfile::Classic2009.round_pressure_bar(0.123_456),
            0.1235
        );
        assert_eq!(CompatProfile::Classic2009.round_flow_lpm(12.34), 12.3);
        assert_eq!(CompatProfile::Classic2009.round_velocity_mps(2.500_01), 2.5);
        assert_eq!(
            CompatProfile::Exact.round_pressure_bar(0.123_456),
            0.123_456
        );
    }

    #[test]
    fn darcy_constants() {
        // float32-π vs double-π, 2.8e-8 relative.
        let a = CompatProfile::Classic2009.darcy_constant();
        let b = CompatProfile::Exact.darcy_constant();
        assert_eq!(a, 0.942477822303772);
        assert!((b - 0.9424777960769379).abs() < 1e-17);
        assert!((a / b - 1.0).abs() < 3e-8);
    }
}
