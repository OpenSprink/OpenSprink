//! Hydrant-only requirements, floating-island ranking, the
//! `TargetUnreachable` unit and an unusable K-factor.
//!
//! Every test calls the public solve / inverse path and checks a solved
//! pressure or flow (solve-level rule).

use std::collections::BTreeSet;

use spri_calc::{
    required_supply_pressure_bar_with_table, required_supply_solution_with_table,
    search_worst_sprinkler_with_table, solve_project_with_table, CalcError, CalcOptions,
};
use spri_catalog::default_equivalent_table;
use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind};
use spri_model::units::{Flow, KFactor, Length, Pressure};
use spri_model::{EmitterId, NodeId, PipeId, Project, SupplyId};

const SUPPLY_PRESSURE_TOLERANCE_BAR: f64 = 1.0e-6;

fn node(project: &mut Project, number: &str, height_m: f64) -> NodeId {
    let id = NodeId::new();
    project.network.insert_node(Node::new(id, number));
    project
        .network
        .nodes
        .get_mut(&id)
        .expect("just inserted")
        .elevation = Length::from_m(height_m);
    id
}

fn pipe(project: &mut Project, number: &str, from: NodeId, to: NodeId, length_m: f64) -> PipeId {
    let mut pipe = Pipe::new(PipeId::new(), number, from, to, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.inner_diameter = default_equivalent_table()
        .inner_diameter(50)
        .expect("DN 50 in the built-in table");
    pipe.length = Length::from_m(length_m);
    let id = pipe.id;
    project.network.insert_pipe(pipe);
    id
}

fn sprinkler(project: &mut Project, number: &str, node: NodeId) -> EmitterId {
    let mut emitter = Emitter::new(EmitterId::new(), number, EmitterKind::Sprinkler, node);
    emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    let id = emitter.id;
    project.network.insert_emitter(emitter);
    id
}

fn supply(project: &mut Project, node: NodeId, bar: f64) {
    let mut supply = Supply::new(SupplyId::new(), "E0", node);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(bar));
    project.network.insert_supply(supply);
}

/// Feed → 20 m DN50 main → one sprinkler.
fn live_network() -> (Project, NodeId) {
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let tee = node(&mut project, "2", 0.0);
    pipe(&mut project, "Z 1-2", feed, tee, 20.0);
    sprinkler(&mut project, "S1", tee);
    supply(&mut project, feed, 6.0);
    (project, tee)
}

/// Adds a disconnected 2-pipe island with a second sprinkler `S2`.
fn add_floating_island(project: &mut Project) -> EmitterId {
    let a = node(project, "10", 0.0);
    let b = node(project, "11", 0.0);
    let c = node(project, "12", 0.0);
    pipe(project, "X 10-11", a, b, 4.0);
    pipe(project, "X 11-12", b, c, 4.0);
    sprinkler(project, "S2", c)
}

fn all_emitters(project: &Project) -> BTreeSet<EmitterId> {
    project.network.emitters.keys().copied().collect()
}

/// A hydrant-only selection is solved for the hydrant's own
/// `Mindestdruck`, not the 0.5-bar sprinkler fallback.
#[test]
fn hydrant_only_selection_uses_the_hydrant_mindestdruck() {
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let hydrant_node = node(&mut project, "2", 0.0);
    pipe(&mut project, "Z 1-2", feed, hydrant_node, 5.0);
    let mut hydrant = Emitter::new(EmitterId::new(), "X2", EmitterKind::Hydrant, hydrant_node);
    hydrant.k_factor = KFactor::from_l_min_bar(150.0, 0.5);
    hydrant.min_pressure = Some(Pressure::from_bar(5.0));
    hydrant.k_law_without_prescribed_flow = true;
    let hydrant_id = hydrant.id;
    project.network.insert_emitter(hydrant);
    supply(&mut project, feed, 6.0);

    let active = all_emitters(&project);
    let solution = required_supply_solution_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
        Some(&active),
    )
    .expect("hydrant-only selection must be answerable")
    .expect("the hydrant Mindestdruck is a requirement");
    let hydrant_pressure = solution.results.emitter[&hydrant_id].pressure.bar();
    assert!(
        (hydrant_pressure - 5.0).abs() < 1e-3,
        "hydrant sits at {hydrant_pressure} bar, expected its 5.0 bar Mindestdruck"
    );
    assert!(
        solution.results.emitter[&hydrant_id].flow.l_min() > 0.0,
        "the K-law hydrant discharges at the feed"
    );

    let feed_bar = required_supply_pressure_bar_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
        Some(&active),
        0.5,
    )
    .expect("required feed");
    assert!(
        (feed_bar - solution.supply_pressure.expect("inverse mode").bar()).abs()
            < SUPPLY_PRESSURE_TOLERANCE_BAR,
        "both entry points must agree: {feed_bar} vs the solution feed"
    );
}

