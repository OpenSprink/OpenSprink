//! The transient simulation behind [`super::simulate`].
//!
//! State vector `y = [Q_e … | l_e … | m_r …]`: flow of every pipe (m³/s),
//! wetted length of every pipe (m), gas mass of every gas region (kg). Pipe
//! statuses (wet / front / dry), wet nodes and the region map change only at
//! events, between integration steps.

use super::gas::{effective_area_m2, k_si, orifice_mass_flow_kg_s};
use super::{
    DeliveryError, DeliveryInput, DeliveryResult, DeliverySample, HeadArrival, Outcome,
    PipeFriction, TripCriterion,
};
use spri_hydraulics::laws::{colebrook_friction_factor, hw_loss_si};

/// Length of the virtual stub that carries an open head's orifice, m.
const STUB_LENGTH_M: f64 = 0.02;
/// Smallest stub diameter, m (DN15 bore).
const STUB_MIN_D_M: f64 = 0.015;
/// Shortest pipe the simulation accepts, m (shorter pipes are lengthened).
const MIN_PIPE_LENGTH_M: f64 = 1.0e-3;
/// Laminar/turbulent switch of the Darcy friction factor.
const RE_LAMINAR: f64 = 2350.0;
/// Attempts to land a step on an event before accepting the closest one.
const MAX_EVENT_ATTEMPTS: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Wet,
    Front,
    Dry,
}

/// Oriented network (supply → heads), with one virtual stub per open head.
struct Net {
    pa: Vec<usize>,
    ch: Vec<usize>,
    len: Vec<f64>,
    hyd_ratio: Vec<f64>,
    area: Vec<f64>,
    d: Vec<f64>,
    friction: Vec<PipeFriction>,
    z: Vec<f64>,
    children: Vec<Vec<usize>>,
    parent_pipe: Vec<Option<usize>>,
    /// Reachable nodes in breadth-first order from the root.
    order: Vec<usize>,
    /// Head index of a virtual orifice node.
    orifice_of_node: Vec<Option<usize>>,
    head_node: Vec<usize>,
    head_stub: Vec<usize>,
    head_k_si: Vec<f64>,
    head_area: Vec<f64>,
    /// Pipe lies beyond the valve (stubs included).
    downstream: Vec<bool>,
    is_stub: Vec<bool>,
    valve_pipe: usize,
}

#[derive(Debug, Clone, Copy)]
struct Region {
    n: f64,
    k: f64,
}

#[derive(Default)]
struct Scratch {
    vol: Vec<f64>,
    p_abs: Vec<f64>,
    t_k: Vec<f64>,
    c: Vec<f64>,
    r: Vec<f64>,
    pb: Vec<f64>,
    boundary: Vec<bool>,
    a: Vec<f64>,
    b: Vec<f64>,
    p_node: Vec<f64>,
}

struct Sim<'a> {
    input: &'a DeliveryInput,
    net: Net,
    status: Vec<Status>,
    blocked: Vec<bool>,
    node_wet: Vec<bool>,
    region_of: Vec<usize>,
    regions: Vec<Region>,
    valve_open: bool,
    /// Turbulent Darcy factor per pipe, refreshed at every step start.
    turb_f: Vec<f64>,
    head_time: Vec<Option<f64>>,
    node_time: Vec<Option<f64>>,
}

