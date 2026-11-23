//! Independent hand calculations against `spri_calc::solve_project_with_table`.
//!
//! Every expected value comes from hand calculations, worked from the
//! standards' formulas with a calculator — not from `spri-hydraulics`. The file pins
//! eight cases: one sprinkler, a four-head branch, a branch with a 2 m riser nipple,
//! two balanced branches, equivalent lengths for fittings/valves, one Darcy–Weisbach
//! pipe at two velocities, a pump-curve intersection and a two-loop Hardy–Cross grid.
//!
//! Tolerances: pressure 0.001 bar and flow 0.1 l/min (the acceptance values). The
//! Darcy case additionally notes the solver's 1e-3 Colebrook stopping criterion; the
//! resulting difference is below 7.6e-4 bar for the chosen flows, so the same
//! tolerance holds.

use spri_calc::{solve_project_with_table, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_hydraulics::CompatProfile;
use spri_model::network::{
    Emitter, EmitterKind, FittingCount, FittingKind, Node, Pipe, PipeRole, Supply, SupplyKind,
    SupplyPoint, Valve, ValveKind,
};
use spri_model::units::{Flow, KFactor, Length, Pressure, Viscosity};
use spri_model::{EmitterId, FrictionMethod, NodeId, PipeId, Project, Results, SupplyId, ValveId};
use std::collections::BTreeMap;

/// Pressure tolerance, bar.
const P_TOL: f64 = 0.001;
/// Flow tolerance, l/min.
const Q_TOL: f64 = 0.1;

/// Exact-constant Hazen–Williams profile, so the hand formula `6.05e5` is the law.
fn options() -> CalcOptions {
    CalcOptions {
        profile: CompatProfile::Exact,
        ..CalcOptions::default()
    }
}

fn solve(project: &Project) -> Results {
    let catalog = default_equivalent_table();
    solve_project_with_table(project, &catalog, &options()).expect("hand-calc network must solve")
}

fn add_node(project: &mut Project, number: &str, elevation_m: f64) -> NodeId {
    let id = NodeId::new();
    let mut node = Node::new(id, number);
    node.elevation = Length::from_m(elevation_m);
    project.network.insert_node(node);
    id
}

fn add_pipe(
    project: &mut Project,
    number: &str,
    from: NodeId,
    to: NodeId,
    dn: i32,
    length_m: f64,
) -> PipeId {
    let mut pipe = Pipe::new(PipeId::new(), number, from, to, PipeRole::Strangrohr);
    pipe.nominal_dn = dn;
    pipe.inner_diameter = default_equivalent_table()
        .inner_diameter(dn)
        .expect("DN present in the default table");
    pipe.length = Length::from_m(length_m);
    let id = pipe.id;
    project.network.insert_pipe(pipe);
    id
}

fn add_sprinkler(project: &mut Project, node: NodeId, k_l_min_bar: f64) -> EmitterId {
    let id = EmitterId::new();
    let mut emitter = Emitter::new(id, "S", EmitterKind::Sprinkler, node);
    emitter.k_factor = KFactor::from_l_min_bar(k_l_min_bar, 0.5);
    project.network.insert_emitter(emitter);
    id
}

fn add_hydrant(project: &mut Project, node: NodeId, flow_l_min: f64) -> EmitterId {
    let id = EmitterId::new();
    let mut emitter = Emitter::new(id, "H", EmitterKind::Hydrant, node);
    emitter.min_flow = Flow::from_l_min(flow_l_min);
    project.network.insert_emitter(emitter);
    id
}

fn add_fixed_supply(project: &mut Project, node: NodeId, bar: f64) {
    let mut supply = Supply::new(SupplyId::new(), "E0", node);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(bar));
    project.network.insert_supply(supply);
}

fn close(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: solver {actual:.12}, hand {expected:.12}, difference {:.3e} \
         (tolerance {tolerance:.3e})",
        (actual - expected).abs()
    );
}

