//! Property tests on random **model-level** hydraulic projects.
//!
//! The plugin-level generator (`spri-ocs/tests/robust.rs`) exercises the
//! drawing → gather → command surface; this file isolates the physics so the
//! same invariants can be checked on many more random networks without the CAD
//! overhead:
//!
//! * every solved value is finite (no NaN/inf in a figure),
//! * mass balance `ΣQ_in = ΣQ_out + discharge` at every node,
//! * energy: `total_loss = friction + static = p_from − p_to` on every pipe,
//! * `Q = K·p^n` at every emitter,
//! * `total_supply = total_demand`,
//! * required feed pressure = worst sprinkler minimum pressure + the losses on
//!   its path,
//! * raising the feed pressure never lowers a sprinkler flow,
//! * raising the Hazen–Williams C never raises a pipe's resistance,
//! * scaling all K scales the total demand monotonically; without losses the
//!   flows scale exactly.
//!
//! Random cases are deterministic from a `u64` seed. The default case count is
//! small enough for `cargo test --workspace`; `SPRI_PROPTEST_CASES=2000` runs the long
//! version.
//!
//! Failing seeds belong in `robust.proptest-regressions` and, once minimised,
//! as named test cases in this file.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use spri_calc::{
    solve_project_with_table, solve_scenario_with_table, CalcMode, CalcOptions, CalcScenario,
    MinPressureAtEmitters,
};
use spri_catalog::default_equivalent_table;
use spri_hydraulics::laws;
use spri_model::ids::{DesignAreaId, EmitterId, NodeId, PipeId, SupplyId};
use spri_model::network::{
    Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind, SupplyPoint,
};
use spri_model::units::{Flow, KFactor, Length, Pressure};
use spri_model::{DesignArea, FrictionMethod, Project};

/// Deterministic 64-bit LCG (no extra dependency).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo)
    }
    fn f64(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (self.next() as f64 / u64::MAX as f64) * (hi - lo)
    }
    fn bool(&mut self, probability: f64) -> bool {
        self.f64(0.0, 1.0) < probability
    }
    fn pick<T: Copy>(&mut self, values: &[T]) -> T {
        values[self.range(0, values.len() as u64) as usize]
    }
}

/// Pipe inner diameters (mm) in the generator's size ladder.
const DIAMETERS_MM: [f64; 9] = [26.9, 33.4, 41.8, 53.3, 67.9, 80.9, 105.3, 130.0, 155.4];

/// One random project plus the information the checks need.
struct Case {
    project: Project,
    active: Option<BTreeSet<EmitterId>>,
    supply_pressure_bar: f64,
    /// True when the case intentionally has no fixed-pressure supply or a
    /// disconnected component (solving may legitimately return a clear error).
    degenerate: bool,
}

/// Degenerate shapes the generator occasionally produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Degenerate {
    None,
    ZeroLengthPipe,
    DisconnectedPart,
    NoSupply,
    WeakSupply,
    ZeroK,
    VeryLongPipe,
    DuplicateNumbers,
}

impl Degenerate {
    fn from_index(index: u64) -> Self {
        match index % 12 {
            0..=4 => Degenerate::None,
            5 => Degenerate::ZeroLengthPipe,
            6 => Degenerate::DisconnectedPart,
            7 => Degenerate::NoSupply,
            8 => Degenerate::WeakSupply,
            9 => Degenerate::ZeroK,
            10 => Degenerate::VeryLongPipe,
            _ => Degenerate::DuplicateNumbers,
        }
    }
}

