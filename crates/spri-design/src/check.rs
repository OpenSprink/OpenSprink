//! Pass/fail checks (Pruefungen) against the design basis.
//!
//! Each [`Check`] carries a stable `id`, the clause it comes from, the
//! requirement text (both unit systems where the source is US) and the actual
//! value from the calculation. `passed: None` means the model does not carry
//! the data needed to decide the check — it is neither a pass nor a failure.
//!
//! Water is incompressible and the model is SI internally: density `mm/min`,
//! area `m²`, flow `l/min`, pressure `bar`, velocity `m/s`.
//!
//! German: *Wirkfläche* (operating area), *Beaufschlagung* (density),
//! *Fliessgeschwindigkeit* (flow velocity), *Einspeisung* (water supply).

use std::collections::BTreeSet;

use spri_model::network::{Emitter, EmitterKind};
use spri_model::requirements::emitter_density_requirement;
use spri_model::units::Pressure;
use spri_model::{DesignArea, EmitterId, NodeId, Project, Results};

use crate::basis::{design_basis, DesignBasis};
use crate::error::DesignError;
use crate::standard::Standard;

/// Stable check ids (used by tests and report consumers).
pub mod ids {
    /// Design density: every active sprinkler's flow ≥ density × its coverage (one check).
    pub const DENSITY_FLOW: &str = "density-flow";
    /// Minimum operating pressure at every active sprinkler (one check).
    pub const MIN_PRESSURE: &str = "min-pressure";
    /// Calculated design area vs required operating area.
    pub const DESIGN_AREA: &str = "design-area";
    /// Total design-area discharge vs density × area.
    pub const DESIGN_DISCHARGE: &str = "design-discharge";
    /// Maximum protected area per sprinkler.
    pub const MAX_COVERAGE: &str = "max-coverage";
    /// Minimum sprinkler K-factor.
    pub const MIN_K_FACTOR: &str = "min-k-factor";
    /// Minimum nominal pipe diameter.
    pub const MIN_PIPE_DIAMETER: &str = "min-pipe-diameter";
    /// Flow-velocity limits (warning-level where the standard has one).
    pub const VELOCITY: &str = "velocity";
    /// Maximum pressure at a sprinkler.
    pub const MAX_PRESSURE: &str = "max-pressure";
    /// Supply pressure available vs required.
    pub const SUPPLY_PRESSURE: &str = "supply-pressure";
    /// Water volume = total flow × duration.
    pub const WATER_VOLUME: &str = "water-volume";
}

/// One verdict for one requirement of the applied standard.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    /// Stable machine-readable id (see [`ids`]).
    pub id: &'static str,
    /// Short human title, including the element where applicable.
    pub title: String,
    /// The requirement as worded for the report (both units where relevant).
    pub requirement: String,
    /// What the calculation actually produced.
    pub actual: String,
    /// `Some(true)` pass, `Some(false)` fail, `None` = model data missing or
    /// the standard has no such requirement.
    pub passed: Option<bool>,
    /// Clause / table of the applied standard.
    pub clause: &'static str,
}

impl Check {
    fn new(
        id: &'static str,
        title: impl Into<String>,
        requirement: impl Into<String>,
        actual: impl Into<String>,
        passed: Option<bool>,
        clause: &'static str,
    ) -> Self {
        Self {
            id,
            title: title.into(),
            requirement: requirement.into(),
            actual: actual.into(),
            passed,
            clause,
        }
    }
}

/// Supply-boundary figures passed in by the caller.
///
/// The calculation's supply model lives in `spri-ocs` (`SupplyFigures` /
/// `SupplyDiagram`); this crate must not build a second one.
/// The caller fills these plain numbers from that model.
#[derive(Debug, Clone, PartialEq)]
pub struct SupplyBoundary {
    /// Pressure required at the supply boundary in **bar** (never clamped);
    /// `None` when the run has no design point (no sprinkler minimum pressure).
    pub required_bar: Option<f64>,
    /// Pressure available at the supply boundary in **bar**.
    pub available_bar: Option<f64>,
    /// `available_bar − required_bar` in **bar**.
    pub reserve_bar: Option<f64>,
}

/// Supply-vs-demand summary of the checked calculation run.
#[derive(Debug, Clone, PartialEq)]
pub struct SupplyDemand {
    /// Sum of the active sprinkler/nozzle discharges in **l/min**.
    pub sprinkler_flow_lpm: f64,
    /// Hose-stream allowance added to the sprinkler demand in **l/min**.
    pub hose_allowance_lpm: f64,
    /// `sprinkler_flow_lpm + hose_allowance_lpm` in **l/min**.
    pub total_flow_lpm: f64,
    /// Pressure required at the supply boundary to meet the end-head
    /// requirements in **bar** (`None` without a design point).
    pub required_pressure_bar: Option<f64>,
    /// Pressure available at the supply boundary in **bar**, when the project
    /// carries a fixed pressure, supply curve or tank level.
    pub available_pressure_bar: Option<f64>,
    /// `available_pressure_bar − required_pressure_bar` in **bar**.
    pub reserve_bar: Option<f64>,
    /// Required supply duration in **min**.
    pub duration_min: Option<f64>,
    /// Required water volume `total_flow_lpm × duration_min / 1000` in **m³**.
    pub water_volume_m3: f64,
}

