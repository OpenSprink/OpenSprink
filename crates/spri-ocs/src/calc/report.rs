//! Results summary on the command line (§2.8).
//!
//! The interactive results window lives in [`crate::calc::results_window`]; the
//! command-line summary stays here because it is also printed right after a
//! successful calculation.

use crate::i18n::{t, tf};
use crate::units::Quantity;
use ocs_plugin_api::host::HostApi;
use spri_model::Project;

use crate::panel::SupplyFigures;

/// Print the one-screen summary to the OCS command line.
pub fn print_summary(host: &mut dyn HostApi, project: &Project, figures: &SupplyFigures) {
    let units = crate::units::current();
    let Some(results) = &project.results else {
        host.push_info(t("report.no_results"));
        return;
    };
    let summary = &results.summary;
    let iterations = summary
        .iterations
        .map(|iterations| iterations.to_string())
        .unwrap_or_else(|| "-".to_string());
    host.push_info(&tf(
        "report.calc_summary",
        &[
            ("nodes", &project.network.nodes.len()),
            ("pipes", &project.network.pipes.len()),
            ("emitters", &project.network.emitters.len()),
            (
                "demand",
                &units.format(Quantity::Flow, summary.total_demand.l_min(), 2),
            ),
            ("iterations", &iterations),
        ],
    ));
    if let Some(available) = figures.available_bar {
        let margin = figures.required_bar.map(|required| {
            if required < 0.0 {
                tf(
                    "report.surplus",
                    &[("bar", &units.format(Quantity::Pressure, -required, 3))],
                )
            } else {
                tf(
                    "report.required",
                    &[("bar", &units.format(Quantity::Pressure, required, 3))],
                )
            }
        });
        host.push_info(&tf(
            "report.supply_pressure",
            &[
                ("available", &units.format(Quantity::Pressure, available, 3)),
                ("margin", &margin.unwrap_or_default()),
            ],
        ));
    }
    for pump in &figures.pumps {
        host.push_info(&tf(
            "report.pump",
            &[
                ("label", &pump.label),
                ("flow", &units.format(Quantity::Flow, pump.flow_l_min, 1)),
                ("head", &units.format(Quantity::Pressure, pump.head_bar, 3)),
                (
                    "suction",
                    &units.format(Quantity::Pressure, pump.suction_bar, 3),
                ),
                (
                    "discharge",
                    &units.format(Quantity::Pressure, pump.discharge_bar, 3),
                ),
            ],
        ));
    }
    let envelope = crate::calc::export::pressure_envelope(results);
    let min_sprinkler = envelope.map_or(0.0, |envelope| envelope.min_bar);
    let max_sprinkler = envelope.map_or(0.0, |envelope| envelope.max_bar);
    let max_velocity = crate::calc::export::max_velocity(results);
    host.push_info(&tf(
        "report.sprinklers",
        &[
            (
                "min",
                &units.format_value(Quantity::Pressure, min_sprinkler, 3),
            ),
            ("max", &units.format(Quantity::Pressure, max_sprinkler, 3)),
            (
                "velocity",
                &units.format(Quantity::Velocity, max_velocity, 2),
            ),
            ("warnings", &results.warnings.len()),
        ],
    ));
    for warning in &results.warnings {
        host.push_info(&tf(
            "report.warning",
            &[("code", &warning.code), ("message", &warning.message)],
        ));
    }
}
