//! Project → [`DeliveryInput`]: the dry part of the drawing, the pipes from
//! the supply to the dry valve, the open heads and the supply.
//!
//! Pipe data comes from the same pricing as the steady calculation
//! ([`crate::pricing::pipe_link_parameters`]: inner diameter, geometric and
//! equivalent length, C) and the same friction law ([`FrictionLaw`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use spri_hydraulics::types::FrictionModel;
use spri_model::ids::{EmitterId, NodeId};
use spri_model::network::{EmitterKind, PipeRole, SupplyKind, ValveKind};
use spri_model::{FrictionMethod, Project};

use super::{
    DeliveryInput, DeliveryNode, DeliveryPipe, DeliverySupply, GasSpec, Numerics, OpenHead,
    PipeFriction, TripSpec, WaterSpec, G_M_S2, P_ATM_PA,
};
use crate::pricing::{
    is_ideal_connector, pipe_link_parameters, plan_valves, FrictionLaw, ValvePlacement,
};
use crate::{CalcError, CalcOptions};

/// What the caller decides (standard rules, valve and accelerator data).
#[derive(Debug, Clone, PartialEq)]
pub struct DeliverySettings {
    /// The initially open heads.
    pub open_heads: OpenHeads,
    /// Gas properties and initial (gauge) pressure.
    pub gas: GasSpec,
    /// Valve trip.
    pub trip: TripSpec,
    /// Integration settings.
    pub numerics: Numerics,
}

/// Which heads open at the start of the delivery test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenHeads {
    /// This many heads by the remote-branch-line rule (NFPA 13 §8.2.4.4,
    /// FM DS 2-0): 1, 2 or 4 (VdS 1).
    Remote(usize),
    /// The heads the designer selected as the most remote ones (NFPA 13
    /// §8.2.4.3: "the selected most-remote sprinkler(s)").
    Selected(Vec<EmitterId>),
}

/// A project prepared for [`super::simulate`].
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectDelivery {
    /// The simulation input.
    pub input: DeliveryInput,
    /// Model node of every input node (zero-length connectors merged).
    pub node_ids: Vec<NodeId>,
    /// The open heads, in the order of [`DeliveryInput::open_heads`].
    pub open_emitters: Vec<EmitterId>,
}

/// Why a project cannot be simulated.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ExtractError {
    /// No dry alarm valve in the drawing.
    #[error("no dry alarm valve in the network")]
    NoDryValve,
    /// More than one dry alarm valve.
    #[error(
        "{0} dry alarm valves; the delivery time is calculated per valve, one valve per network"
    )]
    SeveralDryValves(usize),
    /// No or several supplies.
    #[error("the delivery time needs exactly one water supply ({0} found)")]
    Supplies(usize),
    /// Pumps are not modelled in the transient yet.
    #[error("pumps are not modelled in the delivery-time calculation")]
    Pumps,
    /// Foam premix (power law) is not modelled.
    #[error("the delivery-time calculation is for water (no power-law premix)")]
    PowerLaw,
    /// No sprinkler downstream of the valve.
    #[error("no sprinkler or nozzle downstream of the dry valve")]
    NoHeads,
    /// A selected head is not a sprinkler or nozzle with a K-factor
    /// downstream of the dry valve.
    #[error("{0} selected sprinkler(s) are not downstream of the dry valve or have no K-factor")]
    SelectedNotDownstream(usize),
    /// Pricing error from the steady calculation.
    #[error(transparent)]
    Calc(#[from] CalcError),
}

