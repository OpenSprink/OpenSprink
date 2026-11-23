//! Standard verification block (`Normprüfung`, standard check) after `SPRI_CALC`.
//!
//! `spri-design` answers *"does this calculation satisfy the applied standard,
//! requirement by requirement?"* ([`spri_design::check_project`]). This module
//! runs that check after a successful calculation, stores a compact
//! [`DesignSummary`] in the project record (`legacy["design.report"]`) and
//! renders the same rows in the dock panel, the results window and the report.
//!
//! The numerical requirements (density per sprinkler, minimum pressure, hose
//! allowance, duration, water volume) are P0; the formal pass/fail wording is
//! P2.
//!
//! Per-area data: the check runs with the selected design area's
//! density and area ([`spri_model::DesignArea::target_density_mm_min`],
//! [`spri_model::DesignArea::area_m2`]) overlaid on the project header, so a
//! per-area run uses that area's criteria instead of the global header values.
//!
//! Units: density `mm/min`, area `m²`, pressure `bar`, flow `l/min`,
//! volume `m³`, duration `min`.

use crate::i18n::{t, tf};
use crate::units::Quantity;
use ocs_plugin_api::host::HostApi;
use serde::{Deserialize, Serialize};
use spri_model::{DesignArea, Project};

/// Project-record key under which the last design summary is stored.
pub(crate) const LEGACY_KEY: &str = "design.report";

/// One requirement row of the compact block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct DesignCheckLine {
    /// Stable `spri-design` check id (`density-flow`, `min-pressure`, …).
    pub id: String,
    /// Short title (includes the sprinkler number where applicable).
    pub title: String,
    /// Requirement text from the standard.
    pub requirement: String,
    /// What the calculation produced.
    pub actual: String,
    /// `"pass"`, `"fail"` or `"open"` (model data missing).
    pub status: String,
}

/// Compact, serializable form of [`spri_design::DesignReport`] for the panel,
/// results window and report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct DesignSummary {
    /// Applied standard as text.
    pub standard: String,
    /// Hazard class used by the table lookup.
    pub hazard_class: String,
    /// Density with both unit systems where the source has them.
    pub density_text: String,
    /// Operating area with both unit systems.
    pub area_text: String,
    /// Standard/sprinkler minimum end-head pressure, bar.
    pub min_pressure_bar: Option<f64>,
    /// Hose-stream allowance added to the demand, l/min.
    pub hose_allowance_l_min: Option<f64>,
    /// Required supply duration, min.
    pub duration_min: Option<f64>,
    /// Required water volume (`total flow × duration`), m³.
    pub water_volume_m3: f64,
    /// Pressure required at the supply boundary, bar.
    pub required_pressure_bar: Option<f64>,
    /// Pressure available at the supply boundary, bar.
    pub available_pressure_bar: Option<f64>,
    /// `true` when no non-warning check failed.
    pub passed: bool,
    /// One row per requirement.
    pub checks: Vec<DesignCheckLine>,
}

impl DesignSummary {
    /// Number of failed non-warning checks.
    pub(crate) fn failure_count(&self) -> usize {
        self.checks
            .iter()
            .filter(|check| check.status == "fail")
            .count()
    }

    /// Number of checks whose model data is missing (`open`).
    pub(crate) fn open_count(&self) -> usize {
        self.checks
            .iter()
            .filter(|check| check.status == "open")
            .count()
    }

    /// Compact verdict line for the panel/results window.
    pub(crate) fn verdict_line(&self) -> String {
        let units = crate::units::current();
        let failures = self.failure_count();
        let open = self.open_count();
        let mut line = format!(
            "{} · {}",
            self.standard,
            if self.passed {
                t("design.requirements_met").to_string()
            } else {
                tf("design.requirement_s_not_met", &[("failures", &failures)])
            }
        );
        if open > 0 {
            line.push_str(&tf("design.open_value_s", &[("open", &open)]));
        }
        line.push_str(&tf(
            "design.required_supply_bar",
            &[(
                "required_pressure_bar",
                &self
                    .required_pressure_bar
                    .map(|bar| units.format(Quantity::Pressure, bar, 2))
                    .unwrap_or_else(|| "–".to_string()),
            )],
        ));
        line
    }

    /// The key figures line (density, pressure, hose, duration, volume).
    pub(crate) fn figures_line(&self) -> String {
        let units = crate::units::current();
        tf(
            "design.density_area_min_pressure_hose",
            &[
                ("density_text", &self.density_text),
                ("area_text", &self.area_text),
                (
                    "min_pressure_bar",
                    &self
                        .min_pressure_bar
                        .map(|bar| {
                            tf(
                                "design.bar",
                                &[("bar", &units.format(Quantity::Pressure, bar, 2))],
                            )
                        })
                        .unwrap_or_else(|| "–".to_string()),
                ),
                (
                    "hose_allowance_l_min",
                    &self
                        .hose_allowance_l_min
                        .map(|flow| {
                            tf(
                                "design.l_min",
                                &[("flow", &units.format(Quantity::Flow, flow, 0))],
                            )
                        })
                        .unwrap_or_else(|| "–".to_string()),
                ),
                (
                    "duration_min",
                    &self
                        .duration_min
                        .map(|minutes| tf("design.min", &[("minutes", &format!("{:.0}", minutes))]))
                        .unwrap_or_else(|| "–".to_string()),
                ),
                (
                    "water_volume_m3",
                    &units.format(Quantity::Volume, self.water_volume_m3, 1),
                ),
            ],
        )
    }
}