// ---------------------------------------------------------------------------
// Case 1 — one sprinkler on one pipe
// ---------------------------------------------------------------------------

#[test]
fn case_01_one_sprinkler_on_one_pipe() {
    let mut project = Project::new();
    let feed = add_node(&mut project, "F", 0.0);
    let head = add_node(&mut project, "H", 0.0);
    let pipe = add_pipe(&mut project, "F-H", feed, head, 50, 30.0);
    let sprinkler = add_sprinkler(&mut project, head, 80.0);
    add_fixed_supply(&mut project, feed, 5.0);

    let results = solve(&project);
    close(
        results.node[&head].pressure.bar(),
        4.851_967_074_535,
        P_TOL,
        "p_H",
    );
    close(
        results.emitter[&sprinkler].flow.l_min(),
        176.217_448_843_825,
        Q_TOL,
        "Q",
    );
    close(
        results.pipe[&pipe].friction_loss.bar(),
        0.148_032_925_465,
        P_TOL,
        "pipe loss",
    );
}

// ---------------------------------------------------------------------------
// Case 2 — four-head branch, head by head from the remote end
// ---------------------------------------------------------------------------

#[test]
fn case_02_four_head_branch_from_the_remote_end() {
    let mut project = Project::new();
    let feed = add_node(&mut project, "F", 0.0);
    let t0 = add_node(&mut project, "T0", 0.0);
    let t1 = add_node(&mut project, "T1", 0.0);
    let t2 = add_node(&mut project, "T2", 0.0);
    let t3 = add_node(&mut project, "T3", 0.0);
    let t4 = add_node(&mut project, "T4", 0.0);

    let lead = add_pipe(&mut project, "F-T0", feed, t0, 50, 10.0);
    let p01 = add_pipe(&mut project, "T0-T1", t0, t1, 40, 3.0);
    let p12 = add_pipe(&mut project, "T1-T2", t1, t2, 40, 3.0);
    let p23 = add_pipe(&mut project, "T2-T3", t2, t3, 40, 3.0);
    let p34 = add_pipe(&mut project, "T3-T4", t3, t4, 40, 3.0);

    let heads = [
        add_sprinkler(&mut project, t1, 80.0),
        add_sprinkler(&mut project, t2, 80.0),
        add_sprinkler(&mut project, t3, 80.0),
        add_sprinkler(&mut project, t4, 80.0),
    ];
    add_fixed_supply(&mut project, feed, 0.731_610_615_791);

    let results = solve(&project);
    // Head pressures and discharges, remote (S4) → feed (S1).
    let expected = [
        (t1, 0.571_322_313_312, 60.468_692_769_017),
        (t2, 0.526_580_146_410, 58.052_673_814_606),
        (t3, 0.505_748_129_739, 56.892_776_609_426),
        (t4, 0.500_000_000_000, 56.568_542_494_924),
    ];
    for (index, (node, pressure, flow)) in expected.iter().enumerate() {
        close(
            results.node[node].pressure.bar(),
            *pressure,
            P_TOL,
            &format!("S{} pressure", index + 1),
        );
        close(
            results.emitter[&heads[index]].flow.l_min(),
            *flow,
            Q_TOL,
            &format!("S{} flow", index + 1),
        );
    }
    let pipe_expected = [
        (p34, 56.568_542_494_924),
        (p23, 113.461_319_104_350),
        (p12, 171.513_992_918_956),
        (p01, 231.982_685_687_973),
        (lead, 231.982_685_687_973),
    ];
    for (pipe, flow) in pipe_expected {
        close(
            results.pipe[&pipe].flow.l_min(),
            flow,
            Q_TOL,
            "branch pipe flow",
        );
    }
}

// ---------------------------------------------------------------------------
// Case 3 — branch with a 2 m riser nipple
// ---------------------------------------------------------------------------