/// Complete verdict of one calculation run against one standard.
#[derive(Debug, Clone, PartialEq)]
pub struct DesignReport {
    /// Applied standard.
    pub standard: Standard,
    /// Design basis resolved from the standard and the project overrides.
    pub basis: DesignBasis,
    /// Supply/demand balance of the run.
    pub supply: SupplyDemand,
    /// One [`Check`] per requirement (per sprinkler where the requirement is
    /// per sprinkler).
    pub checks: Vec<Check>,
    /// Data the model does not currently carry for full standard coverage
    /// (the "needs model data X" list).
    pub model_data_gaps: Vec<&'static str>,
}

impl DesignReport {
    /// The check with `id`, if present (first match).
    pub fn check(&self, id: &str) -> Option<&Check> {
        self.checks.iter().find(|check| check.id == id)
    }

    /// All checks with `id`.
    pub fn checks_by_id<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Check> {
        self.checks.iter().filter(move |check| check.id == id)
    }

    /// `true` when no non-warning check reports `Some(false)`. Checks with
    /// `passed: None` do not count as failures; warning-level velocity
    /// findings are reported by [`Self::warnings`] instead.
    pub fn passed(&self) -> bool {
        self.failures().next().is_none()
    }

    /// The failed checks (excluding warning-level velocity checks).
    pub fn failures(&self) -> impl Iterator<Item = &Check> {
        self.checks
            .iter()
            .filter(|check| check.passed == Some(false) && !is_warning(check))
    }

    /// The failed checks that are warning-level only (velocity, where the
    /// standard states a limit as a check rather than a design driver).
    pub fn warnings(&self) -> impl Iterator<Item = &Check> {
        self.checks
            .iter()
            .filter(|check| check.passed == Some(false) && is_warning(check))
    }
}

/// `true` for warning-level checks (velocity).
pub fn is_warning(check: &Check) -> bool {
    check.id == ids::VELOCITY
}

/// Checks the already-solved `results` against `project`'s applied standard.
///
/// `supply` carries the feed-pressure figures of the calculation's own supply
/// model (`spri_ocs::calc::export::supply_figures`): required feed pressure,
/// available pressure and reserve. This crate does not derive them again.
///
/// # Errors
/// [`DesignError::MissingStandard`], [`DesignError::UnknownStandard`],
/// [`DesignError::UnknownHazardClass`], [`DesignError::NoActiveSprinklers`],
/// or any [`DesignError`] from [`design_basis`].
pub fn check(
    project: &Project,
    results: &Results,
    supply: &SupplyBoundary,
) -> Result<DesignReport, DesignError> {
    let standard = Standard::from_project(project).ok_or_else(|| {
        let text = project.header.standard.trim();
        if text.is_empty() {
            DesignError::MissingStandard
        } else {
            DesignError::UnknownStandard(text.to_string())
        }
    })?;
    let basis = design_basis(standard, project)?;

    let mut active = active_sprinklers(project, results);
    if active.is_empty() {
        return Err(DesignError::NoActiveSprinklers);
    }
    let area = selected_design_area(project, &active);
    if let Some(area) = area {
        let members: BTreeSet<EmitterId> = area.members.iter().copied().collect();
        let intersection: BTreeSet<EmitterId> = active.intersection(&members).copied().collect();
        if !intersection.is_empty() {
            active = intersection;
        }
    }

    let coverage_fallback = match (basis.design_area_m2, active.len()) {
        (Some(area), count) if count > 0 && area > 0.0 => Some(area / count as f64),
        _ => None,
    };

    let mut checks = Vec::new();
    checks.extend(density_flow_checks(
        standard,
        &basis,
        project,
        results,
        &active,
        coverage_fallback,
    ));
    checks.extend(min_pressure_checks(
        standard, &basis, project, results, &active,
    ));
    checks.push(design_area_check(standard, &basis, area, project, &active));
    checks.push(design_discharge_check(standard, &basis, results, &active));
    if let Some(check) = max_coverage_check(standard, &basis, project, &active, coverage_fallback) {
        checks.push(check);
    }
    if let Some(check) = min_k_factor_check(standard, &basis, project, &active) {
        checks.push(check);
    }
    if let Some(check) = min_pipe_diameter_check(standard, &basis, project, results) {
        checks.push(check);
    }
    checks.push(velocity_check(standard, &basis, project, results));
    checks.push(max_pressure_check(standard, &basis, results, &active));

    let supply = supply_demand(&basis, results, &active, supply);
    checks.push(supply_check(standard, &supply));
    checks.push(water_volume_check(standard, &supply));

    Ok(DesignReport {
        standard,
        basis,
        supply,
        checks,
        model_data_gaps: model_data_gaps(standard).to_vec(),
    })
}

