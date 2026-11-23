//! Solver-level network input and output types (Netzmodell).
//!
//! These types are deliberately **independent of `spri-model`**: the model→solver conversion is
//! a separate small layer. Indices are `usize`; the caller maps stable IDs to indices.
//!
//! All input/output quantities are **SI**: Pa, m³/s, m/s, m, kg/m³.

use crate::pump::PumpCurve;

/// A hydraulic network (hydraulisches Netz) ready to be solved.
#[derive(Debug, Clone, PartialEq)]
pub struct HydNetwork {
    /// Nodes (Knoten), referenced by index.
    pub nodes: Vec<HydNode>,
    /// Links (Rohre/Bauteile) connecting node indices, referenced by index.
    pub links: Vec<HydLink>,
    /// Pressure-dependent outlets (sprinklers, nozzles, K-law hydrants), each attached to a node.
    /// Several may share one node, each with its own law; the solver reports every one's own
    /// discharge in [`HydSolution::emitter_flow_m3s`].
    pub emitters: Vec<HydEmitter>,
}

/// A pressure-dependent outlet `q = k · p^exponent` attached to a node: mathematically a
/// pseudo-link from the node to the atmosphere (EPANET emitter).
#[derive(Debug, Clone, PartialEq)]
pub struct HydEmitter {
    /// Node index the outlet discharges from.
    pub node: usize,
    /// Discharge coefficient `k` such that `q [m³/s] = k · p[Pa]^exponent` (see [`k_metric`]).
    pub k: f64,
    /// Discharge exponent `n` (0.5 sprinklers, 0.4 Lechler nozzles), `0 < n < 1`.
    pub exponent: f64,
}

impl HydEmitter {
    /// An outlet with the metric K-factor law `Q [l/min] = K · p[bar]^exponent`.
    pub fn metric(node: usize, k_factor_lpm_bar: f64, exponent: f64) -> Self {
        HydEmitter {
            node,
            k: k_metric(k_factor_lpm_bar, exponent),
            exponent,
        }
    }
}

/// A node of the network (Knoten).
#[derive(Debug, Clone, PartialEq)]
pub struct HydNode {
    /// Elevation above the project datum, in m.
    pub elevation_m: f64,
    /// What kind of node this is.
    pub kind: HydNodeKind,
}

/// Node kinds (Knotenarten).
#[derive(Debug, Clone, PartialEq)]
pub enum HydNodeKind {
    /// Plain junction (Verzweigungsknoten) with a fixed withdrawal (outflow) `demand_m3s` in m³/s.
    /// Positive = water leaves the network here; 0 = pure junction.
    Junction {
        /// Fixed demand (Entnahme), in m³/s.
        demand_m3s: f64,
    },
    /// Fixed-head node (Druckvorgabe / Einspeisepunkt): supply pressure is prescribed, e.g. a
    /// reservoir, a city-main connection or the gauge point of a supply. The solver treats it as
    /// a boundary condition and reports the net injected flow in
    /// [`HydSolution::residuals`].
    FixedHead {
        /// Prescribed pressure (Druck), in Pa (gauge).
        pressure_pa: f64,
    },
    /// Shorthand for a junction carrying **one** pressure-dependent outflow (Auslauf mit
    /// Druckabhängigkeit) `q = k · p^exponent`; the solver treats it exactly like a
    /// [`HydNodeKind::Junction`] without demand plus one [`HydEmitter`] on the node. Its discharge is
    /// reported in [`HydSolution::node_emitter_flow_m3s`].
    ///
    /// `min_pressure_pa` is the sprinkler minimum operating pressure (Mindestdruck, VdS G.05).
    /// It is **design-layer data, not a solver floor** — the calculation does not
    /// floor the solver on it; the solver reports its result and `spri-design` checks it
    /// later.
    Emitter {
        /// Discharge coefficient `k` such that `q [m³/s] = k · p[Pa]^exponent`.
        /// Use [`HydNode::sprinkler`] to build one from a metric K-factor.
        k: f64,
        /// Discharge exponent `n` (0.5 sprinklers, 0.4 Lechler nozzles — `SC` §6.2).
        exponent: f64,
        /// Minimum operating pressure (Mindestdruck), in Pa; design checks only.
        min_pressure_pa: f64,
    },
}

