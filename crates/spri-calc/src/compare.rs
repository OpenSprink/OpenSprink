//! Comparison of a solved run with a `WASSER.DAT` result, using the
//! engineering tolerances defined here.
//!
//! The tolerance table is the single source for the regression test and
//! the comparison command; they import
//! [`engineering_tolerance`] / [`print_tolerance`] from here instead of keeping
//! a copy.

use spri_model::{Project, Results};

/// Engineering tolerance of one quantity.
///
/// * pressure / Δp: `0.01 bar`
/// * flow: `max(1 % of the reference, 0.5 l/min)`
/// * velocity: `0.02 m/s`
/// * lengths / diameters / heights: `0.01 m` / `0.01 mm`
pub fn engineering_tolerance(quantity: &str, golden: f64) -> f64 {
    match quantity {
        "p_start" | "p_end" | "dp" => 0.01,
        "q_pipe" | "q_sprinkler" | "cover_q_hydr" | "cover_q_nenn" | "cover_q_reserve" => {
            (golden.abs() * 0.01).max(0.5)
        }
        "v" | "cover_v_max" => 0.02,
        "length"
        | "hydraulic_length"
        | "cover_height"
        | "cover_lowest_height"
        | "per_dn_length"
        | "equivalent_length" => 0.01,
        "diameter" => 0.01,
        "height" => 0.01,
        "k_factor" => 0.5,
        "friction_gradient" => 0.001,
        _ => 0.01,
    }
}

/// Print-exact tolerance: half a unit of the printed last digit.
pub fn print_tolerance(quantity: &str) -> f64 {
    match quantity {
        "p_start" | "p_end" | "cover_p_nenn" | "cover_p_reserve" => 0.0005,
        "dp" | "friction_gradient" => 0.00005,
        "q_pipe" | "q_sprinkler" | "cover_q_nenn" => 0.05,
        "cover_q_hydr" | "cover_q_reserve" => 0.005,
        "v" | "cover_v_max" => 0.005,
        "length"
        | "hydraulic_length"
        | "cover_height"
        | "cover_lowest_height"
        | "per_dn_length"
        | "equivalent_length" => 0.005,
        "diameter" | "height" => 0.005,
        "k_factor" => 0.5,
        _ => 0.005,
    }
}

/// One compared figure.
#[derive(Debug, Clone, PartialEq)]
pub struct Deviation {
    /// Element designation (`pipe`, node number, sprinkler number).
    pub element: String,
    /// Quantity key (`p_end`, `q_pipe`, `v`, `dp`, `q_sprinkler`).
    pub quantity: &'static str,
    /// Reference value from `WASSER.DAT`.
    pub golden: f64,
    /// Our solved value.
    pub ours: f64,
    /// Engineering tolerance of this figure.
    pub tolerance: f64,
    /// Unit shown in the report.
    pub unit: &'static str,
}

impl Deviation {
    /// `ours - golden`.
    pub fn delta(&self) -> f64 {
        self.ours - self.golden
    }

    /// Whether the deviation is inside the engineering tolerance.
    pub fn within(&self) -> bool {
        self.delta().abs() <= self.tolerance
    }
}

/// Result of [`compare_results`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ComparisonReport {
    /// Every compared figure, in pipe → node → sprinkler order.
    pub deviations: Vec<Deviation>,
    /// Figures the reference file has and our run does not (a mapping failure).
    pub missing: Vec<String>,
}

impl ComparisonReport {
    /// Deviations outside the engineering tolerance, worst first.
    pub fn failures(&self) -> Vec<&Deviation> {
        let mut failures: Vec<&Deviation> = self
            .deviations
            .iter()
            .filter(|deviation| !deviation.within())
            .collect();
        failures.sort_by(|a, b| {
            let a = a.delta().abs() / a.tolerance.max(1e-12);
            let b = b.delta().abs() / b.tolerance.max(1e-12);
            b.total_cmp(&a)
        });
        failures
    }

    /// Largest `|Δ| / tolerance` over all figures.
    pub fn worst_ratio(&self) -> f64 {
        self.deviations
            .iter()
            .map(|deviation| deviation.delta().abs() / deviation.tolerance.max(1e-12))
            .fold(0.0, f64::max)
    }