/// Convenience wrapper around [`check()`] for a project that still carries its
/// solved [`Results`] in [`Project::results`].
pub fn check_project(
    project: &Project,
    supply: &SupplyBoundary,
) -> Result<DesignReport, DesignError> {
    let results = project
        .results
        .as_ref()
        .ok_or(DesignError::MissingResults)?;
    check(project, results, supply)
}

// ---------------------------------------------------------------------------
// Element selection
// ---------------------------------------------------------------------------

fn active_sprinklers(project: &Project, results: &Results) -> BTreeSet<EmitterId> {
    project
        .network
        .emitters
        .iter()
        .filter(|(id, emitter)| {
            matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle)
                && results
                    .emitter
                    .get(id)
                    .map(|result| result.flow.m3_s() > 0.0)
                    .unwrap_or(false)
        })
        .map(|(id, _)| *id)
        .collect()
}

fn selected_design_area<'a>(
    project: &'a Project,
    active: &BTreeSet<EmitterId>,
) -> Option<&'a DesignArea> {
    let mut first_with_members = None;
    for area in &project.design_areas {
        if first_with_members.is_none() && !area.members.is_empty() {
            first_with_members = Some(area);
        }
        if area.members.iter().any(|id| active.contains(id)) {
            return Some(area);
        }
    }
    first_with_members.or_else(|| project.design_areas.first())
}

fn nozzle_or_sprinkler(emitter: &Emitter) -> bool {
    matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle)
}

// ---------------------------------------------------------------------------
// Individual checks
// ---------------------------------------------------------------------------

