//! Solver stress corpus for the Global Gradient Algorithm (GGA).
//!
//! The goal is *robustness*, not golden accuracy: every solve must return
//! `Ok`, report `converged`, produce finite values, satisfy node mass balance
//! to ≤ 1e-6 l/min + 1e-9 × the largest flow, need ≤ 50 iterations, and close emitters at `p ≤ 0`.
//!
//! Two suites:
//! * [`stress_real_spr_corpus`] — every `.SPR` under `$SPRI_TEST_CORPUS/spr/`
//!   imported with `spri_io::import::spr`, all sprinklers active, solved at
//!   fixed feed pressures 0, 0.5, 1, 2, 5, 10, 15, 30, 100 bar. Env-gated:
//!   skipped with a message when `SPRI_TEST_CORPUS` is unset (external data,
//!   `_IMPL_RULES.md`).
//! * The synthetic cases below — no samples needed, always run.
//!
//! # Mass balance convention
//! `Results` carries signed pipe flows (`from → to`) and emitter discharges.
//! The residual `Σ q_in − Σ q_out − q_emitter` is zero at every **non-supply**
//! node; at a supply node it equals the net injected supply flow (information,
//! not an error, `HydSolution::residuals`). Fixed-pressure supplies and the
//! model-side node of a curve supply are therefore excluded from the check.
//!
//! # Valves
//! [`spri_calc::build_hyd_network_with_table`] places valves. A check
//! valve whose `from`/`to` ends are already joined by pipes sits in a loop and
//! is rejected with `check-valve-in-loop`; the loop case below pins that.
//!
//! German: *Rechenkern* (solver core), *Massenbilanz* (mass balance),
//! *Einspeisung* (supply), *Kennlinie* (pump curve).
#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use spri_calc::{solve_project_with_table, solve_scenario_with_table, CalcOptions, CalcScenario};
use spri_catalog::{default_equivalent_table, EquivalentLengthTable};
use spri_io::import::spr::spr_to_project;
use spri_io::spr;
use spri_model::{
    Emitter, EmitterId, EmitterKind, Flow, KFactor, Length, Node, NodeId, Pipe, PipeId, PipeRole,
    Pressure, Project, Results, Supply, SupplyId, SupplyKind, SupplyPoint, Valve, ValveId,
    ValveKind,
};

/// Iteration cap.
const MAX_ITERATIONS: u32 = 50;

/// Node mass-balance tolerance in l/min.
const MASS_BALANCE_TOL_L_MIN: f64 = 1.0e-6;
/// Relative part of the mass-balance tolerance (× the largest pipe flow): the solver balances
/// nodes to roundoff of the head solve, which scales with the flow level (1e-9 relative is
/// ~2e-6 l/min at 2000 l/min, i.e. 100 bar runs).
const MASS_BALANCE_REL_TOL: f64 = 1.0e-9;

/// Feed pressures of the corpus sweep in bar.
const CORPUS_PRESSURES_BAR: [f64; 9] = [0.0, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 100.0];

// ---------------------------------------------------------------------------
// Synthetic network builder
// ---------------------------------------------------------------------------

/// Inner diameter in mm for a synthetic DN (the default / EN 10220 seamless
/// series, only used to give synthetic pipes a realistic hydraulic ID; every
/// pipe stores its own `inner_diameter`, so the catalog is never consulted).
fn synthetic_inner_diameter_mm(dn: i32) -> f64 {
    match dn {
        15 => 16.0,
        20 => 21.6,
        25 => 27.2,
        32 => 35.9,
        40 => 41.8,
        50 => 53.0,
        65 => 70.3,
        80 => 82.5,
        100 => 107.1,
        125 => 131.7,
        150 => 159.3,
        200 => 207.3,
        250 => 260.4,
        300 => 309.7,
        350 => 344.4,
        400 => 393.8,
        450 => 444.4,
        500 => 495.4,
        600 => 597.4,
        other => panic!("no synthetic inner diameter for DN {other}"),
    }
}

/// Minimal project builder for the synthetic cases: nodes, pipes, sprinklers
/// and one supply, all in SI (`spri_model` units).
struct Fixture {
    /// The project under construction.
    project: Project,
    /// Monotonic counter for presentation numbers.
    next: usize,
}

