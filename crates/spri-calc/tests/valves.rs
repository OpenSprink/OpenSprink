//! Valve placement in the solver network.
//!
//! Pins the three supported shapes — inline on a degree-2 node, own
//! `from`/`to` link, one-way check link — against an equivalent-length
//! hand-edit, plus every `valve-not-inline` / `check-valve-in-loop` case.

use spri_calc::{build_hyd_network_with_table, solve_project_with_table, CalcError, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_model::network::{
    Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind, Valve, ValveKind,
};
use spri_model::units::{KFactor, Length, Pressure};
use spri_model::{
    EmitterId, FittingCount, FittingKind, NodeId, PipeId, Project, SupplyId, ValveId,
};

fn catalog() -> spri_catalog::EquivalentLengthTable {
    default_equivalent_table()
}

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

fn pipe(
    project: &mut Project,
    number: &str,
    from: NodeId,
    to: NodeId,
    dn: i32,
    length_m: f64,
) -> PipeId {
    let mut pipe = Pipe::new(PipeId::new(), number, from, to, PipeRole::Strangrohr);
    pipe.nominal_dn = dn;
    pipe.inner_diameter = catalog().inner_diameter(dn).expect("DN in table");
    pipe.length = Length::from_m(length_m);
    project.network.insert_pipe(pipe.clone());
    pipe.id
}

fn sprinkle(project: &mut Project, node: NodeId, k: f64) {
    let mut emitter = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, node);
    emitter.k_factor = KFactor::from_l_min_bar(k, 0.5);
    project.network.insert_emitter(emitter);
}

fn fixed_supply(project: &mut Project, node: NodeId, bar: f64) {
    let mut supply = Supply::new(SupplyId::new(), "E0", node);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(bar));
    project.network.insert_supply(supply);
}

fn valve(
    project: &mut Project,
    number: &str,
    kind: ValveKind,
    from: NodeId,
    to: NodeId,
) -> ValveId {
    let mut valve = Valve::new(ValveId::new(), number, kind);
    valve.from = Some(from);
    valve.to = Some(to);
    project.network.insert_valve(valve.clone());
    valve.id
}

/// feed → middle → leaf with one sprinkler at the leaf.
fn chain() -> (Project, [NodeId; 3], [PipeId; 2]) {
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let middle = node(&mut project, "2", 0.0);
    let leaf = node(&mut project, "3", 0.0);
    let first = pipe(&mut project, "R 1-2", feed, middle, 50, 10.0);
    let second = pipe(&mut project, "R 2-3", middle, leaf, 50, 10.0);
    sprinkle(&mut project, leaf, 80.0);
    fixed_supply(&mut project, feed, 6.0);
    (project, [feed, middle, leaf], [first, second])
}

fn leaf_pressure_bar(project: &Project, leaf: NodeId) -> f64 {
    leaf_pressure_bar_with(project, leaf, &CalcOptions::default())
}

fn leaf_pressure_bar_with(project: &Project, leaf: NodeId, options: &CalcOptions) -> f64 {
    solve_project_with_table(project, &catalog(), options)
        .expect("solve")
        .node[&leaf]
        .pressure
        .bar()
}

/// Equivalent-length loss pipe of an inline valve in `project`.
fn valve_loss_pipe(project: &Project, options: &CalcOptions) -> PipeId {
    let (_, map) = build_hyd_network_with_table(project, &catalog(), options).expect("build");
    *map.valve_pipes
        .values()
        .next()
        .expect("inline valve recorded on a pipe")
}

/// Set every pipe of `project` to `dn` (the default table's DN50 has no wet or
/// dry alarm value; DN80 has all three valve columns).
fn set_pipe_dn(project: &mut Project, dn: i32) {
    let diameter = catalog().inner_diameter(dn).expect("DN in table");
    for pipe in project.network.pipes.values_mut() {
        pipe.nominal_dn = dn;
        pipe.inner_diameter = diameter;
    }
}