fn random_project(seed: u64) -> Case {
    let mut rng = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let n = 6 + rng.range(0, 19) as usize; // 6..=24 nodes
    let degenerate = if rng.bool(0.22) {
        Degenerate::from_index(rng.range(0, 12))
    } else {
        Degenerate::None
    };
    let darcy = rng.bool(0.18);
    let c_value = rng.pick(&[80.0, 100.0, 120.0, 140.0, 150.0]);
    let pressure_bar = rng.f64(7.0, 12.0);
    let very_long = degenerate == Degenerate::VeryLongPipe;

    let mut project = Project::new();
    project.header.standard = "VdS CEA 4001".to_string();
    project.header.c_value_default = c_value;
    project.header.friction_method = if darcy {
        FrictionMethod::DarcyWeisbach
    } else {
        FrictionMethod::HazenWilliams
    };
    if darcy {
        project.header.default_roughness = Some(Length::from_mm(rng.f64(0.02, 0.4)));
    }

    // --- nodes and tree pipes -------------------------------------------------
    let mut node_ids = Vec::with_capacity(n);
    for i in 0..n {
        let id = NodeId::new();
        let mut node = Node::new(id, format!("N{i}"));
        node.elevation = if i == 0 {
            Length::zero()
        } else {
            Length::from_m(rng.f64(0.0, 8.0))
        };
        project.network.insert_node(node);
        node_ids.push(id);
    }

    let mut parent = vec![0usize; n];
    let mut subtree = vec![1usize; n];
    let mut emitter_k = vec![None; n];
    for i in 1..n {
        parent[i] = rng.range(0, i as u64) as usize;
        // Every non-supply node carries an emitter: a self-limiting demand that
        // keeps the random network feasible at any realistic pipe size.
        let exponent = if rng.bool(0.15) { 0.4 } else { 0.5 };
        let k = if degenerate == Degenerate::ZeroK && i == n - 1 {
            0.0
        } else {
            rng.f64(50.0, 115.0)
        };
        emitter_k[i] = Some((k, exponent));
    }
    for i in (1..n).rev() {
        subtree[parent[i]] += subtree[i];
    }

    let mut existing: BTreeSet<(usize, usize)> = BTreeSet::new();
    for i in 1..n {
        let (a, b) = (parent[i].min(i), parent[i].max(i));
        existing.insert((a, b));
        // Diameter for the subtree demand: deliberately generous so the random
        // layout is feasible at the generated supply pressure.
        let index = (subtree[i].div_ceil(2) as usize).clamp(0, DIAMETERS_MM.len() - 1);
        let length_m = if very_long && i == n - 1 {
            rng.f64(150.0, 300.0)
        } else {
            rng.f64(2.0, 40.0)
        };
        add_pipe(
            &mut project,
            &node_ids,
            parent[i],
            i,
            DIAMETERS_MM[index],
            length_m,
            c_value,
            darcy.then(|| rng.f64(0.02, 0.4)),
        );
    }

    // --- loops (0..=3 extra pipes) -------------------------------------------
    let extra = rng.range(0, 4);
    let mut added = 0;
    let mut attempts = 0;
    while added < extra && attempts < 30 {
        attempts += 1;
        let u = rng.range(0, n as u64) as usize;
        let v = rng.range(0, n as u64) as usize;
        if u == v {
            continue;
        }
        let key = (u.min(v), u.max(v));
        if existing.contains(&key) {
            continue;
        }
        existing.insert(key);
        let index = rng.range(3, DIAMETERS_MM.len() as u64) as usize;
        add_pipe(
            &mut project,
            &node_ids,
            u,
            v,
            DIAMETERS_MM[index],
            rng.f64(2.0, 50.0),
            c_value,
            darcy.then(|| rng.f64(0.02, 0.4)),
        );
        added += 1;
    }

    // --- emitters -------------------------------------------------------------
    let mut emitter_ids = Vec::new();
    for (i, k) in emitter_k.iter().enumerate().skip(1) {
        let Some((k_value, exponent)) = *k else {
            continue;
        };
        let id = EmitterId::new();
        let mut emitter = Emitter::new(id, format!("S{i}"), EmitterKind::Sprinkler, node_ids[i]);
        emitter.k_factor = KFactor::from_l_min_bar(k_value, exponent);
        emitter.min_pressure = Some(Pressure::from_bar(rng.pick(&[0.3, 0.5, 1.0])));
        project.network.insert_emitter(emitter);
        emitter_ids.push(id);
    }

    // --- supply ---------------------------------------------------------------
    let supply_kind = match degenerate {
        Degenerate::NoSupply => None,
        Degenerate::WeakSupply => Some(SupplyKind::FixedPressure(Pressure::from_bar(
            rng.f64(0.01, 0.2),
        ))),
        _ => match rng.range(0, 3) {
            0 => Some(SupplyKind::FixedPressure(Pressure::from_bar(pressure_bar))),
            1 => Some(SupplyKind::Tank {
                level_m: Length::from_m(rng.f64(30.0, 80.0)),
            }),
            _ => {
                let static_bar = pressure_bar;
                let residual_bar = rng.f64(4.0, static_bar - 1.0);
                let test_flow_lpm = rng.f64(2000.0, 8000.0);
                let mut points = Vec::new();
                for step in 0..=6 {
                    let fraction = step as f64 / 6.0;
                    let flow = test_flow_lpm * 1.5 * fraction;
                    let pressure = static_bar - (static_bar - residual_bar) * fraction.powf(1.85);
                    points.push(SupplyPoint {
                        flow: Flow::from_l_min(flow),
                        pressure: Pressure::from_bar(pressure.max(0.1)),
                    });
                }
                Some(SupplyKind::Curve(points))
            }
        },
    };
    if let Some(kind) = supply_kind {
        let mut supply = Supply::new(SupplyId::new(), "E0", node_ids[0]);
        supply.kind = kind;
        project.network.insert_supply(supply);
    }

    // --- design areas ---------------------------------------------------------
    let area_mode = rng.range(0, 4);
    if area_mode > 0 && !emitter_ids.is_empty() {
        let mut members = Vec::new();
        for (index, id) in emitter_ids.iter().enumerate() {
            let take = match area_mode {
                1 => true,
                2 => index % 2 == 0,
                _ => index == 0,
            };
            if take {
                members.push(*id);
            }
        }
        let area = DesignArea::new(
            DesignAreaId::new(),
            "1",
            rng.pick(&[2.5, 5.0, 7.5]),
            rng.pick(&[72.0, 144.0, 260.0]),
        );
        let mut area = area;
        area.members = members;
        project.design_areas.push(area);
    }
    let active = project
        .design_areas
        .first()
        .map(|area| area.members.iter().copied().collect());

    if degenerate == Degenerate::ZeroLengthPipe {
        // A zero-length pipe (ideal connector): its two ends must share a
        // pressure and the reported flow must still satisfy continuity.
        add_pipe(
            &mut project,
            &node_ids,
            parent[n - 1],
            n - 1,
            DIAMETERS_MM[2],
            0.0,
            c_value,
            None,
        );
    }
    if degenerate == Degenerate::DisconnectedPart {
        let a = NodeId::new();
        let b = NodeId::new();
        project.network.insert_node(Node::new(a, "D1"));
        project.network.insert_node(Node::new(b, "D2"));
        let mut pipe = Pipe::new(PipeId::new(), "D1", a, b, PipeRole::Strangrohr);
        pipe.nominal_dn = 32;
        pipe.inner_diameter = Length::from_mm(DIAMETERS_MM[1]);
        pipe.length = Length::from_m(10.0);
        pipe.automatic_fittings = false;
        project.network.insert_pipe(pipe);
        let id = EmitterId::new();
        let mut emitter = Emitter::new(id, "SD1", EmitterKind::Sprinkler, b);
        emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        emitter.min_pressure = Some(Pressure::from_bar(0.5));
        project.network.insert_emitter(emitter);
    }
    if degenerate == Degenerate::DuplicateNumbers {
        for (index, pipe) in project.network.pipes.values_mut().enumerate() {
            pipe.number = format!("R{}", 1 + index % 2);
        }
    }

    Case {
        project,
        active,
        supply_pressure_bar: pressure_bar,
        degenerate: degenerate != Degenerate::None,
    }
}

