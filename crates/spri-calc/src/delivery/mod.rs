//! Water delivery time of dry and pre-action systems (transient simulation).
//!
//! Method, sources, checks and limits: `docs/DELIVERY_TIME.md`.
//!
//! # Model
//! * **Trip phase.** The gas in the pipes downstream of the dry valve vents
//!   through the open heads (choked/subsonic orifice flow, [`gas`]); the gas
//!   follows a polytropic law `p = K·ρⁿ` (`n = 1` isothermal, the FM program's
//!   assumption; `n = γ` isentropic). The valve trips when the gas gauge
//!   pressure falls to the trip pressure (water static pressure at the valve
//!   divided by the differential ratio, or a given pressure), or at the
//!   moment the accelerator acts ([`Accelerator`]) if that is earlier.
//! * **Transit phase.** Rigid (incompressible, inelastic) water columns in a
//!   tree of pipes from the supply. Every wet pipe obeys
//!   `ρ·l/A·dQ/dt = H_up − H_down + ρ·g·(z_up − z_down) − Δp_friction(Q)`
//!   with `H` the total pressure (static + `ρv²/2`), continuous at junctions.
//!   A pipe being filled has its front at the gas pressure plus the front's
//!   velocity head (the energy that accelerates new water). Friction is
//!   quasi-steady over the wetted hydraulic length (fittings pro rata).
//! * **Gas regions.** The dry space splits into regions as fronts pass tees:
//!   a region with a dry open head vents; a region without one is a trapped
//!   pocket (closed, polytropic). A new region keeps the pressure of the region
//!   it split from; mass is shared by volume.
//! * **Open heads** get a short virtual stub (the sprinkler body) whose far end
//!   is the orifice: while dry it vents gas, once wet it discharges water,
//!   `Q = K·√p`.
//! * **End point:** first water at every open head; the
//!   delivery time is the latest of those. No pressure build-up phase, no
//!   safety factor.
//!
//! The pressure solve on the tree is an exact leaf-to-root elimination (no
//! matrix), time integration is adaptive Dormand–Prince 5(4) with exact
//! location of front arrival, trip and accelerator events.

mod extract;
pub mod gas;
mod sim;
#[cfg(test)]
mod tests;

pub use extract::{delivery_input, DeliverySettings, ExtractError, OpenHeads, ProjectDelivery};
pub use sim::simulate;

use spri_hydraulics::HwForm;

/// Standard gravity used by default, m/s².
pub const G_M_S2: f64 = 9.80665;
/// Standard atmosphere, Pa.
pub const P_ATM_PA: f64 = 101_325.0;

/// One node of the delivery network.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeliveryNode {
    /// Elevation, m.
    pub z_m: f64,
}

/// Friction law of a pipe.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PipeFriction {
    /// Hazen–Williams with coefficient `c` in the given standard form.
    HazenWilliams {
        /// Hazen–Williams C.
        c: f64,
        /// Constant form (VdS/NFPA/compat).
        form: HwForm,
    },
    /// Darcy–Weisbach with Colebrook–White (laminar `64/Re` at low Re).
    Darcy {
        /// Absolute roughness, m.
        roughness_m: f64,
    },
    /// No friction (virtual elements and tests).
    None,
}

/// One pipe of the delivery network (undirected; oriented from the supply by
/// the simulation).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeliveryPipe {
    /// End node index.
    pub a: usize,
    /// Other end node index.
    pub b: usize,
    /// Geometric length (water volume and inertia), m.
    pub length_m: f64,
    /// Hydraulic length for friction (geometric + equivalent lengths of
    /// fittings and valves), m.
    pub hydraulic_length_m: f64,
    /// Inner diameter, m.
    pub d_m: f64,
    /// Friction law.
    pub friction: PipeFriction,
}

/// An open sprinkler / test orifice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpenHead {
    /// Node the head sits on.
    pub node: usize,
    /// K-factor in l/min/bar^0.5 (`Q = K·√p`).
    pub k_l_min_bar: f64,
}

/// Water supply at the root node (gauge pressure at the root's elevation).
#[derive(Debug, Clone, PartialEq)]
pub enum DeliverySupply {
    /// Constant pressure, Pa gauge.
    Fixed {
        /// Pressure, Pa gauge.
        p_pa: f64,
    },
    /// Supply curve `(Q m³/s, p Pa gauge)`, ascending in Q; linear
    /// interpolation, linear extrapolation beyond the last point (floored at 0).
    Curve(Vec<(f64, f64)>),
}