#[test]
fn wet_alarm_valve_in_a_dry_project_uses_the_dry_column() {
    // The reference prices the `Ventil` counter with the
    // project's Anlagenart, not with the valve object's own kind.
    let (mut with_valve, [_, middle, leaf], _) = chain();
    set_pipe_dn(&mut with_valve, 80);
    valve(&mut with_valve, "V1", ValveKind::WetAlarm, middle, middle);
    let options = CalcOptions {
        valve_kind: ValveKind::DryAlarm,
        ..CalcOptions::default()
    };
    let loss_pipe = valve_loss_pipe(&with_valve, &options);

    let dry_m = catalog()
        .alarm_valve(80, ValveKind::DryAlarm)
        .expect("R_80")
        .m();
    let wet_m = catalog()
        .alarm_valve(80, ValveKind::WetAlarm)
        .expect("N_80")
        .m();
    assert!(dry_m > 0.0 && wet_m > 0.0 && (dry_m - wet_m).abs() > 1e-9);

    let mut manual = with_valve.clone();
    manual.network.valves.clear();
    manual
        .network
        .pipes
        .get_mut(&loss_pipe)
        .expect("pipe")
        .extra_equivalent_length = Length::from_m(dry_m);

    let with_valve_pressure = leaf_pressure_bar_with(&with_valve, leaf, &options);
    let manual_pressure = leaf_pressure_bar_with(&manual, leaf, &options);
    assert!(
        (with_valve_pressure - manual_pressure).abs() < 1e-9,
        "dry-project wet-alarm valve {with_valve_pressure} bar vs R_ hand-added {manual_pressure} bar"
    );
}

#[test]
fn globe_valve_is_priced_by_the_system_column_not_the_gate_column() {
    // A `Ventil` (globe) must not be priced as a gate valve (`S_`): the
    // system column in `CalcOptions::valve_kind` wins.
    let (mut with_valve, [_, middle, leaf], _) = chain();
    set_pipe_dn(&mut with_valve, 80);
    valve(&mut with_valve, "V1", ValveKind::Globe, middle, middle);
    let options = CalcOptions {
        valve_kind: ValveKind::DryAlarm,
        ..CalcOptions::default()
    };
    let loss_pipe = valve_loss_pipe(&with_valve, &options);

    let system_m = catalog()
        .alarm_valve(80, ValveKind::DryAlarm)
        .expect("R_80")
        .m();
    let gate_m = catalog()
        .alarm_valve(80, ValveKind::Gate)
        .expect("S_80")
        .m();
    assert!(
        (system_m - gate_m).abs() > 1e-9,
        "test needs distinct columns"
    );

    let mut manual = with_valve.clone();
    manual.network.valves.clear();
    manual
        .network
        .pipes
        .get_mut(&loss_pipe)
        .expect("pipe")
        .extra_equivalent_length = Length::from_m(system_m);

    let with_valve_pressure = leaf_pressure_bar_with(&with_valve, leaf, &options);
    let manual_pressure = leaf_pressure_bar_with(&manual, leaf, &options);
    assert!(
        (with_valve_pressure - manual_pressure).abs() < 1e-9,
        "globe valve {with_valve_pressure} bar vs system-column hand-added {manual_pressure} bar"
    );
}

#[test]
fn globe_valve_in_a_hydrant_system_adds_no_equivalent_length() {
    //  §2.1: a hydrant system (`Anlagenart` 6) prices the
    // `Ventil` counter at 0 m, so a globe valve must not change the pressure.
    let (mut with_valve, [_, middle, leaf], _) = chain();
    set_pipe_dn(&mut with_valve, 65);
    valve(&mut with_valve, "V1", ValveKind::Globe, middle, middle);
    let options = CalcOptions {
        valve_kind: ValveKind::NoColumn,
        ..CalcOptions::default()
    };
    let _ = valve_loss_pipe(&with_valve, &options);

    let mut without_valve = with_valve.clone();
    without_valve.network.valves.clear();

    let with_pressure = leaf_pressure_bar_with(&with_valve, leaf, &options);
    let without_pressure = leaf_pressure_bar_with(&without_valve, leaf, &options);
    assert!(
        (with_pressure - without_pressure).abs() < 1e-12,
        "hydrant globe valve {with_pressure} bar must equal no valve {without_pressure} bar"
    );
}