#[allow(clippy::too_many_arguments)]
fn add_pipe(
    project: &mut Project,
    nodes: &[NodeId],
    from: usize,
    to: usize,
    diameter_mm: f64,
    length_m: f64,
    c_value: f64,
    roughness_mm: Option<f64>,
) {
    let mut pipe = Pipe::new(
        PipeId::new(),
        format!("R{}", project.network.pipes.len() + 1),
        nodes[from],
        nodes[to],
        PipeRole::Strangrohr,
    );
    pipe.nominal_dn = diameter_mm.round() as i32;
    pipe.inner_diameter = Length::from_mm(diameter_mm);
    pipe.length = Length::from_m(length_m);
    pipe.c_factor = Some(c_value);
    pipe.roughness = roughness_mm.map(Length::from_mm);
    pipe.extra_equivalent_length = Length::zero();
    pipe.automatic_fittings = false;
    project.network.insert_pipe(pipe);
}

fn options(c_value: f64) -> CalcOptions {
    CalcOptions {
        standard: Some("VdS CEA 4001".to_string()),
        friction_method: Some(FrictionMethod::HazenWilliams),
        c_value_default: Some(c_value),
        apply_c_correction: false,
        ..CalcOptions::default()
    }
}

fn all_finite(results: &spri_model::Results) -> Result<(), String> {
    for (id, node) in &results.node {
        if !node.pressure.pa().is_finite() {
            return Err(format!("node {id:?} pressure {}", node.pressure.pa()));
        }
        if node.head_m.is_some_and(|head| !head.m().is_finite()) {
            return Err(format!("node {id:?} head is not finite"));
        }
    }
    for (id, pipe) in &results.pipe {
        for (name, value) in [
            ("flow", pipe.flow.m3_s()),
            ("velocity", pipe.velocity_m_s),
            ("friction", pipe.friction_loss.pa()),
            ("static", pipe.static_loss.pa()),
            ("total", pipe.total_loss.pa()),
        ] {
            if !value.is_finite() {
                return Err(format!("pipe {id:?} {name} {value}"));
            }
        }
    }
    for (id, emitter) in &results.emitter {
        if !emitter.flow.m3_s().is_finite() || !emitter.pressure.pa().is_finite() {
            return Err(format!(
                "emitter {id:?} flow {} pressure {}",
                emitter.flow.m3_s(),
                emitter.pressure.pa()
            ));
        }
    }
    for (name, value) in [
        ("demand", results.summary.total_demand.m3_s()),
        ("supply", results.summary.total_supply.m3_s()),
        ("min_pressure", results.summary.min_node_pressure.pa()),
        ("max_pressure", results.summary.max_node_pressure.pa()),
    ] {
        if !value.is_finite() {
            return Err(format!("summary {name} {value}"));
        }
    }
    Ok(())
}