impl Fixture {
    /// Empty project with water defaults (C = 120, ρ = 1000 kg/m³).
    fn new() -> Self {
        Self {
            project: Project::new(),
            next: 0,
        }
    }

    /// Adds a node at elevation `z_m` above the datum (m).
    fn node(&mut self, label: &str, z_m: f64) -> NodeId {
        let id = NodeId::new();
        let mut node = Node::new(id, label);
        node.elevation = Length::from_m(z_m);
        self.project.network.insert_node(node);
        id
    }

    /// Adds a pipe `from → to` with nominal `dn` and geometric `length_m`.
    fn pipe(&mut self, from: NodeId, to: NodeId, dn: i32, length_m: f64) -> PipeId {
        self.next += 1;
        let id = PipeId::new();
        let mut pipe = Pipe::new(
            id,
            format!("P{}", self.next),
            from,
            to,
            PipeRole::Verteilerleitung,
        );
        pipe.nominal_dn = dn;
        pipe.inner_diameter = Length::from_mm(synthetic_inner_diameter_mm(dn));
        pipe.length = Length::from_m(length_m);
        self.project.network.insert_pipe(pipe);
        id
    }

    /// Adds a sprinkler with K in l/min·bar⁰·⁵ at `node`.
    fn sprinkler(&mut self, node: NodeId, k_l_min_bar: f64) -> EmitterId {
        self.next += 1;
        let id = EmitterId::new();
        let mut emitter = Emitter::new(id, format!("S{}", self.next), EmitterKind::Sprinkler, node);
        emitter.k_factor = KFactor::from_l_min_bar(k_l_min_bar, 0.5);
        self.project.network.insert_emitter(emitter);
        id
    }

    /// Adds a fixed-pressure supply (bar) at `node`; returns its id.
    fn fixed_supply(&mut self, node: NodeId, bar: f64) -> SupplyId {
        let id = SupplyId::new();
        let mut supply = Supply::new(id, "E0", node);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(bar));
        self.project.network.insert_supply(supply);
        id
    }

    /// Adds a supply curve at `node`, points as `(l/min, bar)`; returns its id.
    fn curve_supply(&mut self, node: NodeId, points: &[(f64, f64)]) -> SupplyId {
        let id = SupplyId::new();
        let mut supply = Supply::new(id, "E0", node);
        supply.kind = SupplyKind::Curve(
            points
                .iter()
                .map(|&(lpm, bar)| SupplyPoint {
                    flow: Flow::from_l_min(lpm),
                    pressure: Pressure::from_bar(bar),
                })
                .collect(),
        );
        self.project.network.insert_supply(supply);
        id
    }

    /// Nodes of every supply (excluded from the mass-balance assertion).
    fn supply_nodes(&self) -> BTreeSet<NodeId> {
        self.project
            .network
            .supplies
            .values()
            .map(|supply| supply.node)
            .collect()
    }
}

/// The built-in AEQUIVAL table (DN 15…600); synthetic pipes carry their IDs.
fn catalog() -> EquivalentLengthTable {
    default_equivalent_table()
}

// ---------------------------------------------------------------------------
// Assertions
// ---------------------------------------------------------------------------

/// Per-solve statistics gathered by [`check_solution`].
#[derive(Debug, Default, Clone, Copy)]
struct RunStats {
    /// Newton iterations reported by the solver.
    iterations: u32,
    /// Worst non-supply node mass-balance error in l/min.
    mass_error_l_min: f64,
}

/// A pipe the build merges into one solver node: no geometric length, no
/// Sonderlänge and no fittings (`spri-calc::pricing::is_ideal_connector`).
///
/// The flow inside such a connector is not determined by node balances when
/// neither side is a leaf (`solve.rs` reports `0` plus a warning), so the mass
/// balance is checked per **merged component**, not per model node.
fn is_ideal_connector(pipe: &Pipe) -> bool {
    pipe.length.m() == 0.0 && pipe.extra_equivalent_length.m() == 0.0 && pipe.fittings.is_empty()
}