/// Runs the delivery-time simulation.
pub fn simulate(input: &DeliveryInput) -> Result<DeliveryResult, DeliveryError> {
    validate(input)?;
    let net = build_net(input)?;
    let trip_pa = input.trip_pressure_pa();
    if input.gas.initial_pressure_pa <= trip_pa {
        return Err(DeliveryError::AirBelowTrip {
            initial_pa: input.gas.initial_pressure_pa,
            trip_pa,
        });
    }
    let dry_volume_m3 = (0..net.pa.len())
        .filter(|&e| net.downstream[e] && !net.is_stub[e])
        .map(|e| net.area[e] * net.len[e])
        .sum();

    let mut sim = Sim::new(input, net);
    let mut y = sim.initial_state();
    let mut sc = Scratch::default();
    let num = input.numerics;
    // Accelerator: a fixed opening time, or a pressure to fall to first
    // (`arm_pa`, Pa gauge) and then a delay.
    let mut accel: Option<f64> = None;
    let mut arm: Option<(f64, f64)> = None;
    match input.trip.accelerator {
        Some(super::Accelerator::Time { trip_s }) if trip_s.is_finite() && trip_s >= 0.0 => {
            accel = Some(trip_s)
        }
        Some(super::Accelerator::PressureDrop { drop_pa, delay_s })
            if drop_pa.is_finite() && drop_pa > 0.0 && delay_s.is_finite() && delay_s >= 0.0 =>
        {
            arm = Some((input.gas.initial_pressure_pa - drop_pa, delay_s))
        }
        _ => {}
    }

    let mut t = 0.0_f64;
    let mut dt = 1.0e-4_f64.min(num.max_step_s);
    let mut steps = 0usize;
    let mut trip_s: Option<f64> = None;
    let mut tripped_by_accelerator = false;
    let mut samples = Vec::new();
    let mut next_sample = 0.0_f64;

    if accel == Some(0.0) {
        sim.open_valve(&mut y);
        trip_s = Some(0.0);
        tripped_by_accelerator = true;
    }

    let outcome = loop {
        if t >= next_sample - 1e-12 {
            samples.push(sim.sample(t, &y, &mut sc));
            next_sample += num.sample_interval_s;
        }
        if sim.head_time.iter().all(Option::is_some) {
            break Outcome::Reached;
        }
        if t >= num.max_time_s {
            break Outcome::TimeLimit;
        }
        sim.refresh_friction(&y);

        let mut cap = num.max_step_s.min(num.max_time_s - t);
        if !sim.valve_open {
            if let Some(ta) = accel {
                cap = cap.min(ta - t);
            }
        }
        let mut h = dt.min(cap).max(1.0e-12);
        let mut accepted = None;
        for _ in 0..1000 {
            let (y_new, err) = sim.dopri_step(&y, h, &mut sc);
            if err.is_nan() || err > 1.0 {
                let factor = if err.is_finite() {
                    (0.9 * err.powf(-0.2)).clamp(0.1, 0.9)
                } else {
                    0.1
                };
                h *= factor;
                continue;
            }
            accepted = Some((y_new, err));
            break;
        }
        let (mut y_new, err) = accepted.expect("step size control failed to converge");
        let suggested = h * (0.9 * err.max(1e-10).powf(-0.2)).min(5.0);

        // Land on events: front arrivals and the trip pressure.
        let mut attempts = 0;
        loop {
            let target_pa = arm.map_or(trip_pa, |(arm_pa, _)| arm_pa.max(trip_pa));
            let theta = sim.event_fraction(&y, &y_new, target_pa, &mut sc);
            if theta >= 1.0 || attempts >= MAX_EVENT_ATTEMPTS {
                break;
            }
            attempts += 1;
            h *= theta.max(1.0e-6);
            y_new = sim.dopri_step(&y, h, &mut sc).0;
        }
        y = y_new;
        t += h;
        steps += 1;
        dt = suggested;

        // Valve trip.
        if !sim.valve_open {
            let gas_pa = sim.valve_gas_gauge_pa(&y, &mut sc);
            if let Some((arm_pa, delay_s)) = arm {
                if gas_pa <= arm_pa + trip_tol(arm_pa) {
                    accel = Some(t + delay_s);
                    arm = None;
                }
            }
            let gas_trip = gas_pa <= trip_pa + trip_tol(trip_pa);
            let accel_trip = accel.is_some_and(|ta| t >= ta - 1e-9);
            if gas_trip || accel_trip {
                tripped_by_accelerator = accel_trip && !gas_trip;
                trip_s = Some(t);
                sim.open_valve(&mut y);
            }
        } else {
            sim.handle_fronts(t, &mut y, &mut sc);
        }
    };

    let heads: Vec<HeadArrival> = sim
        .net
        .head_node
        .iter()
        .zip(&sim.head_time)
        .map(|(&node, time)| HeadArrival {
            node,
            first_water_s: *time,
        })
        .collect();
    let delivery_s = if outcome == Outcome::Reached {
        sim.head_time
            .iter()
            .map(|time| time.unwrap_or(f64::NAN))
            .reduce(f64::max)
    } else {
        None
    };
    let transit_s = match (delivery_s, trip_s) {
        (Some(d), Some(tr)) => Some(d - tr),
        _ => None,
    };
    Ok(DeliveryResult {
        dry_volume_m3,
        trip_pressure_pa: trip_pa,
        trip_s,
        tripped_by_accelerator,
        heads,
        delivery_s,
        transit_s,
        node_arrival_s: sim.node_time.clone(),
        outcome,
        samples,
        steps,
    })
}

fn trip_tol(trip_pa: f64) -> f64 {
    1.0e-7 * trip_pa.abs() + 1.0e-3
}