#[test]
fn case_03_branch_with_riser_nipple() {
    let mut project = Project::new();
    let feed = add_node(&mut project, "F", 0.0);
    let t0 = add_node(&mut project, "T0", 0.0);
    let t1 = add_node(&mut project, "T1", 0.0);
    let t2 = add_node(&mut project, "T2", 2.0); // riser nipple

    let lead = add_pipe(&mut project, "F-T0", feed, t0, 50, 10.0);
    let p01 = add_pipe(&mut project, "T0-T1", t0, t1, 40, 3.0);
    let p12 = add_pipe(&mut project, "T1-T2", t1, t2, 40, 3.0);

    let s1 = add_sprinkler(&mut project, t1, 80.0);
    let s2 = add_sprinkler(&mut project, t2, 80.0);
    add_fixed_supply(&mut project, feed, 0.751_952_378_669);

    let results = solve(&project);
    close(
        results.node[&t1].pressure.bar(),
        0.701_948_129_739,
        P_TOL,
        "p_S1",
    );
    close(
        results.node[&t2].pressure.bar(),
        0.500_000_000_000,
        P_TOL,
        "p_S2",
    );
    close(
        results.emitter[&s1].flow.l_min(),
        67.025_875_826_654,
        Q_TOL,
        "Q_S1",
    );
    close(
        results.emitter[&s2].flow.l_min(),
        56.568_542_494_924,
        Q_TOL,
        "Q_S2",
    );
    close(
        results.pipe[&p12].flow.l_min(),
        56.568_542_494_924,
        Q_TOL,
        "riser flow",
    );
    close(
        results.pipe[&p12].static_loss.bar(),
        0.196_200_000_000,
        P_TOL,
        "2 m static head",
    );
    close(
        results.pipe[&p12].friction_loss.bar(),
        0.005_748_129_739,
        P_TOL,
        "riser friction",
    );
    close(
        results.pipe[&p01].flow.l_min(),
        123.594_418_321_578,
        Q_TOL,
        "branch flow",
    );
    close(
        results.pipe[&lead].flow.l_min(),
        123.594_418_321_578,
        Q_TOL,
        "lead-in flow",
    );
}

// ---------------------------------------------------------------------------
// Case 4 — two branches balanced at the junction
// ---------------------------------------------------------------------------

#[test]
fn case_04_two_branches_balanced_at_the_junction() {
    let mut project = Project::new();
    let feed = add_node(&mut project, "F", 0.0);
    let junction = add_node(&mut project, "J", 0.0);
    let a = add_node(&mut project, "A1", 0.0);
    let b = add_node(&mut project, "B1", 0.0);

    let main = add_pipe(&mut project, "F-J", feed, junction, 65, 20.0);
    let branch_a = add_pipe(&mut project, "J-A1", junction, a, 40, 10.0);
    let branch_b = add_pipe(&mut project, "J-B1", junction, b, 32, 25.0);

    let head_a = add_sprinkler(&mut project, a, 80.0);
    let head_b = add_sprinkler(&mut project, b, 80.0);
    add_fixed_supply(&mut project, feed, 5.0);

    let results = solve(&project);
    close(
        results.node[&junction].pressure.bar(),
        4.916_579_433_872,
        P_TOL,
        "p_J",
    );
    close(
        results.emitter[&head_a].flow.l_min(),
        174.584_523_434_394,
        Q_TOL,
        "Q_A",
    );
    close(
        results.emitter[&head_b].flow.l_min(),
        163.899_448_367_708,
        Q_TOL,
        "Q_B",
    );
    close(
        results.node[&a].pressure.bar(),
        4.762_461_847_315,
        P_TOL,
        "p_A",
    );
    close(
        results.node[&b].pressure.bar(),
        4.197_348_308_631,
        P_TOL,
        "p_B",
    );
    close(
        results.pipe[&main].flow.l_min(),
        338.483_971_802_102,
        Q_TOL,
        "Q_main",
    );
    close(
        results.pipe[&branch_a].flow.l_min(),
        174.584_523_434_394,
        Q_TOL,
        "branch A flow",
    );
    close(
        results.pipe[&branch_b].flow.l_min(),
        163.899_448_367_708,
        Q_TOL,
        "branch B flow",
    );
    // Balancing identity: the main flow is the sum of the two branch flows.
    close(
        results.pipe[&main].flow.l_min(),
        results.pipe[&branch_a].flow.l_min() + results.pipe[&branch_b].flow.l_min(),
        Q_TOL,
        "junction continuity",
    );
}