/// Union-find root for [`check_solution`]'s component balance.
fn component_root(parent: &mut BTreeMap<NodeId, NodeId>, mut id: NodeId) -> NodeId {
    while let Some(&next) = parent.get(&id) {
        if next == id {
            break;
        }
        id = next;
    }
    id
}

/// Merges two nodes into one ideal-connector component (smaller root wins).
fn union_components(parent: &mut BTreeMap<NodeId, NodeId>, a: NodeId, b: NodeId) {
    let root_a = component_root(parent, a);
    let root_b = component_root(parent, b);
    if root_a == root_b {
        return;
    }
    if root_a < root_b {
        parent.insert(root_b, root_a);
    } else {
        parent.insert(root_a, root_b);
    }
}

/// Applies the stress assertions to one solved result set.
///
/// Returns the per-solve statistics, or a description of every violation
/// (all checks run so one run reports more than the first problem).
fn check_solution(
    label: &str,
    project: &Project,
    results: &Results,
    supply_nodes: &BTreeSet<NodeId>,
) -> Result<RunStats, String> {
    let mut errors: Vec<String> = Vec::new();

    if !results.summary.converged {
        errors.push("not converged".to_string());
    }
    let iterations = match results.summary.iterations {
        Some(iterations) if iterations <= MAX_ITERATIONS => iterations,
        Some(iterations) => {
            errors.push(format!("{iterations} iterations > {MAX_ITERATIONS} (max)"));
            iterations
        }
        None => {
            errors.push("no iteration count reported".to_string());
            0
        }
    };

    // --- all values finite ----------------------------------------------------
    let mut non_finite = 0usize;
    for node in results.node.values() {
        if !node.pressure.pa().is_finite() {
            non_finite += 1;
        }
        if let Some(head) = node.head_m {
            if !head.m().is_finite() {
                non_finite += 1;
            }
        }
    }
    for pipe in results.pipe.values() {
        for value in [
            pipe.flow.m3_s(),
            pipe.velocity_m_s,
            pipe.friction_loss.pa(),
            pipe.static_loss.pa(),
            pipe.total_loss.pa(),
        ] {
            if !value.is_finite() {
                non_finite += 1;
            }
        }
    }
    for emitter in results.emitter.values() {
        if !emitter.flow.m3_s().is_finite() || !emitter.pressure.pa().is_finite() {
            non_finite += 1;
        }
    }
    for value in [
        results.summary.total_demand.m3_s(),
        results.summary.total_supply.m3_s(),
        results.summary.min_node_pressure.pa(),
        results.summary.max_node_pressure.pa(),
    ] {
        if !value.is_finite() {
            non_finite += 1;
        }
    }
    if non_finite > 0 {
        errors.push(format!("{non_finite} non-finite result value(s)"));
    }

    // --- node mass balance (per merged ideal-connector component) ------------
    // Positive balance = net inflow that no emitter withdrew (should be 0).
    let mut balance: BTreeMap<NodeId, f64> =
        project.network.nodes.keys().map(|&id| (id, 0.0)).collect();
    for (&pipe_id, pipe_result) in &results.pipe {
        let Some(pipe) = project.network.pipes.get(&pipe_id) else {
            continue;
        };
        let q = pipe_result.flow.m3_s();
        if let Some(value) = balance.get_mut(&pipe.from) {
            *value -= q;
        }
        if let Some(value) = balance.get_mut(&pipe.to) {
            *value += q;
        }
    }
    for (&emitter_id, emitter_result) in &results.emitter {
        let Some(emitter) = project.network.emitters.get(&emitter_id) else {
            continue;
        };
        if let Some(value) = balance.get_mut(&emitter.node) {
            *value -= emitter_result.flow.m3_s();
        }
    }

    let mut parent: BTreeMap<NodeId, NodeId> =
        project.network.nodes.keys().map(|&id| (id, id)).collect();
    for pipe in project.network.pipes.values() {
        if is_ideal_connector(pipe) {
            union_components(&mut parent, pipe.from, pipe.to);
        }
    }
    let mut component_balance: BTreeMap<NodeId, f64> = BTreeMap::new();
    for (&node, &residual) in &balance {
        let root = component_root(&mut parent, node);
        *component_balance.entry(root).or_insert(0.0) += residual;
    }
    let supply_roots: BTreeSet<NodeId> = supply_nodes
        .iter()
        .map(|&node| component_root(&mut parent, node))
        .collect();

    let max_flow_l_min = results
        .pipe
        .values()
        .map(|r| r.flow.m3_s().abs() * 60_000.0)
        .fold(0.0_f64, f64::max);
    let mass_tol_l_min = MASS_BALANCE_TOL_L_MIN + MASS_BALANCE_REL_TOL * max_flow_l_min;
    let mut worst_mass_error_l_min = 0.0_f64;
    let mut balance_violations = 0usize;
    for (&component, &residual) in &component_balance {
        if supply_roots.contains(&component) {
            continue; // net injected supply, not an error
        }
        let error_l_min = residual.abs() * 60_000.0;
        worst_mass_error_l_min = worst_mass_error_l_min.max(error_l_min);
        if error_l_min > mass_tol_l_min {
            balance_violations += 1;
            if balance_violations <= 5 {
                errors.push(format!(
                    "component {component}: mass balance {error_l_min:.3e} l/min > {mass_tol_l_min:.1e}"
                ));
            }
        }
    }
    if balance_violations > 5 {
        errors.push(format!(
            "… and {} more mass-balance violations",
            balance_violations - 5
        ));
    }

    // --- closed emitters carry no flow ---------------------------------------
    let mut closed_violations = 0usize;
    for (&emitter_id, emitter_result) in &results.emitter {
        if emitter_result.pressure.pa() <= 0.0 && emitter_result.flow.m3_s() != 0.0 {
            closed_violations += 1;
            if closed_violations <= 5 {
                errors.push(format!(
                    "emitter {emitter_id}: p = {:.3} bar ≤ 0 but q = {:.3e} l/min ≠ 0",
                    emitter_result.pressure.bar(),
                    emitter_result.flow.l_min()
                ));
            }
        }
    }
    if closed_violations > 5 {
        errors.push(format!(
            "… and {} more zero-pressure emitters with flow",
            closed_violations - 5
        ));
    }

    if errors.is_empty() {
        Ok(RunStats {
            iterations,
            mass_error_l_min: worst_mass_error_l_min,
        })
    } else {
        Err(format!("{label}: {}", errors.join("; ")))
    }
}

