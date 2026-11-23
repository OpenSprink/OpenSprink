//! The calculation engine: model → graph → solver network → results.
//!
//! * `graph`: one link per element, one outlet node per emitter;
//! * `reduce`: unsupplied parts removed, lossless links contracted;
//! * the GGA solve (`spri-hydraulics`);
//! * `results`: read off the solution.
//!
//! Pricing (diameters, friction, equivalent lengths, valve columns) is shared with the report and
//! the exporter through [`crate::pricing`]'s pricing functions.

pub(crate) mod graph;
pub(crate) mod reduce;
pub(crate) mod results;

use std::collections::BTreeMap;

use spri_hydraulics::solver::{solve_checked, SolverOptions};
use spri_hydraulics::types::HydSolution;
use spri_hydraulics::HydError;
use spri_model::results::{Results, Warning};
use spri_model::Project;

use crate::options::CalcOptions;
use crate::solve::NO_FLOW_RELATIVE;
use crate::CalcError;

use graph::{Graph, Origin};
use reduce::Reduced;

/// Iteration cap of the tee-orientation fixed point.
const MAX_FITTING_ORIENTATION_PASSES: usize = 4;

/// One built and solved state.
struct Solved {
    graph: Graph,
    reduced: Reduced,
    solution: HydSolution,
}

fn solver_options(project: &Project, opts: &CalcOptions) -> SolverOptions {
    SolverOptions {
        profile: opts.profile,
        density_kg_m3: project.header.fluid_density.kg_m3(),
        ..SolverOptions::default()
    }
}

fn build_and_solve(project: &Project, opts: &CalcOptions) -> Result<Solved, CalcError> {
    let graph = graph::build(project, opts)?;
    let reduced = reduce::reduce(&graph);
    if reduced.network.nodes.is_empty() {
        // Nothing is connected to a supply: there is nothing to solve.
        return Err(CalcError::Solver(HydError::NoSupply));
    }
    let solution = solve_checked(&reduced.network, &solver_options(project, opts))?;
    Ok(Solved {
        graph,
        reduced,
        solution,
    })
}

/// Signed solved flow per model pipe that has a solver link (positive `from → to`), without the
/// no-flow noise below [`NO_FLOW_RELATIVE`] of the largest one, so a closed branch can't flip a
/// tee. Contracted connectors are not included (they own no fitting).
fn solved_directions(solved: &Solved) -> BTreeMap<spri_model::PipeId, f64> {
    let mut flows = BTreeMap::new();
    let mut max = 0.0_f64;
    for (i, link) in solved.graph.links.iter().enumerate() {
        let Origin::Pipe(pipe) = link.origin else {
            continue;
        };
        let Some(index) = solved.reduced.link[i] else {
            continue;
        };
        let flow = solved.solution.link_flow_m3s[index];
        if flow.is_finite() {
            max = max.max(flow.abs());
            flows.insert(pipe, flow);
        }
    }
    // With no real flow at all (no sprinkler open) every sign is solver noise: there are no
    // directions, and the placement falls back to the topology (deterministic).
    if max * 60_000.0 < NO_FLOW_ABSOLUTE_L_MIN {
        return BTreeMap::new();
    }
    let threshold = max * NO_FLOW_RELATIVE;
    flows.retain(|_, flow| flow.abs() > threshold);
    flows
}

/// Below this largest pipe flow (l/min) the network carries no water: far below any open
/// sprinkler, far above the solver's flow tolerance (1e-8 l/min).
const NO_FLOW_ABSOLUTE_L_MIN: f64 = 1e-6;

fn automatic_counts(
    network: &spri_model::Network,
) -> BTreeMap<spri_model::PipeId, Vec<spri_model::FittingCount>> {
    let mut counts = BTreeMap::new();
    for (&id, pipe) in &network.pipes {
        if pipe.derived_fittings.is_empty() {
            continue;
        }
        let mut fittings = pipe.derived_fittings.clone();
        fittings.sort_by_key(|count| count.kind);
        counts.insert(id, fittings);
    }
    counts
}

/// Attaches the automatic fittings of the network that was actually solved, so the caller stores
/// those and not a re-derivation from the result flows: without settlement that re-derivation is
/// the next iterate, a different tee placement than the losses were computed with
/// (a regression finding: 20 pipes off by one tee each).
fn with_solved_fittings(mut results: Results, solved: &Project) -> Results {
    results.solved_fittings = Some(
        solved
            .network
            .pipes
            .iter()
            .map(|(&id, pipe)| (id, (pipe.fittings.clone(), pipe.derived_fittings.clone())))
            .collect(),
    );
    results
}