// ---------------------------------------------------------------------------
// Case 5 — fittings and an alarm valve as equivalent lengths
// ---------------------------------------------------------------------------

#[test]
fn case_05_fittings_and_alarm_valve_equivalent_lengths() {
    let mut project = Project::new();
    let feed = add_node(&mut project, "F", 0.0);
    let mid = add_node(&mut project, "M", 0.0);
    let head = add_node(&mut project, "H", 0.0);

    let first = add_pipe(&mut project, "F-M", feed, mid, 80, 5.0);
    let second = add_pipe(&mut project, "M-H", mid, head, 80, 5.0);
    project
        .network
        .pipes
        .get_mut(&first)
        .expect("first pipe")
        .fittings = vec![FittingCount::new(FittingKind::Bogen, 1)];
    project
        .network
        .pipes
        .get_mut(&second)
        .expect("second pipe")
        .fittings = vec![FittingCount::new(FittingKind::TStueck, 1)];

    let mut valve = Valve::new(ValveId::new(), "V1", ValveKind::WetAlarm);
    valve.from = Some(mid);
    valve.to = Some(mid);
    project.network.insert_valve(valve);

    let sprinkler = add_sprinkler(&mut project, head, 80.0);
    add_fixed_supply(&mut project, feed, 6.0);

    let results = solve(&project);
    close(
        results.node[&head].pressure.bar(),
        5.985_796_775_598,
        P_TOL,
        "p_H",
    );
    close(
        results.emitter[&sprinkler].flow.l_min(),
        195.727_104_315_745,
        Q_TOL,
        "Q",
    );
    // DN 80 (82.5 mm): 10 m geometric + 1.10 elbow + 4.75 tee + 4.60 wet alarm valve
    // (VdS table + published alarm valve data) = 20.45 m.
    close(
        results.pipe[&first].friction_loss.bar() + results.pipe[&second].friction_loss.bar(),
        0.014_203_224_402,
        P_TOL,
        "total friction loss",
    );
}

// ---------------------------------------------------------------------------
// Case 6 — Darcy–Weisbach at two velocities
// ---------------------------------------------------------------------------

fn darcy_project(flow_l_min: f64) -> (Project, NodeId, NodeId, PipeId) {
    let mut project = Project::new();
    project.header.friction_method = FrictionMethod::DarcyWeisbach;
    project.header.default_roughness = Some(Length::from_mm(0.25));
    project.header.fluid_viscosity = Viscosity::from_mm2_s(1.0);
    let feed = add_node(&mut project, "F", 0.0);
    let gauge = add_node(&mut project, "G", 0.0);
    let pipe = add_pipe(&mut project, "F-G", feed, gauge, 50, 30.0);
    add_hydrant(&mut project, gauge, flow_l_min);
    add_fixed_supply(&mut project, feed, 5.0);
    (project, feed, gauge, pipe)
}

