//! Brute-force cross-check of the worst-sprinkler search on the grid demo:
//! prescribe each active head at its **effective** requirement
//! pressure `(q_required/K)^(1/n)` (`emitter_required_pressure_bar`),
//! solve the required supply pressure, and compare with
//! `search_worst_sprinkler_with_table`.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::BTreeSet;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_calc::scenario::{CalcMode, CalcScenario, MinPressureAtEmitters};
use spri_calc::CalcOptions;
use spri_catalog::default_equivalent_table;
use spri_model::EmitterId;
use spri_ocs::persist;

fn dispatch(host: &mut support::HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

#[test]
fn brute_force_worst_sprinkler_on_the_grid_demo() {
    let mut host = support::build_grid().expect("grid demo");
    assert!(dispatch(&mut host, "SPRI_CALC"), "calculate");
    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let area = project.design_areas.first().expect("design area");
    let active: BTreeSet<EmitterId> = area.members.iter().copied().collect();
    let catalog = default_equivalent_table();
    let options = CalcOptions::default();

    let mut table = Vec::new();
    for emitter in project
        .network
        .emitters
        .values()
        .filter(|emitter| active.contains(&emitter.id))
    {
        let target = spri_calc::scenario::emitter_required_pressure_bar(&project, emitter)
            .or_else(|| emitter.min_pressure.map(|p| p.bar()))
            .unwrap_or(spri_calc::scenario::DEFAULT_MIN_SPRINKLER_PRESSURE_BAR);
        let solution = spri_calc::solve_scenario_with_table(
            &project,
            &catalog,
            &options,
            &CalcScenario {
                active_emitters: Some(active.clone()),
                mode: CalcMode::RequiredPressureAtEmitter {
                    emitter: emitter.id,
                    target: MinPressureAtEmitters::from_bar(target),
                },
                ..CalcScenario::default()
            },
        )
        .expect("solve prescribed head");
        let supply = solution
            .supply_pressure
            .map(|p| p.bar())
            .unwrap_or(f64::NAN);
        let flow = solution.results.summary.total_demand.l_min();
        table.push((emitter.number.clone(), supply, flow));
    }
    table.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (number, supply, flow) in &table {
        println!("{number:>6}  supply {supply:8.4} bar  flow {flow:9.2} l/min");
    }
    let expected = table.first().expect("active heads");
    let searched = spri_calc::search_worst_sprinkler_with_table(
        &project,
        &catalog,
        &options,
        Some(&active),
        12.0,
    )
    .expect("two-pass search");
    let searched_number = project
        .network
        .emitters
        .get(&searched.worst.emitter)
        .map(|emitter| emitter.number.clone())
        .unwrap_or_default();
    println!(
        "brute force {expected:?}  search {searched_number} (pass 1 {:.3} bar)",
        searched.pass1_supply_bar
    );
    assert_eq!(
        searched_number, expected.0,
        "search must agree with the brute-force required supply pressure"
    );
    let searched_supply = searched
        .solution
        .supply_pressure
        .expect("pass 2 reports the feed pressure")
        .bar();
    assert!(
        (searched_supply - expected.1).abs() < 1e-3,
        "search feed {searched_supply:.4} bar vs brute-force {:.4} bar",
        expected.1
    );
}