fn validate(input: &DeliveryInput) -> Result<(), DeliveryError> {
    let n = input.nodes.len();
    for node in [input.root, input.valve_node] {
        if node >= n {
            return Err(DeliveryError::BadNode { node });
        }
    }
    if input.open_heads.is_empty() {
        return Err(DeliveryError::NoOpenHead);
    }
    for head in &input.open_heads {
        if head.node >= n {
            return Err(DeliveryError::BadNode { node: head.node });
        }
        if !(head.k_l_min_bar.is_finite() && head.k_l_min_bar > 0.0) {
            return Err(DeliveryError::Invalid(
                "open head K-factor must be positive",
            ));
        }
    }
    for pipe in &input.pipes {
        for node in [pipe.a, pipe.b] {
            if node >= n {
                return Err(DeliveryError::BadNode { node });
            }
        }
        if !(pipe.d_m.is_finite() && pipe.d_m > 0.0) {
            return Err(DeliveryError::Invalid("pipe diameter must be positive"));
        }
        if !(pipe.length_m.is_finite() && pipe.length_m >= 0.0)
            || !(pipe.hydraulic_length_m.is_finite() && pipe.hydraulic_length_m >= 0.0)
        {
            return Err(DeliveryError::Invalid(
                "pipe length must be finite and not negative",
            ));
        }
    }
    if input.nodes.iter().any(|node| !node.z_m.is_finite()) {
        return Err(DeliveryError::Invalid("node elevation must be finite"));
    }
    let gas = &input.gas;
    if !(gas.initial_pressure_pa.is_finite()
        && gas.temperature_k > 0.0
        && gas.r_j_kg_k > 0.0
        && gas.gamma > 1.0
        && gas.n_vent >= 1.0
        && gas.n_pocket >= 1.0)
    {
        return Err(DeliveryError::Invalid("gas properties"));
    }
    if let TripCriterion::Ratio(ratio) = input.trip.criterion {
        if !(ratio.is_finite() && ratio > 0.0) {
            return Err(DeliveryError::Invalid(
                "differential ratio must be positive",
            ));
        }
    }
    let num = &input.numerics;
    if !(num.rel_tol > 0.0
        && num.max_time_s > 0.0
        && num.sample_interval_s > 0.0
        && num.front_start_m > 0.0
        && num.event_tol_m > 0.0
        && num.max_step_s > 0.0)
    {
        return Err(DeliveryError::Invalid(
            "numerical settings must be positive",
        ));
    }
    if !(input.water.density_kg_m3 > 0.0 && input.water.kinematic_viscosity_m2_s > 0.0) {
        return Err(DeliveryError::Invalid("water properties"));
    }
    if !(input.p_atm_pa > 0.0 && input.g_m_s2.is_finite()) {
        return Err(DeliveryError::Invalid("ambient pressure / gravity"));
    }
    Ok(())
}

fn build_net(input: &DeliveryInput) -> Result<Net, DeliveryError> {
    let n_in = input.nodes.len();
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); n_in];
    for (e, pipe) in input.pipes.iter().enumerate() {
        adjacency[pipe.a].push(e);
        if pipe.b != pipe.a {
            adjacency[pipe.b].push(e);
        }
    }
    // Orient by breadth-first search from the root.
    let mut pa = vec![usize::MAX; input.pipes.len()];
    let mut ch = vec![usize::MAX; input.pipes.len()];
    let mut seen = vec![false; n_in];
    let mut order = vec![input.root];
    seen[input.root] = true;
    let mut i = 0;
    while i < order.len() {
        let node = order[i];
        i += 1;
        for &e in &adjacency[node] {
            if pa[e] != usize::MAX {
                continue;
            }
            let pipe = &input.pipes[e];
            let other = if pipe.a == node { pipe.b } else { pipe.a };
            if seen[other] {
                return Err(DeliveryError::Loop { pipe: e });
            }
            seen[other] = true;
            pa[e] = node;
            ch[e] = other;
            order.push(other);
        }
    }
    if !seen[input.valve_node] {
        return Err(DeliveryError::ValveUnreachable);
    }

    let mut net = Net {
        pa: Vec::new(),
        ch: Vec::new(),
        len: Vec::new(),
        hyd_ratio: Vec::new(),
        area: Vec::new(),
        d: Vec::new(),
        friction: Vec::new(),
        z: input.nodes.iter().map(|node| node.z_m).collect(),
        children: vec![Vec::new(); n_in],
        parent_pipe: vec![None; n_in],
        order,
        orifice_of_node: vec![None; n_in],
        head_node: Vec::new(),
        head_stub: Vec::new(),
        head_k_si: Vec::new(),
        head_area: Vec::new(),
        downstream: Vec::new(),
        is_stub: Vec::new(),
        valve_pipe: usize::MAX,
    };
    // Reachable pipes only; ids are re-numbered.
    for (e, pipe) in input.pipes.iter().enumerate() {
        if pa[e] == usize::MAX {
            continue;
        }
        let length = pipe.length_m.max(MIN_PIPE_LENGTH_M);
        // Friction acts over the hydraulic length; a pipe shorter than the
        // minimum keeps its full hydraulic length (e.g. an own-link valve).
        let ratio = pipe.hydraulic_length_m.max(pipe.length_m) / length;
        push_pipe(
            &mut net,
            pa[e],
            ch[e],
            length,
            ratio,
            pipe.d_m,
            pipe.friction,
            false,
        );
    }

    // Downstream flags: the valve's subtree.
    let mut node_down = vec![false; n_in];
    for &node in &net.order {
        if let Some(parent) = net.parent_pipe[node] {
            let up = net.pa[parent];
            node_down[node] = node_down[up] || up == input.valve_node;
        }
    }
    for e in 0..net.pa.len() {
        net.downstream[e] = node_down[net.ch[e]];
    }
    match net.children[input.valve_node].as_slice() {
        [single] => net.valve_pipe = *single,
        _ => {
            return Err(DeliveryError::Invalid(
                "the dry valve node must have exactly one downstream pipe",
            ))
        }
    }

    // Virtual head stubs.
    let rho = input.water.density_kg_m3;
    for head in &input.open_heads {
        if !node_down[head.node] {
            return Err(DeliveryError::HeadNotDownstream { node: head.node });
        }
        let area = effective_area_m2(head.k_l_min_bar, rho);
        let d = STUB_MIN_D_M.max(1.5 * (4.0 * area / std::f64::consts::PI).sqrt());
        let orifice = net.z.len();
        net.z.push(net.z[head.node]);
        net.children.push(Vec::new());
        net.parent_pipe.push(None);
        net.orifice_of_node.push(Some(net.head_node.len()));
        net.order.push(orifice);
        let stub = push_pipe(
            &mut net,
            head.node,
            orifice,
            STUB_LENGTH_M,
            1.0,
            d,
            PipeFriction::None,
            true,
        );
        net.downstream[stub] = true;
        net.head_node.push(head.node);
        net.head_stub.push(stub);
        net.head_k_si.push(k_si(head.k_l_min_bar));
        net.head_area.push(area);
    }
    Ok(net)
}