/// Solves `project` and applies [`check_solution`], panicking with the full
/// label on failure (synthetic cases).
fn solve_and_check(label: &str, project: &Project, supply_nodes: &BTreeSet<NodeId>) -> RunStats {
    let results = solve_project_with_table(project, &catalog(), &CalcOptions::default())
        .unwrap_or_else(|error| panic!("{label}: solve failed: {error}"));
    check_solution(label, project, &results, supply_nodes)
        .unwrap_or_else(|errors| panic!("{errors}"))
}

// ---------------------------------------------------------------------------
// Synthetic hard cases
// ---------------------------------------------------------------------------

/// Huge diameter ratio: DN 600 main next to a DN 15 branch, both directions.
#[test]
fn huge_diameter_ratios() {
    // Contraction: DN 600 main → DN 15 branch.
    let mut fixture = Fixture::new();
    let source = fixture.node("S", 0.0);
    let joint = fixture.node("J", 0.0);
    let leaf = fixture.node("E", 0.0);
    fixture.pipe(source, joint, 600, 100.0);
    fixture.pipe(joint, leaf, 15, 10.0);
    fixture.sprinkler(leaf, 80.0);
    fixture.fixed_supply(source, 5.0);
    let supply_nodes = fixture.supply_nodes();
    solve_and_check(
        "DN600 main → DN15 branch @ 5 bar",
        &fixture.project,
        &supply_nodes,
    );

    // Expansion: DN 15 main → DN 600 header with a sprinkler.
    let mut fixture = Fixture::new();
    let source = fixture.node("S", 0.0);
    let joint = fixture.node("J", 0.0);
    let leaf = fixture.node("E", 0.0);
    fixture.pipe(source, joint, 15, 10.0);
    fixture.pipe(joint, leaf, 600, 100.0);
    fixture.sprinkler(leaf, 80.0);
    fixture.fixed_supply(source, 5.0);
    let supply_nodes = fixture.supply_nodes();
    solve_and_check(
        "DN15 main → DN600 header @ 5 bar",
        &fixture.project,
        &supply_nodes,
    );
}