/// Solves `project` with the engine.
///
/// The automatic fittings of the flow-direction convention depend on the flow direction (a tee belongs to
/// the pipe whose upstream end is at the node), so a project that carries automatic fittings is
/// solved, re-derived with its own solved directions and solved again until the placement is
/// stable (at most [`MAX_FITTING_ORIENTATION_PASSES`]; an unsettled placement is a warning).
pub(crate) fn solve_project(project: &Project, opts: &CalcOptions) -> Result<Results, CalcError> {
    let standard = opts.standard.as_deref().unwrap_or(&project.header.standard);
    let fitting_options = spri_geom::FittingOptions {
        convention: spri_geom::FittingConvention::for_standard(standard),
        ..spri_geom::FittingOptions::default()
    };
    let iterates = fitting_options.convention == spri_geom::FittingConvention::FlowDirection
        && project
            .network
            .pipes
            .values()
            .any(|pipe| !pipe.derived_fittings.is_empty());
    let finish = |project: &Project, solved: &Solved| {
        results::assemble(
            project,
            &solved.graph,
            &solved.reduced,
            &solved.solution,
            opts,
            &solver_options(project, opts),
        )
    };
    if !iterates {
        let solved = build_and_solve(project, opts)?;
        return Ok(finish(project, &solved));
    }

    let mut prepared = project.clone();
    for _ in 0..MAX_FITTING_ORIENTATION_PASSES {
        let solved = build_and_solve(&prepared, opts)?;
        let directions = solved_directions(&solved);
        let derived = spri_geom::derive_fittings_with_flow_directions(
            &prepared.network,
            fitting_options,
            &directions,
        );
        if derived.per_pipe == automatic_counts(&prepared.network) {
            return Ok(with_solved_fittings(finish(&prepared, &solved), &prepared));
        }
        spri_geom::apply_to_network_with_flow_directions(
            &mut prepared.network,
            fitting_options,
            &directions,
        );
    }
    let solved = build_and_solve(&prepared, opts)?;
    let directions = solved_directions(&solved);
    let settled = spri_geom::derive_fittings_with_flow_directions(
        &prepared.network,
        fitting_options,
        &directions,
    )
    .per_pipe
        == automatic_counts(&prepared.network);
    let mut results = with_solved_fittings(finish(&prepared, &solved), &prepared);
    if !settled {
        results.warnings.push(Warning {
            code: "fitting-orientation".to_string(),
            message: format!(
                "tee orientation did not settle after {MAX_FITTING_ORIENTATION_PASSES} \
                 solve/derive passes; using the last solved flow directions \
                 (T-Stück-Orientierung nicht stabil)"
            ),
        });
    }
    Ok(results)
}

/// Solver indices of the model elements, for tests and diagnostics (`build_hyd_network`).
#[derive(Debug, Clone, Default)]
pub struct IdMap {
    /// Solver node index → the model node it represents (the smallest model node merged into
    /// it), `None` for a node that is only an element node (outlet, valve or pump split).
    pub node_ids: Vec<Option<spri_model::NodeId>>,
    /// Model node → solver node (absent: not connected to a supply).
    pub node_index: BTreeMap<spri_model::NodeId, usize>,
    /// Solver link → the model pipe it is, if any.
    pub link_pipes: Vec<Option<spri_model::PipeId>>,
    /// Model pipe → its solver link (absent: contracted, short-circuited or removed).
    pub pipe_link: BTreeMap<spri_model::PipeId, usize>,
    /// Model pipes contracted as lossless connectors.
    pub ideal_pipes: Vec<spri_model::PipeId>,
    /// Inline valves → the pipe whose equivalent length carries their loss.
    pub valve_pipes: BTreeMap<spri_model::ValveId, spri_model::PipeId>,
    /// Valves with a solver link of their own (own link, or the one-way element of a check valve).
    pub valve_links: BTreeMap<spri_model::ValveId, usize>,
    /// Placed pumps → their solver link.
    pub pump_links: BTreeMap<spri_model::PumpId, usize>,
    /// Emitters → their outlet's solver node.
    pub emitter_node: BTreeMap<spri_model::EmitterId, usize>,
}

impl IdMap {
    /// Solver node of a model node.
    pub fn node(&self, id: spri_model::NodeId) -> Option<usize> {
        self.node_index.get(&id).copied()
    }

    /// Model pipe behind a solver link.
    pub fn pipe(&self, link: usize) -> Option<spri_model::PipeId> {
        self.link_pipes.get(link).copied().flatten()
    }
}

fn id_map(project: &Project, opts: &CalcOptions, graph: &Graph, reduced: &Reduced) -> IdMap {
    let mut map = IdMap {
        node_ids: vec![None; reduced.network.nodes.len()],
        link_pipes: vec![None; reduced.network.links.len()],
        ..IdMap::default()
    };
    for (&id, &graph_node) in &graph.model_node {
        if let Some(index) = reduced.node[graph_node] {
            map.node_index.insert(id, index);
            let slot = &mut map.node_ids[index];
            if slot.map_or(true, |current| id < current) {
                *slot = Some(id);
            }
        }
    }
    for (i, link) in graph.links.iter().enumerate() {
        match (link.origin, reduced.link[i]) {
            (Origin::Pipe(pipe), Some(index)) => {
                map.link_pipes[index] = Some(pipe);
                map.pipe_link.insert(pipe, index);
            }
            (Origin::Pipe(pipe), None) if reduced.contracted[i] => map.ideal_pipes.push(pipe),
            (Origin::Valve(valve), Some(index)) => {
                map.valve_links.insert(valve, index);
            }
            (Origin::Pump(pump), Some(index)) => {
                map.pump_links.insert(pump, index);
            }
            _ => {}
        }
    }
    for (&emitter, &graph_node) in &graph.emitter_node {
        if let Some(index) = reduced.node[graph_node] {
            map.emitter_node.insert(emitter, index);
        }
    }
    if let Ok((_, plans)) = crate::pricing::plan_valves(project, &project.tables, opts) {
        for plan in plans {
            if let crate::pricing::ValvePlacement::Inline { loss_pipe }
            | crate::pricing::ValvePlacement::InlineCheck { loss_pipe, .. } = plan.placement
            {
                map.valve_pipes.insert(plan.valve, loss_pipe);
            }
        }
    }
    map
}

/// Builds the solver network of `project` and the map of its solver indices.
pub fn build_hyd_network(
    project: &Project,
    opts: &CalcOptions,
) -> Result<(spri_hydraulics::types::HydNetwork, IdMap), CalcError> {
    let graph = graph::build(project, opts)?;
    let reduced = reduce::reduce(&graph);
    let map = id_map(project, opts, &graph, &reduced);
    Ok((reduced.network, map))
}