#[allow(clippy::too_many_arguments)]
fn push_pipe(
    net: &mut Net,
    pa: usize,
    ch: usize,
    length: f64,
    hyd_ratio: f64,
    d: f64,
    friction: PipeFriction,
    stub: bool,
) -> usize {
    let e = net.pa.len();
    net.pa.push(pa);
    net.ch.push(ch);
    net.len.push(length);
    net.hyd_ratio.push(hyd_ratio);
    net.area.push(std::f64::consts::PI / 4.0 * d * d);
    net.d.push(d);
    net.friction.push(friction);
    net.children[pa].push(e);
    net.parent_pipe[ch] = Some(e);
    net.downstream.push(false);
    net.is_stub.push(stub);
    e
}

impl<'a> Sim<'a> {
    fn new(input: &'a DeliveryInput, net: Net) -> Self {
        let pipes = net.pa.len();
        let nodes = net.z.len();
        let mut node_wet = vec![true; nodes];
        let mut status = vec![Status::Wet; pipes];
        for e in 0..pipes {
            if net.downstream[e] {
                status[e] = Status::Dry;
                node_wet[net.ch[e]] = false;
            }
        }
        let heads = net.head_node.len();
        Sim {
            input,
            net,
            status,
            blocked: vec![false; pipes],
            node_wet,
            region_of: vec![usize::MAX; pipes],
            regions: Vec::new(),
            valve_open: false,
            turb_f: vec![0.02; pipes],
            head_time: vec![None; heads],
            node_time: vec![None; input.nodes.len()],
        }
    }

    fn pipes(&self) -> usize {
        self.net.pa.len()
    }

    fn initial_state(&mut self) -> Vec<f64> {
        let e_count = self.pipes();
        let mut y = vec![0.0; 2 * e_count];
        for e in 0..e_count {
            y[e_count + e] = if self.status[e] == Status::Wet {
                self.net.len[e]
            } else {
                0.0
            };
        }
        // Initial gas: every component at the initial pressure.
        let gas = self.input.gas;
        let p0 = gas.initial_pressure_pa + self.input.p_atm_pa;
        let rho0 = p0 / (gas.r_j_kg_k * gas.temperature_k);
        let components = self.components();
        self.regions.clear();
        let mut masses = Vec::new();
        for pipes in components {
            let vol: f64 = pipes.iter().map(|&e| self.dry_volume(e, &y)).sum();
            let vents = pipes.iter().any(|&e| self.net.is_stub[e]);
            let n = if vents { gas.n_vent } else { gas.n_pocket };
            let index = self.regions.len();
            self.regions.push(Region {
                n,
                k: p0 / rho0.powf(n),
            });
            masses.push(rho0 * vol);
            for e in pipes {
                self.region_of[e] = index;
            }
        }
        y.extend(masses);
        y
    }

    fn dry_volume(&self, e: usize, y: &[f64]) -> f64 {
        let l = y[self.pipes() + e];
        self.net.area[e] * (self.net.len[e] - l).max(0.0)
    }

    /// Connected components of the dry space (pipes that are not wet).
    fn components(&self) -> Vec<Vec<usize>> {
        let e_count = self.pipes();
        let mut parent: Vec<usize> = (0..e_count).collect();
        fn find(parent: &mut [usize], mut x: usize) -> usize {
            while parent[x] != x {
                parent[x] = parent[parent[x]];
                x = parent[x];
            }
            x
        }
        let dry = |e: usize| self.status[e] != Status::Wet;
        for node in 0..self.net.z.len() {
            if self.node_wet[node] {
                continue;
            }
            let mut incident: Vec<usize> = self.net.children[node]
                .iter()
                .copied()
                .filter(|&e| dry(e))
                .collect();
            if let Some(p) = self.net.parent_pipe[node] {
                if dry(p) {
                    incident.push(p);
                }
            }
            if let Some((&first, rest)) = incident.split_first() {
                for &e in rest {
                    let (ra, rb) = (find(&mut parent, first), find(&mut parent, e));
                    if ra != rb {
                        parent[rb] = ra;
                    }
                }
            }
        }
        let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
        for e in 0..e_count {
            if dry(e) {
                let root = find(&mut parent, e);
                groups.entry(root).or_default().push(e);
            }
        }
        groups.into_values().collect()
    }

