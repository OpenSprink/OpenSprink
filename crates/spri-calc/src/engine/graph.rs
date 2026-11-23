//! Stage 2 of the calculation pipeline: the hydraulic graph.
//!
//! Every element of the model becomes **one link** of one graph, by one rule per element type:
//!
//! * a pipe is a link between its two nodes (lossless when it carries no loss at all);
//! * an element that sits *on* a node (inline check valve, pump) splits that node: the downstream
//!   side moves to a new node and the element is the link between them ([`Graph::split`]);
//! * a valve with its own `from`/`to` is a link between them;
//! * a curve supply is a pump link from a 0 Pa reservoir node;
//! * **every emitter has its own outlet node**, joined to its model node by its connection link.
//!
//! Nothing is merged here; lossless links are contracted in the next stage ([`super::reduce`]).

use std::collections::BTreeMap;

use spri_hydraulics::pump::PumpCurve;
use spri_hydraulics::types::FrictionModel;
use spri_model::ids::{EmitterId, NodeId, PipeId, PumpId, SupplyId, ValveId};
use spri_model::network::{Emitter, SupplyKind, ValveKind};
use spri_model::Project;

use crate::options::CalcOptions;
use crate::pricing::{
    is_ideal_connector, missing_inner_diameter_rows_for, pipe_link_parameters, pipe_standard,
    plan_pumps, plan_valves, project_default_c, zero_length_auto_fill_m, FrictionLaw,
    ValvePlacement,
};
use crate::{CalcError, MissingSeriesRow};

/// What a graph link represents in the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Origin {
    /// A model pipe.
    Pipe(PipeId),
    /// A valve's one-way element or its own link.
    Valve(ValveId),
    /// The equivalent-length pipe in series with an own-link check valve.
    ValveLoss(ValveId),
    /// A placed pump.
    Pump(PumpId),
    /// The pump link of a supply characteristic curve.
    SupplyCurve(SupplyId),
    /// An emitter's connection from its model node to its outlet node.
    Connection(EmitterId),
}

/// The law of a graph link.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Law {
    /// Friction pipe of total length `length_m + equiv_m`.
    Pipe {
        length_m: f64,
        equiv_m: f64,
        diameter_m: f64,
        friction: FrictionModel,
    },
    /// No loss at all; carries only the elevation difference of its ends.
    Lossless,
    /// One-way element, open `from → to`.
    Check,
    /// Pump or supply curve, delivering `from → to`.
    Pump(PumpCurve),
}

/// A graph node.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Node {
    pub elevation_m: f64,
    /// Prescribed gauge pressure (supply), Pa.
    pub fixed_pa: Option<f64>,
    /// Fixed withdrawal, m³/s.
    pub demand_m3s: f64,
    /// The model node this graph node is, if any (element nodes have none).
    pub model: Option<NodeId>,
}

/// A graph link.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Link {
    pub from: usize,
    pub to: usize,
    pub law: Law,
    pub origin: Origin,
}

/// A pressure-dependent outlet on a graph node.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Outlet {
    pub node: usize,
    pub emitter: EmitterId,
    /// SI coefficient `q [m³/s] = k·p[Pa]^n`.
    pub k_si: f64,
    pub exponent: f64,
}

/// A note the graph build wants in the results' warnings.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Note {
    pub code: &'static str,
    pub message: String,
}

/// The hydraulic graph of one project.
#[derive(Debug, Clone, Default)]
pub(crate) struct Graph {
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    pub outlets: Vec<Outlet>,
    /// Model node → graph node.
    pub model_node: BTreeMap<NodeId, usize>,
    /// Emitter → its outlet node.
    pub emitter_node: BTreeMap<EmitterId, usize>,
    /// Model pipe → its link.
    pub pipe_link: BTreeMap<PipeId, usize>,
    /// Placed pump → (its link, its suction pipe, its curve).
    pub pumps: BTreeMap<PumpId, (usize, PipeId, PumpCurve)>,
    pub notes: Vec<Note>,
}

/// Which end of a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    From,
    To,
}

impl Graph {
    fn add_node(&mut self, elevation_m: f64, model: Option<NodeId>) -> usize {
        self.nodes.push(Node {
            elevation_m,
            fixed_pa: None,
            demand_m3s: 0.0,
            model,
        });
        self.nodes.len() - 1
    }

    fn add_link(&mut self, from: usize, to: usize, law: Law, origin: Origin) -> usize {
        self.links.push(Link {
            from,
            to,
            law,
            origin,
        });
        self.links.len() - 1
    }