#[test]
fn case_06_darcy_weisbach_at_two_velocities() {
    let (project, _feed, gauge, pipe) = darcy_project(150.0);
    let results = solve(&project);
    close(
        results.pipe[&pipe].flow.l_min(),
        150.0,
        Q_TOL,
        "fixed hydrant flow",
    );
    close(
        results.node[&gauge].pressure.bar(),
        4.885_818_541_391,
        P_TOL,
        "p_G at 150 l/min",
    );
    close(
        results.pipe[&pipe].friction_loss.bar(),
        0.114_181_458_609,
        P_TOL,
        "loss at 150 l/min",
    );

    let (project, _feed, gauge, pipe) = darcy_project(450.0);
    let results = solve(&project);
    close(
        results.pipe[&pipe].flow.l_min(),
        450.0,
        Q_TOL,
        "fixed hydrant flow",
    );
    close(
        results.node[&gauge].pressure.bar(),
        4.005_978_513_489,
        P_TOL,
        "p_G at 450 l/min",
    );
    close(
        results.pipe[&pipe].friction_loss.bar(),
        0.994_021_486_511,
        P_TOL,
        "loss at 450 l/min",
    );
}

// ---------------------------------------------------------------------------
// Case 7 — pump/supply curve intersection
// ---------------------------------------------------------------------------

#[test]
fn case_07_pump_curve_intersection() {
    let mut project = Project::new();
    let feed = add_node(&mut project, "F", 0.0);
    let head = add_node(&mut project, "H", 0.0);
    let pipe = add_pipe(&mut project, "F-H", feed, head, 50, 30.0);
    let sprinkler = add_sprinkler(&mut project, head, 80.0);

    // Three collinear points: p = 5 - Q/500, so the monotone interpolation is exact.
    let mut supply = Supply::new(SupplyId::new(), "E0", feed);
    supply.kind = SupplyKind::Curve(vec![
        SupplyPoint {
            flow: Flow::from_l_min(0.0),
            pressure: Pressure::from_bar(5.0),
        },
        SupplyPoint {
            flow: Flow::from_l_min(500.0),
            pressure: Pressure::from_bar(4.0),
        },
        SupplyPoint {
            flow: Flow::from_l_min(1000.0),
            pressure: Pressure::from_bar(3.0),
        },
    ]);
    project.network.insert_supply(supply);

    let results = solve(&project);
    close(
        results.pipe[&pipe].flow.l_min(),
        170.103_435_494_033,
        Q_TOL,
        "operating flow",
    );
    close(
        results.node[&feed].pressure.bar(),
        4.659_793_129_012,
        P_TOL,
        "pump head",
    );
    close(
        results.node[&head].pressure.bar(),
        4.521_121_682_324,
        P_TOL,
        "head pressure",
    );
    close(
        results.emitter[&sprinkler].flow.l_min(),
        170.103_435_494_033,
        Q_TOL,
        "sprinkler flow",
    );
    close(
        results.pipe[&pipe].friction_loss.bar(),
        0.138_671_446_688,
        P_TOL,
        "pipe loss",
    );
}

// ---------------------------------------------------------------------------
// Case 8 — two-loop grid, Hardy–Cross
// ---------------------------------------------------------------------------