    /// Rebuilds the gas regions after a topology change (regions only split).
    fn rebuild_regions(&mut self, y: &mut Vec<f64>, sc: &mut Scratch) {
        let e_count = self.pipes();
        self.gas_state(y, sc);
        let old_vol = sc.vol.clone();
        let old_p = sc.p_abs.clone();
        let old_mass: Vec<f64> = y[2 * e_count..].to_vec();
        let gas = self.input.gas;
        let components = self.components();
        let mut regions = Vec::new();
        let mut masses = Vec::new();
        let mut region_of = vec![usize::MAX; e_count];
        for pipes in components {
            let old = self.region_of[pipes[0]];
            let vol: f64 = pipes.iter().map(|&e| self.dry_volume(e, y)).sum();
            if vol <= 0.0 || old == usize::MAX {
                continue;
            }
            let mass = if old_vol[old] > 0.0 {
                old_mass[old] * vol / old_vol[old]
            } else {
                0.0
            };
            let vents = pipes
                .iter()
                .any(|&e| self.net.is_stub[e] && self.status[e] != Status::Wet);
            let n = if vents { gas.n_vent } else { gas.n_pocket };
            let rho = mass / vol;
            let index = regions.len();
            regions.push(Region {
                n,
                k: if rho > 0.0 {
                    old_p[old] / rho.powf(n)
                } else {
                    0.0
                },
            });
            masses.push(mass);
            for e in pipes {
                region_of[e] = index;
            }
        }
        self.regions = regions;
        self.region_of = region_of;
        y.truncate(2 * e_count);
        y.extend(masses);
    }

    /// Volume, absolute pressure and temperature of every gas region.
    fn gas_state(&self, y: &[f64], sc: &mut Scratch) {
        let e_count = self.pipes();
        let r_count = self.regions.len();
        sc.vol.clear();
        sc.vol.resize(r_count, 0.0);
        for e in 0..e_count {
            let r = self.region_of[e];
            if r != usize::MAX && self.status[e] != Status::Wet {
                sc.vol[r] += self.dry_volume(e, y);
            }
        }
        sc.p_abs.clear();
        sc.t_k.clear();
        let gas = self.input.gas;
        for (r, region) in self.regions.iter().enumerate() {
            let vol = sc.vol[r].max(1.0e-15);
            let mass = y[2 * e_count + r].max(0.0);
            let rho = mass / vol;
            let p = region.k * rho.powf(region.n);
            sc.p_abs.push(p);
            sc.t_k.push(if rho > 0.0 {
                p / (rho * gas.r_j_kg_k)
            } else {
                gas.temperature_k
            });
        }
    }

    fn active(&self, e: usize) -> bool {
        self.status[e] != Status::Dry && !self.blocked[e]
    }

    fn refresh_friction(&mut self, y: &[f64]) {
        let nu = self.input.water.kinematic_viscosity_m2_s;
        for (e, &q) in y.iter().enumerate().take(self.pipes()) {
            if let PipeFriction::Darcy { roughness_m } = self.net.friction[e] {
                let v = (q / self.net.area[e]).abs();
                let re = (v * self.net.d[e] / nu).max(RE_LAMINAR);
                let d_over_e = if roughness_m > 0.0 {
                    self.net.d[e] / roughness_m
                } else {
                    f64::INFINITY
                };
                self.turb_f[e] = colebrook_friction_factor(re, d_over_e);
            }
        }
    }

    /// Friction pressure loss (Pa, signed with the flow) over a wetted length.
    fn friction_pa(&self, e: usize, q: f64, wetted_m: f64) -> f64 {
        if q == 0.0 {
            return 0.0;
        }
        let lf = wetted_m * self.net.hyd_ratio[e];
        let d = self.net.d[e];
        match self.net.friction[e] {
            PipeFriction::None => 0.0,
            PipeFriction::HazenWilliams { c, form } => {
                hw_loss_si(lf, q.abs(), c, d, form).copysign(q)
            }
            PipeFriction::Darcy { .. } => {
                let rho = self.input.water.density_kg_m3;
                let nu = self.input.water.kinematic_viscosity_m2_s;
                let v = q / self.net.area[e];
                let re = v.abs() * d / nu;
                if re <= RE_LAMINAR {
                    32.0 * rho * nu * lf * v / (d * d)
                } else {
                    self.turb_f[e] * lf / d * rho * v * v.abs() / 2.0
                }
            }
        }
    }