/// Builds the simulation input for `project`.
pub fn delivery_input(
    project: &Project,
    opts: &CalcOptions,
    settings: &DeliverySettings,
) -> Result<ProjectDelivery, ExtractError> {
    let network = &project.network;
    let dry: Vec<_> = network
        .valves
        .values()
        .filter(|valve| valve.kind == ValveKind::DryAlarm)
        .collect();
    let valve = match dry.as_slice() {
        [] => return Err(ExtractError::NoDryValve),
        [one] => *one,
        many => return Err(ExtractError::SeveralDryValves(many.len())),
    };
    if !network.pumps.is_empty() {
        return Err(ExtractError::Pumps);
    }
    let supply = match network.supplies.values().collect::<Vec<_>>().as_slice() {
        [one] => *one,
        other => return Err(ExtractError::Supplies(other.len())),
    };

    // Merge the nodes of zero-length, lossless connectors.
    let tables = &project.tables;
    let (valve_extra, plans) = plan_valves(project, tables, opts)?;
    let mut merge: BTreeMap<NodeId, NodeId> = BTreeMap::new();
    fn find(merge: &mut BTreeMap<NodeId, NodeId>, node: NodeId) -> NodeId {
        let mut root = node;
        while let Some(&up) = merge.get(&root) {
            if up == root {
                break;
            }
            root = up;
        }
        merge.insert(node, root);
        root
    }
    for pipe in network.pipes.values() {
        if is_ideal_connector(pipe) && !valve_extra.contains_key(&pipe.id) {
            let (a, b) = (find(&mut merge, pipe.from), find(&mut merge, pipe.to));
            if a != b {
                merge.insert(b, a);
            }
        }
    }
    let mut index: BTreeMap<NodeId, usize> = BTreeMap::new();
    let mut node_ids = Vec::new();
    let mut nodes = Vec::new();
    for (id, node) in &network.nodes {
        let rep = find(&mut merge, *id);
        if let Some(&i) = index.get(&rep) {
            index.insert(*id, i);
            continue;
        }
        let rep_node = network.nodes.get(&rep).unwrap_or(node);
        let i = nodes.len();
        nodes.push(DeliveryNode {
            z_m: rep_node.elevation.m(),
        });
        node_ids.push(rep);
        index.insert(rep, i);
        index.insert(*id, i);
    }
    let node_of = |id: NodeId| index.get(&id).copied();

    let law = FrictionLaw::new(project, opts)?;
    let to_friction = |model: FrictionModel| -> Result<PipeFriction, ExtractError> {
        match model {
            FrictionModel::HazenWilliams { c, form } => Ok(PipeFriction::HazenWilliams { c, form }),
            FrictionModel::DarcyColebrook { roughness_m, .. } => {
                Ok(PipeFriction::Darcy { roughness_m })
            }
            FrictionModel::PowerLaw { .. } => Err(ExtractError::PowerLaw),
        }
    };

    let mut pipes = Vec::new();
    let mut roles = Vec::new();
    for pipe in network.pipes.values() {
        let valve_equiv_m = valve_extra.get(&pipe.id).copied();
        if is_ideal_connector(pipe) && valve_equiv_m.is_none() {
            continue;
        }
        let (Some(a), Some(b)) = (node_of(pipe.from), node_of(pipe.to)) else {
            continue;
        };
        let (length_m, equiv_m, d_m, c) =
            pipe_link_parameters(project, tables, opts, pipe, valve_equiv_m.unwrap_or(0.0))?;
        pipes.push(DeliveryPipe {
            a,
            b,
            length_m,
            hydraulic_length_m: length_m + equiv_m,
            d_m,
            friction: to_friction(law.model(c, pipe.roughness))?,
        });
        roles.push(Some(pipe.role));
    }

    // The valve: an inline valve is its node; an own-link valve is a short
    // pipe that carries its equivalent length.
    let plan = plans
        .iter()
        .find(|plan| plan.valve == valve.id)
        .ok_or(ExtractError::NoDryValve)?;
    let valve_node = match &plan.placement {
        ValvePlacement::OwnLink {
            from,
            to,
            loss_m,
            diameter_m,
            c,
        } => {
            let (Some(a), Some(b)) = (node_of(*from), node_of(*to)) else {
                return Err(ExtractError::NoDryValve);
            };
            pipes.push(DeliveryPipe {
                a,
                b,
                length_m: 0.0,
                hydraulic_length_m: *loss_m,
                d_m: *diameter_m,
                friction: to_friction(law.model(*c, None))?,
            });
            roles.push(None);
            // The end nearer the supply is the valve node.
            let root = node_of(supply.node).ok_or(ExtractError::Supplies(0))?;
            let depth = bfs_depth(nodes.len(), &pipes, root);
            if depth[a] <= depth[b] {
                a
            } else {
                b
            }
        }
        ValvePlacement::Inline { .. } | ValvePlacement::InlineCheck { .. } => valve
            .from
            .or(valve.to)
            .and_then(node_of)
            .ok_or(ExtractError::NoDryValve)?,
    };
    let root = node_of(supply.node).ok_or(ExtractError::Supplies(0))?;

    let water = match opts
        .friction_method
        .unwrap_or(project.header.friction_method)
    {
        FrictionMethod::DarcyWeisbach => WaterSpec {
            density_kg_m3: project.header.fluid_density.kg_m3(),
            kinematic_viscosity_m2_s: project.header.fluid_viscosity.m2_s(),
        },
        _ => WaterSpec::default(),
    };
    let supply_spec = match &supply.kind {
        SupplyKind::FixedPressure(p) => DeliverySupply::Fixed { p_pa: p.pa() },
        SupplyKind::Curve(points) => {
            let mut curve: Vec<(f64, f64)> = points
                .iter()
                .map(|point| (point.flow.m3_s(), point.pressure.pa()))
                .collect();
            curve.sort_by(|a, b| a.0.total_cmp(&b.0));
            DeliverySupply::Curve(curve)
        }
        SupplyKind::Tank { level_m } => DeliverySupply::Fixed {
            p_pa: water.density_kg_m3 * G_M_S2 * level_m.m(),
        },
    };

    // Open heads.
    let heads_by_node: Vec<(usize, EmitterId, f64)> = network
        .emitters
        .values()
        .filter(|emitter| matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle))
        .filter_map(|emitter| {
            let k = emitter.k_factor.l_min_bar();
            (k.is_finite() && k > 0.0)
                .then(|| node_of(emitter.node).map(|n| (n, emitter.id, k)))
                .flatten()
        })
        .collect();
    let chosen = choose_open_heads(
        nodes.len(),
        &pipes,
        &roles,
        root,
        valve_node,
        &heads_by_node,
        &settings.open_heads,
    )?;
    if chosen.is_empty() {
        return Err(ExtractError::NoHeads);
    }
    let open_heads = chosen
        .iter()
        .map(|&(node, _, k)| OpenHead {
            node,
            k_l_min_bar: k,
        })
        .collect();
    let open_emitters = chosen.iter().map(|&(_, id, _)| id).collect();

    Ok(ProjectDelivery {
        input: DeliveryInput {
            nodes,
            pipes,
            root,
            valve_node,
            open_heads,
            supply: supply_spec,
            gas: settings.gas,
            trip: settings.trip,
            water,
            p_atm_pa: P_ATM_PA,
            g_m_s2: G_M_S2,
            numerics: settings.numerics,
        },
        node_ids,
        open_emitters,
    })
}