/// Sprinkler numbers for a check's text: the first few, then "+ n more".
fn number_list(numbers: &[String]) -> String {
    const SHOWN: usize = 6;
    let mut text = numbers
        .iter()
        .take(SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if numbers.len() > SHOWN {
        text.push_str(&format!(" + {} more", numbers.len() - SHOWN));
    }
    text
}

/// One check for the design-density requirement of all active sprinklers: each must discharge
/// at least `density × its coverage` (or its entered minimum flow, if higher). The minimum
/// pressure is its own check ([`min_pressure_checks`]), so the K-law term of
/// [`spri_model::requirements::emitter_required_flow_l_min`] is not repeated
/// here (the requirement is either a minimum pressure or a design density).
fn density_flow_checks(
    standard: Standard,
    _basis: &DesignBasis,
    project: &Project,
    results: &Results,
    active: &BTreeSet<EmitterId>,
    _coverage_fallback: Option<f64>,
) -> Vec<Check> {
    struct Head {
        number: String,
        actual: f64,
        required: f64,
        density: Option<spri_model::requirements::DensityRequirement>,
    }
    let mut heads = Vec::new();
    let mut without = Vec::new();
    for id in active {
        let Some(emitter) = project.network.emitters.get(id) else {
            continue;
        };
        if !nozzle_or_sprinkler(emitter) {
            continue;
        }
        let Some(result) = results.emitter.get(id) else {
            continue;
        };
        let density = emitter_density_requirement(project, emitter);
        let input = emitter.min_flow.l_min().abs();
        let required = density.map_or(0.0, |d| d.flow_l_min()).max(input);
        if !(required.is_finite() && required > 0.0) {
            without.push(emitter.number.clone());
            continue;
        }
        heads.push(Head {
            number: emitter.number.clone(),
            actual: result.flow.l_min(),
            required,
            density,
        });
    }
    if heads.is_empty() {
        if without.is_empty() {
            return Vec::new();
        }
        return vec![Check::new(
            ids::DENSITY_FLOW,
            "Design density",
            "Sprinkler flow ≥ design density × coverage",
            format!("no coverage or density: {}", number_list(&without)),
            None,
            density_clause(standard),
        )];
    }
    // The requirement text: one density/coverage when all heads share it.
    let first = heads[0].density;
    let uniform = heads
        .iter()
        .all(|head| head.density == first && (head.required - heads[0].required).abs() < 1e-9);
    let requirement = match (uniform, first) {
        (true, Some(d)) if (d.flow_l_min() - heads[0].required).abs() < 1e-9 => format!(
            "Sprinkler flow ≥ {:.2} mm/min × {:.2} m² = {:.1} l/min",
            d.density_mm_min,
            d.coverage_m2,
            d.flow_l_min()
        ),
        (true, _) => format!("Sprinkler flow ≥ {:.1} l/min", heads[0].required),
        _ => "Sprinkler flow ≥ design density × its coverage".to_string(),
    };
    let failing: Vec<String> = heads
        .iter()
        .filter(|head| !at_least(head.actual, head.required))
        .map(|head| head.number.clone())
        .collect();
    let worst = heads
        .iter()
        .min_by(|a, b| (a.actual / a.required).total_cmp(&(b.actual / b.required)))
        .expect("non-empty");
    let mut actual = if failing.is_empty() {
        format!(
            "lowest {:.1} l/min at {} (needs {:.1})",
            worst.actual, worst.number, worst.required
        )
    } else {
        format!(
            "{} of {} below: {}; lowest {:.1} of {:.1} l/min at {}",
            failing.len(),
            heads.len(),
            number_list(&failing),
            worst.actual,
            worst.required,
            worst.number
        )
    };
    if !without.is_empty() {
        actual.push_str(&format!("; no coverage: {}", number_list(&without)));
    }
    vec![Check::new(
        ids::DENSITY_FLOW,
        "Design density",
        requirement,
        actual,
        Some(failing.is_empty()),
        density_clause(standard),
    )]
}

/// One check for the minimum pressure of all active sprinklers: the standard's minimum, or a
/// sprinkler's own minimum where that is higher.
fn min_pressure_checks(
    standard: Standard,
    basis: &DesignBasis,
    project: &Project,
    results: &Results,
    active: &BTreeSet<EmitterId>,
) -> Vec<Check> {
    let mut heads: Vec<(String, f64, f64)> = Vec::new();
    let mut own_higher = false;
    for id in active {
        let Some(emitter) = project.network.emitters.get(id) else {
            continue;
        };
        let Some(result) = results.emitter.get(id) else {
            continue;
        };
        let own = emitter
            .min_pressure
            .map(Pressure::bar)
            .filter(|bar| *bar > 0.0);
        let required = match (basis.min_end_head_pressure_bar, own) {
            (Some(a), Some(b)) => {
                own_higher |= b > a + 1e-9;
                a.max(b)
            }
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => continue,
        };
        heads.push((emitter.number.clone(), result.pressure.bar(), required));
    }
    if heads.is_empty() {
        return Vec::new();
    }
    let uniform = heads.iter().all(|head| (head.2 - heads[0].2).abs() < 1e-9);
    let requirement = match (uniform, basis.min_end_head_pressure_bar) {
        (true, _) => format!("Sprinkler pressure ≥ {:.2} bar", heads[0].2),
        (false, Some(std)) if own_higher => {
            format!("Sprinkler pressure ≥ {std:.2} bar (or the sprinkler's own higher minimum)")
        }
        _ => "Sprinkler pressure ≥ the sprinkler's minimum".to_string(),
    };
    let failing: Vec<String> = heads
        .iter()
        .filter(|(_, actual, required)| !at_least(*actual, *required))
        .map(|(number, _, _)| number.clone())
        .collect();
    let worst = heads
        .iter()
        .min_by(|a, b| (a.1 - a.2).total_cmp(&(b.1 - b.2)))
        .expect("non-empty");
    let actual = if failing.is_empty() {
        format!("lowest {:.3} bar at {}", worst.1, worst.0)
    } else {
        format!(
            "{} of {} below: {}; lowest {:.3} of {:.2} bar at {}",
            failing.len(),
            heads.len(),
            number_list(&failing),
            worst.1,
            worst.2,
            worst.0
        )
    };
    vec![Check::new(
        ids::MIN_PRESSURE,
        "Minimum pressure",
        requirement,
        actual,
        Some(failing.is_empty()),
        pressure_clause(standard),
    )]
}

fn design_area_check(
    standard: Standard,
    basis: &DesignBasis,
    area: Option<&DesignArea>,
    project: &Project,
    active: &BTreeSet<EmitterId>,
) -> Check {
    let recorded = area
        .map(|area| area.area_m2)
        .filter(|value| value.is_finite() && *value > 0.0);
    let coverages: Vec<Option<f64>> = active
        .iter()
        .filter_map(|id| project.network.emitters.get(id))
        .map(|emitter| {
            emitter
                .coverage_area_m2
                .filter(|value| value.is_finite() && *value > 0.0)
        })
        .collect();
    let sum_coverage = if !coverages.is_empty() && coverages.iter().all(Option::is_some) {
        Some(coverages.iter().filter_map(|value| *value).sum::<f64>())
    } else {
        None
    };
    let actual = sum_coverage.or(recorded);
    let sum_text = sum_coverage
        .map(|value| format!("{value:.2} m²"))
        .unwrap_or_else(|| "incomplete".to_string());
    let actual_text = match (actual, sum_coverage) {
        (Some(value), Some(_)) => format!("{value:.2} m² (sum of the sprinkler coverages)"),
        (Some(value), None) => format!("{value:.2} m² (design area record; coverage {sum_text})"),
        (None, _) => "no design area record and no complete coverage data".to_string(),
    };
    let passed = match (actual, basis.design_area_m2) {
        (Some(actual), Some(required)) => Some(at_least(actual, required)),
        _ => None,
    };
    Check::new(
        ids::DESIGN_AREA,
        "Design area actually calculated",
        format!(
            "Design area ≥ {} ({})",
            basis.area_text(),
            match basis.source("design_area_m2") {
                Some(source) if source.contains("user override") => "entered in the project",
                Some(source) => source,
                None => "applied standard",
            }
        ),
        actual_text,
        passed,
        area_clause(standard),
    )
}

fn design_discharge_check(
    standard: Standard,
    basis: &DesignBasis,
    results: &Results,
    active: &BTreeSet<EmitterId>,
) -> Check {
    let actual: f64 = active
        .iter()
        .filter_map(|id| results.emitter.get(id))
        .map(|result| result.flow.l_min())
        .sum();
    let required = match (basis.design_density_mm_min, basis.design_area_m2) {
        (Some(density), Some(area)) => Some(density * area),
        _ => None,
    };
    let passed = required.map(|required| at_least(actual, required));
    let requirement = match required {
        Some(required) => format!(
            "Total sprinkler flow ≥ {} × {} = {required:.0} l/min",
            basis.density_text(),
            basis.area_text()
        ),
        None => "density and design area must be known to state the demand".to_string(),
    };
    Check::new(
        ids::DESIGN_DISCHARGE,
        "Design-area total discharge",
        requirement,
        format!("{actual:.0} l/min from {} sprinklers", active.len()),
        passed,
        discharge_clause(standard),
    )
}

fn max_coverage_check(
    standard: Standard,
    basis: &DesignBasis,
    project: &Project,
    active: &BTreeSet<EmitterId>,
    coverage_fallback: Option<f64>,
) -> Option<Check> {
    let max = basis.max_area_per_sprinkler_m2?;
    let mut worst: Option<(f64, String)> = None;
    let mut complete = true;
    for id in active {
        let Some(emitter) = project.network.emitters.get(id) else {
            continue;
        };
        let coverage = emitter
            .coverage_area_m2
            .filter(|value| value.is_finite() && *value > 0.0)
            .or(coverage_fallback);
        match coverage {
            Some(coverage) => {
                if worst
                    .as_ref()
                    .map(|(value, _)| coverage > *value)
                    .unwrap_or(true)
                {
                    worst = Some((coverage, emitter.number.clone()));
                }
            }
            None => complete = false,
        }
    }
    let passed = match (worst.as_ref(), complete) {
        (Some((value, _)), true) => Some(*value <= max + tolerance(max)),
        _ => None,
    };
    let actual = match worst.as_ref() {
        Some((value, number)) => format!("largest {value:.2} m² at {number}"),
        None => "no coverage data in the model".to_string(),
    };
    Some(Check::new(
        ids::MAX_COVERAGE,
        "Maximum protected area per sprinkler",
        format!("Coverage per sprinkler ≤ {max:.2} m²"),
        actual,
        passed,
        coverage_clause(standard),
    ))
}

fn min_k_factor_check(
    standard: Standard,
    basis: &DesignBasis,
    project: &Project,
    active: &BTreeSet<EmitterId>,
) -> Option<Check> {
    let required = basis.min_k_factor_l_min_bar?;
    let mut minimum: Option<(f64, String)> = None;
    for id in active {
        let Some(emitter) = project.network.emitters.get(id) else {
            continue;
        };
        let k = emitter.k_factor.l_min_bar();
        if minimum
            .as_ref()
            .map(|(value, _)| k < *value)
            .unwrap_or(true)
        {
            minimum = Some((k, emitter.number.clone()));
        }
    }
    let (value, number) = minimum?;
    Some(Check::new(
        ids::MIN_K_FACTOR,
        "Minimum sprinkler K-factor",
        format!("K-factor ≥ {required:.0}"),
        format!("smallest K {value:.1} at {number}"),
        Some(at_least(value, required)),
        k_factor_clause(standard),
    ))
}

fn min_pipe_diameter_check(
    standard: Standard,
    basis: &DesignBasis,
    project: &Project,
    results: &Results,
) -> Option<Check> {
    let required = basis.min_nominal_dn?;
    let mut minimum: Option<(i32, String)> = None;
    for (id, pipe) in &project.network.pipes {
        let flowing = results
            .pipe
            .get(id)
            .map(|result| result.flow.m3_s().abs() > 0.0)
            .unwrap_or(false);
        if !flowing || pipe.nominal_dn <= 0 {
            continue;
        }
        if minimum
            .as_ref()
            .map(|(dn, _)| pipe.nominal_dn < *dn)
            .unwrap_or(true)
        {
            minimum = Some((pipe.nominal_dn, pipe.number.clone()));
        }
    }
    let (dn, number) = minimum?;
    Some(Check::new(
        ids::MIN_PIPE_DIAMETER,
        "Minimum nominal pipe diameter",
        format!("Pipe size ≥ DN {required}"),
        format!("smallest flowing DN {dn} (pipe {number})"),
        Some(dn >= required),
        pipe_diameter_clause(standard),
    ))
}

fn velocity_check(
    standard: Standard,
    basis: &DesignBasis,
    project: &Project,
    results: &Results,
) -> Check {
    let valves = valve_nodes(project);
    let general = basis.max_velocity_m_s;
    let valve_limit = basis.max_valve_velocity_m_s.or(general);
    if general.is_none() && valve_limit.is_none() {
        let max = results
            .pipe
            .values()
            .map(|result| result.velocity_m_s)
            .fold(0.0_f64, f64::max);
        return Check::new(
            ids::VELOCITY,
            "Flow velocity",
            format!("{standard} states no flow-velocity limit"),
            format!("highest calculated velocity {max:.2} m/s"),
            None,
            velocity_clause(standard),
        );
    }

    let mut worst: Option<(f64, String, f64)> = None; // ratio, pipe, limit
    for (id, result) in &results.pipe {
        let Some(pipe) = project.network.pipes.get(id) else {
            continue;
        };
        let at_valve = valves.contains(&pipe.from) || valves.contains(&pipe.to);
        let limit = if at_valve { valve_limit } else { general };
        let Some(limit) = limit.filter(|limit| limit.is_finite() && *limit > 0.0) else {
            continue;
        };
        let ratio = result.velocity_m_s / limit;
        if worst
            .as_ref()
            .map(|(value, _, _)| ratio > *value)
            .unwrap_or(true)
        {
            worst = Some((ratio, pipe.number.clone(), limit));
        }
    }

    match worst {
        Some((ratio, number, limit)) => {
            let actual = ratio * limit;
            Check::new(
                ids::VELOCITY,
                "Warning — flow velocity",
                format!(
                    "Velocity ≤ {:.1} m/s in pipes, ≤ {:.1} m/s at valves (Annex G.1.3)",
                    general.unwrap_or(limit),
                    valve_limit.unwrap_or(limit)
                ),
                format!(
                    "highest {actual:.2} m/s in {number} ({:.0} % of its {limit:.1} m/s limit)",
                    ratio * 100.0
                ),
                Some(ratio <= 1.0 + tolerance(1.0)),
                velocity_clause(standard),
            )
        }
        None => Check::new(
            ids::VELOCITY,
            "Flow velocity",
            "velocity limits apply only where the standard states them",
            "no flowing pipe result",
            None,
            velocity_clause(standard),
        ),
    }
}

fn max_pressure_check(
    standard: Standard,
    basis: &DesignBasis,
    results: &Results,
    active: &BTreeSet<EmitterId>,
) -> Check {
    let max = active
        .iter()
        .filter_map(|id| results.emitter.get(id))
        .map(|result| result.pressure.bar())
        .fold(0.0_f64, f64::max);
    match basis.max_system_pressure_bar {
        Some(limit) => Check::new(
            ids::MAX_PRESSURE,
            "Maximum pressure at a sprinkler",
            format!("Sprinkler pressure ≤ {limit:.2} bar"),
            format!("highest {max:.3} bar"),
            Some(max <= limit + tolerance(limit)),
            max_pressure_clause(standard),
        ),
        None => Check::new(
            ids::MAX_PRESSURE,
            "Maximum pressure at a sprinkler",
            format!("{standard} states no maximum sprinkler pressure"),
            format!("highest {max:.3} bar"),
            None,
            max_pressure_clause(standard),
        ),
    }
}

// ---------------------------------------------------------------------------
// Supply / demand
// ---------------------------------------------------------------------------

fn supply_demand(
    basis: &DesignBasis,
    results: &Results,
    active: &BTreeSet<EmitterId>,
    supply: &SupplyBoundary,
) -> SupplyDemand {
    let sprinkler_flow_lpm: f64 = active
        .iter()
        .filter_map(|id| results.emitter.get(id))
        .map(|result| result.flow.l_min())
        .sum();
    let hose_allowance_lpm = basis.hose_allowance_l_min.unwrap_or(0.0);
    let total_flow_lpm = sprinkler_flow_lpm + hose_allowance_lpm;
    let duration_min = basis.duration_min;
    let water_volume_m3 = total_flow_lpm * duration_min.unwrap_or(0.0) / 1000.0;

    SupplyDemand {
        sprinkler_flow_lpm,
        hose_allowance_lpm,
        total_flow_lpm,
        required_pressure_bar: supply.required_bar,
        available_pressure_bar: supply.available_bar,
        reserve_bar: supply.reserve_bar,
        duration_min,
        water_volume_m3,
    }
}

fn supply_check(standard: Standard, supply: &SupplyDemand) -> Check {
    let Some(required) = supply.required_pressure_bar else {
        return Check::new(
            ids::SUPPLY_PRESSURE,
            "Water supply pressure",
            "no required supply pressure: the run has no sprinkler minimum pressure",
            match supply.available_pressure_bar {
                Some(available) => format!("available {available:.2} bar"),
                None => "no supply pressure in the project".to_string(),
            },
            None,
            supply_clause(standard),
        );
    };
    let requirement = format!(
        "Supply pressure ≥ {required:.2} bar at {:.0} l/min",
        supply.total_flow_lpm
    ) + &if supply.hose_allowance_lpm > 0.0 {
        format!(
            " (incl. {:.0} l/min hose allowance)",
            supply.hose_allowance_lpm
        )
    } else {
        String::new()
    };
    let (actual, passed) = match supply.available_pressure_bar {
        Some(available) => (
            format!(
                "available {available:.2} bar, reserve {}",
                supply
                    .reserve_bar
                    .map(|reserve| format!("{reserve:.2} bar"))
                    .unwrap_or_else(|| "–".to_string())
            ),
            Some(at_least(available, required)),
        ),
        None => (
            format!("required {required:.2} bar; no supply pressure in the project"),
            None,
        ),
    };
    Check::new(
        ids::SUPPLY_PRESSURE,
        "Water supply pressure",
        requirement,
        actual,
        passed,
        supply_clause(standard),
    )
}

fn water_volume_check(standard: Standard, supply: &SupplyDemand) -> Check {
    let actual = format!(
        "{:.2} m³ = {:.0} l/min × {} min",
        supply.water_volume_m3,
        supply.total_flow_lpm,
        supply
            .duration_min
            .map(|duration| format!("{duration:.0}"))
            .unwrap_or_else(|| "?".to_string())
    );
    Check::new(
        ids::WATER_VOLUME,
        "Required water volume",
        "Water volume = total flow × duration",
        actual,
        Some(supply.duration_min.is_some() && supply.total_flow_lpm > 0.0),
        duration_clause(standard),
    )
}

// ---------------------------------------------------------------------------
// Clause and source text
// ---------------------------------------------------------------------------

fn density_clause(standard: Standard) -> &'static str {
    match standard {
        Standard::VdsCea4001 => "VdS CEA 4001 §6.01 Table 6.01 / G.3.1",
        Standard::Nfpa13_2025 => "NFPA 13 (2025) §28.2.4.7.1",
        Standard::FmDs3_0 => "FM DS 3-0 §2.2 (F-40) / DS 3-26 Table 2.3.1.10",
    }
}

