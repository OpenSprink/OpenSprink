//! Dead-branch pruning must follow the solver graph.
//!
//! An own-link valve (`from != to`) joins two model nodes without a model
//! pipe. The pruner used to see a dead end behind it and zeroed a live pipe.

use spri_calc::{solve_project_with_table, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_model::ids::{EmitterId, NodeId, PipeId, SupplyId, ValveId};
use spri_model::network::{
    Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind, Valve, ValveKind,
};
use spri_model::units::{Length, Pressure};
use spri_model::Project;

#[test]
fn pipe_behind_an_own_link_valve_keeps_its_flow() {
    let mut project = Project::new();
    let supply_node = NodeId::new();
    let valve_from = NodeId::new();
    let valve_to = NodeId::new();
    let sprinkler_node = NodeId::new();
    for (index, id) in [supply_node, valve_from, valve_to, sprinkler_node]
        .into_iter()
        .enumerate()
    {
        project
            .network
            .insert_node(Node::new(id, format!("N{index}")));
    }
    let mut supply = Supply::new(SupplyId::new(), "E0", supply_node);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(5.0));
    project.network.insert_supply(supply);

    let mut feed = Pipe::new(
        PipeId::new(),
        "R1",
        supply_node,
        valve_from,
        PipeRole::Strangrohr,
    );
    feed.nominal_dn = 50;
    feed.length = Length::from_m(10.0);
    feed.c_factor = Some(120.0);
    project.network.insert_pipe(feed);

    let mut behind = Pipe::new(
        PipeId::new(),
        "R2",
        valve_to,
        sprinkler_node,
        PipeRole::Strangrohr,
    );
    behind.nominal_dn = 50;
    behind.length = Length::from_m(10.0);
    behind.c_factor = Some(120.0);
    let behind_id = behind.id;
    project.network.insert_pipe(behind);

    let mut valve = Valve::new(ValveId::new(), "V1", ValveKind::WetAlarm);
    valve.from = Some(valve_from);
    valve.to = Some(valve_to);
    project.network.insert_valve(valve);

    let mut sprinkler = Emitter::new(
        EmitterId::new(),
        "S1",
        EmitterKind::Sprinkler,
        sprinkler_node,
    );
    sprinkler.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(sprinkler);

    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve with an own-link valve");

    let behind = results.pipe.get(&behind_id).expect("pipe result");
    let total = results.summary.total_demand.l_min();
    assert!(total > 0.0, "the sprinkler discharges: {total}");
    assert!(
        behind.flow.l_min() > 0.0,
        "a live pipe behind the valve must carry the flow, got {}",
        behind.flow.l_min()
    );
    assert!(
        (behind.flow.l_min() - total).abs() < 1e-6,
        "all the water goes through the pipe behind the valve: {} vs {total}",
        behind.flow.l_min()
    );
    assert!(
        behind.friction_loss.bar() > 0.0,
        "a flowing pipe has friction, got {}",
        behind.friction_loss.bar()
    );
}