    /// Right-hand side `dy/dt`.
    fn rhs(&self, y: &[f64], dy: &mut [f64], sc: &mut Scratch) {
        let e_count = self.pipes();
        dy.iter_mut().for_each(|v| *v = 0.0);
        self.gas_state(y, sc);
        let input = self.input;
        let gas = input.gas;

        // Gas venting through dry open heads.
        for (h, &stub) in self.net.head_stub.iter().enumerate() {
            if self.status[stub] == Status::Wet {
                continue;
            }
            let r = self.region_of[stub];
            if r == usize::MAX {
                continue;
            }
            let mdot = orifice_mass_flow_kg_s(
                sc.p_abs[r],
                sc.t_k[r],
                input.p_atm_pa,
                self.net.head_area[h],
                gas.gamma,
                gas.r_j_kg_k,
            );
            dy[2 * e_count + r] -= mdot;
        }
        if !self.valve_open {
            return;
        }

        let rho = input.water.density_kg_m3;
        let g = input.g_m_s2;
        let floor = 0.25 * input.numerics.front_start_m;
        sc.c.clear();
        sc.c.resize(e_count, 0.0);
        sc.r.clear();
        sc.r.resize(e_count, 0.0);
        sc.pb.clear();
        sc.pb.resize(e_count, 0.0);
        sc.boundary.clear();
        sc.boundary.resize(e_count, false);
        for e in 0..e_count {
            if !self.active(e) {
                continue;
            }
            let len = self.net.len[e];
            let q = y[e];
            let area = self.net.area[e];
            let v = q / area;
            let (wetted, z_end) = match self.status[e] {
                Status::Front => {
                    let l = y[e_count + e].clamp(floor.min(len), len);
                    let z_pa = self.net.z[self.net.pa[e]];
                    let z_ch = self.net.z[self.net.ch[e]];
                    (l, z_pa + (z_ch - z_pa) * l / len)
                }
                _ => (len, self.net.z[self.net.ch[e]]),
            };
            sc.c[e] = area / (rho * wetted);
            sc.r[e] =
                rho * g * (self.net.z[self.net.pa[e]] - z_end) - self.friction_pa(e, q, wetted);
            match self.status[e] {
                Status::Front => {
                    let r = self.region_of[e];
                    sc.pb[e] = sc.p_abs[r] - input.p_atm_pa + 0.5 * rho * v * v.abs();
                    sc.boundary[e] = true;
                }
                Status::Wet if self.net.is_stub[e] => {
                    let h =
                        self.net.orifice_of_node[self.net.ch[e]].expect("stub ends at an orifice");
                    let k = self.net.head_k_si[h];
                    let p_orifice = if q > 0.0 { (q / k).powi(2) } else { 0.0 };
                    sc.pb[e] = p_orifice + 0.5 * rho * v * v.abs();
                    sc.boundary[e] = true;
                }
                _ => {}
            }
        }
        let root = input.root;
        let q_root: f64 = self.net.children[root]
            .iter()
            .filter(|&&e| self.active(e))
            .map(|&e| y[e])
            .sum();
        let p_root = input.supply.pressure_pa(q_root);
        self.eliminate(sc, None, y);
        let dq = self.back_substitute(sc, p_root);
        for e in 0..e_count {
            if self.active(e) {
                dy[e] = dq[e];
                if self.status[e] == Status::Front {
                    dy[e_count + e] = y[e] / self.net.area[e];
                }
            }
        }
    }

    /// Leaf-to-root elimination: for every internal wet node `j`,
    /// `inflow_j = a_j·P_j + b_j`. With `sources`, `b_j` includes
    /// `−(q_parent − Σ q_children)` (continuity projection).
    fn eliminate(&self, sc: &mut Scratch, sources: Option<()>, y: &[f64]) {
        let nodes = self.net.z.len();
        sc.a.clear();
        sc.a.resize(nodes, 0.0);
        sc.b.clear();
        sc.b.resize(nodes, 0.0);
        for &j in self.net.order.iter().rev() {
            if !self.internal(j) || j == self.input.root {
                continue;
            }
            let mut a = 0.0;
            let mut b = 0.0;
            if sources.is_some() {
                let parent =
                    self.net.parent_pipe[j]
                        .map_or(0.0, |p| if self.active(p) { y[p] } else { 0.0 });
                let out: f64 = self.net.children[j]
                    .iter()
                    .filter(|&&e| self.active(e))
                    .map(|&e| y[e])
                    .sum();
                b -= parent - out;
            }
            for &e in &self.net.children[j] {
                if !self.active(e) {
                    continue;
                }
                let c = sc.c[e];
                if sc.boundary[e] {
                    a += c;
                    b += c * (sc.r[e] - sc.pb[e]);
                } else {
                    let k = self.net.ch[e];
                    let den = c + sc.a[k];
                    a += sc.a[k] * c / den;
                    b += c * (sc.a[k] * sc.r[e] + sc.b[k]) / den;
                }
            }
            sc.a[j] = a;
            sc.b[j] = b;
        }
    }

    /// Root-to-leaf pass: node pressures and `dQ/dt` of every active pipe.
    fn back_substitute(&self, sc: &mut Scratch, p_root: f64) -> Vec<f64> {
        let mut dq = vec![0.0; self.pipes()];
        sc.p_node.clear();
        sc.p_node.resize(self.net.z.len(), 0.0);
        sc.p_node[self.input.root] = p_root;
        for &j in &self.net.order {
            if !self.internal(j) {
                continue;
            }
            let pj = sc.p_node[j];
            for &e in &self.net.children[j] {
                if !self.active(e) {
                    continue;
                }
                let c = sc.c[e];
                if sc.boundary[e] {
                    dq[e] = c * (pj - sc.pb[e] + sc.r[e]);
                } else {
                    let k = self.net.ch[e];
                    let pk = (c * (pj + sc.r[e]) - sc.b[k]) / (c + sc.a[k]);
                    sc.p_node[k] = pk;
                    dq[e] = c * (pj - pk + sc.r[e]);
                }
            }
        }
        dq
    }