impl DeliverySupply {
    /// Gauge pressure at flow `q` (m³/s); negative flow is treated as 0.
    pub fn pressure_pa(&self, q_m3_s: f64) -> f64 {
        match self {
            DeliverySupply::Fixed { p_pa } => *p_pa,
            DeliverySupply::Curve(points) => {
                let q = q_m3_s.max(0.0);
                match points.len() {
                    0 => 0.0,
                    1 => points[0].1,
                    n => {
                        let mut i = 0;
                        while i + 2 < n && q > points[i + 1].0 {
                            i += 1;
                        }
                        let (q0, p0) = points[i];
                        let (q1, p1) = points[i + 1];
                        let p = if q1 > q0 {
                            p0 + (p1 - p0) * (q - q0) / (q1 - q0)
                        } else {
                            p0
                        };
                        p.max(0.0)
                    }
                }
            }
        }
    }
}

/// Gas properties and initial state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GasSpec {
    /// Initial gas pressure, Pa gauge.
    pub initial_pressure_pa: f64,
    /// Gas temperature, K.
    pub temperature_k: f64,
    /// Specific gas constant, J/(kg·K) (air 287.05, nitrogen 296.8).
    pub r_j_kg_k: f64,
    /// Ratio of specific heats (1.4 for air and nitrogen).
    pub gamma: f64,
    /// Polytropic exponent of the venting gas (1 = isothermal, γ = isentropic).
    pub n_vent: f64,
    /// Polytropic exponent of trapped pockets.
    pub n_pocket: f64,
}

impl GasSpec {
    /// Air at 20 °C, isothermal.
    pub fn air(initial_pressure_pa: f64) -> Self {
        Self {
            initial_pressure_pa,
            temperature_k: 293.15,
            r_j_kg_k: 287.05,
            gamma: 1.4,
            n_vent: 1.0,
            n_pocket: 1.0,
        }
    }
}

/// When the dry valve opens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TripCriterion {
    /// Differential ratio: trips at `p_water,static,valve / ratio` (gauge).
    Ratio(f64),
    /// Explicit trip pressure, Pa gauge.
    GaugePressure(f64),
}

/// Valve trip settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TripSpec {
    /// Gas-pressure criterion.
    pub criterion: TripCriterion,
    /// Accelerator / quick-opening device: opens the valve when it acts, if
    /// the gas criterion has not been met earlier.
    pub accelerator: Option<Accelerator>,
}

/// How an accelerator / quick-opening device is modelled.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Accelerator {
    /// The device acts when the system gas pressure has dropped by `drop_pa`
    /// from its initial value, plus a mechanical delay. Reliable Bulletin 323
    /// (Model B1): 3.5 psi drop + 1 s; this blowdown model reproduces its
    /// Table B within about 2 %.
    PressureDrop {
        /// Pressure drop that makes the device act, Pa.
        drop_pa: f64,
        /// Mechanical delay until the valve opens, s.
        delay_s: f64,
    },
    /// A known time from the opening of the heads (manufacturer value or
    /// test result), s.
    Time {
        /// Time, s.
        trip_s: f64,
    },
}

/// Water properties.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterSpec {
    /// Density, kg/m³.
    pub density_kg_m3: f64,
    /// Kinematic viscosity, m²/s.
    pub kinematic_viscosity_m2_s: f64,
}

impl Default for WaterSpec {
    fn default() -> Self {
        Self {
            density_kg_m3: 1000.0,
            kinematic_viscosity_m2_s: 1.004e-6,
        }
    }
}

/// Integration settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Numerics {
    /// Relative error tolerance per step.
    pub rel_tol: f64,
    /// Simulation stops (outcome [`Outcome::TimeLimit`]) after this time, s.
    pub max_time_s: f64,
    /// Interval of the recorded time series, s.
    pub sample_interval_s: f64,
    /// Initial wetted length of a pipe the water enters, m.
    pub front_start_m: f64,
    /// Front arrival is located to this distance, m.
    pub event_tol_m: f64,
    /// Upper limit of the step size, s.
    pub max_step_s: f64,
}

impl Default for Numerics {
    fn default() -> Self {
        Self {
            rel_tol: 1.0e-6,
            max_time_s: 600.0,
            sample_interval_s: 0.1,
            front_start_m: 0.01,
            event_tol_m: 1.0e-5,
            max_step_s: 0.05,
        }
    }
}