impl HydNode {
    /// A sprinkler (Sprinkler) with the metric K-factor law `Q [l/min] = K · p[bar]^exponent`
    /// (VdS F-05: `Q = K·√p`, exponent 0.5; Lechler nozzles 0.4).
    ///
    /// `min_pressure_bar` is the VdS minimum pressure (Mindestdruck) kept for design checks.
    pub fn sprinkler(
        elevation_m: f64,
        k_factor_lpm_bar: f64,
        exponent: f64,
        min_pressure_bar: f64,
    ) -> Self {
        HydNode {
            elevation_m,
            kind: HydNodeKind::Emitter {
                k: k_metric(k_factor_lpm_bar, exponent),
                exponent,
                min_pressure_pa: min_pressure_bar * 1e5,
            },
        }
    }
}

/// Convert a metric K-factor (`Q [l/min] = K · p[bar]^n`) to the SI coefficient used in
/// [`HydNodeKind::Emitter::k`] (`q [m³/s] = k · p[Pa]^n`).
pub fn k_metric(k_lpm_bar: f64, exponent: f64) -> f64 {
    // q_si = (K·p_bar^n)/60000 and p_bar = p_pa/1e5
    //      = K/60000 · (p_pa/1e5)^n = [K/60000·(1e-5)^n] · p_pa^n
    k_lpm_bar / 60_000.0 * 10f64.powf(-5.0 * exponent)
}

/// A link between two nodes: pipe (Rohr), pump (Pumpe), check valve (Rückschlagklappe) or a
/// fixed local loss (fester Druckverlust).
#[derive(Debug, Clone, PartialEq)]
pub struct HydLink {
    /// Start node index (flow direction `from → to` is positive).
    pub from: usize,
    /// End node index.
    pub to: usize,
    /// The constitutive law (Verlustgesetz) of this link.
    pub law: LinkLaw,
}

/// Constitutive laws (Verlustgesetze) of a link. All parameters are SI.
#[derive(Debug, Clone, PartialEq)]
pub enum LinkLaw {
    /// Pipe (Rohr): friction plus geometric + equivalent length.
    Pipe {
        /// Geometric length in m.
        length_m: f64,
        /// Equivalent length (Äquivalentlänge) of fittings in m, already C-corrected by the
        /// caller (`L = L_geom + (Σ counts·eq)·k_C + Sonderlänge`). Total length used
        /// by the law is `length_m + equiv_length_m`.
        equiv_length_m: f64,
        /// Inner diameter in m.
        diameter_m: f64,
        /// Friction model (Reibungsmodell).
        friction: FrictionModel,
    },
    /// Pump (Pumpe): adds the curve head between `from` and `to`. Modelled exactly like a
    /// supply characteristic curve, too (a "pump" *is* a feed-in point): a public
    /// main `P(Q)` is a link from a `FixedHead{0 Pa}` reservoir node whose curve gives the
    /// available pressure.
    Pump {
        /// Head (pressure rise) curve; see [`PumpCurve`].
        curve: PumpCurve,
    },
    /// Check valve (Rückschlagklappe): one-way element `from → to` with status switching and
    /// hysteresis. Open, it is regularised by a small linear resistance;
    /// closed, it blocks flow (q = 0).
    CheckValve,
    /// Static-only (lossless) link: carries the elevation difference between its two nodes but no
    /// friction. Used for a height-only emitter connection on the exact
    /// profiles and for a zero-priced own-link valve across elevations; the solver models it as a
    /// tiny linear resistance whose loss bound is documented in
    /// [`crate::solver::IDEAL_LINK_RESISTANCE_BAR_PER_LPM`].
    Ideal,
    /// Fixed local loss (fester Druckverlust): `Δp [Pa] = k · q · |q|` with `q` in m³/s
    /// (a K-coefficient-style loss already reduced to `k`).
    FixedLoss {
        /// Quadratic loss coefficient in Pa·s²/m⁶.
        k: f64,
    },
}

/// Friction models (Reibungsmodelle) selectable per pipe.
#[derive(Debug, Clone, PartialEq)]
pub enum FrictionModel {
    /// Hazen–Williams (water). `form` picks the constant representation (one
    /// physical constant, three print forms).
    HazenWilliams {
        /// Hazen–Williams C value; default 120.0.
        c: f64,
        /// Which standard/engine form of the constant to use.
        form: HwForm,
    },
    /// Darcy–Weisbach with Colebrook–White (non-water: foam, antifreeze, high pressure).
    DarcyColebrook {
        /// Absolute roughness ε in m (VdS: k = 0.5 mm steel / 0.05 mm inox; NFPA Table
        /// A.27.2.4.8.2). The UI stores ε/100 mm in the C field.
        roughness_m: f64,
        /// Fluid: density and kinematic viscosity.
        fluid: Fluid,
    },
    /// Power-law fluid (premix / foam), Metzner–Reed.
    PowerLaw {
        /// Flow-behaviour index `n` (dimensionless; 1.0 = Newtonian).
        flow_index: f64,
        /// Consistency coefficient `K` in Pa·sⁿ.
        consistency_pa_s_n: f64,
        /// Fluid density ρ in kg/m³.
        density_kg_m3: f64,
    },
}