    /// A wet node that is not an orifice (orifices are boundaries).
    fn internal(&self, node: usize) -> bool {
        self.node_wet[node] && self.net.orifice_of_node[node].is_none()
    }

    /// Minimum-energy correction of the flows so continuity holds exactly at
    /// every wet junction (after topology changes, and against drift).
    fn project(&self, y: &mut [f64], sc: &mut Scratch) {
        let e_count = self.pipes();
        let rho = self.input.water.density_kg_m3;
        let floor = 0.25 * self.input.numerics.front_start_m;
        sc.c.clear();
        sc.c.resize(e_count, 0.0);
        sc.r.clear();
        sc.r.resize(e_count, 0.0);
        sc.pb.clear();
        sc.pb.resize(e_count, 0.0);
        sc.boundary.clear();
        sc.boundary.resize(e_count, false);
        for e in 0..e_count {
            if !self.active(e) {
                continue;
            }
            let len = self.net.len[e];
            let wetted = if self.status[e] == Status::Front {
                y[e_count + e].clamp(floor.min(len), len)
            } else {
                len
            };
            sc.c[e] = self.net.area[e] / (rho * wetted);
            sc.boundary[e] = self.status[e] == Status::Front || self.net.is_stub[e];
        }
        self.eliminate(sc, Some(()), y);
        let dq = self.back_substitute(sc, 0.0);
        for e in 0..e_count {
            if self.active(e) {
                y[e] += dq[e];
            }
        }
    }