/// `(node balance l/min, supply node balance l/min)`.
fn balances(project: &Project, results: &spri_model::Results) -> BTreeMap<NodeId, f64> {
    let mut balance: BTreeMap<NodeId, f64> =
        project.network.nodes.keys().map(|id| (*id, 0.0)).collect();
    for (id, pipe) in &project.network.pipes {
        let Some(result) = results.pipe.get(id) else {
            continue;
        };
        let q = result.flow.l_min();
        if let Some(value) = balance.get_mut(&pipe.from) {
            *value -= q;
        }
        if let Some(value) = balance.get_mut(&pipe.to) {
            *value += q;
        }
    }
    for (id, emitter) in &project.network.emitters {
        let Some(result) = results.emitter.get(id) else {
            continue;
        };
        if let Some(value) = balance.get_mut(&emitter.node) {
            *value -= result.flow.l_min();
        }
    }
    balance
}

fn assert_mass_balance(project: &Project, results: &spri_model::Results) {
    let balance = balances(project, results);
    let supply_nodes: BTreeSet<NodeId> = project
        .network
        .supplies
        .values()
        .map(|supply| supply.node)
        .collect();
    let throughput = results.summary.total_demand.l_min().abs().max(1.0);
    // The reporting zero for pipes below `NO_FLOW_RELATIVE × max_flow` is
    // applied after the emitter continuity correction (`solve.rs`), so allow
    // exactly that amount in the reconstructed node balance.
    let max_pipe_flow = results
        .pipe
        .values()
        .map(|pipe| pipe.flow.l_min().abs())
        .fold(0.0_f64, f64::max);
    // Only a node touching a reported-zero pipe can carry the zeroing
    // difference; all others must balance to the solver tolerance.
    let zero_adjacent: BTreeSet<NodeId> = project
        .network
        .pipes
        .iter()
        .filter(|(id, _)| {
            results
                .pipe
                .get(*id)
                .is_some_and(|pipe| pipe.flow.l_min() == 0.0)
        })
        .flat_map(|(_, pipe)| [pipe.from, pipe.to])
        .collect();
    let strict = 1e-5 + 1e-7 * throughput;
    let zeroing = strict + spri_calc::solve::NO_FLOW_RELATIVE * max_pipe_flow;
    for (id, value) in &balance {
        let tolerance = if zero_adjacent.contains(id) {
            zeroing
        } else {
            strict
        };
        if supply_nodes.contains(id) {
            // At a fixed-head node the residual is the supply entering the net.
            let supplied = -value;
            assert!(
                (supplied - results.summary.total_supply.l_min()).abs() <= tolerance,
                "supply node {id:?}: balance {supplied} l/min vs summary total_supply {} l/min",
                results.summary.total_supply.l_min()
            );
        } else {
            assert!(
                value.abs() <= tolerance,
                "node {id:?}: mass balance {:e} l/min (throughput {throughput}, tolerance {tolerance:e})",
                value
            );
        }
    }
    assert!(
        (results.summary.total_supply.l_min() - results.summary.total_demand.l_min()).abs()
            <= strict,
        "total supply {} l/min vs demand {} l/min",
        results.summary.total_supply.l_min(),
        results.summary.total_demand.l_min()
    );
}