#[test]
fn inline_wet_alarm_valve_equals_hand_added_equivalent_length() {
    let (mut with_valve, [_, middle, leaf], _) = chain();
    set_pipe_dn(&mut with_valve, 80);
    valve(&mut with_valve, "V1", ValveKind::WetAlarm, middle, middle);

    // Which pipe carries the loss is an IdMap detail; ask the builder.
    let (_, map) = build_hyd_network_with_table(&with_valve, &catalog(), &CalcOptions::default())
        .expect("build");
    let manual_pipe = *map
        .valve_pipes
        .values()
        .next()
        .expect("inline valve recorded on a pipe");
    let equivalent = catalog()
        .alarm_valve(80, ValveKind::WetAlarm)
        .expect("N_80")
        .m();
    assert!(equivalent > 0.0);

    let mut manual = with_valve.clone();
    manual.network.valves.clear();
    manual
        .network
        .pipes
        .get_mut(&manual_pipe)
        .expect("pipe")
        .extra_equivalent_length = Length::from_m(equivalent);

    let with_valve_pressure = leaf_pressure_bar(&with_valve, leaf);
    let manual_pressure = leaf_pressure_bar(&manual, leaf);
    assert!(
        (with_valve_pressure - manual_pressure).abs() < 1e-9,
        "valve {with_valve_pressure} bar vs hand-added {manual_pressure} bar"
    );
}

#[test]
fn own_link_valve_equals_hand_added_equivalent_length() {
    // feed → a → b → leaf, where the a→b connection is the valve itself.
    let mut with_valve = Project::new();
    let feed = node(&mut with_valve, "1", 0.0);
    let a = node(&mut with_valve, "2", 0.0);
    let b = node(&mut with_valve, "3", 0.0);
    let leaf = node(&mut with_valve, "4", 0.0);
    pipe(&mut with_valve, "R 1-2", feed, a, 50, 10.0);
    pipe(&mut with_valve, "R 3-4", b, leaf, 50, 10.0);
    sprinkle(&mut with_valve, leaf, 80.0);
    fixed_supply(&mut with_valve, feed, 6.0);
    valve(&mut with_valve, "V1", ValveKind::WetAlarm, a, b);

    let equivalent = catalog()
        .alarm_valve(50, ValveKind::WetAlarm)
        .expect("N_50")
        .m();

    let mut manual = with_valve.clone();
    manual.network.valves.clear();
    let mut bridge = Pipe::new(PipeId::new(), "valve", a, b, PipeRole::Strangrohr);
    bridge.nominal_dn = 50;
    bridge.inner_diameter = catalog().inner_diameter(50).expect("DN50");
    bridge.extra_equivalent_length = Length::from_m(equivalent);
    manual.network.insert_pipe(bridge);

    let with_valve_pressure = leaf_pressure_bar(&with_valve, leaf);
    let manual_pressure = leaf_pressure_bar(&manual, leaf);
    assert!(
        (with_valve_pressure - manual_pressure).abs() < 1e-9,
        "own-link valve {with_valve_pressure} bar vs hand-added {manual_pressure} bar"
    );
}