/// Very short (0.01 m) and very long (2 km) pipes in one series chain.
#[test]
fn very_long_and_very_short_pipes() {
    let mut fixture = Fixture::new();
    let source = fixture.node("S", 0.0);
    let a = fixture.node("A", 0.0);
    let b = fixture.node("B", 0.0);
    let leaf = fixture.node("E", 0.0);
    fixture.pipe(source, a, 100, 0.01);
    fixture.pipe(a, b, 100, 2_000.0);
    fixture.pipe(b, leaf, 100, 0.01);
    fixture.sprinkler(leaf, 80.0);
    fixture.fixed_supply(source, 5.0);
    let supply_nodes = fixture.supply_nodes();
    let stats = solve_and_check(
        "0.01 m + 2 km + 0.01 m @ 5 bar",
        &fixture.project,
        &supply_nodes,
    );
    assert!(
        stats.iterations <= MAX_ITERATIONS,
        "long/short pipe chain used {} iterations",
        stats.iterations
    );
}

/// Near-zero flow: one remote sprinkler on a very large main.
#[test]
fn near_zero_flow_remote_sprinkler() {
    let mut fixture = Fixture::new();
    let source = fixture.node("S", 0.0);
    let leaf = fixture.node("E", 0.0);
    fixture.pipe(source, leaf, 600, 2_000.0);
    fixture.sprinkler(leaf, 80.0);
    fixture.fixed_supply(source, 5.0);
    let supply_nodes = fixture.supply_nodes();
    let results = solve_project_with_table(&fixture.project, &catalog(), &CalcOptions::default())
        .unwrap_or_else(|error| panic!("near-zero-flow solve failed: {error}"));
    check_solution(
        "one remote sprinkler on 2 km DN600 @ 5 bar",
        &fixture.project,
        &results,
        &supply_nodes,
    )
    .unwrap_or_else(|errors| panic!("{errors}"));
    // The point of the case: demand is tiny compared with the main's capacity.
    assert!(
        results.summary.total_demand.l_min() < 1_000.0,
        "expected near-zero flow, got {:.1} l/min",
        results.summary.total_demand.l_min()
    );
}

/// Deep elevation spans: +100 m and −100 m between supply and sprinkler.
#[test]
fn deep_elevation_spans() {
    for (z_m, feed_bar, what) in [
        (100.0, 20.0, "rising +100 m"),
        (-100.0, 5.0, "falling −100 m"),
    ] {
        let mut fixture = Fixture::new();
        let source = fixture.node("S", 0.0);
        let leaf = fixture.node("E", z_m);
        fixture.pipe(source, leaf, 80, 50.0);
        fixture.sprinkler(leaf, 80.0);
        fixture.fixed_supply(source, feed_bar);
        let supply_nodes = fixture.supply_nodes();
        solve_and_check(
            &format!("{what} @ {feed_bar} bar"),
            &fixture.project,
            &supply_nodes,
        );
    }
}

/// Builds an `side × side` grid of sprinkler nodes fed from one source.
///
/// Every grid node carries one K = 80 sprinkler; horizontal and vertical edges
/// are `dn` pipes of `spacing_m`. The supply sits on its own source node,
/// connected to grid node `(0, 0)` by a short DN 300 feeder.
fn grid_project(
    side: usize,
    spacing_m: f64,
    dn: i32,
    feed_bar: f64,
) -> (Project, BTreeSet<NodeId>) {
    let mut fixture = Fixture::new();
    let source = fixture.node("S", 0.0);
    let mut ids = Vec::with_capacity(side * side);
    for row in 0..side {
        for col in 0..side {
            ids.push(fixture.node(&format!("N{row}_{col}"), 0.0));
        }
    }
    fixture.pipe(source, ids[0], 300, 10.0);
    for row in 0..side {
        for col in 0..side {
            let index = row * side + col;
            if col + 1 < side {
                fixture.pipe(ids[index], ids[index + 1], dn, spacing_m);
            }
            if row + 1 < side {
                fixture.pipe(ids[index], ids[index + side], dn, spacing_m);
            }
            fixture.sprinkler(ids[index], 80.0);
        }
    }
    fixture.fixed_supply(source, feed_bar);
    let supply_nodes = fixture.supply_nodes();
    (fixture.project, supply_nodes)
}