fn assert_energy(project: &Project, results: &spri_model::Results) {
    for (id, pipe) in &project.network.pipes {
        let result = &results.pipe[id];
        let combined = result.friction_loss.pa() + result.static_loss.pa();
        assert!(
            (result.total_loss.pa() - combined).abs() <= 1e-9,
            "pipe {id:?}: total {} != friction {} + static {}",
            result.total_loss.pa(),
            result.friction_loss.pa(),
            result.static_loss.pa()
        );
        let dp = results.node[&pipe.from].pressure.pa() - results.node[&pipe.to].pressure.pa();
        // A zero-flow pipe has `total_loss = static = 0`; the solver's head
        // residual on that closed branch is still a few 1e-5 Pa. Flowing pipes
        // must satisfy the identity to the 1e-5 Pa level.
        let tolerance = if result.flow.l_min() == 0.0 {
            1e-3
        } else {
            1e-5
        };
        assert!(
            (result.total_loss.pa() - dp).abs() <= tolerance,
            "pipe {id:?}: total loss {} Pa != p_from-p_to {} Pa",
            result.total_loss.pa(),
            dp
        );
    }
}

fn assert_emitter_law(project: &Project, results: &spri_model::Results) {
    for (id, emitter) in &project.network.emitters {
        if !matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle) {
            continue;
        }
        let result = &results.emitter[id];
        let pressure_bar = result.pressure.bar().max(0.0);
        let expected =
            emitter.k_factor.l_min_bar() * pressure_bar.powf(emitter.k_factor.exponent());
        let actual = result.flow.l_min();
        let tolerance = 1e-4 * expected.abs().max(1.0) + 1e-6;
        assert!(
            (actual - expected).abs() <= tolerance,
            "emitter {id:?}: Q {actual} l/min != K·p^n {expected} l/min at {pressure_bar} bar"
        );
    }
}

/// Sum of `p_start − p_end` along the flow path from `from` to `to`.
fn path_loss_bar(
    project: &Project,
    results: &spri_model::Results,
    from: NodeId,
    to: NodeId,
) -> Option<f64> {
    let mut visited: BTreeSet<NodeId> = BTreeSet::new();
    let mut queue: std::collections::VecDeque<(NodeId, f64)> = std::collections::VecDeque::new();
    queue.push_back((from, 0.0));
    visited.insert(from);
    while let Some((node, loss)) = queue.pop_front() {
        if node == to {
            return Some(loss);
        }
        for (id, pipe) in &project.network.pipes {
            let Some(result) = results.pipe.get(id) else {
                continue;
            };
            let q = result.flow.m3_s();
            if q.abs() <= 1e-12 {
                continue;
            }
            let (next, edge_loss) = if q >= 0.0 {
                if pipe.from != node {
                    continue;
                }
                (pipe.to, result.total_loss.bar())
            } else {
                if pipe.to != node {
                    continue;
                }
                (pipe.from, -result.total_loss.bar())
            };
            if visited.insert(next) {
                queue.push_back((next, loss + edge_loss));
            }
        }
    }
    None
}

