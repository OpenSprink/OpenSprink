//! Stage 5: results.
//!
//! Everything is read off the solution through the graph and [`Reduced`]; nothing is recomputed.
//! The only derived quantities are the flows of contracted (lossless) links, which follow from
//! continuity, and the exact zero of dead branches, which follows from the topology.

use std::collections::BTreeMap;

use spri_hydraulics::solver::SolverOptions;
use spri_hydraulics::types::{HydNodeKind, HydSolution};
use spri_model::network::EmitterKind;
use spri_model::results::{EmitterResult, NodeResult, PipeResult, Results, Warning};
use spri_model::units::{Flow, Length, Pressure};
use spri_model::Project;

use super::graph::{Graph, Law};
use super::reduce::Reduced;
use crate::options::CalcOptions;

/// Flow (m³/s) on every graph link: solver links read directly, contracted links from continuity,
/// removed and short-circuited links 0. Returns the flows and the number of contracted loops.
fn graph_link_flows(
    graph: &Graph,
    reduced: &Reduced,
    solution: &HydSolution,
) -> (Vec<f64>, Vec<(usize, usize)>) {
    let mut flow = vec![0.0f64; graph.links.len()];
    for (i, link) in reduced.link.iter().enumerate() {
        if let Some(index) = link {
            flow[i] = solution.link_flow_m3s[*index];
        }
    }

    // Net outflow each graph node must pass on through its contracted links:
    // b = Σ_in(real) − Σ_out(real) − outlet discharge − demand.
    let n = graph.nodes.len();
    let mut b = vec![0.0f64; n];
    for (i, link) in graph.links.iter().enumerate() {
        if reduced.link[i].is_some() {
            b[link.to] += flow[i];
            b[link.from] -= flow[i];
        }
    }
    for (i, outlet) in graph.outlets.iter().enumerate() {
        if let Some(index) = reduced.outlet[i] {
            b[outlet.node] -= solution.emitter_flow_m3s[index];
        }
    }
    for (i, node) in graph.nodes.iter().enumerate() {
        if reduced.node[i].is_some() {
            b[i] -= node.demand_m3s;
        }
    }

    // Components of contracted links.
    let mut adjacency: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
    for (i, link) in graph.links.iter().enumerate() {
        if reduced.contracted[i] {
            adjacency[link.from].push((link.to, i));
            adjacency[link.to].push((link.from, i));
        }
    }
    let mut seen = vec![false; n];
    let mut loops = Vec::new();
    for start in 0..n {
        if seen[start] || adjacency[start].is_empty() {
            continue;
        }
        let mut members = vec![start];
        let mut edges: Vec<usize> = Vec::new();
        seen[start] = true;
        let mut cursor = 0;
        while cursor < members.len() {
            let node = members[cursor];
            cursor += 1;
            for &(next, edge) in &adjacency[node] {
                if !edges.contains(&edge) {
                    edges.push(edge);
                }
                if !seen[next] {
                    seen[next] = true;
                    members.push(next);
                }
            }
        }
        // The remainder goes to the node whose inflow is unknown: the fixed head, if the
        // component holds one (the supply delivers what the rest takes). Otherwise the remainder
        // is the solver's own residual and the smallest member takes it.
        let root = members
            .iter()
            .copied()
            .find(|&m| graph.nodes[m].fixed_pa.is_some())
            .unwrap_or_else(|| *members.iter().min().expect("non-empty component"));
        let total: f64 = members.iter().map(|&m| b[m]).sum();
        let mut local: BTreeMap<usize, f64> = members.iter().map(|&m| (m, b[m])).collect();
        *local.get_mut(&root).expect("root is a member") -= total;
        if edges.len() >= members.len() {
            loops.push((members.len(), edges.len()));
            minimum_norm(graph, &members, &edges, &local, &mut flow);
        } else {
            tree(graph, root, &members, &edges, &local, &mut flow);
        }
    }
    (flow, loops)
}