fn pressure_clause(standard: Standard) -> &'static str {
    match standard {
        Standard::VdsCea4001 => "VdS CEA 4001 Table G.05 (G.3.4)",
        Standard::Nfpa13_2025 => "NFPA 13 (2025) §28.2.4.11.1",
        Standard::FmDs3_0 => "FM DS 2-0 §2.5.1.1.2 / DS 3-26 §2.3.1.11",
    }
}

fn area_clause(standard: Standard) -> &'static str {
    match standard {
        Standard::VdsCea4001 => "VdS CEA 4001 §6.01 Table 6.01",
        Standard::Nfpa13_2025 => "NFPA 13 (2025) §19.2.3.1.1 Table 19.2.3.1.1",
        Standard::FmDs3_0 => "FM DS 3-26 Table 2.3.1.10",
    }
}

fn discharge_clause(standard: Standard) -> &'static str {
    match standard {
        Standard::VdsCea4001 => "VdS CEA 4001 G.3.1 / §8.3.2.2",
        Standard::Nfpa13_2025 => "NFPA 13 (2025) §28.2.4.2.5 / §28.2.4.7.1",
        Standard::FmDs3_0 => "FM DS 3-0 F-40/F-45 (density format)",
    }
}

fn coverage_clause(standard: Standard) -> &'static str {
    match standard {
        Standard::VdsCea4001 => "VdS CEA 4001 Table 11.01 (§11.2)",
        Standard::Nfpa13_2025 => "NFPA 13 (2025) §9.5.2 / §28.2.4.6.3",
        Standard::FmDs3_0 => "FM DS 2-0 spacing tables",
    }
}