#[test]
fn zero_loss_own_link_valve_is_an_ideal_connector() {
    // The zero-length auto-fill is for *pipes* only; a valve priced at 0 m is a lossless connector. It
    // must merge its endpoints instead of becoming a ~2 mm fabricated pipe.
    let mut with_valve = Project::new();
    let feed = node(&mut with_valve, "1", 0.0);
    let a = node(&mut with_valve, "2", 0.0);
    let b = node(&mut with_valve, "3", 0.0);
    let leaf = node(&mut with_valve, "4", 0.0);
    pipe(&mut with_valve, "R 1-2", feed, a, 50, 10.0);
    pipe(&mut with_valve, "R 3-4", b, leaf, 50, 10.0);
    sprinkle(&mut with_valve, leaf, 80.0);
    fixed_supply(&mut with_valve, feed, 6.0);

    let mut zero = Valve::new(ValveId::new(), "V0", ValveKind::Globe);
    zero.from = Some(a);
    zero.to = Some(b);
    zero.use_table = false;
    zero.equivalent_length_m = Some(Length::zero());
    let valve_id = zero.id;
    with_valve.network.insert_valve(zero);

    let (_, map) = build_hyd_network_with_table(&with_valve, &catalog(), &CalcOptions::default())
        .expect("build");
    assert_eq!(
        map.node(a),
        map.node(b),
        "a zero-loss valve merges its endpoints like an ideal connector"
    );
    assert!(
        !map.valve_links.contains_key(&valve_id),
        "no solver link for a lossless connector"
    );
    assert_eq!(
        map.node_ids.len(),
        with_valve.network.nodes.len() - 1,
        "a and b share one solver node"
    );

    // The reference is a hand-added zero-length pipe, which the builder also
    // merges as an ideal connector — exactly what the valve must become.
    let mut manual = with_valve.clone();
    manual.network.valves.clear();
    let mut bridge = Pipe::new(PipeId::new(), "ideal", a, b, PipeRole::Strangrohr);
    bridge.nominal_dn = 50;
    bridge.inner_diameter = catalog().inner_diameter(50).expect("DN50");
    manual.network.insert_pipe(bridge);
    let with_pressure = leaf_pressure_bar(&with_valve, leaf);
    let manual_pressure = leaf_pressure_bar(&manual, leaf);
    assert!(
        (with_pressure - manual_pressure).abs() < 1e-12,
        "zero-loss valve {with_pressure} bar vs ideal connector {manual_pressure} bar"
    );
}

#[test]
fn zero_loss_valve_across_elevations_keeps_the_static_head() {
    //  A zero-priced own-link valve is a static-only link,
    // not a rejection. It carries the elevation difference and no friction.
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let a = node(&mut project, "2", 0.0);
    let b = node(&mut project, "3", 1.5);
    let leaf = node(&mut project, "4", 1.5);
    pipe(&mut project, "R 1-2", feed, a, 50, 10.0);
    pipe(&mut project, "R 3-4", b, leaf, 50, 10.0);
    sprinkle(&mut project, leaf, 80.0);
    fixed_supply(&mut project, feed, 6.0);

    let mut zero = Valve::new(ValveId::new(), "V0", ValveKind::Globe);
    zero.from = Some(a);
    zero.to = Some(b);
    zero.use_table = false;
    zero.equivalent_length_m = Some(Length::zero());
    project.network.insert_valve(zero);

    let results =
        solve_project_with_table(&project, &catalog(), &CalcOptions::default()).expect("solve");
    assert!(results.summary.converged);
    let a_bar = results.node[&a].pressure.bar();
    let b_bar = results.node[&b].pressure.bar();
    let expected = a_bar - spri_model::HEAD_BAR_PER_M * 1.5;
    assert!(
        (b_bar - expected).abs() < 1e-6,
        "static-only valve: B {b_bar} bar, expected {expected} bar (A {a_bar} bar)"
    );
}

#[test]
fn zero_loss_own_link_check_valve_keeps_its_one_way_link() {
    // A check valve must stay directional even at 0 m: an ideal connector
    // would allow reverse flow. It keeps only the regularised one-way link,
    // with no fabricated pipe in series.
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let a = node(&mut project, "2", 0.0);
    let b = node(&mut project, "3", 0.0);
    let hydrant_node = node(&mut project, "4", 0.0);
    pipe(&mut project, "R 1-2", feed, a, 50, 10.0);
    pipe(&mut project, "R 3-4", b, hydrant_node, 50, 10.0);
    fixed_supply(&mut project, feed, 6.0);
    let mut hydrant = Emitter::new(EmitterId::new(), "H1", EmitterKind::Hydrant, hydrant_node);
    hydrant.min_flow = spri_model::units::Flow::from_l_min(100.0);
    project.network.insert_emitter(hydrant);

    let mut zero = Valve::new(ValveId::new(), "CV0", ValveKind::Check);
    zero.from = Some(a);
    zero.to = Some(b);
    zero.use_table = false;
    zero.equivalent_length_m = Some(Length::zero());
    let valve_id = zero.id;
    project.network.insert_valve(zero);

    let (network, map) =
        build_hyd_network_with_table(&project, &catalog(), &CalcOptions::default()).expect("build");
    assert_ne!(map.node(a), map.node(b), "the check valve is not merged");
    let index = *map
        .valve_links
        .get(&valve_id)
        .expect("check valve has a one-way link");
    assert!(matches!(
        network.links[index].law,
        spri_hydraulics::types::LinkLaw::CheckValve
    ));
    assert!(
        map.link_pipes[index].is_none(),
        "no pipe is fabricated in series with the lossless check valve"
    );
    let results =
        solve_project_with_table(&project, &catalog(), &CalcOptions::default()).expect("solve");
    assert!((results.summary.total_demand.l_min() - 100.0).abs() < 1e-6);
}