/// Large grid (50 × 50) with all 2500 sprinklers open.
#[test]
fn large_grid_all_sprinklers_open() {
    let (project, supply_nodes) = grid_project(50, 3.0, 150, 30.0);
    solve_and_check("50×50 grid, all open @ 30 bar", &project, &supply_nodes);
}

/// Same kind of grid with exactly one open sprinkler (scenario activation).
#[test]
fn grid_with_single_open_sprinkler() {
    let (project, supply_nodes) = grid_project(20, 3.0, 100, 10.0);
    let only: BTreeSet<EmitterId> = project
        .network
        .emitters
        .keys()
        .next()
        .copied()
        .map(|id| BTreeSet::from([id]))
        .unwrap_or_default();
    assert_eq!(only.len(), 1, "grid must have at least one emitter");
    let scenario = CalcScenario {
        active_emitters: Some(only),
        ..CalcScenario::default()
    };
    let solution =
        solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &scenario)
            .unwrap_or_else(|error| panic!("single-open grid solve failed: {error}"));
    check_solution(
        "20×20 grid, one open sprinkler @ 10 bar",
        &project,
        &solution.results,
        &supply_nodes,
    )
    .unwrap_or_else(|errors| panic!("{errors}"));
}

/// Parallel pipes of identical and of nearly identical resistance.
#[test]
fn parallel_pipes_identical_and_near_identical() {
    for (length_b_m, what) in [(100.0, "identical"), (100.1, "near-identical")] {
        let mut fixture = Fixture::new();
        let source = fixture.node("S", 0.0);
        let a = fixture.node("A", 0.0);
        let b = fixture.node("B", 0.0);
        let leaf = fixture.node("E", 0.0);
        fixture.pipe(source, a, 150, 10.0);
        let left = fixture.pipe(a, b, 80, 100.0);
        let right = fixture.pipe(a, b, 80, length_b_m);
        fixture.pipe(b, leaf, 80, 5.0);
        fixture.sprinkler(leaf, 80.0);
        fixture.fixed_supply(source, 5.0);
        let supply_nodes = fixture.supply_nodes();
        solve_and_check(
            &format!("parallel pipes ({what}) @ 5 bar"),
            &fixture.project,
            &supply_nodes,
        );

        let results =
            solve_project_with_table(&fixture.project, &catalog(), &CalcOptions::default())
                .unwrap_or_else(|error| panic!("parallel-pipe solve failed: {error}"));
        let q_left = results.pipe[&left].flow.l_min();
        let q_right = results.pipe[&right].flow.l_min();
        assert!(
            q_left > 0.0 && q_right > 0.0,
            "{what}: expected both parallel pipes to flow, got {q_left:.3} and {q_right:.3} l/min"
        );
        let ratio = q_left / q_right;
        let tolerance = if what == "identical" { 1.0e-3 } else { 5.0e-3 };
        assert!(
            (ratio - 1.0).abs() <= tolerance,
            "{what}: parallel flow ratio {ratio:.6} outside ±{tolerance}"
        );
    }
}