/// Resolves the design area of a run: the index the calculation just chose,
/// else the area the stored results belong to.
pub(crate) fn active_area(project: &Project, area_index: Option<usize>) -> Option<&DesignArea> {
    match area_index {
        Some(index) => project
            .design_areas
            .get(index.min(project.design_areas.len().saturating_sub(1))),
        None => crate::features::dry::design_area_of_results(project),
    }
}

/// Runs `spri-design` for `project` and stores the compact summary in the
/// project record. Returns the summary, or `None` when the standard/hazard
/// class is not resolvable (the calculation itself still succeeds).
pub(crate) fn capture(
    host: &mut dyn HostApi,
    project: &mut Project,
    area_index: Option<usize>,
    figures: &crate::panel::SupplyFigures,
) -> Option<DesignSummary> {
    match summary_from_figures(project, area_index, figures) {
        Some(summary) => {
            match serde_json::to_value(&summary) {
                Ok(value) => {
                    project.legacy.insert(LEGACY_KEY.to_string(), value);
                }
                Err(error) => host.push_info(&tf(
                    "design.design_check_could_not_be",
                    &[("error", &error)],
                )),
            }
            Some(summary)
        }
        None => {
            project.legacy.remove(LEGACY_KEY);
            host.push_info(t("design.standard_check_not_available_set"));
            None
        }
    }
}

/// A design-basis value in the display units, or the "not stated" note.
fn basis_text(value_si: Option<f64>, quantity: crate::units::Quantity, decimals: usize) -> String {
    match value_si {
        Some(value) => crate::units::current().format(quantity, value, decimals),
        None => t("design.not_stated").to_string(),
    }
}

/// Computes the summary for `project` with the selected area's per-area data
/// overlaid on the header.
pub(crate) fn summary_from(project: &Project, area_index: Option<usize>) -> Option<DesignSummary> {
    // One supply model for the panel, report and standard check: the
    // calculation's `SupplyFigures`, not a second check-local one.
    let figures = crate::calc::export::supply_figures(project, project.results.as_ref()?);
    summary_from_figures(project, area_index, &figures)
}

fn summary_from_figures(
    project: &Project,
    area_index: Option<usize>,
    figures: &crate::panel::SupplyFigures,
) -> Option<DesignSummary> {
    let mut checked = project.clone();
    // The check of stored results reads the header the run read.
    checked.header = crate::features::dry::run_header(project).clone();
    // One standard source: the run settings, not the mirror.
    checked.header.standard = crate::features::dry::run_standard(project)
        .label()
        .to_string();
    if let Some(area) = active_area(project, area_index) {
        if area.target_density_mm_min.is_finite() && area.target_density_mm_min > 0.0 {
            checked.header.design_density_mm_min = area.target_density_mm_min;
        }
        if area.area_m2.is_finite() && area.area_m2 > 0.0 {
            checked.header.design_area_m2 = area.area_m2;
        }
    }
    let boundary = spri_design::SupplyBoundary {
        required_bar: figures.required_bar,
        available_bar: figures.available_bar,
        reserve_bar: figures.reserve_bar(),
    };
    let report = spri_design::check_project(&checked, &boundary).ok()?;
    Some(DesignSummary {
        standard: report.standard.to_string(),
        hazard_class: report.basis.hazard_class.clone(),
        density_text: basis_text(
            report.basis.design_density_mm_min,
            crate::units::Quantity::Density,
            2,
        ),
        area_text: basis_text(report.basis.design_area_m2, crate::units::Quantity::Area, 2),
        min_pressure_bar: report.basis.min_end_head_pressure_bar,
        hose_allowance_l_min: if report.supply.hose_allowance_lpm > 0.0 {
            Some(report.supply.hose_allowance_lpm)
        } else {
            report.basis.hose_allowance_l_min
        },
        duration_min: report.supply.duration_min,
        water_volume_m3: report.supply.water_volume_m3,
        required_pressure_bar: report.supply.required_pressure_bar,
        available_pressure_bar: report.supply.available_pressure_bar,
        passed: report.passed(),
        checks: report
            .checks
            .iter()
            .map(|check| DesignCheckLine {
                id: check.id.to_string(),
                title: check.title.clone(),
                requirement: check.requirement.clone(),
                actual: check.actual.clone(),
                status: match check.passed {
                    Some(true) => "pass",
                    Some(false) if spri_design::is_warning(check) => "warning",
                    Some(false) => "fail",
                    None => "open",
                }
                .to_string(),
            })
            .collect(),
    })
}