#[test]
fn inline_check_valve_is_one_way_away_from_the_supply() {
    // supply 6 bar → a → (check) → b → dead end. Flow must go a→b.
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let a = node(&mut project, "2", 0.0);
    let b = node(&mut project, "3", 0.0);
    pipe(&mut project, "R 1-2", feed, a, 50, 10.0);
    pipe(&mut project, "R 2-3", a, b, 50, 10.0);
    fixed_supply(&mut project, feed, 6.0);
    // Put a demand at b so water must flow through the check valve.
    let mut hydrant = Emitter::new(EmitterId::new(), "H1", EmitterKind::Hydrant, b);
    hydrant.min_flow = spri_model::units::Flow::from_l_min(100.0);
    project.network.insert_emitter(hydrant);
    valve(&mut project, "CV1", ValveKind::Check, a, a);

    let results =
        solve_project_with_table(&project, &catalog(), &CalcOptions::default()).expect("solve");
    assert!(results.summary.converged);
    // The hydrant gets its flow and pressure drops along the chain.
    assert!((results.summary.total_demand.l_min() - 100.0).abs() < 1e-6);
    assert!(results.node[&b].pressure.bar() < results.node[&a].pressure.bar());
}

#[test]
fn check_valve_blocks_reverse_flow_between_two_supplies() {
    // High supply H = 10 bar feeds node A; weak supply L = 1 bar feeds B.
    // The check valve points B → A (towards the stronger side), so the
    // natural A → B flow is reverse and must be blocked: P1 carries no water
    // while the hydrant at C is fed entirely by the weak supply.
    let mut project = Project::new();
    let high = node(&mut project, "H", 0.0);
    let a = node(&mut project, "A", 0.0);
    let b = node(&mut project, "B", 0.0);
    let c = node(&mut project, "C", 0.0);
    let p1 = pipe(&mut project, "R H-A", high, a, 50, 1.0);
    let _p2 = pipe(&mut project, "R B-C", b, c, 50, 1.0);
    fixed_supply(&mut project, high, 10.0);
    fixed_supply(&mut project, b, 1.0);
    let mut hydrant = Emitter::new(EmitterId::new(), "H1", EmitterKind::Hydrant, c);
    hydrant.min_flow = spri_model::units::Flow::from_l_min(100.0);
    project.network.insert_emitter(hydrant);
    valve(&mut project, "CV1", ValveKind::Check, b, a);

    let results =
        solve_project_with_table(&project, &catalog(), &CalcOptions::default()).expect("solve");
    assert!(results.summary.converged);
    assert!(
        results.pipe[&p1].flow.l_min().abs() < 1e-6,
        "check valve leaked {} l/min through P1",
        results.pipe[&p1].flow.l_min()
    );

    // Same topology without the check valve: A and B are joined by a real
    // pipe and the strong supply drives flow through P1.
    let mut open = project.clone();
    open.network.valves.clear();
    let mut bridge = Pipe::new(PipeId::new(), "bridge", b, a, PipeRole::Strangrohr);
    bridge.nominal_dn = 50;
    bridge.inner_diameter = catalog().inner_diameter(50).expect("DN50");
    bridge.length = Length::from_m(1.0);
    open.network.insert_pipe(bridge);
    let open_results =
        solve_project_with_table(&open, &catalog(), &CalcOptions::default()).expect("solve");
    assert!(
        open_results.pipe[&p1].flow.l_min().abs() > 1.0,
        "the reference network should carry flow through P1, got {}",
        open_results.pipe[&p1].flow.l_min()
    );
}

