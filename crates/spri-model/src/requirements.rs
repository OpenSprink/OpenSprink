//! Per-emitter operating requirements shared by the calculation, the report
//! verdict and the check.
//!
//! One source: the report's sprinkler OK/FAIL,
//! the inverse required-supply modes and `SPRI_CHECK` all call these two
//! functions. `spri-calc` re-exports them under its historical names.
//!
//! German: *Mindestdruck* (minimum pressure), *Wasserbeaufschlagung* (design
//! density), *Wirkfläche* (design area).

use crate::network::Emitter;
use crate::project::Project;
use crate::units::Pressure;

/// Common minimum sprinkler pressure when neither the drawing nor the model
/// carries one, in **bar**: VdS CEA 4001 and NFPA 13 both use 0.5 bar
/// (7 psi) — NFPA 13 §28.2.4.
pub const DEFAULT_MIN_SPRINKLER_PRESSURE_BAR: f64 = 0.5;

/// The design-density share of a sprinkler's requirement: its density (own, else its design
/// area's, else the project's) on its own coverage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DensityRequirement {
    /// Design density, mm/min (= l/(min·m²)).
    pub density_mm_min: f64,
    /// Coverage (protected area) of the sprinkler, m².
    pub coverage_m2: f64,
}

impl DensityRequirement {
    /// Required flow `density × coverage`, l/min.
    pub fn flow_l_min(&self) -> f64 {
        self.density_mm_min * self.coverage_m2
    }
}

/// [`DensityRequirement`] of `emitter`; `None` without a positive coverage or density.
pub fn emitter_density_requirement(
    project: &Project,
    emitter: &Emitter,
) -> Option<DensityRequirement> {
    // The sprinkler's own density is authoritative; the area
    // matrix/header only fill in when the emitter inherits.
    let density_mm_min = emitter
        .density_mm_min
        .filter(|density| density.is_finite() && *density > 0.0)
        .or_else(|| {
            emitter
                .design_area
                .and_then(|id| project.design_areas.iter().find(|area| area.id == id))
                .map(|area| area.target_density_mm_min)
                .filter(|density| density.is_finite() && *density > 0.0)
        })
        .unwrap_or(project.header.design_density_mm_min);
    let coverage_m2 = emitter
        .coverage_area_m2
        .filter(|area| area.is_finite() && *area > 0.0)?;
    (density_mm_min.is_finite() && density_mm_min > 0.0).then_some(DensityRequirement {
        density_mm_min,
        coverage_m2,
    })
}

/// Required discharge of an emitter in **l/min** for the worst-sprinkler
/// criterion and every report column:
/// `q_required = max(K · p_min^n, |q_input|, coverage · density)`.
///
/// # Why these three terms
///
/// The design-area matrix is not evaluated *inside the calculation*: the only
/// readers of the five-row table are the report printer and the copy
/// constructors. The CAD side reduces the area to a per-element demand
/// `−wasserAusflussRate = −max(Schutzfläche · Wasserbeaufschlagung,
/// √Mindestdruck · K)`; the
/// calculator re-derives `p = max(p_file, (|q|/K)^(1/n))` and `q = K·p^n`,
/// which is idempotent — the stored demand *is* the
/// requirement. The area check judges and enforces
/// `max(K·√p, |q_input|)` at the key sprinkler. Hence the three terms above:
/// the K-law at `p_min`, the CAD's per-element demand `|q_input|`, and its
/// `area · density` half (the emitter's own density first, else its design
/// area, else the project density).
///
/// `p_min` is the emitter's own minimum operating pressure, else
/// [`DEFAULT_MIN_SPRINKLER_PRESSURE_BAR`]. `q_input` is
/// [`crate::network::Emitter::min_flow`] (the input flow, stored
/// negative in `SPRINK.DAT`). Returns `None` when the emitter has no usable
/// K-factor, no positive requirement, or the result is not finite.
pub fn emitter_required_flow_l_min(project: &Project, emitter: &Emitter) -> Option<f64> {
    // A K ≤ 0 or a non-positive exponent cannot deliver
    // any requirement; refusing it here keeps this function and
    // `emitter_required_pressure_bar` consistent (the latter already rejects
    // the same emitters because it cannot invert the law).
    let k = emitter.k_factor.l_min_bar();
    let exponent = emitter.k_factor.exponent();
    if !(k.is_finite() && k > 0.0 && exponent.is_finite() && exponent > 0.0) {
        return None;
    }
    let required_pressure_bar = emitter
        .min_pressure
        .map(Pressure::bar)
        .filter(|bar| bar.is_finite() && *bar > 0.0)
        .unwrap_or(DEFAULT_MIN_SPRINKLER_PRESSURE_BAR);
    // `q = K·p^n` in the legacy display units (l/min, bar); the pressure is
    // positive by construction above.
    let k_flow = k * required_pressure_bar.powf(exponent);
    let input_flow = emitter.min_flow.l_min().abs();
    let area_flow = emitter_density_requirement(project, emitter)
        .map_or(0.0, |requirement| requirement.flow_l_min());
    let required = k_flow.max(input_flow).max(area_flow);
    (required.is_finite() && required > 0.0).then_some(required)
}

/// Effective pressure requirement of one sprinkler/nozzle in **bar**:
/// `(q_required / K)^(1/n)`, with `q_required` from
/// [`emitter_required_flow_l_min`].
///
/// `p = max(p_file, (|Q|/K)^(1/n))` and
/// `q = K·p^n`; the prescribed
/// pressure is this effective requirement, not the raw type `Mindestdruck`.
/// The two differ whenever `|q_input|` or `coverage · density` beats
/// `K · p_min^n`: K 80, 10 mm/min × 9 m² = 90 l/min needs
/// `(90/80)² = 1.265625 bar`, while `Mindestdruck` is only 0.5 bar.
///
/// This is the one source for the pass-2 target of
/// `spri_calc::search_worst_sprinkler` and the explicit-sprinkler mode
/// (`CalcMode::RequiredPressureAtEmitter`); report verdicts compare the same
/// requirement through [`emitter_required_flow_l_min`].
///
/// Returns `None` when [`emitter_required_flow_l_min`] has no usable
/// requirement or the K-law cannot be inverted (`K ≤ 0`, `n ≤ 0`, or a
/// non-finite result).
pub fn emitter_required_pressure_bar(project: &Project, emitter: &Emitter) -> Option<f64> {
    let required_flow = emitter_required_flow_l_min(project, emitter)?;
    let k = emitter.k_factor.l_min_bar();
    let exponent = emitter.k_factor.exponent();
    if !(k.is_finite() && k > 0.0 && exponent.is_finite() && exponent > 0.0) {
        return None;
    }
    let pressure = (required_flow / k).powf(1.0 / exponent);
    (pressure.is_finite() && pressure > 0.0).then_some(pressure)
}