/// Test-local Hardy–Cross iteration for the two-loop grid of `cases.md` case 8.
///
/// This is deliberately a plain textbook implementation (resistance form
/// `h = r·Q·|Q|^0.85`, loop correction `ΔQ = −Σh / (1.85·Σ|h|/|Q|)`); it uses
/// nothing from `spri-hydraulics`.
fn hardy_cross_flows() -> BTreeMap<&'static str, f64> {
    let resistance = |length_m: f64, diameter_mm: f64| {
        6.05e5 * length_m / (120f64.powf(1.85) * diameter_mm.powf(4.87))
    };
    let r = BTreeMap::from([
        ("AB", resistance(50.0, 53.0)),
        ("BC", resistance(60.0, 41.8)),
        ("CF", resistance(40.0, 41.8)),
        ("AD", resistance(40.0, 53.0)),
        ("DE", resistance(50.0, 41.8)),
        ("EF", resistance(60.0, 41.8)),
        ("BE", resistance(40.0, 35.9)),
    ]);
    let mut q = BTreeMap::from([
        ("AB", 300.0),
        ("BC", 250.0),
        ("CF", 50.0),
        ("AD", 200.0),
        ("DE", 200.0),
        ("EF", 150.0),
        ("BE", 50.0),
    ]);
    let loops: [[(&str, f64); 4]; 2] = [
        [("AB", 1.0), ("BE", 1.0), ("DE", -1.0), ("AD", -1.0)],
        [("BC", 1.0), ("CF", 1.0), ("EF", -1.0), ("BE", -1.0)],
    ];
    let h = |name: &str, flow: f64| r[name] * flow * flow.abs().powf(0.85);

    for _ in 0..200 {
        let mut largest = 0.0_f64;
        for lp in &loops {
            let sum_h: f64 = lp.iter().map(|(name, sign)| sign * h(name, q[name])).sum();
            let denominator: f64 = 1.85
                * lp.iter()
                    .map(|(name, _)| h(name, q[name]).abs() / q[name].abs())
                    .sum::<f64>();
            let delta = -sum_h / denominator;
            for (name, sign) in lp {
                *q.get_mut(name).expect("grid pipe") += sign * delta;
            }
            largest = largest.max(delta.abs());
        }
        if largest < 1e-12 {
            break;
        }
    }
    q
}

#[test]
fn case_08_two_loop_hardy_cross_grid() {
    // The local iteration converges to the hand values of cases.md.
    let hand = hardy_cross_flows();
    let expected = [
        ("AB", 311.358_734_317_127),
        ("BC", 218.037_587_699_673),
        ("CF", 18.037_587_699_673),
        ("AD", 188.641_265_682_873),
        ("DE", 188.641_265_682_873),
        ("EF", 181.962_412_300_327),
        ("BE", 93.321_146_617_455),
    ];
    for (name, flow) in expected {
        close(hand[name], flow, 1e-6, "local Hardy–Cross flow");
    }

    let mut project = Project::new();
    let a = add_node(&mut project, "A", 0.0);
    let b = add_node(&mut project, "B", 0.0);
    let c = add_node(&mut project, "C", 0.0);
    let d = add_node(&mut project, "D", 0.0);
    let e = add_node(&mut project, "E", 0.0);
    let f = add_node(&mut project, "F", 0.0);

    let mut pipes = BTreeMap::new();
    pipes.insert("AB", add_pipe(&mut project, "AB", a, b, 50, 50.0));
    pipes.insert("BC", add_pipe(&mut project, "BC", b, c, 40, 60.0));
    pipes.insert("CF", add_pipe(&mut project, "CF", c, f, 40, 40.0));
    pipes.insert("AD", add_pipe(&mut project, "AD", a, d, 50, 40.0));
    pipes.insert("DE", add_pipe(&mut project, "DE", d, e, 40, 50.0));
    pipes.insert("EF", add_pipe(&mut project, "EF", e, f, 40, 60.0));
    pipes.insert("BE", add_pipe(&mut project, "BE", b, e, 32, 40.0));

    add_hydrant(&mut project, c, 200.0);
    add_hydrant(&mut project, e, 100.0);
    add_hydrant(&mut project, f, 200.0);
    add_fixed_supply(&mut project, a, 6.0);

    let results = solve(&project);
    for (name, flow) in expected {
        close(
            results.pipe[&pipes[name]].flow.l_min(),
            flow,
            Q_TOL,
            &format!("solver pipe {name}"),
        );
    }
    let pressure_expected = [
        (a, 6.000_000_000_000),
        (b, 5.292_788_136_756),
        (c, 3.897_782_831_352),
        (d, 5.776_110_114_683),
        (e, 4.886_828_160_195),
        (f, 3.888_533_044_790),
    ];
    for (node, pressure) in pressure_expected {
        close(
            results.node[&node].pressure.bar(),
            pressure,
            P_TOL,
            "solver node pressure",
        );
    }
}