/// Flows on a tree of contracted links: each link carries the net demand of the subtree behind it.
fn tree(
    graph: &Graph,
    root: usize,
    members: &[usize],
    edges: &[usize],
    b: &BTreeMap<usize, f64>,
    flow: &mut [f64],
) {
    let mut children: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
    for &edge in edges {
        let link = &graph.links[edge];
        children.entry(link.from).or_default().push((link.to, edge));
        children.entry(link.to).or_default().push((link.from, edge));
    }
    let mut parent_edge: BTreeMap<usize, usize> = BTreeMap::new();
    let mut order = vec![root];
    let mut visited: std::collections::BTreeSet<usize> = [root].into_iter().collect();
    let mut cursor = 0;
    while cursor < order.len() {
        let node = order[cursor];
        cursor += 1;
        for &(next, edge) in children.get(&node).map(Vec::as_slice).unwrap_or_default() {
            if visited.insert(next) {
                parent_edge.insert(next, edge);
                order.push(next);
            }
        }
    }
    debug_assert_eq!(order.len(), members.len());
    // Subtree sums of b, children before parents.
    let mut subtree: BTreeMap<usize, f64> = b.clone();
    for &node in order.iter().rev() {
        if let Some(&edge) = parent_edge.get(&node) {
            let link = &graph.links[edge];
            let parent = if link.from == node {
                link.to
            } else {
                link.from
            };
            // `s` is the surplus of the subtree behind `node`; it leaves towards the parent.
            let s = subtree[&node];
            flow[edge] = if link.from == node { s } else { -s };
            *subtree.get_mut(&parent).expect("parent is a member") += s;
        }
    }
}

/// Minimum-norm flows on a contracted component with loops (the split round a lossless loop is
/// not determined by continuity).
fn minimum_norm(
    graph: &Graph,
    members: &[usize],
    edges: &[usize],
    b: &BTreeMap<usize, f64>,
    flow: &mut [f64],
) {
    // Continuity at node i: Σ_in q − Σ_out q + b_i = 0. With q = λ_to − λ_from the left side is
    // the graph Laplacian, L·λ = −b; the first member is grounded (λ = 0).
    let index: BTreeMap<usize, usize> = members.iter().enumerate().map(|(k, &m)| (m, k)).collect();
    let m = members.len() - 1;
    let mut a = vec![vec![0.0f64; m]; m];
    let mut rhs = vec![0.0f64; m];
    for (k, &member) in members.iter().enumerate().skip(1) {
        rhs[k - 1] = -b[&member];
    }
    for &edge in edges {
        let link = &graph.links[edge];
        let (f, t) = (index[&link.from], index[&link.to]);
        for (u, su) in [(f, -1.0f64), (t, 1.0f64)] {
            for (v, sv) in [(f, -1.0f64), (t, 1.0f64)] {
                if u > 0 && v > 0 {
                    a[u - 1][v - 1] += su * sv;
                }
            }
        }
    }
    let Some(lambda) = cholesky_solve(&a, &rhs) else {
        return;
    };
    let potential = |k: usize| if k == 0 { 0.0 } else { lambda[k - 1] };
    for &edge in edges {
        let link = &graph.links[edge];
        flow[edge] = potential(index[&link.to]) - potential(index[&link.from]);
    }
}

/// Graph links on dead branches: tree branches that end only in closed outlets or nothing.
/// Terminals are fixed heads, demands, discharging outlets and the ends of pumps and check valves.
fn dead_links(graph: &Graph, reduced: &Reduced, solution: &HydSolution) -> Vec<bool> {
    let n = graph.nodes.len();
    let mut terminal = vec![false; n];
    for (i, node) in graph.nodes.iter().enumerate() {
        terminal[i] = node.fixed_pa.is_some() || node.demand_m3s > 0.0;
    }
    for (i, outlet) in graph.outlets.iter().enumerate() {
        if reduced.outlet[i].is_some_and(|index| solution.emitter_flow_m3s[index] != 0.0) {
            terminal[outlet.node] = true;
        }
    }
    for link in &graph.links {
        if matches!(link.law, Law::Pump(_) | Law::Check) {
            terminal[link.from] = true;
            terminal[link.to] = true;
        }
    }
    let mut incident: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, link) in graph.links.iter().enumerate() {
        if link.from != link.to {
            incident[link.from].push(i);
            incident[link.to].push(i);
        }
    }
    let mut removed = vec![false; graph.links.len()];
    let mut live: Vec<usize> = incident.iter().map(Vec::len).collect();
    let mut queue: Vec<usize> = (0..n).filter(|&i| live[i] == 1 && !terminal[i]).collect();
    while let Some(node) = queue.pop() {
        if live[node] != 1 {
            continue;
        }
        let Some(&edge) = incident[node].iter().find(|&&e| !removed[e]) else {
            continue;
        };
        removed[edge] = true;
        let link = &graph.links[edge];
        let other = if link.from == node {
            link.to
        } else {
            link.from
        };
        live[node] -= 1;
        live[other] -= 1;
        if live[other] == 1 && !terminal[other] {
            queue.push(other);
        }
    }
    removed
}