fn expect_valve_not_inline(project: &Project) -> CalcError {
    let error = solve_project_with_table(project, &catalog(), &CalcOptions::default())
        .expect_err("valve placement must fail");
    assert_eq!(error.code(), Some("valve-not-inline"), "{error}");
    error
}

#[test]
fn valve_on_a_degree_one_node_is_rejected() {
    let (mut project, [feed, _, _], _) = chain();
    // The feed node has exactly one pipe and no emitter.
    valve(&mut project, "V1", ValveKind::WetAlarm, feed, feed);
    let error = expect_valve_not_inline(&project);
    assert!(error.to_string().contains("V1"), "{error}");
}

#[test]
fn valve_on_an_emitter_node_is_rejected() {
    let (mut project, [_, middle, _], _) = chain();
    // The middle node has degree 2 but now also an emitter.
    let mut emitter = Emitter::new(EmitterId::new(), "S2", EmitterKind::Sprinkler, middle);
    emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    project.network.insert_emitter(emitter);
    valve(&mut project, "V1", ValveKind::WetAlarm, middle, middle);
    expect_valve_not_inline(&project);
}

#[test]
fn valve_on_unknown_dn_is_rejected() {
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let middle = node(&mut project, "2", 0.0);
    let leaf = node(&mut project, "3", 0.0);
    pipe(&mut project, "R 1-2", feed, middle, 50, 10.0);
    pipe(&mut project, "R 2-3", middle, leaf, 50, 10.0);
    // DN 77 has no AEQUIVAL row: the valve's DN is unknown.
    for pipe in project.network.pipes.values_mut() {
        pipe.nominal_dn = 77;
        pipe.inner_diameter = Length::zero();
    }
    sprinkle(&mut project, leaf, 80.0);
    fixed_supply(&mut project, feed, 6.0);
    valve(&mut project, "V1", ValveKind::WetAlarm, middle, middle);
    let error = solve_project_with_table(&project, &catalog(), &CalcOptions::default())
        .expect_err("unknown DN must fail closed");
    assert!(
        matches!(error, CalcError::InnerDiameterMissing { .. }),
        "expected the missing table row, got {error}"
    );
}

#[test]
fn unconnected_valve_is_rejected() {
    let (mut project, [_, _, leaf], _) = chain();
    let id = ValveId::new();
    project
        .network
        .insert_valve(Valve::new(id, "V1", ValveKind::WetAlarm));
    // `leaf` unused here; keep the chain explicit.
    let _ = leaf;
    expect_valve_not_inline(&project);
}