    /// Number of figures compared.
    pub fn compared(&self) -> usize {
        self.deviations.len()
    }
}

/// Compares every pipe, node and emitter the reference run contains.
pub fn compare_results(project: &Project, ours: &Results, golden: &Results) -> ComparisonReport {
    let mut report = ComparisonReport::default();

    for (id, theirs) in &golden.pipe {
        let Some(name) = project
            .network
            .pipes
            .get(id)
            .map(|pipe| pipe.number.clone())
        else {
            report
                .missing
                .push(format!("WASSER.DAT pipe {id:?} is not in the project"));
            continue;
        };
        let Some(mine) = ours.pipe.get(id) else {
            report.missing.push(format!("no result for pipe {name}"));
            continue;
        };
        push(
            &mut report,
            &name,
            "q_pipe",
            theirs.flow.l_min(),
            mine.flow.l_min(),
            "l/min",
        );
        push(
            &mut report,
            &name,
            "v",
            theirs.velocity_m_s,
            mine.velocity_m_s,
            "m/s",
        );
        push(
            &mut report,
            &name,
            "dp",
            theirs.friction_loss.bar(),
            mine.friction_loss.bar(),
            "bar",
        );
    }

    for (id, theirs) in &golden.node {
        let Some(name) = project
            .network
            .nodes
            .get(id)
            .map(|node| node.number.clone())
        else {
            report
                .missing
                .push(format!("WASSER.DAT node {id:?} is not in the project"));
            continue;
        };
        let Some(mine) = ours.node.get(id) else {
            report.missing.push(format!("no result for node {name}"));
            continue;
        };
        push(
            &mut report,
            &name,
            "p_end",
            theirs.pressure.bar(),
            mine.pressure.bar(),
            "bar",
        );
    }

    for (id, theirs) in &golden.emitter {
        let Some(name) = project
            .network
            .emitters
            .get(id)
            .map(|emitter| emitter.number.clone())
        else {
            report
                .missing
                .push(format!("WASSER.DAT sprinkler {id:?} is not in the project"));
            continue;
        };
        let Some(mine) = ours.emitter.get(id) else {
            report
                .missing
                .push(format!("no result for sprinkler {name}"));
            continue;
        };
        push(
            &mut report,
            &name,
            "q_sprinkler",
            theirs.flow.l_min(),
            mine.flow.l_min(),
            "l/min",
        );
        push(
            &mut report,
            &name,
            "p_end",
            theirs.pressure.bar(),
            mine.pressure.bar(),
            "bar",
        );
    }

    // Totals are a report figure in their own right.
    push(
        &mut report,
        "Σ",
        "q_sprinkler",
        golden.summary.total_demand.l_min(),
        ours.summary.total_demand.l_min(),
        "l/min",
    );
    report
}

fn push(
    report: &mut ComparisonReport,
    element: &str,
    quantity: &'static str,
    golden: f64,
    ours: f64,
    unit: &'static str,
) {
    report.deviations.push(Deviation {
        element: element.to_string(),
        quantity,
        golden,
        ours,
        tolerance: engineering_tolerance(quantity, golden),
        unit,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tolerances_match_the_engineering_contract() {
        assert_eq!(engineering_tolerance("p_end", 1.0), 0.01);
        assert_eq!(engineering_tolerance("q_pipe", 100.0), 1.0);
        assert_eq!(engineering_tolerance("q_pipe", 10.0), 0.5);
        assert_eq!(engineering_tolerance("v", 2.0), 0.02);
        assert_eq!(print_tolerance("p_end"), 0.0005);
    }

    #[test]
    fn a_deviation_slightly_over_tolerance_fails() {
        let deviation = Deviation {
            element: "R 1-1".to_string(),
            quantity: "p_end",
            golden: 1.0,
            ours: 1.011,
            tolerance: engineering_tolerance("p_end", 1.0),
            unit: "bar",
        };
        assert!(!deviation.within());
        let report = ComparisonReport {
            deviations: vec![deviation],
            missing: Vec::new(),
        };
        assert_eq!(report.failures().len(), 1);
    }
}