/// Check valves in loops: the model-level valve elements are documented as not
/// yet placed in the solver network, so this probes loop topology and the
/// warning, not the check-valve law (see module docs).
#[test]
fn check_valves_in_loops_are_rejected() {
    let mut fixture = Fixture::new();
    let source = fixture.node("S", 0.0);
    let a = fixture.node("A", 0.0);
    let b = fixture.node("B", 0.0);
    let leaf = fixture.node("E", 0.0);
    fixture.pipe(source, a, 100, 10.0);
    let arm_ab = fixture.pipe(a, b, 80, 20.0);
    let arm_ba = fixture.pipe(b, a, 80, 20.0);
    fixture.pipe(a, leaf, 80, 5.0);
    fixture.sprinkler(b, 80.0);
    fixture.sprinkler(leaf, 80.0);
    fixture.fixed_supply(source, 5.0);

    for (number, from, to) in [("CV1", a, b), ("CV2", b, a)] {
        let mut valve = Valve::new(ValveId::new(), number, ValveKind::Check);
        valve.from = Some(from);
        valve.to = Some(to);
        fixture.project.network.insert_valve(valve);
    }

    // Both valve ends are already joined by the A↔B loop arms, so the flow
    // direction of either check valve is ambiguous.
    let error = solve_project_with_table(&fixture.project, &catalog(), &CalcOptions::default())
        .expect_err("check valve in a pipe loop must be rejected");
    assert_eq!(error.code(), Some("check-valve-in-loop"), "{error}");
    let spri_calc::CalcError::CheckValveInLoop { valve } = error else {
        panic!("expected CheckValveInLoop, got {error:?}");
    };
    assert!(valve == "CV1" || valve == "CV2", "{valve}");

    // Keep the arm ids referenced so the fixture topology stays explicit.
    assert!(fixture.project.network.pipes.contains_key(&arm_ab));
    assert!(fixture.project.network.pipes.contains_key(&arm_ba));
}

/// Pump/supply curve at both curve ends: shut-off (Q ≈ 0) and high flow.
#[test]
fn pump_curve_at_both_ends() {
    // Curve: 8 bar shut-off, 2 bar at 3000 l/min.
    let points = [(0.0, 8.0), (1_000.0, 6.0), (3_000.0, 2.0)];

    // Low end: dead-end main, no emitter → the pump link runs at Q ≈ 0.
    let mut fixture = Fixture::new();
    let source = fixture.node("S", 0.0);
    let dead_end = fixture.node("A", 0.0);
    fixture.pipe(source, dead_end, 100, 100.0);
    fixture.curve_supply(source, &points);
    let supply_nodes = fixture.supply_nodes();
    let results = solve_project_with_table(&fixture.project, &catalog(), &CalcOptions::default())
        .unwrap_or_else(|error| panic!("pump curve low-end solve failed: {error}"));
    check_solution(
        "pump curve low end (Q ≈ 0)",
        &fixture.project,
        &results,
        &supply_nodes,
    )
    .unwrap_or_else(|errors| panic!("{errors}"));
    assert!(
        results.summary.total_demand.l_min().abs() < 1.0e-3,
        "low-end case must have (near) zero demand, got {:.3e} l/min",
        results.summary.total_demand.l_min()
    );

    // High end: twelve large sprinklers draw close to the curve's 3000 l/min.
    let mut fixture = Fixture::new();
    let source = fixture.node("S", 0.0);
    let header = fixture.node("H", 0.0);
    fixture.pipe(source, header, 150, 50.0);
    for index in 0..12 {
        let leaf = fixture.node(&format!("E{index}"), 0.0);
        fixture.pipe(header, leaf, 32, 10.0);
        fixture.sprinkler(leaf, 150.0);
    }
    fixture.curve_supply(source, &points);
    let supply_nodes = fixture.supply_nodes();
    let results = solve_project_with_table(&fixture.project, &catalog(), &CalcOptions::default())
        .unwrap_or_else(|error| panic!("pump curve high-end solve failed: {error}"));
    check_solution(
        "pump curve high end (Q near 3000 l/min)",
        &fixture.project,
        &results,
        &supply_nodes,
    )
    .unwrap_or_else(|errors| panic!("{errors}"));
    assert!(
        results.summary.total_demand.l_min() > 2_000.0,
        "high-end case should draw near the curve's upper end, got {:.1} l/min",
        results.summary.total_demand.l_min()
    );
}

// ---------------------------------------------------------------------------
// Real .SPR corpus (env-gated)
// ---------------------------------------------------------------------------

/// Recursively collects `.SPR` files (case-insensitive extension) under `dir`.
fn collect_spr_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_spr_files(&path, out);
        } else if path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("spr"))
        {
            out.push(path);
        }
    }
}

/// Forces every supply of `project` to a fixed pressure (bar) and returns the
/// supply nodes (excluded from the mass-balance check).
fn force_fixed_supply(project: &mut Project, bar: f64) -> BTreeSet<NodeId> {
    let mut nodes = BTreeSet::new();
    for supply in project.network.supplies.values_mut() {
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(bar));
        nodes.insert(supply.node);
    }
    nodes
}