/// Complete input of one delivery-time simulation.
#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryInput {
    /// Nodes (index = id used by pipes and heads).
    pub nodes: Vec<DeliveryNode>,
    /// Pipes; together a tree (loops are rejected).
    pub pipes: Vec<DeliveryPipe>,
    /// Supply node.
    pub root: usize,
    /// Dry valve node: every pipe beyond it (seen from the root) is dry.
    pub valve_node: usize,
    /// Open heads (1, 2 or 4 by the standard; any number allowed).
    pub open_heads: Vec<OpenHead>,
    /// Supply at the root.
    pub supply: DeliverySupply,
    /// Gas.
    pub gas: GasSpec,
    /// Valve trip.
    pub trip: TripSpec,
    /// Water.
    pub water: WaterSpec,
    /// Ambient pressure, Pa.
    pub p_atm_pa: f64,
    /// Gravity, m/s².
    pub g_m_s2: f64,
    /// Integration settings.
    pub numerics: Numerics,
}

impl DeliveryInput {
    /// Static water pressure at the valve (supply at zero flow, corrected by
    /// the height between supply and valve), Pa gauge.
    pub fn static_at_valve_pa(&self) -> f64 {
        self.supply.pressure_pa(0.0)
            + self.water.density_kg_m3
                * self.g_m_s2
                * (self.nodes[self.root].z_m - self.nodes[self.valve_node].z_m)
    }

    /// Air pressure at which the valve trips, Pa gauge.
    pub fn trip_pressure_pa(&self) -> f64 {
        match self.trip.criterion {
            TripCriterion::GaugePressure(p) => p,
            TripCriterion::Ratio(ratio) => self.static_at_valve_pa() / ratio,
        }
    }
}

/// How the simulation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Water reached every open head.
    Reached,
    /// [`Numerics::max_time_s`] passed first.
    TimeLimit,
}

/// First water at one open head.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadArrival {
    /// Node of the head.
    pub node: usize,
    /// Time from the opening of the heads, s (`None` = not reached).
    pub first_water_s: Option<f64>,
}

/// One point of the recorded time series.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeliverySample {
    /// Time, s.
    pub t_s: f64,
    /// Lowest gauge pressure of a venting gas region (the gas that still
    /// blocks an open head), Pa; `None` once every head is wet.
    pub vent_gas_pa: Option<f64>,
    /// Flow out of the supply, m³/s.
    pub supply_flow_m3_s: f64,
    /// Water volume downstream of the valve, m³.
    pub water_downstream_m3: f64,
}

/// Result of [`simulate`].
#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryResult {
    /// Pipe volume downstream of the dry valve, m³ (without the virtual head stubs).
    pub dry_volume_m3: f64,
    /// Trip pressure, Pa gauge.
    pub trip_pressure_pa: f64,
    /// Valve trip time, s (`None` = the valve did not open in time).
    pub trip_s: Option<f64>,
    /// Whether the accelerator time governed the trip.
    pub tripped_by_accelerator: bool,
    /// First water per open head (input order).
    pub heads: Vec<HeadArrival>,
    /// Water delivery time (latest first water), s.
    pub delivery_s: Option<f64>,
    /// Transit time `delivery − trip`, s.
    pub transit_s: Option<f64>,
    /// First water per input node (index = input node id), s from the opening
    /// of the heads; `None` = dry at the end or not downstream of the valve.
    pub node_arrival_s: Vec<Option<f64>>,
    /// End of the simulation.
    pub outcome: Outcome,
    /// Recorded time series.
    pub samples: Vec<DeliverySample>,
    /// Accepted integration steps.
    pub steps: usize,
}

/// Input errors.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DeliveryError {
    /// The pipes form a loop (not permitted in dry/pre-action systems).
    #[error("the dry system contains a loop (pipe {pipe}); gridded or looped dry systems are not permitted")]
    Loop {
        /// A pipe that closes a loop.
        pipe: usize,
    },
    /// A node index is out of range.
    #[error("pipe or head references node {node}, which does not exist")]
    BadNode {
        /// The index.
        node: usize,
    },
    /// The valve is not connected to the supply.
    #[error("the dry valve is not connected to the supply")]
    ValveUnreachable,
    /// An open head is not downstream of the valve.
    #[error("open head at node {node} is not downstream of the dry valve")]
    HeadNotDownstream {
        /// Head node.
        node: usize,
    },
    /// No open head given.
    #[error("no open head")]
    NoOpenHead,
    /// A value is not finite or not physical.
    #[error("invalid input: {0}")]
    Invalid(&'static str),
    /// The initial gas pressure does not hold the valve closed.
    #[error(
        "initial air pressure {initial_pa:.0} Pa is not above the trip pressure {trip_pa:.0} Pa"
    )]
    AirBelowTrip {
        /// Initial gas pressure, Pa gauge.
        initial_pa: f64,
        /// Trip pressure, Pa gauge.
        trip_pa: f64,
    },
}