    /// The end of `link` that currently attaches to model node `node` (after earlier splits the
    /// link may hang off an element node created for that model node).
    fn end_at(&self, link: usize, node: usize) -> Option<End> {
        let l = &self.links[link];
        if l.from == node {
            Some(End::From)
        } else if l.to == node {
            Some(End::To)
        } else {
            None
        }
    }

    /// Splits off `end` of `link`: the link's end moves to a new node at the same elevation, and
    /// the new node is returned. The caller adds the element link `old end → new node`. Splitting
    /// the same end again (a check valve and a pump on one node) chains the elements.
    pub(crate) fn split(&mut self, link: usize, end: End) -> (usize, usize) {
        let old = match end {
            End::From => self.links[link].from,
            End::To => self.links[link].to,
        };
        let new = self.add_node(self.nodes[old].elevation_m, None);
        match end {
            End::From => self.links[link].from = new,
            End::To => self.links[link].to = new,
        }
        (old, new)
    }
}

/// Builds the graph of `project`.
pub(crate) fn build(project: &Project, opts: &CalcOptions) -> Result<Graph, CalcError> {
    let network = &project.network;
    let tables = &project.tables;

    let undefined = network
        .supplies
        .values()
        .filter(|supply| !supply.defined)
        .count();
    if undefined > 0 {
        return Err(CalcError::SupplyNotSet { count: undefined });
    }
    let missing = missing_inner_diameter_rows_for(project, pipe_standard(project, opts), tables);
    if !missing.is_empty() {
        return Err(CalcError::InnerDiameterMissing { problems: missing });
    }

    let friction = FrictionLaw::new(project, opts)?;
    let (valve_extra, valve_plans) = plan_valves(project, tables, opts)?;
    let pump_plans = plan_pumps(project, opts)?;

    let mut graph = Graph::default();

    // --- model nodes, in id order --------------------------------------------------------------
    for (&id, node) in &network.nodes {
        let index = graph.add_node(node.elevation.m(), Some(id));
        graph.model_node.insert(id, index);
    }

    // --- pipes ----------------------------------------------------------------------------------
    for pipe in network.pipes.values() {
        let from = graph.model_node[&pipe.from];
        let to = graph.model_node[&pipe.to];
        let valve_equiv_m = valve_extra.get(&pipe.id).copied();
        let law = if is_ideal_connector(pipe) && valve_equiv_m.is_none() {
            Law::Lossless
        } else {
            let (length_m, equiv_m, diameter_m, c) =
                pipe_link_parameters(project, tables, opts, pipe, valve_equiv_m.unwrap_or(0.0))?;
            // A pipe that carries fittings but prices to 0 m keeps a finite law through the
            // zero-length auto-fill.
            let (length_m, equiv_m) = if length_m + equiv_m == 0.0 {
                (zero_length_auto_fill_m(diameter_m * 1000.0), 0.0)
            } else {
                (length_m, equiv_m)
            };
            Law::Pipe {
                length_m,
                equiv_m,
                diameter_m,
                friction: friction.model(c, pipe.roughness),
            }
        };
        let link = graph.add_link(from, to, law, Origin::Pipe(pipe.id));
        graph.pipe_link.insert(pipe.id, link);
    }

    // --- valves ---------------------------------------------------------------------------------
    for plan in &valve_plans {
        match &plan.placement {
            // Priced into the loss pipe's equivalent length above (there is no separate valve
            // element; the valve is a fitting column of the pipe).
            ValvePlacement::Inline { .. } => {}
            ValvePlacement::InlineCheck {
                node,
                downstream_pipe,
                ..
            } => {
                let link = graph.pipe_link[downstream_pipe];
                let at = graph.model_node[node];
                let end = graph.end_at(link, at).ok_or_else(|| {
                    CalcError::InvalidNetwork(format!(
                        "check valve '{}' is not at an end of pipe '{}'",
                        plan.number, network.pipes[downstream_pipe].number
                    ))
                })?;
                let (upstream, downstream) = graph.split(link, end);
                graph.add_link(upstream, downstream, Law::Check, Origin::Valve(plan.valve));
            }
            ValvePlacement::OwnLink {
                from,
                to,
                loss_m,
                diameter_m,
                c,
            } => {
                let from = graph.model_node[from];
                let to = graph.model_node[to];
                let loss = || Law::Pipe {
                    length_m: 0.0,
                    equiv_m: *loss_m,
                    diameter_m: *diameter_m,
                    friction: friction.model(*c, None),
                };
                match (plan.kind == ValveKind::Check, *loss_m > 0.0) {
                    (true, true) => {
                        let middle = graph.add_node(graph.nodes[from].elevation_m, None);
                        graph.add_link(from, middle, loss(), Origin::ValveLoss(plan.valve));
                        graph.add_link(middle, to, Law::Check, Origin::Valve(plan.valve));
                    }
                    (true, false) => {
                        graph.add_link(from, to, Law::Check, Origin::Valve(plan.valve));
                    }
                    (false, true) => {
                        graph.add_link(from, to, loss(), Origin::Valve(plan.valve));
                    }
                    (false, false) => {
                        graph.add_link(from, to, Law::Lossless, Origin::Valve(plan.valve));
                    }
                }
            }
        }
    }

    // --- pumps ----------------------------------------------------------------------------------
    for plan in &pump_plans {
        let link = graph.pipe_link[&plan.downstream_pipe];
        let at = graph.model_node[&plan.node];
        // After a check-valve split on the same pipe end the pipe hangs off that element node;
        // follow it so the elements chain.
        let end = graph
            .end_at(link, at)
            .or_else(|| {
                let l = &graph.links[link];
                [(l.from, End::From), (l.to, End::To)]
                    .into_iter()
                    .find(|(node, _)| graph.nodes[*node].model.is_none())
                    .map(|(_, end)| end)
            })
            .ok_or_else(|| {
                CalcError::InvalidNetwork(format!(
                    "pump '{}' is not at an end of pipe '{}'",
                    plan.number, network.pipes[&plan.downstream_pipe].number
                ))
            })?;
        let (upstream, downstream) = graph.split(link, end);
        let pump_link = graph.add_link(
            upstream,
            downstream,
            Law::Pump(plan.curve.clone()),
            Origin::Pump(plan.pump),
        );
        graph.pumps.insert(
            plan.pump,
            (pump_link, plan.upstream_pipe, plan.curve.clone()),
        );
    }

    // --- supplies -------------------------------------------------------------------------------
    let density = project.header.fluid_density.kg_m3();
    for supply in network.supplies.values() {
        let node = *graph
            .model_node
            .get(&supply.node)
            .ok_or_else(|| CalcError::InvalidNetwork("supply on unknown node".into()))?;
        let fixed = |graph: &mut Graph, pa: f64| -> Result<(), CalcError> {
            if graph.nodes[node].fixed_pa.is_some() {
                return Err(CalcError::InvalidNetwork(format!(
                    "two supplies feed node '{}'",
                    network.nodes[&supply.node].number
                )));
            }
            graph.nodes[node].fixed_pa = Some(pa);
            Ok(())
        };
        match &supply.kind {
            SupplyKind::FixedPressure(pressure) => fixed(&mut graph, pressure.pa())?,
            SupplyKind::Tank { level_m } => fixed(
                &mut graph,
                opts.profile.static_head_bar_per_m(density) * level_m.m() * 1e5,
            )?,
            SupplyKind::Curve(points) => {
                let curve = PumpCurve::new(
                    points
                        .iter()
                        .map(|point| (point.flow.m3_s() * 60_000.0, point.pressure.bar()))
                        .collect(),
                )
                .map_err(CalcError::Solver)?;
                let reservoir = graph.add_node(graph.nodes[node].elevation_m, None);
                graph.nodes[reservoir].fixed_pa = Some(0.0);
                graph.add_link(
                    reservoir,
                    node,
                    Law::Pump(curve),
                    Origin::SupplyCurve(supply.id),
                );
            }
        }
    }

    // --- emitters -------------------------------------------------------------------------------
    for emitter in network.emitters.values() {
        let at = *graph
            .model_node
            .get(&emitter.node)
            .ok_or_else(|| CalcError::InvalidNetwork("emitter on unknown node".into()))?;
        let (law, height_m) = connection_law(project, opts, &friction, emitter, &mut graph.notes)?;
        let outlet = graph.add_node(graph.nodes[at].elevation_m + height_m, None);
        graph.add_link(at, outlet, law, Origin::Connection(emitter.id));
        graph.emitter_node.insert(emitter.id, outlet);
        if emitter.is_pressure_dependent() {
            graph.outlets.push(Outlet {
                node: outlet,
                emitter: emitter.id,
                k_si: emitter.k_factor.si(),
                exponent: emitter.k_factor.exponent(),
            });
        } else {
            graph.nodes[outlet].demand_m3s += emitter.min_flow.m3_s().max(0.0);
        }
    }

    Ok(graph)
}