/// Assembles [`Results`] from the solved network.
pub(crate) fn assemble(
    project: &Project,
    graph: &Graph,
    reduced: &Reduced,
    solution: &HydSolution,
    opts: &CalcOptions,
    solver_options: &SolverOptions,
) -> Results {
    let density = project.header.fluid_density.kg_m3();
    let k_s = opts.profile.static_head_bar_per_m(density);
    let fingerprint = format!(
        "spri-calc {} profile={:?} valve={:?} c_correction={} rho_kg_m3={:.1} \
         flow_tol_lpm={:.1e} head_tol_bar={:.1e}",
        env!("CARGO_PKG_VERSION"),
        opts.profile,
        opts.valve_kind,
        opts.apply_c_correction,
        density,
        solver_options.flow_tol_lpm,
        solver_options.head_tol_bar,
    );
    let mut results = Results::new(fingerprint);

    // A solver node is connected when it was not removed and the solve did not leave it floating
    // (cut off by a closed check valve or a stopped pump).
    let solved = |graph_node: usize| -> Option<usize> {
        reduced.node[graph_node]
            .filter(|&index| !solution.floating_nodes.get(index).copied().unwrap_or(false))
    };

    // --- nodes -----------------------------------------------------------------------------------
    for (&id, &graph_node) in &graph.model_node {
        let model = &project.network.nodes[&id];
        let index = solved(graph_node);
        let pressure_pa = index.map_or(0.0, |index| solution.node_pressure_pa[index]);
        results.node.insert(
            id,
            NodeResult {
                pressure: Pressure::from_pa(pressure_pa),
                velocity_pressure: None,
                head_m: index
                    .map(|_| Length::from_m(pressure_pa / 1e5 / k_s + model.elevation.m())),
                connected: index.is_some(),
            },
        );
    }

    // --- emitters --------------------------------------------------------------------------------
    let mut outlet_of: BTreeMap<spri_model::EmitterId, usize> = BTreeMap::new();
    for (i, outlet) in graph.outlets.iter().enumerate() {
        outlet_of.insert(outlet.emitter, i);
    }
    for (&id, emitter) in &project.network.emitters {
        let graph_node = graph.emitter_node[&id];
        let index = solved(graph_node);
        let flow_m3s = match (index, outlet_of.get(&id)) {
            (None, _) => 0.0,
            (Some(_), Some(&outlet)) => {
                reduced.outlet[outlet].map_or(0.0, |k| solution.emitter_flow_m3s[k])
            }
            (Some(_), None) => graph.nodes[graph_node].demand_m3s,
        };
        let pressure_pa = index.map_or(0.0, |index| solution.node_pressure_pa[index]);
        results.emitter.insert(
            id,
            EmitterResult {
                flow: Flow::from_m3_s(flow_m3s),
                pressure: Pressure::from_pa(pressure_pa),
                connected: index.is_some(),
            },
        );
        if reduced.node[graph_node].is_none() {
            let kind = match emitter.kind {
                EmitterKind::Sprinkler => "sprinkler",
                EmitterKind::Nozzle => "nozzle",
                EmitterKind::Hydrant => "hydrant",
                EmitterKind::External => "external element",
            };
            results.warnings.push(Warning {
                code: "floating-emitter".to_string(),
                message: format!(
                    "{kind} {} is not connected to the supply; its flow and pressure are not \
                     calculated",
                    emitter.number
                ),
            });
        }
    }

    // --- pipes -----------------------------------------------------------------------------------
    let (flow, loops) = graph_link_flows(graph, reduced, solution);
    let dead = dead_links(graph, reduced, solution);
    for (&pipe_id, &link) in &graph.pipe_link {
        let pipe = &project.network.pipes[&pipe_id];
        let z_from = project.network.nodes[&pipe.from].elevation.m();
        let z_to = project.network.nodes[&pipe.to].elevation.m();
        let static_pa = k_s * (z_to - z_from) * 1e5;
        let result = match reduced.link[link] {
            Some(index) if !dead[link] => PipeResult {
                flow: Flow::from_m3_s(flow[link]),
                velocity_m_s: solution.link_velocity[index],
                friction_loss: Pressure::from_pa(solution.link_friction_loss[index]),
                static_loss: Pressure::from_pa(static_pa),
                total_loss: Pressure::from_pa(solution.link_friction_loss[index] + static_pa),
            },
            Some(_) => PipeResult {
                flow: Flow::zero(),
                velocity_m_s: 0.0,
                friction_loss: Pressure::zero(),
                static_loss: Pressure::from_pa(static_pa),
                total_loss: Pressure::from_pa(static_pa),
            },
            // Contracted (lossless, same elevation), short-circuited or removed: no loss; a
            // contracted link carries its continuity flow.
            None => PipeResult {
                flow: Flow::from_m3_s(if dead[link] { 0.0 } else { flow[link] }),
                velocity_m_s: 0.0,
                friction_loss: Pressure::zero(),
                static_loss: Pressure::zero(),
                total_loss: Pressure::zero(),
            },
        };
        results.pipe.insert(pipe_id, result);
        if reduced.shorted[link] {
            results.warnings.push(Warning {
                code: "pipe-short-circuited".to_string(),
                message: format!(
                    "pipe {} is bridged by a zero-length connection between its two nodes and \
                     carries no flow",
                    pipe.number
                ),
            });
        }
    }
    for (nodes, edges) in loops {
        results.warnings.push(Warning {
            code: "ideal-connector-loop".to_string(),
            message: format!(
                "{edges} zero-length ideal connector(s) across {nodes} merged node(s) form a loop; \
                 the flow split round the loop is not determined by continuity (ideal connectors \
                 have no resistance), so the minimum-norm solution is reported — continuity at \
                 every model node is still exact"
            ),
        });
    }

    // --- parts not connected to a supply ---------------------------------------------------------
    add_island_warnings(project, graph, reduced, solution, &mut results);

    // --- summary ---------------------------------------------------------------------------------
    let mut total_supply_m3s = 0.0;
    for (index, node) in reduced.network.nodes.iter().enumerate() {
        if matches!(node.kind, HydNodeKind::FixedHead { .. }) {
            total_supply_m3s -= solution.residuals[index];
        }
    }
    let connected: Vec<f64> = results
        .node
        .values()
        .filter(|node| node.connected)
        .map(|node| node.pressure.pa())
        .collect();
    let (min_pa, max_pa) = if connected.is_empty() {
        (0.0, 0.0)
    } else {
        (
            connected.iter().copied().fold(f64::INFINITY, f64::min),
            connected.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        )
    };
    results.summary.total_demand = results
        .emitter
        .values()
        .fold(Flow::zero(), |sum, emitter| sum + emitter.flow);
    results.summary.total_supply = Flow::from_m3_s(total_supply_m3s);
    results.summary.min_node_pressure = Pressure::from_pa(min_pa);
    results.summary.max_node_pressure = Pressure::from_pa(max_pa);
    results.summary.iterations = Some(solution.iterations as u32);
    results.summary.converged = solution.converged;

    let sprinklers: Vec<_> = project
        .network
        .emitters
        .values()
        .filter(|emitter| matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle))
        .collect();
    if !sprinklers.is_empty()
        && !sprinklers.iter().any(|emitter| {
            results
                .emitter
                .get(&emitter.id)
                .is_some_and(|result| result.flow.l_min() > 1.0e-9)
        })
    {
        results.warnings.push(Warning {
            code: "supply-insufficient".to_string(),
            message: "water supply pressure is insufficient to open any sprinkler".to_string(),
        });
    }

    for note in &graph.notes {
        results.warnings.push(Warning {
            code: note.code.to_string(),
            message: note.message.clone(),
        });
    }
    add_pump_warnings(project, graph, reduced, solution, &mut results);
    let unplaced = project
        .network
        .pumps
        .values()
        .filter(|pump| pump.node.is_none())
        .count();
    if unplaced > 0 {
        results.warnings.push(Warning {
            code: "pumps-not-placed".to_string(),
            message: format!(
                "{unplaced} pump element(s) are not placed in the solver network yet \
                 (pumps live in the catalog; a supply curve is modelled via SupplyKind::Curve)"
            ),
        });
    }
    results
}