fn adjacency(nodes: usize, pipes: &[DeliveryPipe]) -> Vec<Vec<(usize, usize)>> {
    let mut adj = vec![Vec::new(); nodes];
    for (e, pipe) in pipes.iter().enumerate() {
        adj[pipe.a].push((e, pipe.b));
        adj[pipe.b].push((e, pipe.a));
    }
    adj
}

fn bfs_depth(nodes: usize, pipes: &[DeliveryPipe], root: usize) -> Vec<usize> {
    let adj = adjacency(nodes, pipes);
    let mut depth = vec![usize::MAX; nodes];
    depth[root] = 0;
    let mut queue = VecDeque::from([root]);
    while let Some(n) = queue.pop_front() {
        for &(_, m) in &adj[n] {
            if depth[m] == usize::MAX {
                depth[m] = depth[n] + 1;
                queue.push_back(m);
            }
        }
    }
    depth
}

/// The initially open heads per NFPA 13 §8.2.4.4 / FM DS 2-0 Fig. 2.3.4.1.5:
/// the most remote head (longest pipe path from the valve); for two heads the
/// next one on the same branch line; for four, two more on the adjacent branch
/// line (the line whose tee on the main is nearest along the pipes).
///
/// A branch line is the set of heads whose path to the valve leaves the
/// branch-line pipes (role `Strangrohr` and drops/risers) at the same main
/// node. Without roles every head is its own line, and the most remote heads
/// are taken in order of distance.
fn choose_open_heads(
    node_count: usize,
    pipes: &[DeliveryPipe],
    roles: &[Option<PipeRole>],
    root: usize,
    valve: usize,
    heads: &[(usize, EmitterId, f64)],
    open: &OpenHeads,
) -> Result<Vec<(usize, EmitterId, f64)>, ExtractError> {
    let adj = adjacency(node_count, pipes);
    // Tree from the root: parent pipe and path length.
    let mut parent: Vec<Option<(usize, usize)>> = vec![None; node_count];
    let mut dist = vec![f64::NAN; node_count];
    let mut seen = vec![false; node_count];
    seen[root] = true;
    dist[root] = 0.0;
    let mut queue = VecDeque::from([root]);
    while let Some(n) = queue.pop_front() {
        for &(e, m) in &adj[n] {
            if !seen[m] {
                seen[m] = true;
                parent[m] = Some((e, n));
                dist[m] = dist[n] + pipes[e].length_m;
                queue.push_back(m);
            }
        }
    }
    let downstream = |mut n: usize| {
        while let Some((_, up)) = parent[n] {
            if up == valve {
                return true;
            }
            n = up;
        }
        false
    };
    let branch_like = |role: Option<PipeRole>| {
        matches!(
            role,
            Some(PipeRole::Strangrohr) | Some(PipeRole::FallSteigrohr) | Some(PipeRole::Other(_))
        )
    };
    let any_main = roles.iter().any(|role| {
        matches!(
            role,
            Some(PipeRole::Verteilerleitung) | Some(PipeRole::Hauptverteilerleitung)
        )
    });
    // Attachment node of a head's branch line on the main.
    let attach = |head: usize| -> usize {
        if !any_main {
            return head;
        }
        let mut n = head;
        while let Some((e, up)) = parent[n] {
            if !branch_like(roles[e]) || up == valve {
                return up;
            }
            n = up;
        }
        n
    };
    let mut candidates: Vec<(usize, EmitterId, f64)> = heads
        .iter()
        .copied()
        .filter(|&(node, _, _)| seen[node] && downstream(node))
        .collect();
    // Most remote first; ties by id for determinism.
    candidates.sort_by(|a, b| dist[b.0].total_cmp(&dist[a.0]).then(a.1.cmp(&b.1)));
    let count = match open {
        OpenHeads::Remote(count) => (*count).max(1),
        OpenHeads::Selected(ids) => {
            let wanted: BTreeSet<EmitterId> = ids.iter().copied().collect();
            let chosen: Vec<_> = candidates
                .iter()
                .copied()
                .filter(|head| wanted.contains(&head.1))
                .collect();
            let missing = wanted.len() - chosen.len();
            if missing > 0 {
                return Err(ExtractError::SelectedNotDownstream(missing));
            }
            return Ok(chosen);
        }
    };
    let Some(&first) = candidates.first() else {
        return Ok(Vec::new());
    };
    let mut chosen = vec![first];
    let mut used: BTreeSet<EmitterId> = BTreeSet::from([first.1]);
    let line = attach(first.0);
    let take_from = |line_node: usize,
                     n: usize,
                     chosen: &mut Vec<(usize, EmitterId, f64)>,
                     used: &mut BTreeSet<EmitterId>| {
        for &head in &candidates {
            if chosen.len() >= n {
                break;
            }
            if !used.contains(&head.1) && attach(head.0) == line_node {
                used.insert(head.1);
                chosen.push(head);
            }
        }
    };
    take_from(line, count.min(2), &mut chosen, &mut used);
    if count > 2 {
        // The adjacent line: the other attachment node nearest to `line` along the pipes.
        let tree_distance = |a: usize, b: usize| -> f64 {
            let mut ancestors = BTreeMap::new();
            let mut n = a;
            ancestors.insert(n, 0.0);
            while let Some((e, up)) = parent[n] {
                let d = ancestors[&n] + pipes[e].length_m;
                ancestors.insert(up, d);
                n = up;
            }
            let mut n = b;
            let mut d = 0.0;
            loop {
                if let Some(da) = ancestors.get(&n) {
                    return da + d;
                }
                let Some((e, up)) = parent[n] else {
                    return f64::INFINITY;
                };
                d += pipes[e].length_m;
                n = up;
            }
        };
        let mut lines: Vec<usize> = candidates
            .iter()
            .map(|head| attach(head.0))
            .filter(|&node| node != line)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        lines.sort_by(|&a, &b| tree_distance(line, a).total_cmp(&tree_distance(line, b)));
        if let Some(&next) = lines.first() {
            let target = (chosen.len() + 2).min(count);
            take_from(next, target, &mut chosen, &mut used);
        }
    }
    // Fill up with the most remote remaining heads.
    for &head in &candidates {
        if chosen.len() >= count {
            break;
        }
        if used.insert(head.1) {
            chosen.push(head);
        }
    }
    Ok(chosen)
}
