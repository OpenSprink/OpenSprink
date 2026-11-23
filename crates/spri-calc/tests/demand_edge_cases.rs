//! Static-only links, hydrant requirements, floating fixed demand and the
//! report/area-search entry points.
//!
//! Every test calls the public end-to-end path (`solve_project` /
//! `required_supply_*`), not only `build_hyd_network`.

use std::collections::BTreeSet;

use spri_calc::{
    required_supply_pressure_bar_with_table, required_supply_solution_with_table,
    solve_project_with_table, CalcOptions,
};
use spri_catalog::default_equivalent_table;
use spri_hydraulics::CompatProfile;
use spri_io::export::dat::{project_to_sprink_dat, ExportOptions};
use spri_io::import::dat::{sprink_dat_to_project, SprinkDatSet};
use spri_model::network::{
    Emitter, EmitterConnection, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind, Valve,
    ValveKind,
};
use spri_model::units::{Flow, KFactor, Length, Pressure};
use spri_model::{EmitterId, NodeId, PipeId, Project, SupplyId, ValveId};

/// `spri_calc::scenario::SUPPLY_PRESSURE_TOLERANCE_BAR` (bar).
const SUPPLY_PRESSURE_TOLERANCE_BAR: f64 = 1.0e-6;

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
    let id = pipe.id;
    project.network.insert_pipe(pipe);
    id
}

fn sprinkle(project: &mut Project, number: &str, node: NodeId) -> EmitterId {
    let mut emitter = Emitter::new(EmitterId::new(), number, EmitterKind::Sprinkler, node);
    emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    let id = emitter.id;
    project.network.insert_emitter(emitter);
    id
}

fn hydrant(project: &mut Project, number: &str, node: NodeId, flow_l_min: f64) -> EmitterId {
    let mut emitter = Emitter::new(EmitterId::new(), number, EmitterKind::Hydrant, node);
    emitter.min_flow = Flow::from_l_min(flow_l_min);
    let id = emitter.id;
    project.network.insert_emitter(emitter);
    id
}

fn supply(project: &mut Project, node: NodeId, bar: f64) {
    let mut supply = Supply::new(SupplyId::new(), "E0", node);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(bar));
    project.network.insert_supply(supply);
}

/// Feed → 10 m main → tee; one sprinkler on the tee with a **zero-length**
/// connection of `height_m`.
fn height_only_connection(height_m: f64) -> (Project, NodeId, EmitterId) {
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let tee = node(&mut project, "2", 0.0);
    pipe(&mut project, "Z 1-2", feed, tee, 10.0);
    let emitter = sprinkle(&mut project, "S1", tee);
    project
        .network
        .emitters
        .get_mut(&emitter)
        .expect("emitter")
        .connection = Some(EmitterConnection {
        equivalent_length_m: 0.0,
        nominal_dn: 25,
        c_factor: None,
        height_m,
        elbow_count: 0,
        series: None,
    });
    supply(&mut project, feed, 6.0);
    (project, tee, emitter)
}

fn solve(project: &Project, profile: CompatProfile) -> spri_model::Results {
    solve_project_with_table(
        project,
        &default_equivalent_table(),
        &CalcOptions::with_profile(profile),
    )
    .expect("solve")
}

/// Friction (bar) of the DN25 connection riser of `height_only_connection`: a pipe of length
/// `|height|` at the solved emitter flow.
fn riser_friction_bar(height_m: f64, flow_l_min: f64, profile: CompatProfile) -> f64 {
    let form = match profile {
        CompatProfile::Exact => spri_hydraulics::HwForm::Vds,
        _ => spri_hydraulics::HwForm::TruncatedConstant,
    };
    let d_mm = default_equivalent_table()
        .inner_diameter(25)
        .expect("DN25 row")
        .mm();
    spri_hydraulics::laws::hw_loss_bar(height_m.abs(), flow_l_min, 120.0, d_mm, form)
}

/// A height-only connection carries its static head on Production/Exact, and its
/// friction length is the height (a riser is at least as long as it is high):
/// `p_head = p_tee − k_s·height − friction(|height|)`, within 1e-6 bar.
#[test]
fn height_only_connection_carries_the_static_head_on_spri_calc6_and_exact() {
    for profile in [CompatProfile::Production, CompatProfile::Exact] {
        for height_m in [2.5, -2.5] {
            let (project, tee, emitter) = height_only_connection(height_m);
            let results = solve(&project, profile);
            let tee_bar = results.node[&tee].pressure.bar();
            let head_bar = results.emitter[&emitter].pressure.bar();
            let flow = results.emitter[&emitter].flow.l_min();
            let friction = riser_friction_bar(height_m, flow, profile);
            assert!(
                friction > 1e-4,
                "the riser has real friction: {friction} bar"
            );
            let expected = tee_bar - spri_model::HEAD_BAR_PER_M * height_m - friction;
            assert!(
                (head_bar - expected).abs() < 1e-6,
                "{profile:?}, height {height_m:+} m: head {head_bar} bar, tee {tee_bar} bar, \
                 expected {expected} bar"
            );
            assert!(results.summary.converged);
            assert!(results.emitter[&emitter].flow.l_min() > 0.0);
        }
    }
}