/// One warning per part of the network without a supply: removed parts (never solved) and parts
/// the solve cut off (closed check valve, stopped pump).
fn add_island_warnings(
    project: &Project,
    graph: &Graph,
    reduced: &Reduced,
    solution: &HydSolution,
    results: &mut Results,
) {
    let n = graph.nodes.len();
    let off = |i: usize| match reduced.node[i] {
        None => true,
        Some(index) => solution.floating_nodes.get(index).copied().unwrap_or(false),
    };
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); n];
    for link in &graph.links {
        if off(link.from) && off(link.to) {
            adjacency[link.from].push(link.to);
            adjacency[link.to].push(link.from);
        }
    }
    let mut seen = vec![false; n];
    for start in 0..n {
        if seen[start] || !off(start) {
            continue;
        }
        let mut numbers: Vec<&str> = Vec::new();
        let mut demand_l_min = 0.0;
        // A part the solve cut off (it is in the solved network) is fed by a supply in
        // principle: a check valve stays closed or a pump stopped at this supply pressure.
        let mut cut_by_solve = false;
        let mut stack = vec![start];
        seen[start] = true;
        while let Some(i) = stack.pop() {
            cut_by_solve |= reduced.node[i].is_some();
            if let Some(id) = graph.nodes[i].model {
                numbers.push(project.network.nodes[&id].number.as_str());
            }
            demand_l_min += graph.nodes[i].demand_m3s * 60_000.0;
            for &j in &adjacency[i] {
                if !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        if numbers.is_empty() {
            continue;
        }
        numbers.sort_by(|left, right| {
            let numeric = |value: &str| value.parse::<i64>().ok();
            numeric(left)
                .cmp(&numeric(right))
                .then_with(|| left.cmp(right))
        });
        let demand_note = if demand_l_min > 0.0 {
            format!("; demand {demand_l_min} l/min not supplied")
        } else {
            String::new()
        };
        let message = if cut_by_solve {
            format!(
                "nodes {} are cut off by a closed check valve or a stopped pump: the supply \
                 pressure does not open it; check the \
                 supply pressure; their pressures are not calculated and no flow is \
                 supplied{demand_note}",
                numbers.join(", ")
            )
        } else {
            format!(
                "nodes {} form a disconnected part with no supply; their pressures are not calculated and no flow is supplied{demand_note}",
                numbers.join(", ")
            )
        };
        results.warnings.push(Warning {
            code: "floating-island".to_string(),
            message,
        });
    }
}

/// A head rise after the curve has fallen above this share is reported: a
/// digitised curve can wobble by about a percent, a larger kink is a data error.
const PUMP_KINK_WARN_PERCENT: f64 = 2.0;

/// Pump duty and suction-side warnings (suction velocity, pump duty, unstable
/// branch of a hump curve, a kinked curve).
fn add_pump_warnings(
    project: &Project,
    graph: &Graph,
    reduced: &Reduced,
    solution: &HydSolution,
    results: &mut Results,
) {
    for (&pump_id, (link, suction_pipe, curve)) in &graph.pumps {
        let Some(pump) = project.network.pumps.get(&pump_id) else {
            continue;
        };
        let flow_lpm = reduced.link[*link]
            .map_or(0.0, |index| solution.link_flow_m3s[index])
            .max(0.0)
            * 60_000.0;
        let available_bar = curve.head_bar(flow_lpm);
        if let Some((kink_flow_lpm, rise_percent)) = curve.valley_rise() {
            if rise_percent > PUMP_KINK_WARN_PERCENT {
                results.warnings.push(Warning {
                    code: "pump-curve-kink".to_string(),
                    message: format!(
                        "Pump {}: the curve's head rises again by {:.1} % at {:.0} l/min after                          falling; check the curve points (Kennlinie mit Knick)",
                        pump.number, rise_percent, kink_flow_lpm
                    ),
                });
            }
        }
        if let Some((peak_flow_lpm, peak_head_bar)) = curve.peak() {
            if flow_lpm > 1.0e-9 && flow_lpm < peak_flow_lpm {
                results.warnings.push(Warning {
                    code: "pump-unstable-branch".to_string(),
                    message: format!(
                        "Pump {}: duty point {:.0} l/min lies left of the curve peak \
                         ({:.0} l/min at {:.2} bar); the rising branch is unstable \
                         (Betriebspunkt links vom Scheitelpunkt)",
                        pump.number, flow_lpm, peak_flow_lpm, peak_head_bar
                    ),
                });
            }
        }
        // System demand at the duty flow: the pump's lift plus the largest shortfall of an
        // emitter below its own requirement — the same requirement function as the report verdict
        // and the inverse modes: a sprinkler needs the pressure that
        // delivers max(K·p_minⁿ, |q_input|, area·density); a hydrant its minimum pressure.
        let mut deficit_bar = 0.0f64;
        for emitter in project.network.emitters.values() {
            if emitter.min_pressure.is_none() {
                continue;
            }
            let Some(result) = results.emitter.get(&emitter.id).filter(|r| r.connected) else {
                continue;
            };
            let required_bar = if emitter.is_pressure_dependent() {
                spri_model::requirements::emitter_required_pressure_bar(project, emitter)
            } else {
                emitter.min_pressure.map(Pressure::bar)
            };
            if let Some(required_bar) = required_bar {
                deficit_bar = deficit_bar.max((required_bar - result.pressure.bar()).max(0.0));
            }
        }
        if deficit_bar > 1.0e-3 {
            results.warnings.push(Warning {
                code: "pump-duty".to_string(),
                message: format!(
                    "Pump {}: {:.2} bar available at {:.0} l/min < system demand \
                     {:.2} bar",
                    pump.number,
                    available_bar,
                    flow_lpm,
                    available_bar + deficit_bar
                ),
            });
        }
        let Some(pipe_result) = results.pipe.get(suction_pipe) else {
            continue;
        };
        if pipe_result.velocity_m_s > 2.5 {
            let number = project
                .network
                .pipes
                .get(suction_pipe)
                .map_or("?", |pipe| pipe.number.as_str());
            results.warnings.push(Warning {
                code: "pump-suction-velocity".to_string(),
                message: format!(
                    "Pump {}: suction line {} velocity {:.2} m/s > 2.5 m/s (Saugleitung)",
                    pump.number, number, pipe_result.velocity_m_s
                ),
            });
        }
    }
}

/// Dense Cholesky solve of the small symmetric positive-definite system `a·x = b` (the grounded
/// Laplacian of one contracted component). `None` when `a` is not positive definite.
fn cholesky_solve(a: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    let mut l = vec![vec![0.0f64; n]; n];
    for i in 0..n {
        for j in 0..=i {
            let dot: f64 = l[i][..j].iter().zip(&l[j][..j]).map(|(x, y)| x * y).sum();
            let sum = a[i][j] - dot;
            if i == j {
                if sum <= 0.0 {
                    return None;
                }
                l[i][i] = sum.sqrt();
            } else {
                l[i][j] = sum / l[j][j];
            }
        }
    }
    // Forward: L·y = b.
    let mut y = vec![0.0f64; n];
    for i in 0..n {
        let dot: f64 = l[i][..i].iter().zip(&y[..i]).map(|(x, y)| x * y).sum();
        y[i] = (b[i] - dot) / l[i][i];
    }
    // Backward: Lᵀ·x = y.
    let mut x = vec![0.0f64; n];
    for i in (0..n).rev() {
        let dot: f64 = (i + 1..n).map(|k| l[k][i] * x[k]).sum();
        x[i] = (y[i] - dot) / l[i][i];
    }
    Some(x)
}