#[test]
fn check_valve_in_a_pipe_loop_is_rejected() {
    let (mut project, [feed, middle, leaf], _) = chain();
    // Add an alternative path feed→leaf, then put the check valve across it.
    let bypass = PipeId::new();
    let mut pipe = Pipe::new(bypass, "bypass", feed, leaf, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.inner_diameter = catalog().inner_diameter(50).expect("DN50");
    pipe.length = Length::from_m(5.0);
    project.network.insert_pipe(pipe);
    valve(&mut project, "CV1", ValveKind::Check, middle, leaf);

    let error = solve_project_with_table(&project, &catalog(), &CalcOptions::default())
        .expect_err("loop must be rejected");
    assert_eq!(error.code(), Some("check-valve-in-loop"), "{error}");
    assert!(error.to_string().contains("CV1"), "{error}");
}

#[test]
fn manual_equivalent_length_overrides_the_table() {
    // AequiLaenge with AequiAuto off wins over the table.
    let (mut with_valve, [_, middle, leaf], _) = chain();
    let id = valve(&mut with_valve, "V1", ValveKind::Gate, middle, middle);
    with_valve
        .network
        .valves
        .get_mut(&id)
        .expect("valve")
        .equivalent_length_m = Some(Length::from_m(5.0));
    with_valve
        .network
        .valves
        .get_mut(&id)
        .expect("valve")
        .use_table = false;

    let (_, map) = build_hyd_network_with_table(&with_valve, &catalog(), &CalcOptions::default())
        .expect("build");
    let loss_pipe = *map.valve_pipes.values().next().expect("valve pipe");

    let mut manual = with_valve.clone();
    manual.network.valves.clear();
    manual
        .network
        .pipes
        .get_mut(&loss_pipe)
        .expect("pipe")
        .extra_equivalent_length = Length::from_m(5.0);

    let with_valve_pressure = leaf_pressure_bar(&with_valve, leaf);
    let manual_pressure = leaf_pressure_bar(&manual, leaf);
    assert!(
        (with_valve_pressure - manual_pressure).abs() < 1e-9,
        "manual {with_valve_pressure} bar vs hand-added {manual_pressure} bar"
    );
    // And the manual value is not the table value for DN50.
    assert_ne!(
        catalog()
            .alarm_valve(50, ValveKind::Gate)
            .expect("S_50")
            .m(),
        5.0
    );
}

#[test]
fn a_stored_fitting_length_already_contains_the_valve_and_reducer() {
    //  The `.SPR` total is the run's complete fitting loss
    // (it includes the `Ventil` column and any reducer). While it is set, a
    // `Valve` element on the same pipe and the reducer length must not be
    // added again.
    let (mut project, [_, middle, leaf], _) = chain();
    set_pipe_dn(&mut project, 65);
    valve(&mut project, "V1", ValveKind::Gate, middle, middle);
    let options = CalcOptions::default();
    let loss_pipe = valve_loss_pipe(&project, &options);
    {
        let pipe = project.network.pipes.get_mut(&loss_pipe).expect("pipe");
        pipe.fittings_length_override = Some(Length::from_m(2.5));
        pipe.reducer_equivalent_length = Length::from_m(1.0);
        pipe.fittings = vec![FittingCount::new(FittingKind::Reducer, 2)];
    }

    let mut without_valve = project.clone();
    without_valve.network.valves.clear();

    let with_valve_pressure = leaf_pressure_bar(&project, leaf);
    let without_valve_pressure = leaf_pressure_bar(&without_valve, leaf);
    assert!(
        (with_valve_pressure - without_valve_pressure).abs() < 1e-9,
        "stored 2.5 m already contains the valve and reducer: {with_valve_pressure} bar vs \
         {without_valve_pressure} bar"
    );
}

#[test]
fn hydrant_delivers_its_required_flow_exactly() {
    // The solved hydrant flow equals Fördermenge; the
    // prescribed node withdrawal is the fixed point of a K-rescale loop.
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let hydrant_node = node(&mut project, "2", 0.0);
    pipe(&mut project, "Z 1-2", feed, hydrant_node, 50, 20.0);
    fixed_supply(&mut project, feed, 6.0);
    let mut hydrant = Emitter::new(EmitterId::new(), "H1", EmitterKind::Hydrant, hydrant_node);
    hydrant.min_flow = spri_model::units::Flow::from_l_min(200.0);
    let id = hydrant.id;
    project.network.insert_emitter(hydrant);

    let results =
        solve_project_with_table(&project, &catalog(), &CalcOptions::default()).expect("solve");
    let flow = results.emitter[&id].flow.l_min();
    assert!(
        (flow - 200.0).abs() < 1e-9,
        "hydrant delivers {flow} l/min, required 200"
    );
    // Hand check: 200 l/min = 3.333e-3 m³/s through DN50 (di = 53 mm) over
    // 20 m at C = 120 gives a finite positive drop below the 6 bar feed.
    let v = 200.0 / 60_000.0 / (std::f64::consts::PI / 4.0 * 0.053_f64.powi(2));
    assert!(v > 1.4 && v < 1.6, "hand-check velocity {v} m/s");
    let pressure = results.node[&hydrant_node].pressure.bar();
    assert!(pressure > 0.0 && pressure < 6.0, "pressure {pressure} bar");
}

#[test]
fn required_supply_is_found_behind_a_check_valve_and_a_riser() {
    // A common shape: feed at 0 m → check valve → 15 m riser → sprinkler. At the first
    // trial pressures the check valve stays shut (the static head is not overcome), which cuts
    // the sprinkler off. That is "no flow yet", not an island: the search must go on and find
    // the feed pressure (≈ 1.5 bar static + 0.5 bar at the head + friction).
    let mut project = Project::new();
    let feed = node(&mut project, "1", 0.0);
    let a = node(&mut project, "2", 0.0);
    let top = node(&mut project, "3", 15.0);
    pipe(&mut project, "R 1-2", feed, a, 50, 2.0);
    pipe(&mut project, "R 2-3", a, top, 50, 15.0);
    sprinkle(&mut project, top, 80.0);
    project
        .network
        .emitters
        .values_mut()
        .for_each(|emitter| emitter.min_pressure = Some(Pressure::from_bar(0.5)));
    fixed_supply(&mut project, feed, 6.0);
    valve(&mut project, "CV1", ValveKind::Check, a, a);

    let solution = spri_calc::required_supply_solution_with_table(
        &project,
        &catalog(),
        &CalcOptions::default(),
        None,
    )
    .expect("the required feed pressure is found")
    .expect("the sprinkler carries a requirement");
    let required = solution.supply_pressure.expect("feed pressure").bar();
    assert!(
        (1.9..3.0).contains(&required),
        "required feed pressure {required:.3} bar"
    );
}

/// Two supply trains, each with an inline check valve before the common header (the check
/// valves on two pump discharges). Both sides of each valve lead to a supply, so the side
/// without sprinklers is upstream; the weaker train's valve closes instead of taking water
/// from the stronger one (refused as "check-valve-in-loop" before, Dec 2026).
#[test]
fn check_valves_on_two_supply_trains_point_into_the_system() {
    let mut project = Project::new();
    let tank_a = node(&mut project, "A0", 0.0);
    let a1 = node(&mut project, "A1", 0.0);
    let tank_b = node(&mut project, "B0", 0.0);
    let b1 = node(&mut project, "B1", 0.0);
    let header = node(&mut project, "H", 0.0);
    let leaf = node(&mut project, "L", 0.0);
    pipe(&mut project, "R A0-A1", tank_a, a1, 50, 2.0);
    let a_line = pipe(&mut project, "R A1-H", a1, header, 50, 2.0);
    pipe(&mut project, "R B0-B1", tank_b, b1, 50, 2.0);
    let b_line = pipe(&mut project, "R B1-H", b1, header, 50, 2.0);
    pipe(&mut project, "R H-L", header, leaf, 50, 10.0);
    sprinkle(&mut project, leaf, 80.0);
    fixed_supply(&mut project, tank_a, 6.0);
    fixed_supply(&mut project, tank_b, 3.0);
    valve(&mut project, "CVA", ValveKind::Check, a1, a1);
    valve(&mut project, "CVB", ValveKind::Check, b1, b1);

    let results =
        solve_project_with_table(&project, &catalog(), &CalcOptions::default()).expect("solve");
    assert!(results.summary.converged);
    // Signed along each line's from → to (train → header).
    let qa = results.pipe[&a_line].flow.l_min();
    let qb = results.pipe[&b_line].flow.l_min();
    assert!(qa > 1.0, "the strong train feeds the system: {qa} l/min");
    assert!(
        qb.abs() < 1e-6,
        "the weak train's check valve is closed: {qb} l/min"
    );
}

/// Both sides of a check valve lead to a supply and to sprinklers: the message names the
/// real reason (not a loop) and the valve.
#[test]
fn a_check_valve_with_supplies_and_sprinklers_on_both_sides_is_named() {
    let (mut project, [feed, middle, leaf], _) = chain();
    let far = node(&mut project, "4", 0.0);
    pipe(&mut project, "R 3-4", leaf, far, 50, 5.0);
    fixed_supply(&mut project, far, 6.0);
    sprinkle(&mut project, feed, 80.0);
    valve(&mut project, "CV1", ValveKind::Check, middle, middle);
    let error = solve_project_with_table(&project, &catalog(), &CalcOptions::default())
        .expect_err("direction cannot be told");
    assert_eq!(error.code(), Some("check-valve-direction"), "{error}");
    assert!(error.to_string().contains("CV1"), "{error}");
}