/// Which form of the Hazen–Williams constant a pipe uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HwForm {
    /// VdS CEA 4001 F-01 form: `p = 6.05·10⁵·L·Q^1.85/(C^1.85·d^4.87)` (SI, p bar, Q l/min,
    /// d mm, L m).
    #[default]
    Vds,
    /// NFPA 13 27.2.2.1.2 form — same value `6.05·10⁵` (the engines and all three
    /// standards agree on one physical constant; kept distinct for provenance per standard
    /// profile).
    Nfpa,
    /// The internal flow form with the truncated constant `0.00074942` — the
    /// bit-compatibility representation.
    TruncatedConstant,
    /// The GGA/EPANET solver form: EPANET's US-customary constant `4.727`
    /// (`h[ft] = 4.727·L[ft]·Q[cfs]^1.85/(C^1.85·D[ft]^4.87)`) with the
    /// exponent changed to 1.85, converted exactly to SI. That gives
    /// **1.0134 × 6.05·10⁵**: a conversion artefact, not a standard value.
    /// Used only to compare against other printouts; never a
    /// design default.
    GgaComparison,
}

/// Fluid properties for Darcy–Weisbach.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fluid {
    /// Density ρ in kg/m³ (default 1000).
    pub density_kg_m3: f64,
    /// Kinematic viscosity ν in m²/s (water default ≈ 1.0·10⁻⁶; the
    /// compatibility profile uses 1.02193344e-6).
    pub kinematic_viscosity_m2_s: f64,
}

impl Default for Fluid {
    fn default() -> Self {
        Fluid {
            density_kg_m3: 1000.0,
            kinematic_viscosity_m2_s: 1.0e-6,
        }
    }
}

/// Result of a solve (Rechenergebnis), SI units.
#[derive(Debug, Clone, PartialEq)]
pub struct HydSolution {
    /// Absolute pressure per node in Pa (gauge).
    pub node_pressure_pa: Vec<f64>,
    /// Flow per link in m³/s, positive in the `from → to` direction (signed, as stored in
    /// `WASSER.DAT` files).
    pub link_flow_m3s: Vec<f64>,
    /// Flow velocity per link in m/s, ≥ 0; 0 for non-pipe links (the
    /// engine reports `maxStrom` but enforces **no** velocity limit).
    pub link_velocity: Vec<f64>,
    /// Pure friction loss (Reibungsverlust) per link in Pa, signed with the flow: the loss law
    /// `h_i(q_i)` evaluated at the solved flow — **no static/elevation term is included**
    /// (pumps and closed check valves report `0.0`; open check valves and fixed losses report
    /// their own loss).
    pub link_friction_loss: Vec<f64>,
    /// Discharge per [`HydNetwork::emitters`] entry in m³/s (≥ 0): the solver's own outlet flow,
    /// so the node balances close exactly with it.
    pub emitter_flow_m3s: Vec<f64>,
    /// Discharge of a node's [`HydNodeKind::Emitter`] shorthand in m³/s, per node (0 elsewhere).
    pub node_emitter_flow_m3s: Vec<f64>,
    /// Pump head gain (Druckhub) per link in Pa at the solved flow, from the pump curve;
    /// `0.0` for every non-pump link. Reported separately from
    /// [`HydSolution::link_friction_loss`] because gain and loss have opposite signs.
    pub link_head_gain_pa: Vec<f64>,
    /// Newton iterations performed.
    pub iterations: usize,
    /// Node mass-balance residuals (Restfehler) in m³/s: `Σ q_in − Σ q_out − demand − emitter`.
    ///
    /// Zero (within tolerance) at every non-fixed node. At `FixedHead` nodes the value is the net
    /// flow injected by the supply (information, not an error).
    pub residuals: Vec<f64>,
    /// Per solver node, `true` when it lies in a **floating island** with no
    /// active path to a known head. Such a node has no
    /// physical pressure — [`HydSolution::node_pressure_pa`] there is only an
    /// arbitrary held head and must not be reported as a result.
    pub floating_nodes: Vec<bool>,
    /// Whether the flow and pressure tolerances were met within the iteration cap.
    pub converged: bool,
}
