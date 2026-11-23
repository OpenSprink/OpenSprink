//! Emitter predicates and required-flow figures shared by every output.
//!
//! One source for the report HTML, the CSV exports, the PDF and the results
//! window. Before this module each renderer had its own copy:
//! HTML/CSV printed a project-density fallback and listed nozzles, the PDF and
//! results window required an assigned design area and listed sprinklers only.

use spri_model::{Emitter, EmitterKind, Project};

/// Whether `emitter` discharges through a sprinkler/nozzle K-law.
///
/// Hydrants and external elements are fixed node demands, not sprinklers, and
/// must not appear in the sprinkler table or the design-density selection.
pub(crate) fn is_sprinkler(emitter: &Emitter) -> bool {
    matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle)
}

/// Required flow of one emitter in l/min: the solver crate's single
/// definition `max(K·p_min^n, |q_input|, coverage·density)`
/// ([`spri_calc::scenario::emitter_required_flow_l_min`]), shared with the
/// worst-sprinkler ranking.
pub(crate) fn required_emitter_flow(project: &Project, emitter: &Emitter) -> Option<f64> {
    spri_calc::scenario::emitter_required_flow_l_min(project, emitter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_model::{EmitterId, KFactor, Pressure};

    #[test]
    fn required_flow_is_the_larger_of_area_demand_and_minimum_pressure_flow() {
        let mut project = Project::new();
        project.header.design_density_mm_min = 5.0;
        let mut emitter = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, {
            spri_model::NodeId::new()
        });
        emitter.coverage_area_m2 = Some(12.0);
        emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        emitter.min_pressure = Some(Pressure::from_bar(0.5));
        // 5 mm/min × 12 m² = 60 l/min beats K√p = 80·√0.5 ≈ 56.6 l/min.
        let flow = required_emitter_flow(&project, &emitter).expect("required flow");
        assert!((flow - 60.0).abs() < 1e-9, "{flow}");
        // A high minimum pressure flips the larger term.
        emitter.min_pressure = Some(Pressure::from_bar(2.0));
        let flow = required_emitter_flow(&project, &emitter).expect("required flow");
        assert!((flow - 80.0 * 2.0f64.sqrt()).abs() < 1e-9, "{flow}");
    }

    #[test]
    fn hydrants_are_not_sprinklers() {
        let emitter = Emitter::new(
            EmitterId::new(),
            "H1",
            EmitterKind::Hydrant,
            spri_model::NodeId::new(),
        );
        assert!(!is_sprinkler(&emitter));
        let nozzle = Emitter::new(
            EmitterId::new(),
            "D1",
            EmitterKind::Nozzle,
            spri_model::NodeId::new(),
        );
        assert!(is_sprinkler(&nozzle));
    }
}