fn assert_required_pressure_path(case: &Case, options: &CalcOptions) {
    let project = &case.project;
    let catalog = default_equivalent_table();
    let active = case.active.clone();
    let target_bar = project
        .network
        .emitters
        .values()
        .filter(|emitter| {
            matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle)
                && active
                    .as_ref()
                    .map_or(true, |set| set.contains(&emitter.id))
        })
        .filter_map(|emitter| emitter.min_pressure.map(|pressure| pressure.bar()))
        .fold(f64::INFINITY, f64::min);
    if !target_bar.is_finite() || target_bar <= 0.0 {
        return;
    }
    let scenario = CalcScenario {
        active_emitters: active.clone(),
        mode: CalcMode::RequiredSupplyPressure {
            target: MinPressureAtEmitters::from_bar(target_bar),
        },
        ..CalcScenario::default()
    };
    let Ok(solution) = solve_scenario_with_table(project, &catalog, options, &scenario) else {
        return; // A starved or disconnected case has its own clear error.
    };
    let Some(supply_pressure) = solution.supply_pressure else {
        return;
    };
    assert!(
        supply_pressure.bar().is_finite(),
        "required supply pressure is not finite"
    );
    assert!(
        (solution.min_emitter_pressure.bar() - target_bar).abs() < 1e-4,
        "required-pressure run: min emitter {} bar, target {target_bar} bar",
        solution.min_emitter_pressure.bar()
    );
    let supply_node = solution
        .project
        .network
        .supplies
        .values()
        .next()
        .map(|supply| supply.node);
    let worst = solution
        .project
        .network
        .emitters
        .values()
        .filter(|emitter| {
            matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle)
                && active
                    .as_ref()
                    .map_or(true, |set| set.contains(&emitter.id))
        })
        .filter_map(|emitter| {
            solution.results.emitter.get(&emitter.id).map(|result| {
                (
                    emitter.node,
                    result.pressure.bar(),
                    emitter.min_pressure.map(|p| p.bar()),
                )
            })
        })
        .min_by(|a, b| a.1.total_cmp(&b.1));
    let Some((worst_node, worst_pressure, _)) = worst else {
        return;
    };
    assert!((worst_pressure - target_bar).abs() < 1e-3);
    if let Some(supply_node) = supply_node {
        if let Some(losses) = path_loss_bar(
            &solution.project,
            &solution.results,
            supply_node,
            worst_node,
        ) {
            let expected = target_bar + losses;
            assert!(
                (supply_pressure.bar() - expected).abs() <= 1e-3,
                "required pressure {} bar != min {target_bar} + path losses {losses} = {expected} bar",
                supply_pressure.bar()
            );
        }
    }
}

fn assert_supply_pressure_monotonic(case: &Case, options: &CalcOptions) {
    let catalog = default_equivalent_table();
    let base_bar = case.supply_pressure_bar.max(1.0);
    let solve = |pressure_bar: f64| {
        solve_scenario_with_table(
            &case.project,
            &catalog,
            options,
            &CalcScenario {
                active_emitters: case.active.clone(),
                mode: CalcMode::PrescribedSupplyPressure {
                    supply_bar: pressure_bar,
                },
                ..CalcScenario::default()
            },
        )
        .ok()
    };
    let (Some(low), Some(high)) = (solve(base_bar), solve(base_bar + 2.0)) else {
        return;
    };
    for emitter in case.project.network.emitters.values() {
        if !matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle)
            || case
                .active
                .as_ref()
                .is_some_and(|set| !set.contains(&emitter.id))
        {
            continue;
        }
        let low_flow = low.results.emitter[&emitter.id].flow.l_min();
        let high_flow = high.results.emitter[&emitter.id].flow.l_min();
        assert!(
            high_flow >= low_flow - 1e-6,
            "raising supply {base_bar} → {} bar lowered emitter {:?} from {low_flow} to {high_flow} l/min",
            base_bar + 2.0,
            emitter.id
        );
    }
}