/// DAT round trip: export → import → solve keeps the height-only connection, its static
/// head and its riser friction.
#[test]
fn height_only_connection_survives_a_dat_round_trip() {
    let (project, _tee, _) = height_only_connection(2.5);
    let mut project = project;
    // The exchange format needs the legacy conversion-table id.
    project.legacy.insert(
        "dat.line27".to_string(),
        serde_json::json!({ "conversionTableID": 1 }),
    );
    let written = project_to_sprink_dat(&project, ExportOptions::default()).expect("export");
    let reimported = sprink_dat_to_project(&SprinkDatSet::new(written)).expect("re-import");
    let mut project = reimported.project;
    // The exchange format stores no supply pressure; use the same 6 bar.
    for supply in project.network.supplies.values_mut() {
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(6.0));
    }
    let tee = *project
        .network
        .nodes
        .keys()
        .find(|id| project.network.nodes[*id].number == "2")
        .expect("tee node survives");
    let emitter = *project
        .network
        .emitters
        .keys()
        .next()
        .expect("emitter survives");
    assert!(
        project.network.emitters[&emitter]
            .connection
            .as_ref()
            .is_some_and(|connection| (connection.height_m - 2.5).abs() < 1e-12),
        "the connection height is kept"
    );
    let results = solve(&project, CompatProfile::Production);
    let tee_bar = results.node[&tee].pressure.bar();
    let head_bar = results.emitter[&emitter].pressure.bar();
    let flow = results.emitter[&emitter].flow.l_min();
    let expected = tee_bar
        - spri_model::HEAD_BAR_PER_M * 2.5
        - riser_friction_bar(2.5, flow, CompatProfile::Production);
    assert!(
        (head_bar - expected).abs() < 1e-6,
        "round trip: head {head_bar} bar, expected {expected} bar"
    );
}

/// A zero-priced own-link valve across elevations is a static-only link,
/// not a hard error.
#[test]
fn zero_loss_own_link_valve_across_an_elevation_solves() {
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let low = node(&mut project, "2", 0.0);
    let high = node(&mut project, "3", 1.5);
    let outlet = node(&mut project, "4", 1.5);
    pipe(&mut project, "Z 1-2", feed, low, 10.0);
    pipe(&mut project, "R 3-4", high, outlet, 10.0);
    sprinkle(&mut project, "S1", outlet);
    supply(&mut project, feed, 6.0);
    let mut valve = Valve::new(ValveId::new(), "V1", ValveKind::Globe);
    valve.from = Some(low);
    valve.to = Some(high);
    valve.use_table = true;
    project.network.insert_valve(valve);

    let options = CalcOptions {
        valve_kind: ValveKind::NoColumn, // prices every Ventil column at 0 m
        ..CalcOptions::with_profile(CompatProfile::Production)
    };
    let results = solve_project_with_table(&project, &default_equivalent_table(), &options)
        .expect("a zero-loss valve across an elevation must solve");
    assert!(results.summary.converged);
    let low_bar = results.node[&low].pressure.bar();
    let high_bar = results.node[&high].pressure.bar();
    // The valve is lossless and is the only link low → high, so the static
    // head (`k_s·1.5 m`) is the whole difference.
    let expected = low_bar - spri_model::HEAD_BAR_PER_M * 1.5;
    assert!(
        (high_bar - expected).abs() < 1e-6,
        "static-only valve: high {high_bar} bar, expected {expected} bar (low {low_bar} bar)"
    );
    assert!(
        results
            .emitter
            .values()
            .next()
            .expect("emitter")
            .flow
            .l_min()
            > 0.0
    );
}

/// Feed → tee → sprinkler plus an independent 30 l/min hydrant.
fn sprinkler_and_hydrant(hydrant_flow_l_min: Option<f64>) -> Project {
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let tee = node(&mut project, "2", 0.0);
    let hydrant_node = node(&mut project, "3", 0.0);
    pipe(&mut project, "Z 1-2", feed, tee, 10.0);
    pipe(&mut project, "H 2-3", tee, hydrant_node, 5.0);
    sprinkle(&mut project, "S1", tee);
    if let Some(flow) = hydrant_flow_l_min {
        hydrant(&mut project, "H1", hydrant_node, flow);
    }
    supply(&mut project, feed, 6.0);
    project
}