/// The connection link of an emitter and its outlet height above the model node.
///
/// * stored length `l > 0`: a pipe of length `max(l, |h|)`;
/// * length 0 and height `h ≠ 0`: a pipe of length `|h|` (a riser is at least as long as it is
///   high), with a note naming the emitter;
/// * length 0, no height, historical profile, DN set: the zero-length auto-fill;
/// * otherwise, and for fixed-demand emitters: lossless.
fn connection_law(
    project: &Project,
    opts: &CalcOptions,
    friction: &FrictionLaw,
    emitter: &Emitter,
    notes: &mut Vec<Note>,
) -> Result<(Law, f64), CalcError> {
    let Some(connection) = emitter.connection.as_ref() else {
        return Ok((Law::Lossless, 0.0));
    };
    if !emitter.is_pressure_dependent() {
        return Ok((Law::Lossless, 0.0));
    }
    if !connection.height_m.is_finite() {
        return Err(CalcError::InvalidNetwork(format!(
            "emitter '{}' connection height is not finite",
            emitter.number
        )));
    }
    let height_m = if connection.height_m.abs() < 1e-9 {
        0.0
    } else {
        connection.height_m
    };
    let stored_m = if connection.equivalent_length_m.is_finite() {
        connection.equivalent_length_m.max(0.0)
    } else {
        0.0
    };
    let auto_fill = stored_m == 0.0
        && height_m == 0.0
        && connection.nominal_dn > 0
        && opts.profile.emitter_connection_is_pipe();
    if stored_m == 0.0 && height_m == 0.0 && !auto_fill {
        return Ok((Law::Lossless, 0.0));
    }
    if connection.nominal_dn == 0 {
        notes.push(Note {
            code: "connection-no-dn",
            message: format!(
                "emitter {}: its connection has a length or height but no DN; it is taken as \
                 lossless",
                emitter.number
            ),
        });
        return Ok((Law::Lossless, height_m));
    }
    let dn = i32::try_from(connection.nominal_dn).map_err(|_| {
        CalcError::InvalidNetwork(format!(
            "emitter '{}' connection DN {} does not fit the table key",
            emitter.number, connection.nominal_dn
        ))
    })?;
    // The arm-over's own pipe standard when one is chosen, else the project's default table.
    let diameter_m = connection
        .series
        .as_deref()
        .and_then(|series| project.tables.pipe_inner_diameter_mm(Some(series), dn))
        .map(|mm| mm / 1000.0)
        .or_else(|| {
            project
                .tables
                .inner_diameter(dn)
                .map(|diameter| diameter.m())
        })
        .ok_or_else(|| CalcError::InnerDiameterMissing {
            problems: vec![MissingSeriesRow {
                dn,
                series: "the built-in table".to_string(),
                pipes: vec![emitter.number.clone()],
                suggestion: "another nominal diameter".to_string(),
            }],
        })?;
    let c = connection
        .c_factor
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or_else(|| project_default_c(project, opts));
    let length_m = if auto_fill {
        zero_length_auto_fill_m(diameter_m * 1000.0)
    } else {
        if stored_m == 0.0 {
            notes.push(Note {
                code: "connection-length-from-height",
                message: format!(
                    "emitter {}: its connection has a height of {:.3} m but no length; its \
                     friction length is taken as the height",
                    emitter.number,
                    height_m.abs()
                ),
            });
        }
        stored_m.max(height_m.abs())
    };
    // Elbows in the arm-over, priced like a drawn pipe's elbows.
    let equiv_m = if connection.elbow_count > 0 {
        let per_elbow = project
            .tables
            .equivalent_length(dn, spri_model::FittingKind::Bogen)
            .map(|length| length.m())
            .unwrap_or(0.0);
        if per_elbow == 0.0 {
            notes.push(Note {
                code: "connection-elbow-no-length",
                message: format!(
                    "emitter {}: no equivalent length for a DN {dn} elbow in the project table; \
                     its arm-over elbows add no loss",
                    emitter.number
                ),
            });
        }
        f64::from(connection.elbow_count) * per_elbow
    } else {
        0.0
    };
    Ok((
        Law::Pipe {
            length_m,
            equiv_m,
            diameter_m,
            friction: friction.model(c, None),
        },
        height_m,
    ))
}