/// The stored summary, or one recomputed from the stored results (older
/// drawings calculated before this block existed).
pub(crate) fn from_project(project: &Project) -> Option<DesignSummary> {
    if let Some(value) = project.legacy.get(LEGACY_KEY) {
        if let Ok(summary) = serde_json::from_value(value.clone()) {
            return Some(summary);
        }
    }
    if project.results.is_some() {
        summary_from(project, None)
    } else {
        None
    }
}

/// Compact panel/results-window lines for the standard check.
pub(crate) fn panel_lines(project: &Project) -> Vec<String> {
    let Some(summary) = from_project(project) else {
        return Vec::new();
    };
    let mut lines = vec![summary.verdict_line(), summary.figures_line()];
    for check in summary.checks.iter().take(12) {
        lines.push(format!(
            "  {} {}: {}",
            status_symbol(&check.status),
            check.title,
            check.actual
        ));
    }
    if summary.checks.len() > 12 {
        lines.push(tf(
            "design.more",
            &[("value", &(summary.checks.len() - 12))],
        ));
    }
    lines
}

/// Prints the compact block to the OCS command line (first rows only; the
/// panel and report carry the full list).
pub(crate) fn print_summary(host: &mut dyn HostApi, project: &Project, prefix: &str) {
    let Some(summary) = from_project(project) else {
        return;
    };
    host.push_info(&format!("{prefix}: {}", summary.verdict_line()));
    host.push_info(&format!("{prefix}: {}", summary.figures_line()));
    for check in summary.checks.iter().take(4) {
        host.push_info(&format!(
            "{prefix}: {} {} — {}",
            status_symbol(&check.status),
            check.title,
            check.actual
        ));
    }
}

/// Symbol shown in front of a requirement row.
pub(crate) fn status_symbol(status: &str) -> &'static str {
    match status {
        "pass" => "✓",
        "fail" => "✗",
        "warning" => "!",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_model::{DesignArea, DesignAreaId, Project};

    fn project_with_area(density: f64, area_m2: f64) -> Project {
        let mut project = Project::new();
        project.header.standard = "VdS CEA 4001".to_string();
        project.header.hazard_class = "OH2".to_string();
        let mut area = DesignArea::new(DesignAreaId::new(), "1", density, area_m2);
        area.members = Vec::new();
        project.design_areas.push(area);
        project
    }

    #[test]
    fn active_area_follows_the_calculation_selection() {
        let project = project_with_area(5.0, 144.0);
        let area = active_area(&project, None).expect("area");
        assert_eq!(area.target_density_mm_min, 5.0);
        assert_eq!(area.area_m2, 144.0);
    }

    #[test]
    fn stored_design_check_keeps_the_run_area_after_a_dialog_change() {
        // The dialog choice is for the next run; the check of
        // stored results stays with the run snapshot's area.
        let mut project = project_with_area(5.0, 144.0);
        let first_id = project.design_areas[0].id;
        let second = DesignArea::new(DesignAreaId::new(), "2", 10.0, 200.0);
        let second_id = second.id;
        project.design_areas.push(second);
        project.header.active_area_number = "1".to_string();
        project.results = Some(spri_model::Results {
            run: Some(spri_model::RunSnapshot {
                active_area_id: Some(second_id),
                active_area_index: Some(1),
                ..spri_model::RunSnapshot::default()
            }),
            ..spri_model::Results::default()
        });
        assert_eq!(project.design_areas[0].id, first_id);
        let area = active_area(&project, None).expect("stored area");
        assert_eq!(area.number, "2");
        assert!((area.area_m2 - 200.0).abs() < 1e-9);
    }

    #[test]
    fn panel_lines_render_a_stored_summary() {
        let mut project = project_with_area(5.0, 144.0);
        let summary = DesignSummary {
            standard: "VdS CEA 4001".to_string(),
            hazard_class: "OH2".to_string(),
            density_text: "5.00 mm/min".to_string(),
            area_text: "144.00 m²".to_string(),
            min_pressure_bar: Some(0.35),
            hose_allowance_l_min: Some(0.0),
            duration_min: Some(40.0),
            water_volume_m3: 12.5,
            required_pressure_bar: Some(4.2),
            available_pressure_bar: Some(5.0),
            passed: true,
            checks: vec![DesignCheckLine {
                id: "density-flow".to_string(),
                title: "Sprinkler S1 density flow".to_string(),
                requirement: "flow ≥ 5.00 mm/min × 12.00 m² = 60.0 l/min".to_string(),
                actual: "80.0 l/min".to_string(),
                status: "pass".to_string(),
            }],
        };
        project.legacy.insert(
            LEGACY_KEY.to_string(),
            serde_json::to_value(&summary).expect("serialize"),
        );
        let lines = panel_lines(&project);
        assert!(lines.iter().any(|line| line.contains("5.00 mm/min")));
        assert!(lines.iter().any(|line| line.contains("Sprinkler S1")));
        assert!(lines.iter().any(|line| line.contains("12.5 m³")));
    }

    #[test]
    fn missing_standard_yields_no_summary() {
        let project = Project::new();
        assert!(summary_from(&project, None).is_none());
    }
}