fn k_factor_clause(standard: Standard) -> &'static str {
    match standard {
        Standard::VdsCea4001 => "VdS CEA 4001 Table 12.01 / Table G.05",
        Standard::Nfpa13_2025 => "NFPA 13 (2025) Ch. 21",
        Standard::FmDs3_0 => "FM DS 2-0 Table 2.5.2.1.1(b)",
    }
}

fn pipe_diameter_clause(standard: Standard) -> &'static str {
    match standard {
        Standard::VdsCea4001 => "VdS CEA 4001 G.3.5",
        Standard::Nfpa13_2025 => "NFPA 13 (2025) §28.2.1.2",
        Standard::FmDs3_0 => "FM DS 2-0 pipe tables",
    }
}

fn velocity_clause(standard: Standard) -> &'static str {
    match standard {
        Standard::VdsCea4001 => "VdS CEA 4001 Annex G.1.3",
        Standard::Nfpa13_2025 => "NFPA 13 (2025) §28.2.1.4 (no limit)",
        Standard::FmDs3_0 => "FM DS 3-0 §2 (no velocity limit)",
    }
}

fn max_pressure_clause(standard: Standard) -> &'static str {
    match standard {
        Standard::VdsCea4001 => "VdS CEA 4001 §6.4.2",
        Standard::Nfpa13_2025 => "NFPA 13 (2025) §28.2.4.12",
        Standard::FmDs3_0 => "FM DS 3-0 (no maximum stated)",
    }
}

