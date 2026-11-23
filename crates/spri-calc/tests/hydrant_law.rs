//! A hydrant without a prescribed flow is a **K-law outlet** (hydrants and
//! external elements are emitters with a K-factor), while
//! a hydrant with a `Durchflussmenge` stays a fixed node demand
//! (`K·√p_node`).
//!
//! The `.SPR` `ExtElem` group stores only K (`+0x60`) and `Mindestdruck`
//! (`d1`), no flow, so it discharges as `K·√p_node`.
//! These tests fail if `Emitter::is_pressure_dependent` / the solver regress to
//! treating every hydrant as a fixed draw.

use spri_calc::{solve_project_with_table, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_model::units::{Flow, KFactor};
use spri_model::{
    Emitter, EmitterId, EmitterKind, Length, Node, NodeId, Pipe, PipeRole, Pressure, Project,
    Supply, SupplyId, SupplyKind,
};

/// Feed at `supply_bar` → 10 m DN50 → hydrant at the far node.
fn network(supply_bar: f64, k: f64, min_flow_l_min: f64) -> (Project, EmitterId) {
    let mut project = Project::new();
    let feed = NodeId::new();
    project.network.insert_node(Node::new(feed, "E0"));
    let hydrant_node = NodeId::new();
    project.network.insert_node(Node::new(hydrant_node, "H1"));

    let mut supply = Supply::new(SupplyId::new(), "E0", feed);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(supply_bar));
    project.network.insert_supply(supply);

    let mut pipe = Pipe::new(
        spri_model::PipeId::new(),
        "H 1-1",
        feed,
        hydrant_node,
        PipeRole::Hauptverteilerleitung,
    );
    pipe.nominal_dn = 50;
    pipe.inner_diameter = default_equivalent_table()
        .inner_diameter(50)
        .expect("DN 50 in the built-in table");
    pipe.length = Length::from_m(10.0);
    project.network.insert_pipe(pipe);

    let id = EmitterId::new();
    let mut hydrant = Emitter::new(id, "X1", EmitterKind::Hydrant, hydrant_node);
    hydrant.k_factor = KFactor::from_l_min_bar(k, 0.5);
    hydrant.min_flow = Flow::from_l_min(min_flow_l_min);
    hydrant.min_pressure = Some(Pressure::from_bar(5.0));
    // The `.SPR` `ExtElem` importer sets this for a group without a
    // Durchflussmenge; a drawing hydrant with `min_flow == 0` stays inactive.
    hydrant.k_law_without_prescribed_flow = min_flow_l_min == 0.0;
    project.network.insert_emitter(hydrant);
    (project, id)
}

#[test]
fn hydrant_without_a_prescribed_flow_follows_the_k_law() {
    let (project, id) = network(4.0, 150.0, 0.0);
    let table = default_equivalent_table();
    let solution =
        solve_project_with_table(&project, &table, &CalcOptions::default()).expect("solve");
    let result = solution.emitter.get(&id).expect("hydrant result");
    let pressure_bar = result.pressure.bar();
    let expected = 150.0 * pressure_bar.sqrt();
    assert!(
        (result.flow.l_min() - expected).abs() <= 0.5,
        "K-law hydrant: flow {} l/min at {} bar, expected 150·√p = {} l/min",
        result.flow.l_min(),
        pressure_bar,
        expected
    );
    assert!(
        result.flow.l_min() > 250.0,
        "a K-law hydrant at ~4 bar is not the zero fixed demand: {} l/min",
        result.flow.l_min()
    );
    // The fixed 150 l/min demand of the old treatment would be 150.
    assert!(result.flow.l_min() > 151.0);
}

#[test]
fn hydrant_with_a_prescribed_flow_stays_a_fixed_demand() {
    let (project, id) = network(4.0, 150.0, 150.0);
    let table = default_equivalent_table();
    let solution =
        solve_project_with_table(&project, &table, &CalcOptions::default()).expect("solve");
    let result = solution.emitter.get(&id).expect("hydrant result");
    assert!(
        (result.flow.l_min() - 150.0).abs() <= 0.01,
        "fixed hydrant demand: {} l/min, expected 150",
        result.flow.l_min()
    );
    assert!(
        (solution.summary.total_demand.l_min() - 150.0).abs() <= 0.01,
        "total demand {} l/min, expected the fixed 150",
        solution.summary.total_demand.l_min()
    );
}