    /// One Dormand–Prince 5(4) step; returns the new state and the scaled error.
    fn dopri_step(&self, y: &[f64], h: f64, sc: &mut Scratch) -> (Vec<f64>, f64) {
        const C: [[f64; 6]; 6] = [
            [1.0 / 5.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            [3.0 / 40.0, 9.0 / 40.0, 0.0, 0.0, 0.0, 0.0],
            [44.0 / 45.0, -56.0 / 15.0, 32.0 / 9.0, 0.0, 0.0, 0.0],
            [
                19372.0 / 6561.0,
                -25360.0 / 2187.0,
                64448.0 / 6561.0,
                -212.0 / 729.0,
                0.0,
                0.0,
            ],
            [
                9017.0 / 3168.0,
                -355.0 / 33.0,
                46732.0 / 5247.0,
                49.0 / 176.0,
                -5103.0 / 18656.0,
                0.0,
            ],
            [
                35.0 / 384.0,
                0.0,
                500.0 / 1113.0,
                125.0 / 192.0,
                -2187.0 / 6784.0,
                11.0 / 84.0,
            ],
        ];
        const B5: [f64; 7] = [
            35.0 / 384.0,
            0.0,
            500.0 / 1113.0,
            125.0 / 192.0,
            -2187.0 / 6784.0,
            11.0 / 84.0,
            0.0,
        ];
        const B4: [f64; 7] = [
            5179.0 / 57600.0,
            0.0,
            7571.0 / 16695.0,
            393.0 / 640.0,
            -92097.0 / 339200.0,
            187.0 / 2100.0,
            1.0 / 40.0,
        ];
        let n = y.len();
        let mut k: Vec<Vec<f64>> = vec![vec![0.0; n]; 7];
        self.rhs(y, &mut k[0], sc);
        let mut stage = vec![0.0; n];
        for s in 1..7 {
            for i in 0..n {
                let mut acc = 0.0;
                for (j, kj) in k.iter().enumerate().take(s) {
                    acc += C[s - 1][j] * kj[i];
                }
                stage[i] = y[i] + h * acc;
            }
            let (_, rest) = k.split_at_mut(s);
            self.rhs(&stage, &mut rest[0], sc);
        }
        let mut y_new = vec![0.0; n];
        let e_count = self.pipes();
        let rtol = self.input.numerics.rel_tol;
        let mut err: f64 = 0.0;
        for i in 0..n {
            let mut hi = 0.0;
            let mut lo = 0.0;
            for s in 0..7 {
                hi += B5[s] * k[s][i];
                lo += B4[s] * k[s][i];
            }
            y_new[i] = y[i] + h * hi;
            let atol = if i < e_count {
                rtol * 1.0e-3
            } else if i < 2 * e_count {
                rtol
            } else {
                rtol * 1.0e-6
            };
            let scale = atol + rtol * y[i].abs().max(y_new[i].abs());
            err = err.max((h * (hi - lo)).abs() / scale);
        }
        (y_new, err)
    }

    /// Fraction of the step that lands on the first event (1 = no event inside).
    fn event_fraction(&self, y: &[f64], y_new: &[f64], trip_pa: f64, sc: &mut Scratch) -> f64 {
        let e_count = self.pipes();
        let mut theta: f64 = 1.0;
        if self.valve_open {
            let tol = self.input.numerics.event_tol_m;
            for e in 0..e_count {
                if self.status[e] != Status::Front || self.blocked[e] {
                    continue;
                }
                let len = self.net.len[e];
                let (l0, l1) = (y[e_count + e], y_new[e_count + e]);
                if l1 > len + tol && l1 > l0 {
                    theta = theta.min(((len - l0) / (l1 - l0)).max(0.0));
                }
            }
        } else {
            let p0 = self.valve_gas_gauge_pa(y, sc);
            let p1 = self.valve_gas_gauge_pa(y_new, sc);
            if p1 < trip_pa - trip_tol(trip_pa) && p0 > p1 {
                theta = theta.min(((p0 - trip_pa) / (p0 - p1)).max(0.0));
            }
        }
        theta
    }

    fn valve_gas_gauge_pa(&self, y: &[f64], sc: &mut Scratch) -> f64 {
        self.gas_state(y, sc);
        let r = self.region_of[self.net.valve_pipe];
        sc.p_abs[r] - self.input.p_atm_pa
    }

    fn open_valve(&mut self, y: &mut Vec<f64>) {
        self.valve_open = true;
        let e = self.net.valve_pipe;
        let start = self.input.numerics.front_start_m.min(0.5 * self.net.len[e]);
        self.status[e] = Status::Front;
        y[self.pipes() + e] = start;
        y[e] = 0.0;
        let mut sc = Scratch::default();
        self.rebuild_regions(y, &mut sc);
    }

    /// Front arrivals, retreating fronts, region split and projection.
    fn handle_fronts(&mut self, t: f64, y: &mut Vec<f64>, sc: &mut Scratch) {
        let e_count = self.pipes();
        let tol = self.input.numerics.event_tol_m;
        let start = self.input.numerics.front_start_m;
        let floor = 0.5 * start;
        let mut topology_changed = false;
        let mut arrivals = Vec::new();
        for e in 0..e_count {
            if self.status[e] == Status::Front && y[e_count + e] >= self.net.len[e] - tol {
                arrivals.push(e);
            }
        }
        for e in arrivals {
            self.status[e] = Status::Wet;
            self.blocked[e] = false;
            y[e_count + e] = self.net.len[e];
            let k = self.net.ch[e];
            self.node_wet[k] = true;
            topology_changed = true;
            if let Some(h) = self.net.orifice_of_node[k] {
                self.head_time[h].get_or_insert(t);
                continue;
            }
            if let Some(slot) = self.node_time.get_mut(k) {
                slot.get_or_insert(t);
            }
            for i in 0..self.net.children[k].len() {
                let c = self.net.children[k][i];
                if self.status[c] == Status::Dry {
                    self.status[c] = Status::Front;
                    y[e_count + c] = start.min(0.5 * self.net.len[c]);
                    y[c] = 0.0;
                }
            }
        }
        // Retreating fronts stop at the start length (no water leaves a junction).
        let mut flow_changed = false;
        for e in 0..e_count {
            if self.status[e] != Status::Front {
                continue;
            }
            let lim = floor.min(0.5 * self.net.len[e]);
            if y[e_count + e] < lim && y[e] < 0.0 {
                y[e_count + e] = lim;
                y[e] = 0.0;
                self.blocked[e] = true;
                flow_changed = true;
            }
        }
        if topology_changed {
            self.rebuild_regions(y, sc);
        }
        // Release blocked fronts that would advance again.
        if self.blocked.iter().any(|&b| b) {
            let was: Vec<usize> = (0..e_count).filter(|&e| self.blocked[e]).collect();
            for &e in &was {
                self.blocked[e] = false;
            }
            let mut dy = vec![0.0; y.len()];
            self.rhs(y, &mut dy, sc);
            for &e in &was {
                if dy[e] <= 0.0 {
                    self.blocked[e] = true;
                    y[e] = 0.0;
                }
            }
        }
        if topology_changed || flow_changed {
            self.project(y, sc);
        }
    }

    fn sample(&self, t: f64, y: &[f64], sc: &mut Scratch) -> DeliverySample {
        let e_count = self.pipes();
        self.gas_state(y, sc);
        let mut vent: Option<f64> = None;
        for &stub in &self.net.head_stub {
            if self.status[stub] == Status::Wet {
                continue;
            }
            let r = self.region_of[stub];
            if r == usize::MAX {
                continue;
            }
            let p = sc.p_abs[r] - self.input.p_atm_pa;
            vent = Some(vent.map_or(p, |v: f64| v.min(p)));
        }
        let supply_flow_m3_s = if self.valve_open {
            self.net.children[self.input.root]
                .iter()
                .filter(|&&e| self.active(e))
                .map(|&e| y[e])
                .sum()
        } else {
            0.0
        };
        let water_downstream_m3 = (0..e_count)
            .filter(|&e| self.net.downstream[e] && !self.net.is_stub[e])
            .map(|e| self.net.area[e] * y[e_count + e])
            .sum();
        DeliverySample {
            t_s: t,
            vent_gas_pa: vent,
            supply_flow_m3_s,
            water_downstream_m3,
        }
    }
}