fn supply_clause(standard: Standard) -> &'static str {
    match standard {
        Standard::VdsCea4001 => "VdS CEA 4001 §9.7.4 / §3.4.4 (P-12)",
        Standard::Nfpa13_2025 => "NFPA 13 (2025) §28.2.1.6 / §19.1.4.2",
        Standard::FmDs3_0 => "FM DS 3-0 P-26/P-27 (supply curve)",
    }
}

fn duration_clause(standard: Standard) -> &'static str {
    match standard {
        Standard::VdsCea4001 => "VdS CEA 4001 §7.1.1 / §8.3.2.2",
        Standard::Nfpa13_2025 => "NFPA 13 (2025) Table 19.2.3.1.2",
        Standard::FmDs3_0 => "FM DS 3-0 F-65 / DS 3-26 §2.3.1.10",
    }
}

/// Data the model does not currently carry for full standard coverage.
pub fn model_data_gaps(standard: Standard) -> &'static [&'static str] {
    match standard {
        Standard::VdsCea4001 => &[
            "both most- and least-favourable operating areas (G.3.2 / P-05): Results carries one solved run",
            "ring/junction closure tolerances (G.1.5): Results has no per-loop closure residual",
            "in-rack level simultaneity and aisle-width counting (6.2.3.3): only emitter membership is modelled",
            "hydrant / fire-service loads (7.2.2 / F-20): the hose allowance is a project input, not a table value",
            "NPSH and pump-duty checks (9.6.2 / 9.7): no NPSH or rated-flow fields in the model",
            "supply type by countable sprinkler count (Table 8.04): no countable-sprinkler field",
        ],
        Standard::Nfpa13_2025 => &[
            "design-area adjustments (19.2.3.2): model needs ceiling height, construction, quick-response and dry-pipe flags",
            "normal-pressure method (28.2.2.2): Results.velocity_pressure is not populated by the solver",
            "storage/in-rack demand (Ch. 20–25): model needs commodity, storage class and rack layout",
            "hose connection count and locations (19.1.6.3): only a total allowance is modelled",
            "material-specific minimum pipe size (28.2.1.2): model needs the pipe material reliably",
        ],
        Standard::FmDs3_0 => &[
            "hazard category from the occupancy lists (DS 3-26 Tables C-1/C-2): header.hazard_class must already be HC-1/2/3",
            "ceiling-height column of DS 3-26 Table 2.3.1.10: read from legacy design.ceiling_height_m, default 9 m",
            "hose/duration from the occupancy-specific data sheet (§1.8): DS 3-0 has no numbers; DS 3-26 defaults are used",
            "supply duration and tank volume (P-28/F-65): the model carries no tank volume",
            "available/required NPSH and pump curves (P-26): no NPSH fields in the model",
        ],
    }
}

// ---------------------------------------------------------------------------
// Numeric helpers
// ---------------------------------------------------------------------------

fn tolerance(reference: f64) -> f64 {
    reference.abs().max(1.0) * 1.0e-6
}

/// `actual >= required` with a 1e-6 relative tolerance (solver and rounded
/// table values are never bit-exact).
fn at_least(actual: f64, required: f64) -> bool {
    actual.is_finite() && actual >= required - tolerance(required)
}

fn valve_nodes(project: &Project) -> BTreeSet<NodeId> {
    let mut nodes = BTreeSet::new();
    for valve in project.network.valves.values() {
        if let Some(node) = valve.from {
            nodes.insert(node);
        }
        if let Some(node) = valve.to {
            nodes.insert(node);
        }
    }
    nodes
}
