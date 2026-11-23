//! Solve-level tests of the flows on contracted zero-length connectors (
//! §5.2): they follow from continuity at every model node, with the solved real-pipe flows,
//! emitter discharges and fixed demands as boundary conditions.

use spri_calc::{solve_project_with_table, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind};
use spri_model::units::{Flow, KFactor, Length, Pressure};
use spri_model::{EmitterId, NodeId, PipeId, Project, Results, SupplyId};

fn node(project: &mut Project, number: &str) -> NodeId {
    let id = NodeId::new();
    project.network.insert_node(Node::new(id, number));
    id
}

/// A real DN50 pipe of `length_m`, or a zero-length connector when `length_m == 0`.
fn pipe(project: &mut Project, number: &str, from: NodeId, to: NodeId, length_m: f64) -> PipeId {
    let mut pipe = Pipe::new(PipeId::new(), number, from, to, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.inner_diameter = default_equivalent_table().inner_diameter(50).expect("DN50");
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

fn solve(project: &Project) -> Results {
    solve_project_with_table(
        project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve")
}

fn q(results: &Results, pipe: PipeId) -> f64 {
    results.pipe[&pipe].flow.l_min()
}

fn qe(results: &Results, emitter: EmitterId) -> f64 {
    results.emitter[&emitter].flow.l_min()
}

/// Net flow into `node` over the given signed pipes minus what its emitters take.
fn imbalance(project: &Project, results: &Results, node: NodeId) -> f64 {
    let mut net = 0.0;
    for (id, pipe) in &project.network.pipes {
        if pipe.to == node {
            net += q(results, *id);
        }
        if pipe.from == node {
            net -= q(results, *id);
        }
    }
    for (id, emitter) in &project.network.emitters {
        if emitter.node == node {
            net -= qe(results, *id);
        }
    }
    net
}

#[test]
fn a_connector_tree_accumulates_from_its_leaves() {
    // feed → main → tee; from the tee two zero-length stubs to two sprinkler nodes, one of
    // which continues with another stub to a third sprinkler.
    let mut project = Project::new();
    let feed = node(&mut project, "1");
    let tee = node(&mut project, "2");
    let a = node(&mut project, "3");
    let b = node(&mut project, "4");
    let c = node(&mut project, "5");
    let main = pipe(&mut project, "Z", feed, tee, 20.0);
    let to_a = pipe(&mut project, "s-a", tee, a, 0.0);
    let to_b = pipe(&mut project, "s-b", tee, b, 0.0);
    let b_to_c = pipe(&mut project, "s-bc", b, c, 0.0);
    let (ea, eb, ec) = (
        sprinkle(&mut project, "A", a),
        sprinkle(&mut project, "B", b),
        sprinkle(&mut project, "C", c),
    );
    supply(&mut project, feed, 3.0);
    let r = solve(&project);
    assert!((q(&r, to_a) - qe(&r, ea)).abs() < 1e-9);
    assert!((q(&r, b_to_c) - qe(&r, ec)).abs() < 1e-9);
    assert!((q(&r, to_b) - qe(&r, eb) - qe(&r, ec)).abs() < 1e-9);
    assert!((q(&r, main) - qe(&r, ea) - qe(&r, eb) - qe(&r, ec)).abs() < 1e-9);
    for n in [tee, a, b, c] {
        assert!(imbalance(&project, &r, n).abs() < 1e-9, "node balance");
    }
}

#[test]
fn a_connector_between_two_real_pipes_carries_the_through_flow() {
    // feed → pipe → x ⇒ (zero-length) ⇒ y → pipe → sprinkler: the connector carries the whole
    // flow (the old leaf-only rule reported 0 here).
    let mut project = Project::new();
    let feed = node(&mut project, "1");
    let x = node(&mut project, "2");
    let y = node(&mut project, "3");
    let end = node(&mut project, "4");
    pipe(&mut project, "Z", feed, x, 10.0);
    let connector = pipe(&mut project, "c", x, y, 0.0);
    pipe(&mut project, "R", y, end, 10.0);
    let e = sprinkle(&mut project, "S", end);
    // A hydrant on the connector's far node takes a fixed 50 l/min as well.
    let h = hydrant(&mut project, "H", y, 50.0);
    supply(&mut project, feed, 4.0);
    let r = solve(&project);
    assert!((qe(&r, h) - 50.0).abs() < 1e-12);
    assert!((q(&r, connector) - qe(&r, e) - 50.0).abs() < 1e-9);
    assert_eq!(r.pipe[&connector].friction_loss.bar(), 0.0);
    assert_eq!(r.pipe[&connector].velocity_m_s, 0.0);
    for n in [x, y, end] {
        assert!(imbalance(&project, &r, n).abs() < 1e-9);
    }
}

#[test]
fn a_connector_loop_gets_the_minimum_norm_split_and_a_warning() {
    // A triangle of zero-length connectors under one sprinkler: continuity leaves the split
    // round the loop open; the minimum-norm solution splits it evenly by symmetry.
    let mut project = Project::new();
    let feed = node(&mut project, "1");
    let p = node(&mut project, "2");
    let u = node(&mut project, "3");
    let v = node(&mut project, "4");
    pipe(&mut project, "Z", feed, p, 10.0);
    let pu = pipe(&mut project, "c1", p, u, 0.0);
    let pv = pipe(&mut project, "c2", p, v, 0.0);
    let uv = pipe(&mut project, "c3", u, v, 0.0);
    let e = sprinkle(&mut project, "S", v);
    supply(&mut project, feed, 2.0);
    let r = solve(&project);
    let total = qe(&r, e);
    assert!(total > 0.0);
    // Minimum norm: p→v carries 2/3, p→u→v 1/3.
    assert!(
        (q(&r, pv) - 2.0 * total / 3.0).abs() < 1e-9,
        "{}",
        q(&r, pv)
    );
    assert!((q(&r, pu) - total / 3.0).abs() < 1e-9);
    assert!((q(&r, uv) - total / 3.0).abs() < 1e-9);
    assert!(r.warnings.iter().any(|w| w.code == "ideal-connector-loop"));
    for n in [p, u, v] {
        assert!(imbalance(&project, &r, n).abs() < 1e-9);
    }
}

#[test]
fn separate_connector_components_are_solved_independently() {
    // Two branches off one main, each ending in its own zero-length stub.
    let mut project = Project::new();
    let feed = node(&mut project, "1");
    let tee = node(&mut project, "2");
    let l = node(&mut project, "3");
    let r_node = node(&mut project, "4");
    let l_end = node(&mut project, "5");
    let r_end = node(&mut project, "6");
    pipe(&mut project, "Z", feed, tee, 10.0);
    pipe(&mut project, "L", tee, l, 5.0);
    pipe(&mut project, "R", tee, r_node, 15.0);
    let l_stub = pipe(&mut project, "l", l, l_end, 0.0);
    let r_stub = pipe(&mut project, "r", r_node, r_end, 0.0);
    let el = sprinkle(&mut project, "SL", l_end);
    let er = sprinkle(&mut project, "SR", r_end);
    supply(&mut project, feed, 2.5);
    let r = solve(&project);
    assert!((q(&r, l_stub) - qe(&r, el)).abs() < 1e-9);
    assert!((q(&r, r_stub) - qe(&r, er)).abs() < 1e-9);
    assert!(
        qe(&r, el) > qe(&r, er),
        "the shorter branch takes more water"
    );
}

#[test]
fn a_supply_behind_connectors_delivers_through_them() {
    // E0 (supply) ⇒ Z2 ⇒ Z1 by zero-length connectors; a real pipe leaves Z2 and another Z1.
    // The connector at the supply carries everything, the next one the far branch's share.
    let mut project = Project::new();
    let e0 = node(&mut project, "E0");
    let z2 = node(&mut project, "Z2");
    let z1 = node(&mut project, "Z1");
    let a = node(&mut project, "A");
    let b = node(&mut project, "B");
    let at_supply = pipe(&mut project, "Z 3-2", z2, e0, 0.0);
    let between = pipe(&mut project, "Z 3-1", z1, z2, 0.0);
    pipe(&mut project, "Z 2-1", z2, a, 9.0);
    pipe(&mut project, "Z 1-1", z1, b, 9.0);
    let ea = sprinkle(&mut project, "SA", a);
    let eb = sprinkle(&mut project, "SB", b);
    supply(&mut project, e0, 3.0);
    let r = solve(&project);
    let total = qe(&r, ea) + qe(&r, eb);
    // `Z 3-2` is drawn Z2 → E0, so the supply's outflow is negative in its orientation.
    assert!(
        (q(&r, at_supply) + total).abs() < 1e-9,
        "{} vs {total}",
        q(&r, at_supply)
    );
    // `Z 3-1` is drawn Z1 → Z2; the water flows Z2 → Z1, so it is negative too.
    assert!(
        (q(&r, between) + qe(&r, eb)).abs() < 1e-9,
        "{}",
        q(&r, between)
    );
    for n in [z2, z1, a, b] {
        assert!(imbalance(&project, &r, n).abs() < 1e-9);
    }
    assert!((r.summary.total_supply.l_min() - total).abs() < 1e-9);
}