fn assert_c_monotonic(case: &Case) {
    let catalog = default_equivalent_table();
    let low_c = 100.0;
    let high_c = 140.0;
    let low_opts = options(low_c);
    let high_opts = options(high_c);
    let (Ok(low), Ok(high)) = (
        solve_project_with_table(&case.project, &catalog, &low_opts),
        solve_project_with_table(&case.project, &catalog, &high_opts),
    ) else {
        return;
    };
    for (id, pipe_result) in &low.pipe {
        let high_result = &high.pipe[id];
        let q_low = pipe_result.flow.l_min().abs();
        let q_high = high_result.flow.l_min().abs();
        if q_low < 1e-3 || q_high < 1e-3 {
            continue; // regularised near-zero flow: no meaningful resistance
        }
        let low_resistance = pipe_result.friction_loss.pa().abs() / q_low.powf(1.852);
        let high_resistance = high_result.friction_loss.pa().abs() / q_high.powf(1.852);
        assert!(
            high_resistance <= low_resistance * (1.0 + 1e-6) + 1e-12,
            "pipe {id:?}: C {low_c} → {high_c} raised resistance {low_resistance:e} → {high_resistance:e}"
        );
    }
}

fn assert_k_scaling(case: &Case, options: &CalcOptions) {
    let catalog = default_equivalent_table();
    let solve = |scale: f64| {
        let mut project = case.project.clone();
        for emitter in project.network.emitters.values_mut() {
            let k = emitter.k_factor.l_min_bar() * scale;
            emitter.k_factor = KFactor::from_l_min_bar(k, emitter.k_factor.exponent());
        }
        solve_project_with_table(&project, &catalog, options).ok()
    };
    let (Some(base), Some(scaled), Some(smaller)) = (solve(1.0), solve(1.5), solve(0.5)) else {
        return;
    };
    let base_demand = base.summary.total_demand.l_min();
    let scaled_demand = scaled.summary.total_demand.l_min();
    let smaller_demand = smaller.summary.total_demand.l_min();
    assert!(
        scaled_demand >= base_demand - 1e-6 * base_demand.abs().max(1.0),
        "scaling K by 1.5 lowered total demand {base_demand} → {scaled_demand} l/min"
    );
    assert!(
        smaller_demand <= base_demand + 1e-6 * base_demand.abs().max(1.0),
        "scaling K by 0.5 raised total demand {base_demand} → {smaller_demand} l/min"
    );
}

/// One checked random case. Panics (via the assertions) are the finding.
fn check_case(seed: u64) {
    let case = random_project(seed);
    let catalog = default_equivalent_table();
    let opts = options(case.project.header.c_value_default);
    match solve_project_with_table(&case.project, &catalog, &opts) {
        Ok(results) => {
            assert!(
                results.summary.converged,
                "seed {seed}: solver did not converge (residuals {:?})",
                results
                    .warnings
                    .iter()
                    .map(|warning| &warning.message)
                    .collect::<Vec<_>>()
            );
            if let Err(message) = all_finite(&results) {
                panic!("seed {seed}: non-finite result: {message}");
            }
            assert_mass_balance(&case.project, &results);
            assert_energy(&case.project, &results);
            assert_emitter_law(&case.project, &results);
            assert_required_pressure_path(&case, &opts);
            assert_supply_pressure_monotonic(&case, &opts);
            assert_c_monotonic(&case);
            assert_k_scaling(&case, &opts);
        }
        Err(error) => {
            let message = error.to_string();
            assert!(
                !message.trim().is_empty(),
                "seed {seed}: empty error for a failed solve"
            );
            assert!(
                !message.to_ascii_lowercase().contains("nan"),
                "seed {seed}: NaN in the error message: {message}"
            );
            // A random but *valid* case must solve; only the deliberate
            // degenerate shapes may fail (and then with a clear error).
            assert!(
                case.degenerate,
                "seed {seed}: a non-degenerate random project failed to solve: {message}"
            );
        }
    }
}

