//! Floating islands: a part of the network with no path to
//! a supply has no physical pressure. It must be marked "not connected",
//! excluded from the summary min/max, named in a warning, and must not change
//! the live results.

use spri_calc::{solve_project_with_table, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind};
use spri_model::units::{KFactor, Length, Pressure};
use spri_model::{EmitterId, NodeId, PipeId, Project, SupplyId};

fn node(project: &mut Project, number: &str, elevation_m: f64) -> NodeId {
    let id = NodeId::new();
    project.network.insert_node(Node::new(id, number));
    project
        .network
        .nodes
        .get_mut(&id)
        .expect("just inserted")
        .elevation = Length::from_m(elevation_m);
    id
}

fn pipe(project: &mut Project, number: &str, from: NodeId, to: NodeId, length_m: f64) -> PipeId {
    let mut pipe = Pipe::new(PipeId::new(), number, from, to, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.inner_diameter = default_equivalent_table()
        .inner_diameter(50)
        .expect("DN 50 in the built-in table");
    pipe.length = Length::from_m(length_m);
    project.network.insert_pipe(pipe.clone());
    pipe.id
}

fn sprinkle(project: &mut Project, node: NodeId) {
    let mut emitter = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, node);
    emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    project.network.insert_emitter(emitter);
}

/// Live network: feed (6 bar) → middle → leaf (sprinkler).
fn live_network() -> (Project, NodeId) {
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let middle = node(&mut project, "2", 0.0);
    let leaf = node(&mut project, "3", 0.0);
    pipe(&mut project, "R 1-2", feed, middle, 10.0);
    pipe(&mut project, "R 2-3", middle, leaf, 10.0);
    sprinkle(&mut project, leaf);
    let mut supply = Supply::new(SupplyId::new(), "E0", feed);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(6.0));
    project.network.insert_supply(supply);
    (project, leaf)
}

fn solve(project: &Project) -> spri_model::Results {
    solve_project_with_table(
        project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve")
}

#[test]
fn disconnected_pair_is_marked_not_connected_and_excluded_from_the_summary() {
    let (mut project, leaf) = live_network();
    // A second, disconnected pipe pair: never reached by the supply.
    let island_a = node(&mut project, "7", 1.0);
    let island_b = node(&mut project, "8", 1.0);
    pipe(&mut project, "R 7-8", island_a, island_b, 3.0);

    let with_island = solve(&project);
    let mut live_only_project = project.clone();
    live_only_project.network.pipes.retain(|_, pipe| {
        pipe.from != island_a && pipe.to != island_a && pipe.from != island_b && pipe.to != island_b
    });
    live_only_project.network.nodes.remove(&island_a);
    live_only_project.network.nodes.remove(&island_b);
    let live_only = solve(&live_only_project);

    // The island is reported as not connected, not with a held head.
    for id in [island_a, island_b] {
        let result = &with_island.node[&id];
        assert!(!result.connected, "node {id:?} must be marked floating");
        assert_eq!(result.pressure.pa(), 0.0);
        assert!(result.head_m.is_none());
    }
    // The live part is unchanged.
    assert!(with_island.node[&leaf].connected);
    assert_eq!(
        with_island.node[&leaf].pressure.pa(),
        live_only.node[&leaf].pressure.pa()
    );
    assert_eq!(
        with_island.summary.min_node_pressure.pa(),
        live_only.summary.min_node_pressure.pa()
    );
    assert_eq!(
        with_island.summary.max_node_pressure.pa(),
        live_only.summary.max_node_pressure.pa()
    );
    assert_eq!(
        with_island.summary.total_demand.l_min(),
        live_only.summary.total_demand.l_min()
    );

    // A warning names the island's nodes.
    let warning = with_island
        .warnings
        .iter()
        .find(|warning| warning.code == "floating-island")
        .expect("floating-island warning");
    assert!(warning.message.contains('7'), "{}", warning.message);
    assert!(warning.message.contains('8'), "{}", warning.message);
}