/// A hydrant on the supply junction is fed through a static-only link and
/// discharges its K-law at the feed pressure (previously a hard build error).
#[test]
fn a_hydrant_on_the_supply_node_discharges_at_the_feed_pressure() {
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let mut hydrant = Emitter::new(EmitterId::new(), "X2", EmitterKind::Hydrant, feed);
    hydrant.k_factor = KFactor::from_l_min_bar(150.0, 0.5);
    hydrant.min_pressure = Some(Pressure::from_bar(5.0));
    hydrant.k_law_without_prescribed_flow = true;
    let hydrant_id = hydrant.id;
    project.network.insert_emitter(hydrant);
    supply(&mut project, feed, 5.0);

    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("a hydrant on the feed-in must be representable");
    assert!(results.summary.converged);
    let pressure = results.emitter[&hydrant_id].pressure.bar();
    assert!(
        (pressure - 5.0).abs() < 1e-6,
        "hydrant at the supply junction sits at {pressure} bar, expected the 5.0 bar feed"
    );
    let expected_flow = 150.0 * 5.0f64.sqrt();
    let flow = results.emitter[&hydrant_id].flow.l_min();
    assert!(
        (flow - expected_flow).abs() < 1e-3,
        "hydrant discharges {flow} l/min, expected K·√p = {expected_flow} l/min"
    );
}

/// A floating island's sprinkler is not ranked; the connected part still
/// yields the required supply and the worst-sprinkler search.
#[test]
fn floating_island_emitters_are_excluded_from_the_inverse_modes() {
    let (mut project, _tee) = live_network();
    let island_emitter = add_floating_island(&mut project);
    let (live_only, _) = live_network();
    let active = all_emitters(&project);

    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("a floating island must not fail the solve");
    assert!(results.summary.converged);
    assert!(
        !results.emitter[&island_emitter].connected,
        "the island's sprinkler is floating"
    );
    assert_eq!(results.emitter[&island_emitter].flow.l_min(), 0.0);
    let warning = results
        .warnings
        .iter()
        .find(|warning| warning.code == "floating-emitter")
        .expect("floating-emitter warning");
    assert!(
        warning
            .message
            .contains("sprinkler S2 is not connected to the supply"),
        "the warning names the emitter: {}",
        warning.message
    );

    let with_island = required_supply_solution_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
        Some(&active),
    )
    .expect("the connected part has an answer")
    .expect("a requirement exists");
    let connected_only = required_supply_solution_with_table(
        &live_only,
        &default_equivalent_table(),
        &CalcOptions::default(),
        Some(&all_emitters(&live_only)),
    )
    .expect("connected-only answer")
    .expect("a requirement exists");
    let with_feed = with_island.supply_pressure.expect("inverse mode").bar();
    let without_feed = connected_only.supply_pressure.expect("inverse mode").bar();
    assert!(
        (with_feed - without_feed).abs() < SUPPLY_PRESSURE_TOLERANCE_BAR,
        "the island changed the required feed: {with_feed} vs {without_feed} bar"
    );

    let search = search_worst_sprinkler_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
        Some(&active),
        6.0,
    )
    .expect("the worst connected sprinkler must be searchable");
    let worst_number = &search.solution.project.network.emitters[&search.worst.emitter].number;
    assert_eq!(worst_number, "S1", "the island's sprinkler must not win");
    assert!(
        search.worst.actual_flow_l_min > 0.0,
        "the ranked sprinkler flows"
    );
}

/// A K ≤ 0 emitter has neither a flow nor a pressure requirement, so the
/// inverse modes ignore it (the two functions agree).
#[test]
fn a_k_zero_emitter_has_no_requirement() {
    let (mut project, tee) = live_network();
    let mut dead = Emitter::new(EmitterId::new(), "S2", EmitterKind::Sprinkler, tee);
    dead.k_factor = KFactor::from_l_min_bar(0.0, 0.5);
    dead.coverage_area_m2 = Some(9.0);
    dead.density_mm_min = Some(10.0);
    let dead_id = dead.id;
    project.network.insert_emitter(dead);
    let emitter = &project.network.emitters[&dead_id];
    assert_eq!(
        spri_calc::scenario::emitter_required_flow_l_min(&project, emitter),
        None
    );
    assert_eq!(
        spri_calc::scenario::emitter_required_pressure_bar(&project, emitter),
        None
    );

    let (live_only, _) = live_network();
    let with_dead = required_supply_solution_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
        Some(&all_emitters(&project)),
    )
    .expect("the valid head still has an answer")
    .expect("a requirement exists");
    let connected_only = required_supply_solution_with_table(
        &live_only,
        &default_equivalent_table(),
        &CalcOptions::default(),
        Some(&all_emitters(&live_only)),
    )
    .expect("valid answer")
    .expect("a requirement exists");
    assert!(
        (with_dead.supply_pressure.expect("inverse").bar()
            - connected_only.supply_pressure.expect("inverse").bar())
        .abs()
            < SUPPLY_PRESSURE_TOLERANCE_BAR,
        "the K = 0 emitter must not change the required feed"
    );
}

/// `TargetUnreachable` prints the binding flow requirement in l/min, not
/// as a bar figure.
#[test]
fn target_unreachable_reports_a_flow_requirement_in_l_min() {
    let (mut project, _) = live_network();
    let id = *project.network.emitters.keys().next().expect("sprinkler");
    project
        .network
        .emitters
        .get_mut(&id)
        .expect("sprinkler")
        .min_flow = Flow::from_l_min(10_000_000.0);
    let active = all_emitters(&project);
    let error = required_supply_solution_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
        Some(&active),
    )
    .expect_err("an unattainable flow is unreachable");
    assert!(
        matches!(error, CalcError::TargetUnreachable { .. }),
        "{error}"
    );
    let message = error.to_string();
    assert!(
        message.contains("l/min at the sprinklers"),
        "the flow requirement is printed in its own unit: {message}"
    );
    assert!(
        !message.contains("bar at the sprinklers"),
        "a flow requirement must never be printed as bar: {message}"
    );
}