/// Real-network corpus: every `.SPR` under `$SPRI_TEST_CORPUS/spr/`, all
/// sprinklers active, fixed feed pressures 0…100 bar.
///
/// Env-gated (`SPRI_TEST_CORPUS`); skipped with a message when unset. Every
/// failure is listed with file + pressure before the test asserts.
#[test]
fn stress_real_spr_corpus() {
    let Some(samples_root) = env::var_os("SPRI_TEST_CORPUS") else {
        eprintln!(
            "skipping stress_real_spr_corpus: SPRI_TEST_CORPUS is unset \
             (set it to a folder whose `spr/` subfolder holds .SPR files)"
        );
        return;
    };
    let samples_root = PathBuf::from(samples_root);
    let corpus_dir = samples_root.join("spr");
    let mut files = Vec::new();
    collect_spr_files(&corpus_dir, &mut files);
    files.sort();
    assert!(
        !files.is_empty(),
        "no .SPR files found under {}",
        corpus_dir.display()
    );

    let catalog = catalog();
    let options = CalcOptions::default();
    let started = Instant::now();
    let mut failures: Vec<String> = Vec::new();
    let mut projects_imported = 0usize;
    let mut solves = 0usize;
    let mut total_iterations = 0u64;
    let mut max_iterations = 0u32;
    let mut worst_mass_error_l_min = 0.0_f64;

    for path in &files {
        let display = path
            .strip_prefix(&samples_root)
            .unwrap_or(path)
            .display()
            .to_string();
        let file = match spr::read(path) {
            Ok(file) => file,
            Err(error) => {
                failures.push(format!("{display}: decode failed: {error}"));
                continue;
            }
        };
        if file.projects.is_empty() {
            failures.push(format!("{display}: file has no project"));
            continue;
        }
        for project_index in 0..file.projects.len() {
            let imported = match spr_to_project(&file, project_index) {
                Ok(imported) => imported,
                Err(error) => {
                    failures.push(format!(
                        "{display} [project {project_index}]: import failed: {error}"
                    ));
                    continue;
                }
            };
            projects_imported += 1;
            for pressure_bar in CORPUS_PRESSURES_BAR {
                let mut project = imported.project.clone();
                let supply_nodes = force_fixed_supply(&mut project, pressure_bar);
                let label = format!("{display} [project {project_index}] @ {pressure_bar} bar");
                match solve_project_with_table(&project, &catalog, &options) {
                    Ok(results) => {
                        solves += 1;
                        let iterations = results.summary.iterations.unwrap_or(0);
                        total_iterations += u64::from(iterations);
                        max_iterations = max_iterations.max(iterations);
                        match check_solution(&label, &project, &results, &supply_nodes) {
                            Ok(stats) => {
                                worst_mass_error_l_min =
                                    worst_mass_error_l_min.max(stats.mass_error_l_min);
                            }
                            Err(error) => failures.push(error),
                        }
                    }
                    Err(error) => failures.push(format!("{label}: solve failed: {error}")),
                }
            }
        }
    }

    let elapsed = started.elapsed();
    let mean_iterations = if solves > 0 {
        total_iterations as f64 / solves as f64
    } else {
        0.0
    };
    println!();
    println!("Solver stress corpus (GGA)");
    println!("  files              : {}", files.len());
    println!("  projects imported  : {projects_imported}");
    println!("  solves             : {solves}");
    println!("  feed pressures/bar : {CORPUS_PRESSURES_BAR:?}");
    println!("  iterations max/mean: {max_iterations} / {mean_iterations:.2}");
    println!("  worst mass error   : {worst_mass_error_l_min:.3e} l/min");
    println!("  failures           : {}", failures.len());
    println!("  elapsed            : {elapsed:.2?}");
    if !failures.is_empty() {
        println!("  failure list:");
        for failure in &failures {
            println!("    - {failure}");
        }
    }
    assert!(
        failures.is_empty(),
        "{} corpus solve(s) failed (see list above)",
        failures.len()
    );
}