fn default_cases() -> u32 {
    std::env::var("SPRI_PROPTEST_CASES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(48)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(default_cases()))]

    /// Every property above on a random project.
    #[test]
    fn random_project_physics_is_sound(seed in 0u64..1_000_000) {
        check_case(seed);
    }
}

// ---------------------------------------------------------------------------
// Deterministic properties the random generator cannot express cleanly
// ---------------------------------------------------------------------------

/// `Q = K·p^n` and K scaling are exact when the emitters sit at the supply
/// pressure: a short, very wide pipe has no measurable loss, so there is
/// nothing to redistribute between the emitters.
#[test]
fn k_scaling_is_exact_without_losses() {
    let mut project = Project::new();
    let source = NodeId::new();
    let head = NodeId::new();
    project.network.insert_node(Node::new(source, "E0"));
    project.network.insert_node(Node::new(head, "S1"));
    let mut supply = Supply::new(SupplyId::new(), "E0", source);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(5.0));
    project.network.insert_supply(supply);
    let mut pipe = Pipe::new(PipeId::new(), "R1", source, head, PipeRole::Strangrohr);
    pipe.nominal_dn = 1000;
    pipe.inner_diameter = Length::from_mm(1000.0);
    pipe.length = Length::from_m(1e-6);
    pipe.automatic_fittings = false;
    project.network.insert_pipe(pipe);
    let emitter_id = EmitterId::new();
    let mut emitter = Emitter::new(emitter_id, "S1", EmitterKind::Sprinkler, head);
    emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    emitter.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(emitter);

    let catalog = default_equivalent_table();
    let opts = options(120.0);
    let base = solve_project_with_table(&project, &catalog, &opts).expect("solve base");
    let base_flow = base.emitter[&emitter_id].flow.l_min();
    assert!((base.emitter[&emitter_id].pressure.bar() - 5.0).abs() < 1e-6);

    for scale in [0.25, 0.5, 2.0, 4.0] {
        let mut scaled_project = project.clone();
        scaled_project
            .network
            .emitters
            .get_mut(&emitter_id)
            .expect("emitter")
            .k_factor = KFactor::from_l_min_bar(80.0 * scale, 0.5);
        let scaled =
            solve_project_with_table(&scaled_project, &catalog, &opts).expect("solve scaled");
        let scaled_flow = scaled.emitter[&emitter_id].flow.l_min();
        assert!(
            (scaled_flow - base_flow * scale).abs() <= 1e-9 * base_flow.abs().max(1.0),
            "K × {scale}: flow {scaled_flow} != {base_flow} × {scale}"
        );
    }
}

/// Hazen–Williams loss at a fixed flow is strictly decreasing in C.
#[test]
fn hazen_williams_loss_falls_with_c() {
    let q_lpm = 250.0;
    let previous = laws::hw_loss_bar(50.0, q_lpm, 80.0, 53.0, spri_hydraulics::HwForm::Vds);
    for c in [100.0, 120.0, 140.0, 160.0] {
        let loss = laws::hw_loss_bar(50.0, q_lpm, c, 53.0, spri_hydraulics::HwForm::Vds);
        assert!(
            loss < previous,
            "C {c}: loss {loss} did not fall below {previous}"
        );
    }
}

/// The K=0 degenerate case must not divide by zero or emit NaN: the
/// starved emitter simply discharges nothing.
#[test]
fn zero_k_emitter_discharges_nothing_without_nan() {
    let mut project = Project::new();
    let source = NodeId::new();
    let head = NodeId::new();
    project.network.insert_node(Node::new(source, "E0"));
    project.network.insert_node(Node::new(head, "S1"));
    let mut supply = Supply::new(SupplyId::new(), "E0", source);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(5.0));
    project.network.insert_supply(supply);
    let mut pipe = Pipe::new(PipeId::new(), "R1", source, head, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.inner_diameter = Length::from_mm(53.0);
    pipe.length = Length::from_m(10.0);
    pipe.automatic_fittings = false;
    project.network.insert_pipe(pipe);
    let emitter_id = EmitterId::new();
    let mut emitter = Emitter::new(emitter_id, "S1", EmitterKind::Sprinkler, head);
    emitter.k_factor = KFactor::from_l_min_bar(0.0, 0.5);
    emitter.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(emitter);

    let results = solve_project_with_table(&project, &default_equivalent_table(), &options(120.0))
        .expect("solve");
    let flow = results.emitter[&emitter_id].flow.l_min();
    assert!(flow.is_finite());
    assert!(flow.abs() < 1e-9, "K=0 discharged {flow} l/min");
    assert!(all_finite(&results).is_ok());
}