/// A fixed-demand emitter is not a K-law requirement. The required feed
/// pressure of sprinkler + 30 l/min hydrant equals the sprinkler-only answer.
#[test]
fn required_supply_does_not_treat_a_fixed_demand_as_a_flow_requirement() {
    let with_hydrant = sprinkler_and_hydrant(Some(30.0));
    let without_hydrant = sprinkler_and_hydrant(None);
    let active: BTreeSet<EmitterId> = with_hydrant.network.emitters.keys().copied().collect();
    let options = CalcOptions::default();
    let with = required_supply_pressure_bar_with_table(
        &with_hydrant,
        &default_equivalent_table(),
        &options,
        Some(&active),
        0.5,
    )
    .expect("sprinkler + hydrant must have an answer");
    let without = required_supply_pressure_bar_with_table(
        &without_hydrant,
        &default_equivalent_table(),
        &options,
        Some(&without_hydrant.network.emitters.keys().copied().collect()),
        0.5,
    )
    .expect("sprinkler-only answer");
    // The extra 30 l/min is real water through the common main, so the feed
    // pressure moves slightly; the point of the fix is that the hydrant's
    // K-law no longer makes the target unreachable.
    assert!(
        (with - without).abs() < 0.05,
        "hydrant 30 l/min changed the answer: {with} vs {without} bar"
    );
}

/// A floating island with a fixed demand converges, reports its demand as
/// not supplied, and keeps the mass balance.
#[test]
fn floating_island_with_a_fixed_demand_converges_and_reports_it() {
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let tee = node(&mut project, "2", 0.0);
    pipe(&mut project, "Z 1-2", feed, tee, 10.0);
    sprinkle(&mut project, "S1", tee);
    supply(&mut project, feed, 6.0);

    let island_a = node(&mut project, "10", 0.0);
    let island_b = node(&mut project, "11", 0.0);
    let island_c = node(&mut project, "12", 0.0);
    pipe(&mut project, "X 10-11", island_a, island_b, 4.0);
    pipe(&mut project, "X 11-12", island_b, island_c, 4.0);
    let hydrant_id = hydrant(&mut project, "H1", island_b, 400.0);

    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("a floating fixed demand must not fail the solve");
    assert!(results.summary.converged);
    assert!(!results.node[&island_a].connected);
    assert!(!results.node[&island_b].connected);
    assert_eq!(results.emitter[&hydrant_id].flow.l_min(), 0.0);
    assert!(
        (results.summary.total_demand.l_min() - results.summary.total_supply.l_min()).abs() < 1e-6,
        "demand {} vs supply {}",
        results.summary.total_demand.l_min(),
        results.summary.total_supply.l_min()
    );
    let warning = results
        .warnings
        .iter()
        .find(|warning| warning.code == "floating-island")
        .expect("floating-island warning");
    assert!(
        warning.message.contains("demand 400 l/min not supplied"),
        "the warning names the lost demand: {}",
        warning.message
    );
}

/// A hydrant that carries an explicit minimum pressure is
/// a pressure criterion, not a flow ratio.
#[test]
fn required_supply_includes_a_hydrant_residual_pressure() {
    let mut project = sprinkler_and_hydrant(Some(30.0));
    let hydrant_id = project
        .network
        .emitters
        .values()
        .find(|emitter| emitter.number == "H1")
        .expect("hydrant")
        .id;
    project
        .network
        .emitters
        .get_mut(&hydrant_id)
        .expect("hydrant")
        .min_pressure = Some(Pressure::from_bar(5.0));
    let active: BTreeSet<EmitterId> = project.network.emitters.keys().copied().collect();
    let bar = required_supply_pressure_bar_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
        Some(&active),
        0.5,
    )
    .expect("the hydrant pressure is a reachable criterion");
    assert!(
        bar > 5.0,
        "the hydrant's 5 bar residual lifts the feed above the sprinkler-only answer: {bar}"
    );
    // Solve at the returned feed pressure: the hydrant sits on its requirement.
    for supply in project.network.supplies.values_mut() {
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(bar));
    }
    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve at the required pressure");
    let hydrant_pressure = results.emitter[&hydrant_id].pressure.bar();
    assert!(
        (hydrant_pressure - 5.0).abs() < 1e-3,
        "hydrant sits at {hydrant_pressure} bar, expected 5.0"
    );
}

/// The report entry point and the area-search entry point agree when no
/// emitter carries an explicit `min_pressure`.
#[test]
fn the_two_required_supply_entry_points_agree_without_a_min_pressure() {
    let project = sprinkler_and_hydrant(None);
    let active: BTreeSet<EmitterId> = project.network.emitters.keys().copied().collect();
    let options = CalcOptions::default();
    let bar = required_supply_pressure_bar_with_table(
        &project,
        &default_equivalent_table(),
        &options,
        Some(&active),
        0.5,
    )
    .expect("required pressure");
    let solution = required_supply_solution_with_table(
        &project,
        &default_equivalent_table(),
        &options,
        Some(&active),
    )
    .expect("solution")
    .expect("the standard default is a requirement");
    let from_solution = solution.supply_pressure.expect("inverse mode").bar();
    assert!(
        (bar - from_solution).abs() < SUPPLY_PRESSURE_TOLERANCE_BAR,
        "entry points disagree: {bar} vs {from_solution} bar"
    );
}
