//! The **Global Gradient Algorithm** (GGA): Todini & Pilati 1988, in the formulation of
//! EPANET 2.2 (`hydraul.c`, `linkcoeffs`/`newlinkflows`).
//!
//! # Formulation (head units of bar, flows in l/min)
//! Heads `H_j = p_j + k_s·z_j` with `k_s` from the compatibility profile. Every link
//! `i` (from `a` to `b`) has a head-loss law `h_i(q)` with gradient `g_i = dh_i/dq > 0`.
//! Newton on `h_i(q_i) = H_a − H_b` together with continuity gives, per iteration,
//!
//! ```text
//! p_i = 1/g_i,   y_i = p_i·h_i(q_i)
//! A·H = F        A[j][j] += p_i, A[a][b] −= p_i  (variable ends only)
//!                F[j]    = −d_j + Σ_in (q − y) − Σ_out (q − y) + Σ_known-neighbour p·H_known
//! q_i ← q_i − y_i + p_i·(H_a − H_b)
//! ```
//!
//! Emitters (sprinklers, nozzles) are pseudo-links from their node to the atmosphere
//! (`H = k_s·z`, gauge 0) with `h_e(q) = (q/K)^{1/n}`, exactly as EPANET models emitters.
//!
//! # Zero flows: consistent regularisation instead of gradient floors
//! `h(q) = r·|q|^n` with `n > 1` has `g(0) = 0`, so `p = 1/g` is unbounded at zero flow, the
//! known failure mode of the GGA (Elhay & Simpson 2011, *Dealing with zero flows in solving
//! the nonlinear equations for water distribution systems*, J. Hydraul. Eng. 137(10)). A floor
//! on `g` alone makes the law and its derivative inconsistent; Newton then converges only
//! linearly on near-dead links (the previous implementation needed 100–157 iterations on
//! grids with one open sprinkler).
//!
//! Here every law is **replaced below a per-link transition flow `q_t`** by the odd cubic
//! `h = a·q + b·q³` that matches value and slope at `q_t` (C¹). The transition is placed where the
//! physical loss equals [`H_REG_BAR`] (10⁻⁷ bar), so the modified law has an exact, strictly
//! positive gradient everywhere (`g(0) = a = (3−n)/(2n)·g(q_t)`) and Newton keeps its quadratic
//! convergence, while **no link's loss changes by more than 10⁻⁷ bar** (the loss of the cubic
//! and of the physical law both lie between 0 and `H_REG` for `|q| < q_t`). For a 1 m DN25 pipe
//! `q_t ≈ 0.09 l/min`, for a 1 m DN600 pipe `q_t ≈ 280 l/min` (velocity 0.02 m/s).
//!
//! # Active sets
//! Elements with a one-way law are switched with a complementarity rule, re-evaluated after
//! every update: a **sprinkler** discharges only at positive gauge pressure (its pseudo-link is
//! removed when its flow would turn negative and restored when the node pressure is positive);
//! a **check valve** closes when its flow would reverse and reopens when the head difference
//! drives flow forward; a **pump** stops (q = 0) when it would run backwards. Convergence requires
//! an unchanged active set.
//!
//! # Linear algebra
//! `A` is symmetric positive definite on every connected part with a fixed head. It is factored
//! with a sparse Cholesky (`faer`); the symbolic factorisation is computed once (the pattern
//! never changes: switched-off links contribute 0). The solve is followed by two steps of
//! iterative refinement, so the large `p` of nearly dead links can't amplify roundoff. Nodes
//! that are cut off from every fixed head (all incident links switched off) are held at their
//! previous head.
//!
//! # Convergence
//! The solution is accepted when the active set didn't change, every active link and emitter
//! satisfies its law within [`SolverOptions::head_tol_bar`], and every variable node balances
//! within [`SolverOptions::flow_tol_lpm`] plus the roundoff scale of its incident updates
//! (`ε·p·|H|`). These three conditions *are* the solution: a separate flow-change test would
//! only measure the noise of the linear solve. A non-finite state is a
//! [`HydError::NumericalFailure`], never a converged result.
//!
//! # Globalisation
//! The GGA is Newton's method on the KKT system of the convex network content (Collins et al.
//! 1978; Todini & Pilati 1988). Once the flows satisfy continuity, every Newton direction is a
//! descent direction of the content, and an exact line search along it (`Solver::line_search`)
//! guarantees progress; the full step is taken whenever it decreases the content.

use faer::mat::Mat;
use faer::prelude::SpSolver;
use faer::sparse::linalg::solvers::{Cholesky, SymbolicCholesky};
use faer::sparse::{SparseColMat, SymbolicSparseColMat};
use faer::Side;

use crate::error::HydError;
use crate::laws;
use crate::profile::CompatProfile;
use crate::pump::PumpCurve;
use crate::types::{FrictionModel, HydNetwork, HydNodeKind, HydSolution, LinkLaw};

/// Head loss (bar) at which a law is joined to its zero-flow cubic: the regularisation changes
/// no link's loss by more than this (module docs). It also bounds `p = 1/g` per link, which keeps
/// the head system well conditioned.
pub const H_REG_BAR: f64 = 1.0e-7;
/// Lower bound for gradients that have no natural floor (flat pump-curve stretches), bar per l/min.
const G_MIN_PUMP_BAR_PER_LPM: f64 = 1.0e-9;
/// Open check-valve resistance in bar per (l/min): ≈ 1 mbar at 1000 l/min. The check-valve
/// element has no loss parameters of its own; real valve losses come from the equivalent
/// lengths of the adjacent pipe (`AEQUIVAL` column `K_`).
const CHECK_VALVE_RESISTANCE_BAR_PER_LPM: f64 = 1.0e-6;
/// Head difference (bar) above which a closed check valve or a stopped pump restarts.
const RESTART_BAR: f64 = 1.0e-9;

/// Reverse flow that closes a check valve, l/min: above the rounding noise of a link carrying
/// no water (≈1e-11 l/min), far below anything a result shows.
const CHECK_CLOSE_LPM: f64 = 1.0e-6;

/// Curvature of the reverse-flow law of a pump (its closed discharge check valve), bar per
/// (l/min)²: 0.1 bar above the shut-off head leaks about 3e-3 l/min back, nothing on any
/// printed figure, and the law joins the curve smoothly at zero flow.
const PUMP_REVERSE_BAR_PER_LPM2: f64 = 1.0e4;
/// Resistance of a [`LinkLaw::Ideal`] link in bar per (l/min). The link is a static-only
/// connection: its only physical effect is the elevation term already
/// present in the head equation. The solver still needs a strictly positive gradient, so the
/// ideal connector is a linear law `h = r·q` with this `r`. Loss bound: at 1000 l/min the loss is
/// 1.0e-7 bar (≈ 1 mm water column) and at 10 000 l/min 1.0e-6 bar — below every report
/// resolution while keeping the head system well conditioned.
pub const IDEAL_LINK_RESISTANCE_BAR_PER_LPM: f64 = 1.0e-10;
/// Maximum number of status flips of one element before it is frozen (oscillation guard).
const MAX_STATUS_FLIPS: u32 = 8;
/// Safety factor on the roundoff scale `ε·p·|H|` in the per-element convergence tests.
const NOISE_FACTOR: f64 = 100.0;
/// Initial velocity for pipe flows without a caller seed (EPANET: 1 ft/s).
const INITIAL_VELOCITY_M_S: f64 = 0.3048;

/// Tuning of the GGA solver.
#[derive(Debug, Clone, PartialEq)]
pub struct SolverOptions {
    /// Compatibility profile (constants, rounding helpers).
    pub profile: CompatProfile,
    /// Fluid density in kg/m³ for the static head `k_s = 9.81·ρ/10⁵` bar/m (1000 gives
    /// 0.0981 bar/m).
    pub density_kg_m3: f64,
    /// Absolute flow tolerance in l/min for node balances (the default is far
    /// tighter than the 0.1 l/min a hand calculation would accept).
    pub flow_tol_lpm: f64,
    /// Tolerance on `|h_i(q_i) − (H_a − H_b)|` in bar (default 1e-11 bar). It bounds each link's
    /// flow error by `head_tol/g`, so weakly flowing links need a tight value; with quadratic
    /// convergence it costs at most one extra iteration (the law residual reaches ~1e-15 bar).
    pub head_tol_bar: f64,
    /// Iteration cap. A correct GGA with exact derivatives converges in 5–20 iterations on
    /// well-posed networks; the cap only bounds pathological input.
    pub max_iterations: usize,
    /// Optional initial link flows in m³/s (length = number of links, signed `from → to`).
    /// The converged solution doesn't depend on it; it exists for tests and warm starts.
    pub initial_flows_m3s: Option<Vec<f64>>,
}

impl Default for SolverOptions {
    fn default() -> Self {
        SolverOptions {
            profile: CompatProfile::default(),
            density_kg_m3: 1000.0,
            flow_tol_lpm: 1.0e-8,
            head_tol_bar: 1.0e-11,
            max_iterations: 100,
            initial_flows_m3s: None,
        }
    }
}

/// Solve the network with the Global Gradient Algorithm.
///
/// Structural problems (bad indices, no supply, invalid parameters) and numerical failures return
/// `Err`. Reaching the iteration cap is not an error here: the solution comes back with
/// [`HydSolution::converged`] `= false` (use [`solve_checked`] for a hard error).
pub fn solve(network: &HydNetwork, options: &SolverOptions) -> Result<HydSolution, HydError> {
    Solver::new(network, options)?.run()
}

/// Like [`solve`], but turns non-convergence into [`HydError::NotConverged`].
pub fn solve_checked(
    network: &HydNetwork,
    options: &SolverOptions,
) -> Result<HydSolution, HydError> {
    let solution = solve(network, options)?;
    if !solution.converged {
        // Fixed-head residuals are the supplied flow, not an error: report variable nodes only.
        // A floating island has no defined head/flow either, so its unreachable fixed demand
        // is not a convergence failure.
        let max_residual_m3s = solution
            .residuals
            .iter()
            .zip(&network.nodes)
            .enumerate()
            .filter(|(index, (_, n))| {
                !matches!(n.kind, HydNodeKind::FixedHead { .. })
                    && !solution
                        .floating_nodes
                        .get(*index)
                        .copied()
                        .unwrap_or(false)
            })
            .map(|(_, (r, _))| r.abs())
            .fold(0.0f64, nan_max);
        return Err(HydError::NotConverged {
            iterations: solution.iterations,
            max_residual_lpm: max_residual_m3s * 60_000.0,
        });
    }
    Ok(solution)
}

// ---------------------------------------------------------------------------------------------
// Laws
// ---------------------------------------------------------------------------------------------

/// The C¹ zero-flow cubic `h = a·q + b·q³` used for `|q| < q_t`.
#[derive(Debug, Clone, Copy)]
struct Cubic {
    q_t: f64,
    a: f64,
    b: f64,
}

impl Cubic {
    /// Join a law with value `h_t` and slope `g_t` at `q_t > 0` (requires `g_t·q_t < 3·h_t`,
    /// i.e. a local exponent below 3, true for every friction and emitter law).
    fn new(q_t: f64, h_t: f64, g_t: f64) -> Self {
        Cubic {
            q_t,
            a: (3.0 * h_t - g_t * q_t) / (2.0 * q_t),
            b: (g_t * q_t - h_t) / (2.0 * q_t.powi(3)),
        }
    }

    fn eval(&self, q: f64) -> (f64, f64) {
        (
            self.a * q + self.b * q.powi(3),
            self.a + 3.0 * self.b * q * q,
        )
    }
}

/// A head-loss law `h(q)` (bar, signed with `q`) with exact gradient, regularised near zero.
#[derive(Debug, Clone)]
enum Law {
    /// `h = r·|q|^1.85·sgn(q)` (Hazen–Williams; `r` = loss at 1 l/min).
    Power { r: f64, n: f64, cubic: Cubic },
    /// Friction-factor laws (Darcy–Weisbach, power-law fluids): evaluated through `laws`, with a
    /// central-difference gradient; regularised below the flow where the loss reaches `H_REG`.
    Friction {
        model: FrictionEval,
        cubic: Option<Cubic>,
    },
    /// Linear `h = R·q` (open check valve).
    Linear { r: f64 },
    /// Pump: `h = −H(q)`.
    Pump { curve: PumpCurve },
}

#[derive(Debug, Clone)]
struct FrictionEval {
    friction: FrictionModel,
    l_m: f64,
    d_mm: f64,
    profile: CompatProfile,
}

impl FrictionEval {
    fn head(&self, q: f64) -> f64 {
        let qa = q.abs();
        let h = match &self.friction {
            FrictionModel::DarcyColebrook { roughness_m, fluid } => {
                laws::darcy_loss_bar(qa, self.l_m, self.d_mm, *roughness_m, *fluid, self.profile)
            }
            FrictionModel::PowerLaw {
                flow_index,
                consistency_pa_s_n,
                density_kg_m3,
            } => laws::power_law_loss_bar(
                qa,
                self.l_m,
                self.d_mm,
                *flow_index,
                *consistency_pa_s_n,
                *density_kg_m3,
                self.profile,
            ),
            // Hazen–Williams never reaches here (it uses `Law::Power`).
            FrictionModel::HazenWilliams { c, form } => {
                laws::hw_loss_bar(self.l_m, qa, *c, self.d_mm, *form)
            }
        };
        h.copysign(q)
    }

    fn gradient(&self, q: f64) -> f64 {
        let dq = (1.0e-6 * q.abs()).max(1.0e-9);
        (self.head(q + dq) - self.head(q - dq)) / (2.0 * dq)
    }
}

impl Law {
    /// `h = r·|q|^n` regularised at the flow where `r·q^n = H_REG`.
    fn power(r: f64, n: f64) -> Self {
        let q_t = (H_REG_BAR / r).powf(1.0 / n);
        let cubic = Cubic::new(q_t, H_REG_BAR, n * H_REG_BAR / q_t);
        Law::Power { r, n, cubic }
    }

    fn friction(model: FrictionEval) -> Self {
        // Join the cubic where the loss reaches H_REG (bisection on log q between 1e-9 and
        // 1e7 l/min). Laws with a finite gradient at zero (laminar, h ∝ q) are smooth already;
        // the cubic then nearly coincides with them.
        let cubic = if model.head(1.0e7) <= H_REG_BAR {
            None
        } else {
            let (mut lo, mut hi) = (1.0e-9f64.ln(), 1.0e7f64.ln());
            for _ in 0..80 {
                let mid = 0.5 * (lo + hi);
                if model.head(mid.exp()) < H_REG_BAR {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let q_t = hi.exp();
            let (h_t, g_t) = (model.head(q_t), model.gradient(q_t));
            // The C¹ cubic needs a local exponent g·q/h below 3; laminar/turbulent laws are ≤ 2.
            (g_t * q_t < 3.0 * h_t).then(|| Cubic::new(q_t, h_t, g_t))
        };
        Law::Friction { model, cubic }
    }

    /// `(h, g)` at flow `q`.
    fn eval(&self, q: f64) -> (f64, f64) {
        match self {
            Law::Power { r, n, cubic } => {
                if q.abs() < cubic.q_t {
                    cubic.eval(q)
                } else {
                    let qa = q.abs();
                    ((r * qa.powf(*n)).copysign(q), n * r * qa.powf(n - 1.0))
                }
            }
            Law::Friction { model, cubic } => match cubic {
                Some(c) if q.abs() < c.q_t => c.eval(q),
                _ => (model.head(q), model.gradient(q)),
            },
            Law::Linear { r } => (r * q, *r),
            Law::Pump { curve } if q < 0.0 => {
                // Reverse flow meets the closed discharge check valve every fire pump has
                // (EN 12845 10.6, NFPA 20 4.27): below zero flow the head needed rises from the
                // shut-off head with the curve's own slope plus PUMP_REVERSE_BAR_PER_LPM2·q².
                // Extending the curve's first (rising) stretch below zero instead let one pump
                // of two parallel tank + pump supplies drive 3500 l/min backwards through the
                // other at 7.3 bar, a state the solver could not converge in (Dec 2026). The
                // join at q = 0 is smooth (value and gradient), so a pump dead-ended behind a
                // closed check valve settles at zero flow instead of Newton bouncing across a
                // kink.
                let slope = curve.dhead_dq(0.0);
                let head = curve.head_bar(0.0) + slope * q + PUMP_REVERSE_BAR_PER_LPM2 * q * q;
                let g =
                    (slope.abs() - 2.0 * PUMP_REVERSE_BAR_PER_LPM2 * q).max(G_MIN_PUMP_BAR_PER_LPM);
                (-head, g)
            }
            Law::Pump { curve } => {
                // h = −H(q); a falling curve has −H' > 0. A rising stretch (a published
                // curve's pre-peak hump) has −H' < 0; use its magnitude so the Newton
                // correction keeps the right scale instead of relying on the tiny floor
                // (which stagnates on such curves). Flat stretches keep the floor.
                let g = (-curve.dhead_dq(q)).abs().max(G_MIN_PUMP_BAR_PER_LPM);
                (-curve.head_bar(q), g)
            }
        }
    }
}

/// Emitter pseudo-link law `h_e(q) = (q/K)^{1/n}` for `q ≥ 0`, regularised near zero.
#[derive(Debug, Clone)]
struct EmitterLaw {
    k: f64,
    exponent: f64,
    cubic: Cubic,
}

impl EmitterLaw {
    fn new(k: f64, exponent: f64) -> Self {
        // h = (q/K)^m with m = 1/n; join the cubic where h = H_REG, i.e. q_t = K·H_REG^n.
        let m = 1.0 / exponent;
        let q_t = k * H_REG_BAR.powf(exponent);
        let cubic = Cubic::new(q_t, H_REG_BAR, m * H_REG_BAR / q_t);
        EmitterLaw { k, exponent, cubic }
    }

    fn eval(&self, q: f64) -> (f64, f64) {
        if q < self.cubic.q_t {
            self.cubic.eval(q)
        } else {
            let m = 1.0 / self.exponent;
            let base = q / self.k;
            (base.powf(m), m * base.powf(m - 1.0) / self.k)
        }
    }

    /// Flow at gauge pressure `p` (bar), `q = K·p^n` (0 for `p ≤ 0`).
    fn flow(&self, p_bar: f64) -> f64 {
        laws::emitter_flow_lpm(p_bar, self.k, self.exponent)
    }
}

impl Outlet {
    /// An outlet from the SI law `q [m³/s] = k·p[Pa]^n`, closed until initialised.
    fn new(k_si: f64, exponent: f64) -> Self {
        // (l/min)/barⁿ from SI: q_lpm = k·(p_bar·1e5)^n·60000
        let k_native = k_si * 60_000.0 * 10f64.powf(5.0 * exponent);
        Outlet {
            law: EmitterLaw::new(k_native, exponent),
            q: 0.0,
            active: false,
            flips: 0,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Network representation
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pipe,
    CheckValve,
    Pump,
    Fixed,
}

#[derive(Debug, Clone)]
struct Link {
    from: usize,
    to: usize,
    law: Law,
    kind: Kind,
    /// Inner diameter (mm) for the velocity output; 0 for non-pipes.
    d_mm: f64,
    q: f64,
    /// `false` = switched off (closed check valve, stopped pump): `q ≡ 0`, not in `A`.
    active: bool,
    flips: u32,
}

/// One pressure-dependent outlet of a node (a pseudo-link to the atmosphere).
#[derive(Debug, Clone)]
struct Outlet {
    law: EmitterLaw,
    /// Discharge in l/min.
    q: f64,
    /// `false` = closed (gauge pressure ≤ 0): `q ≡ 0`, not in `A`.
    active: bool,
    flips: u32,
}

/// Where an outlet came from, to report its discharge.
#[derive(Debug, Clone, Copy)]
enum OutletSource {
    /// `HydNetwork::emitters[i]`.
    List(usize),
    /// The `HydNodeKind::Emitter` shorthand of a node.
    NodeKind,
}

#[derive(Debug, Clone)]
struct Node {
    /// Head of the atmosphere at this node (gauge 0), `k_s·z − h_ref`, in bar.
    atm: f64,
    /// Known head (bar) of a fixed-pressure node.
    fixed_head: Option<f64>,
    demand: f64,
    /// Pressure-dependent outlets on this node, each with its own law.
    outlets: Vec<(Outlet, OutletSource)>,
}

struct Solver {
    nodes: Vec<Node>,
    /// Length of `HydNetwork::emitters` (reported discharges are indexed by it).
    n_listed_emitters: usize,
    links: Vec<Link>,
    /// Variable index per node (`None` for fixed heads).
    var_of: Vec<Option<usize>>,
    n_var: usize,
    options: SolverOptions,
}

/// CSC pattern of `A` with the value slot of every contribution.
struct Pattern {
    col_ptrs: Vec<usize>,
    row_idx: Vec<usize>,
    diag: Vec<usize>,
    /// Per link with two variable ends: slots of (a,a), (b,b), (a,b), (b,a).
    link: Vec<Option<[usize; 4]>>,
}

impl Solver {
    fn new(network: &HydNetwork, options: &SolverOptions) -> Result<Self, HydError> {
        let n = network.nodes.len();
        if n == 0 {
            return Err(HydError::InvalidInput("network has no nodes".into()));
        }
        if !options.density_kg_m3.is_finite() || options.density_kg_m3 <= 0.0 {
            return Err(HydError::InvalidInput(
                "density must be finite and > 0".into(),
            ));
        }
        let k_s = options.profile.static_head_bar_per_m(options.density_kg_m3);

        let mut nodes = Vec::with_capacity(n);
        let mut var_of = vec![None; n];
        let mut n_var = 0;
        for (i, node) in network.nodes.iter().enumerate() {
            let invalid = |what: &str| HydError::InvalidInput(format!("node {i}: {what}"));
            if !node.elevation_m.is_finite() {
                return Err(invalid("elevation not finite"));
            }
            let mut data = Node {
                atm: k_s * node.elevation_m,
                fixed_head: None,
                demand: 0.0,
                outlets: Vec::new(),
            };
            match node.kind {
                HydNodeKind::Junction { demand_m3s } => {
                    if !demand_m3s.is_finite() {
                        return Err(invalid("demand not finite"));
                    }
                    data.demand = demand_m3s * 60_000.0;
                }
                HydNodeKind::FixedHead { pressure_pa } => {
                    if !pressure_pa.is_finite() {
                        return Err(invalid("pressure not finite"));
                    }
                    data.fixed_head = Some(pressure_pa / 1e5 + k_s * node.elevation_m);
                }
                HydNodeKind::Emitter {
                    k,
                    exponent,
                    min_pressure_pa,
                } => {
                    if !k.is_finite() || k < 0.0 || !exponent.is_finite() || exponent <= 0.0 {
                        return Err(invalid("invalid emitter k/exponent"));
                    }
                    if exponent >= 1.0 {
                        return Err(invalid("emitter exponent must be < 1"));
                    }
                    if !min_pressure_pa.is_finite() || min_pressure_pa < 0.0 {
                        return Err(invalid("min pressure not valid"));
                    }
                    // K = 0 is "no emitter": it never discharges (no pseudo-link at all).
                    if k > 0.0 {
                        data.outlets
                            .push((Outlet::new(k, exponent), OutletSource::NodeKind));
                    }
                }
            }
            if data.fixed_head.is_none() {
                var_of[i] = Some(n_var);
                n_var += 1;
            }
            nodes.push(data);
        }
        for (i, emitter) in network.emitters.iter().enumerate() {
            let invalid = |what: &str| HydError::InvalidInput(format!("emitter {i}: {what}"));
            if emitter.node >= n {
                return Err(HydError::NodeIndexOutOfRange {
                    node: emitter.node,
                    len: n,
                });
            }
            let (k, exponent) = (emitter.k, emitter.exponent);
            if !k.is_finite() || k < 0.0 || !exponent.is_finite() || exponent <= 0.0 {
                return Err(invalid("invalid k/exponent"));
            }
            if exponent >= 1.0 {
                return Err(invalid("exponent must be < 1"));
            }
            if nodes[emitter.node].fixed_head.is_some() {
                return Err(invalid("an outlet cannot sit on a fixed-head node"));
            }
            // K = 0 never discharges; it keeps its slot so its reported flow is 0.
            if k > 0.0 {
                nodes[emitter.node]
                    .outlets
                    .push((Outlet::new(k, exponent), OutletSource::List(i)));
            }
        }
        if nodes.iter().all(|n| n.fixed_head.is_none()) {
            return Err(HydError::NoSupply);
        }
        // Heads are carried relative to the highest fixed head: in nearly static parts of the
        // network every head is then close to 0, so the products p·H of nearly dead links (p up
        // to ~3e9) don't lose the small differences to roundoff (module docs).
        let h_ref = nodes
            .iter()
            .filter_map(|n| n.fixed_head)
            .fold(f64::NEG_INFINITY, f64::max);
        for node in &mut nodes {
            node.atm -= h_ref;
            if let Some(h) = &mut node.fixed_head {
                *h -= h_ref;
            }
        }

        let mut links = Vec::with_capacity(network.links.len());
        for (li, link) in network.links.iter().enumerate() {
            if link.from >= n || link.to >= n {
                return Err(HydError::NodeIndexOutOfRange {
                    node: link.from.max(link.to),
                    len: n,
                });
            }
            let invalid = |what: &str| HydError::InvalidInput(format!("link {li}: {what}"));
            let (law, kind, d_mm) = match &link.law {
                LinkLaw::Pipe {
                    length_m,
                    equiv_length_m,
                    diameter_m,
                    friction,
                } => {
                    if !length_m.is_finite() || !equiv_length_m.is_finite() {
                        return Err(invalid("length not finite"));
                    }
                    let l_m = length_m + equiv_length_m;
                    if l_m <= 0.0 {
                        return Err(invalid("total length (geometric + equivalent) must be > 0"));
                    }
                    if !diameter_m.is_finite() || *diameter_m <= 0.0 {
                        return Err(invalid("diameter must be > 0"));
                    }
                    let d_mm = diameter_m * 1000.0;
                    let law = match friction {
                        FrictionModel::HazenWilliams { c, form } => {
                            if !c.is_finite() || *c <= 0.0 {
                                return Err(invalid("C must be > 0"));
                            }
                            Law::power(laws::hw_loss_bar(l_m, 1.0, *c, d_mm, *form), 1.85)
                        }
                        FrictionModel::DarcyColebrook { roughness_m, fluid } => {
                            if !roughness_m.is_finite()
                                || *roughness_m < 0.0
                                || !fluid.density_kg_m3.is_finite()
                                || fluid.density_kg_m3 <= 0.0
                                || !fluid.kinematic_viscosity_m2_s.is_finite()
                                || fluid.kinematic_viscosity_m2_s <= 0.0
                            {
                                return Err(invalid("invalid roughness or fluid"));
                            }
                            Law::friction(FrictionEval {
                                friction: friction.clone(),
                                l_m,
                                d_mm,
                                profile: options.profile,
                            })
                        }
                        FrictionModel::PowerLaw {
                            flow_index,
                            consistency_pa_s_n,
                            density_kg_m3,
                        } => {
                            let ok = |v: &f64| v.is_finite() && *v > 0.0;
                            if !ok(flow_index) || !ok(consistency_pa_s_n) || !ok(density_kg_m3) {
                                return Err(invalid("invalid power-law fluid"));
                            }
                            Law::friction(FrictionEval {
                                friction: friction.clone(),
                                l_m,
                                d_mm,
                                profile: options.profile,
                            })
                        }
                    };
                    (law, Kind::Pipe, d_mm)
                }
                LinkLaw::Pump { curve } => (
                    Law::Pump {
                        curve: curve.clone(),
                    },
                    Kind::Pump,
                    0.0,
                ),
                LinkLaw::CheckValve => (
                    Law::Linear {
                        r: CHECK_VALVE_RESISTANCE_BAR_PER_LPM,
                    },
                    Kind::CheckValve,
                    0.0,
                ),
                LinkLaw::Ideal => (
                    Law::Linear {
                        r: IDEAL_LINK_RESISTANCE_BAR_PER_LPM,
                    },
                    Kind::Fixed,
                    0.0,
                ),
                LinkLaw::FixedLoss { k } => {
                    if !k.is_finite() || *k <= 0.0 {
                        return Err(invalid("fixed-loss k must be > 0"));
                    }
                    // k [Pa/(m³/s)²] → bar/(l/min)²: Δp_bar = k·q_lpm²/3.6e14
                    (Law::power(k / 3.6e14, 2.0), Kind::Fixed, 0.0)
                }
            };
            links.push(Link {
                from: link.from,
                to: link.to,
                law,
                kind,
                d_mm,
                q: 0.0,
                active: true,
                flips: 0,
            });
        }

        Ok(Solver {
            nodes,
            n_listed_emitters: network.emitters.len(),
            links,
            var_of,
            n_var,
            options: options.clone(),
        })
    }

    fn pattern(&self) -> Pattern {
        let mut entries: Vec<(usize, usize)> = (0..self.n_var).map(|v| (v, v)).collect();
        for l in &self.links {
            if let (Some(a), Some(b)) = (self.var_of[l.from], self.var_of[l.to]) {
                if a != b {
                    entries.push((a, b));
                    entries.push((b, a));
                }
            }
        }
        entries.sort_by_key(|&(row, col)| (col, row));
        entries.dedup();
        let mut col_ptrs = vec![0usize; self.n_var + 1];
        for &(_, col) in &entries {
            col_ptrs[col + 1] += 1;
        }
        for c in 0..self.n_var {
            col_ptrs[c + 1] += col_ptrs[c];
        }
        let slot = |row: usize, col: usize| -> usize {
            let start = col_ptrs[col];
            let rows = &entries[start..col_ptrs[col + 1]];
            // Invariant: every queried (row, col) was inserted above.
            start + rows.partition_point(|&(r, _)| r < row)
        };
        let diag = (0..self.n_var).map(|v| slot(v, v)).collect();
        let link = self
            .links
            .iter()
            .map(|l| match (self.var_of[l.from], self.var_of[l.to]) {
                (Some(a), Some(b)) if a != b => {
                    Some([slot(a, a), slot(b, b), slot(a, b), slot(b, a)])
                }
                _ => None,
            })
            .collect();
        Pattern {
            col_ptrs,
            row_idx: entries.iter().map(|&(r, _)| r).collect(),
            diag,
            link,
        }
    }

    /// Initial state: heads from a static fill of the highest fixed head, emitters active where
    /// that gives positive pressure, pipe flows at 1 ft/s (EPANET) unless seeded by the caller.
    fn initialise(&mut self) -> Result<Vec<f64>, HydError> {
        let h0 = self
            .nodes
            .iter()
            .filter_map(|n| n.fixed_head)
            .fold(f64::NEG_INFINITY, f64::max);
        let heads: Vec<f64> = self
            .nodes
            .iter()
            .map(|n| n.fixed_head.unwrap_or(h0))
            .collect();
        for (j, node) in self.nodes.iter_mut().enumerate() {
            let p = heads[j] - node.atm;
            for (outlet, _) in &mut node.outlets {
                // The same threshold as a restart (`update_active_sets`): a pressure that is
                // positive only by roundoff of the static fill must not open an outlet.
                outlet.active = p > RESTART_BAR;
                outlet.q = if outlet.active {
                    outlet.law.flow(p)
                } else {
                    0.0
                };
            }
        }
        match &self.options.initial_flows_m3s {
            Some(seed) => {
                if seed.len() != self.links.len() {
                    return Err(HydError::InvalidInput(format!(
                        "initial_flows_m3s has length {} but the network has {} links",
                        seed.len(),
                        self.links.len()
                    )));
                }
                if seed.iter().any(|q| !q.is_finite()) {
                    return Err(HydError::InvalidInput(
                        "initial_flows_m3s contains a non-finite value".into(),
                    ));
                }
                for (l, q) in self.links.iter_mut().zip(seed) {
                    l.q = q * 60_000.0;
                }
            }
            None => {
                for l in &mut self.links {
                    l.q = match (&l.kind, &l.law) {
                        (Kind::Pump, Law::Pump { curve }) => {
                            let pts = curve.points();
                            0.5 * (pts[0].0 + pts[pts.len() - 1].0).max(0.0)
                        }
                        (Kind::Pipe, _) => {
                            let area = std::f64::consts::PI * (l.d_mm / 1000.0).powi(2) / 4.0;
                            INITIAL_VELOCITY_M_S * area * 60_000.0
                        }
                        _ => 1.0,
                    };
                }
            }
        }
        Ok(heads)
    }

    fn run(mut self) -> Result<HydSolution, HydError> {
        let mut head = self.initialise()?;
        let pattern = self.pattern();
        let nnz = pattern.row_idx.len();
        let n_var = self.n_var;
        let symbolic = if n_var > 0 {
            let sym = SymbolicSparseColMat::new_checked(
                n_var,
                n_var,
                pattern.col_ptrs.clone(),
                None,
                pattern.row_idx.clone(),
            );
            let mat = SparseColMat::<usize, f64>::new(sym.clone(), vec![0.0; nnz]);
            let chol = SymbolicCholesky::try_new(mat.as_ref().symbolic(), Side::Lower)
                .map_err(|_| HydError::Singular)?;
            Some((sym, chol))
        } else {
            None
        };

        let mut iterations = 0;
        let mut converged = false;
        let mut feasible = false;
        while iterations < self.options.max_iterations {
            iterations += 1;
            check_finite(iterations, "node heads", &head)?;

            // ---- coefficients p = 1/g, y = p·h ----
            let coef: Vec<(f64, f64)> = self
                .links
                .iter()
                .map(|l| {
                    if !l.active {
                        return (0.0, 0.0);
                    }
                    let (h, g) = l.law.eval(l.q);
                    (1.0 / g, h / g)
                })
                .collect();
            // Per node, per outlet: (p, y) of the active pseudo-links.
            let ecoef: Vec<Vec<(f64, f64)>> = self
                .nodes
                .iter()
                .map(|n| {
                    n.outlets
                        .iter()
                        .map(|(o, _)| {
                            if o.active {
                                let (h, g) = o.law.eval(o.q);
                                (1.0 / g, h / g)
                            } else {
                                (0.0, 0.0)
                            }
                        })
                        .collect()
                })
                .collect();

            // ---- nodes without an active path to a known head (floating islands) ----
            let floating = self.floating_nodes();
            self.equalise_floating_heads(&floating, &mut head);

            // ---- assemble and solve A·H = F ----
            if let Some((sym, chol_sym)) = &symbolic {
                let mut values = vec![0.0f64; nnz];
                let mut rhs = vec![0.0f64; n_var];
                for (j, node) in self.nodes.iter().enumerate() {
                    if floating[j] {
                        continue;
                    }
                    if let Some(v) = self.var_of[j] {
                        rhs[v] -= node.demand;
                        for ((outlet, _), &(p, y)) in node.outlets.iter().zip(&ecoef[j]) {
                            if p > 0.0 {
                                values[pattern.diag[v]] += p;
                                rhs[v] += -(outlet.q - y) + p * node.atm;
                            }
                        }
                    }
                }
                for (i, l) in self.links.iter().enumerate() {
                    if !l.active || floating[l.from] || floating[l.to] {
                        continue;
                    }
                    let (p, y) = coef[i];
                    let (va, vb) = (self.var_of[l.from], self.var_of[l.to]);
                    if let Some(a) = va {
                        values[pattern.diag[a]] += p;
                        rhs[a] -= l.q - y;
                        if vb.is_none() {
                            rhs[a] += p * head[l.to];
                        }
                    }
                    if let Some(b) = vb {
                        values[pattern.diag[b]] += p;
                        rhs[b] += l.q - y;
                        if va.is_none() {
                            rhs[b] += p * head[l.from];
                        }
                    }
                    if let Some(s) = pattern.link[i] {
                        values[s[2]] -= p;
                        values[s[3]] -= p;
                    }
                }
                // Floating nodes keep their head (identity rows; their links are left out above).
                for (j, var) in self.var_of.iter().enumerate() {
                    if let (Some(v), true) = (*var, floating[j]) {
                        values[pattern.diag[v]] = 1.0;
                        rhs[v] = head[j];
                    }
                }
                let x = solve_spd(sym, chol_sym, &values, &rhs)?;
                for (j, v) in self.var_of.iter().enumerate() {
                    if let Some(v) = v {
                        head[j] = x[*v];
                    }
                }
            }
            check_finite(iterations, "node heads", &head)?;

            // ---- flow update ----
            // Convergence is judged per element against its own tolerance: the absolute and
            // relative flow tolerances plus the roundoff scale of its update, ε·p·(|H_a|+|H_b|)
            // (a flow change below that is arithmetic noise of the head solve, not progress).
            let flow_tol = self.options.flow_tol_lpm;
            let noise =
                |p: f64, h1: f64, h2: f64| NOISE_FACTOR * f64::EPSILON * p * (h1.abs() + h2.abs());
            // Newton directions (GGA flow update) for links and emitters.
            let link_dir: Vec<f64> = self
                .links
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    if !l.active {
                        return 0.0;
                    }
                    if floating[l.from] || floating[l.to] {
                        return -l.q; // stagnant island: no flow
                    }
                    let (p, y) = coef[i];
                    l.q - y + p * (head[l.from] - head[l.to]) - l.q
                })
                .collect();
            let emitter_dir: Vec<Vec<f64>> = self
                .nodes
                .iter()
                .enumerate()
                .map(|(j, n)| {
                    n.outlets
                        .iter()
                        .zip(&ecoef[j])
                        .map(|((o, _), &(p, y))| {
                            if o.active {
                                -y + p * (head[j] - n.atm)
                            } else {
                                0.0
                            }
                        })
                        .collect()
                })
                .collect();
            // Exact line search on the network content (module docs) once the flows satisfy
            // continuity; before that (first iteration, after a status change) take the full step,
            // which restores continuity.
            let alpha = if feasible {
                self.line_search(&head, &link_dir, &emitter_dir)
            } else {
                1.0
            };

            let mut node_scale = vec![0.0f64; self.nodes.len()];
            for (i, l) in self.links.iter_mut().enumerate() {
                if !l.active {
                    continue;
                }
                let (p, _) = coef[i];
                let dq = alpha * link_dir[i];
                let scale = noise(p, head[l.from], head[l.to]);
                node_scale[l.from] += scale;
                node_scale[l.to] += scale;
                l.q += dq;
            }
            for (j, node) in self.nodes.iter_mut().enumerate() {
                let atm = node.atm;
                for (k, (outlet, _)) in node.outlets.iter_mut().enumerate() {
                    if outlet.active {
                        let (p, _) = ecoef[j][k];
                        node_scale[j] += noise(p, head[j], atm);
                        outlet.q += alpha * emitter_dir[j][k];
                    }
                }
            }
            check_finite(
                iterations,
                "flows",
                &self.links.iter().map(|l| l.q).collect::<Vec<_>>(),
            )?;

            // ---- active sets ----
            let changed = self.update_active_sets(&head);

            // ---- convergence ----
            // A floating island has no defined head and no flow; its nodes (including a fixed
            // demand that cannot be supplied) have nothing to balance.
            let balanced = self
                .mass_residuals()
                .iter()
                .enumerate()
                .filter(|(j, _)| self.var_of[*j].is_some() && !floating[*j])
                .all(|(j, r)| r.abs() <= flow_tol + node_scale[j]);
            // A line search is only valid along continuity-preserving directions.
            feasible = !changed && alpha == 1.0 || (!changed && feasible);
            if !changed
                && balanced
                && self.max_head_residual(&head, &floating) <= self.options.head_tol_bar
            {
                // Complementarity at the solution: an open outlet needs a positive gauge
                // pressure. One that converged at p ≤ 0 (its flow is regularisation noise, the
                // exact answer is "closed") is closed and the iteration continues.
                if self.close_outlets_without_pressure(&head) {
                    feasible = false;
                    continue;
                }
                // An element frozen by the oscillation guard in a state its own law rejects
                // (a closed outlet or check valve with head across it) is no solution: report
                // "not converged" instead of a zero discharge at a positive pressure.
                converged = !self.frozen_state_contradicts(&head);
                break;
            }
        }

        let solution = self.solution(&head, iterations, converged);
        check_finite(iterations, "results", &solution.node_pressure_pa)?;
        Ok(solution)
    }

    /// Nodes with no path of active links to a known head (a fixed-pressure node or an active
    /// emitter, whose far end is the atmosphere). Such an island has no defined head and no flow;
    /// it would make `A` singular, so its nodes are held (module docs).
    fn floating_nodes(&self) -> Vec<bool> {
        let n = self.nodes.len();
        let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); n];
        for l in self.links.iter().filter(|l| l.active) {
            adjacency[l.from].push(l.to);
            adjacency[l.to].push(l.from);
        }
        let mut anchored = vec![false; n];
        let mut stack: Vec<usize> = (0..n)
            .filter(|&j| {
                self.nodes[j].fixed_head.is_some()
                    || self.nodes[j].outlets.iter().any(|(o, _)| o.active)
            })
            .collect();
        for &j in &stack {
            anchored[j] = true;
        }
        while let Some(j) = stack.pop() {
            for &k in &adjacency[j] {
                if !anchored[k] {
                    anchored[k] = true;
                    stack.push(k);
                }
            }
        }
        anchored.iter().map(|a| !a).collect()
    }

    /// A floating island has no defined head and no flow. Holding each node at
    /// its previous head is not enough: after a check valve closed, the nodes
    /// on one side may carry different heads from the iteration before, and
    /// the active links inside the island then keep a head residual that no
    /// flow can settle (the solver reported `NotConverged` at zero supply).
    /// Give every node of a floating component **one** common head instead, so
    /// every internal link satisfies `h(0) = 0 = H_a − H_b`.
    fn equalise_floating_heads(&self, floating: &[bool], head: &mut [f64]) {
        let mut seen = vec![false; self.nodes.len()];
        for start in 0..self.nodes.len() {
            if !floating[start] || seen[start] {
                continue;
            }
            let held = head[start];
            let mut stack = vec![start];
            seen[start] = true;
            while let Some(j) = stack.pop() {
                head[j] = held;
                for l in &self.links {
                    if !l.active {
                        continue;
                    }
                    let other = if l.from == j {
                        l.to
                    } else if l.to == j {
                        l.from
                    } else {
                        continue;
                    };
                    if floating[other] && !seen[other] {
                        seen[other] = true;
                        stack.push(other);
                    }
                }
            }
        }
    }

    /// Step length `α ∈ (0, 1]` minimising the network content along the Newton direction.
    ///
    /// The content `φ(α) = Σ ∫h_i − Σ known heads × flows` is convex for monotone laws, and along
    /// a direction that preserves continuity its derivative is
    /// `φ'(α) = Σ d_i·(h_i(q_i + α·d_i) − (H_a − H_b))` with *any* heads at the variable nodes
    /// (their terms cancel); the freshly solved heads are used. The full Newton step is taken
    /// when `φ'(1) ≤ 0`; otherwise `φ'(α) = 0` is located by bisection.
    fn line_search(&self, head: &[f64], link_dir: &[f64], emitter_dir: &[Vec<f64>]) -> f64 {
        let slope = |alpha: f64| -> f64 {
            let links: f64 = self
                .links
                .iter()
                .zip(link_dir)
                .filter(|(l, _)| l.active)
                .map(|(l, d)| d * (l.law.eval(l.q + alpha * d).0 - (head[l.from] - head[l.to])))
                .sum();
            let emitters: f64 = self
                .nodes
                .iter()
                .enumerate()
                .zip(emitter_dir)
                .map(|((j, n), dirs)| {
                    n.outlets
                        .iter()
                        .zip(dirs)
                        .filter(|((o, _), _)| o.active)
                        .map(|((o, _), d)| d * (o.law.eval(o.q + alpha * d).0 - (head[j] - n.atm)))
                        .sum::<f64>()
                })
                .sum();
            links + emitters
        };
        if slope(1.0) <= 0.0 || slope(0.0) >= 0.0 {
            return 1.0;
        }
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..40 {
            let mid = 0.5 * (lo + hi);
            if slope(mid) > 0.0 {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        hi
    }

    /// Complementarity switching (module docs). Returns `true` if any status changed.
    fn update_active_sets(&mut self, head: &[f64]) -> bool {
        let mut changed = false;
        let floating = self.floating_nodes();
        for l in &mut self.links {
            if l.flips >= MAX_STATUS_FLIPS || !matches!(l.kind, Kind::CheckValve | Kind::Pump) {
                continue;
            }
            let dh = head[l.from] - head[l.to];
            let restart = match (&l.kind, &l.law) {
                // A closed check valve whose downstream side is a floating island has nothing
                // holding it shut (the island has no head): it reopens, and closes again if
                // water then really flows back. Without this an idle pump between a suction and
                // a discharge check valve stayed cut off for good once rounding noise had closed
                // the suction valve, though its shut-off head beat the header (Dec 2026).
                (Kind::CheckValve, _) => dh > RESTART_BAR || (floating[l.to] && !floating[l.from]),
                // A stopped pump restarts when the head it must overcome is below the
                // highest head it can produce. That is the shut-off head of a normally
                // falling curve and the pre-peak maximum of a published hump curve.
                (Kind::Pump, Law::Pump { curve }) => -dh < curve.max_head_bar() - RESTART_BAR,
                _ => false,
            };
            // A check valve closes as soon as its flow reverses. A pump only stops when it would
            // have to deliver more than the highest head it can produce; between shut-off and a
            // hump's peak a forward (unstable) duty point still exists, so it stays active. At
            // zero flow against a closed end it keeps running at shut-off (rounding may make q
            // slightly negative there).
            let stop = match (&l.kind, &l.law) {
                (Kind::Pump, Law::Pump { curve }) => {
                    l.q < 0.0 && -dh > curve.max_head_bar() + RESTART_BAR
                }
                // Reverse flow, not the rounding noise of a link at zero flow.
                _ => l.q < -CHECK_CLOSE_LPM,
            };
            if l.active && stop {
                l.active = false;
                l.q = 0.0;
                l.flips += 1;
                changed = true;
            } else if !l.active && restart {
                l.active = true;
                l.q = 0.0;
                l.flips += 1;
                changed = true;
            }
        }
        // A check valve or pump that just switched changes the heads the outlets see; deciding
        // the outlets on the same, stale heads makes the statuses cycle (two check valves in
        // series and one outlet flipped in a period of three until every element froze, the
        // outlet closed at 7 bar). The outlets are decided on the next iteration.
        if changed {
            return true;
        }
        for (j, node) in self.nodes.iter_mut().enumerate() {
            let p = head[j] - node.atm;
            for (outlet, _) in &mut node.outlets {
                if outlet.flips >= MAX_STATUS_FLIPS {
                    continue;
                }
                if outlet.active && outlet.q <= 0.0 {
                    outlet.active = false;
                    outlet.q = 0.0;
                    outlet.flips += 1;
                    changed = true;
                } else if !outlet.active && p > RESTART_BAR {
                    outlet.active = true;
                    outlet.q = outlet.law.flow(p);
                    outlet.flips += 1;
                    changed = true;
                }
            }
        }
        changed
    }

    /// Whether an element frozen by [`MAX_STATUS_FLIPS`] stayed closed although its restart
    /// condition holds at the final heads.
    fn frozen_state_contradicts(&self, head: &[f64]) -> bool {
        let link = self.links.iter().any(|l| {
            l.flips >= MAX_STATUS_FLIPS
                && !l.active
                && matches!(l.kind, Kind::CheckValve)
                && head[l.from] - head[l.to] > RESTART_BAR
        });
        let outlet = self.nodes.iter().enumerate().any(|(j, node)| {
            let p = head[j] - node.atm;
            node.outlets
                .iter()
                .any(|(o, _)| o.flips >= MAX_STATUS_FLIPS && !o.active && p > RESTART_BAR)
        });
        link || outlet
    }

    /// Closes every open outlet whose gauge pressure is not positive. Returns whether any closed.
    fn close_outlets_without_pressure(&mut self, head: &[f64]) -> bool {
        let mut closed = false;
        for (j, node) in self.nodes.iter_mut().enumerate() {
            let p = head[j] - node.atm;
            for (outlet, _) in &mut node.outlets {
                if outlet.active && p <= 0.0 && outlet.flips < MAX_STATUS_FLIPS {
                    outlet.active = false;
                    outlet.q = 0.0;
                    outlet.flips += 1;
                    closed = true;
                }
            }
        }
        closed
    }

    /// Largest `|h(q) − ΔH|` over active links and emitters, in bar.
    /// Largest law residual over active links and outlets, bar. Elements on a floating island
    /// (cut off by closed check valves or stopped pumps) have no defined head and no flow and
    /// are skipped, as in the balance check: an idle pump between two closed check valves kept
    /// its 8.4 bar shut-off "residual" and the solve never converged (Dec 2026).
    fn max_head_residual(&self, head: &[f64], floating: &[bool]) -> f64 {
        let links = self
            .links
            .iter()
            .filter(|l| l.active && !floating[l.from] && !floating[l.to])
            .map(|l| (l.law.eval(l.q).0 - (head[l.from] - head[l.to])).abs());
        let emitters = self.nodes.iter().enumerate().flat_map(|(j, n)| {
            n.outlets
                .iter()
                .filter(move |(o, _)| o.active && !floating[j])
                .map(move |(o, _)| (o.law.eval(o.q).0 - (head[j] - n.atm)).abs())
        });
        links.chain(emitters).fold(0.0, nan_max)
    }

    /// Per-node balance `Σ q_in − Σ q_out − demand − emitter` in l/min.
    fn mass_residuals(&self) -> Vec<f64> {
        let mut r: Vec<f64> = self
            .nodes
            .iter()
            .map(|n| {
                -n.demand
                    - n.outlets
                        .iter()
                        .filter(|(o, _)| o.active)
                        .map(|(o, _)| o.q)
                        .sum::<f64>()
            })
            .collect();
        for l in &self.links {
            if l.active {
                r[l.from] -= l.q;
                r[l.to] += l.q;
            }
        }
        r
    }

    fn solution(&self, head: &[f64], iterations: usize, converged: bool) -> HydSolution {
        let link_flow_m3s = self.links.iter().map(|l| l.q / 60_000.0).collect();
        let link_velocity = self
            .links
            .iter()
            .map(|l| {
                if l.kind == Kind::Pipe {
                    laws::velocity_mps(l.q, l.d_mm, self.options.profile)
                } else {
                    0.0
                }
            })
            .collect();
        let link_friction_loss = self
            .links
            .iter()
            .map(|l| match l.kind {
                Kind::Pump => 0.0,
                _ if !l.active => 0.0,
                _ => l.law.eval(l.q).0 * 1e5,
            })
            .collect();
        let link_head_gain_pa = self
            .links
            .iter()
            .map(|l| match (&l.law, l.active) {
                (Law::Pump { curve }, true) => curve.head_bar(l.q) * 1e5,
                _ => 0.0,
            })
            .collect();
        // A floating island has no defined head; mark it so the result layer
        // reports "not connected" instead of publishing the held head.
        let floating_nodes = self.floating_nodes();
        let mut emitter_flow_m3s = vec![0.0; self.n_listed_emitters];
        let mut node_emitter_flow_m3s = vec![0.0; self.nodes.len()];
        for (j, node) in self.nodes.iter().enumerate() {
            for (outlet, source) in &node.outlets {
                let q = if outlet.active {
                    outlet.q / 60_000.0
                } else {
                    0.0
                };
                match source {
                    OutletSource::List(i) => emitter_flow_m3s[*i] = q,
                    OutletSource::NodeKind => node_emitter_flow_m3s[j] = q,
                }
            }
        }
        HydSolution {
            emitter_flow_m3s,
            node_emitter_flow_m3s,
            node_pressure_pa: self
                .nodes
                .iter()
                .enumerate()
                .map(|(j, n)| (head[j] - n.atm) * 1e5)
                .collect(),
            link_flow_m3s,
            link_velocity,
            link_friction_loss,
            link_head_gain_pa,
            iterations,
            residuals: self.mass_residuals().iter().map(|r| r / 60_000.0).collect(),
            floating_nodes,
            converged,
        }
    }
}

/// Solve the SPD system `A·x = b` (CSC values over `sym`) with two refinement steps.
fn solve_spd(
    sym: &SymbolicSparseColMat<usize>,
    chol_sym: &SymbolicCholesky<usize>,
    values: &[f64],
    b: &[f64],
) -> Result<Vec<f64>, HydError> {
    let mat = SparseColMat::<usize, f64>::new(sym.clone(), values.to_vec());
    let chol = Cholesky::try_new_with_symbolic(chol_sym.clone(), mat.as_ref(), Side::Lower)
        .map_err(|_| HydError::Singular)?;
    let n = b.len();
    let solve = |rhs: &[f64]| -> Vec<f64> {
        let mut m = Mat::<f64>::zeros(n, 1);
        for (i, v) in rhs.iter().enumerate() {
            m[(i, 0)] = *v;
        }
        chol.solve_in_place(m.as_mut());
        (0..n).map(|i| m[(i, 0)]).collect()
    };
    let mut x = solve(b);
    for _ in 0..2 {
        // r = b − A·x  (A symmetric, stored in full)
        let mut r = b.to_vec();
        let col_ptrs = sym.col_ptrs();
        let row_idx = sym.row_indices();
        for col in 0..n {
            for k in col_ptrs[col]..col_ptrs[col + 1] {
                r[row_idx[k]] -= values[k] * x[col];
            }
        }
        let dx = solve(&r);
        for (xi, di) in x.iter_mut().zip(dx) {
            *xi += di;
        }
    }
    Ok(x)
}

/// `max` that propagates NaN (`f64::max` ignores it).
fn nan_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// Reject a non-finite state as [`HydError::NumericalFailure`].
fn check_finite(iteration: usize, what: &str, values: &[f64]) -> Result<(), HydError> {
    if values.iter().any(|v| !v.is_finite()) {
        return Err(HydError::NumericalFailure {
            iteration,
            what: what.to_string(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{HwForm, HydLink, HydNode};

    fn hw(from: usize, to: usize, l: f64, d: f64) -> HydLink {
        HydLink {
            from,
            to,
            law: LinkLaw::Pipe {
                length_m: l,
                equiv_length_m: 0.0,
                diameter_m: d,
                friction: FrictionModel::HazenWilliams {
                    c: 120.0,
                    form: HwForm::Vds,
                },
            },
        }
    }

    fn supply(bar: f64) -> HydNode {
        HydNode {
            elevation_m: 0.0,
            kind: HydNodeKind::FixedHead {
                pressure_pa: bar * 1e5,
            },
        }
    }

    fn demand(lpm: f64) -> HydNode {
        HydNode {
            elevation_m: 0.0,
            kind: HydNodeKind::Junction {
                demand_m3s: lpm / 60_000.0,
            },
        }
    }

    #[test]
    fn cubic_matches_value_and_slope_and_stays_monotone() {
        for (r, n) in [(8.9e-6, 1.85), (2.9e-12, 1.85), (1.0 / 6400.0, 2.0)] {
            let law = Law::power(r, n);
            let Law::Power { cubic, .. } = &law else {
                unreachable!()
            };
            let q_t = cubic.q_t;
            let (h_in, g_in) = law.eval(q_t * (1.0 - 1e-12));
            let (h_out, g_out) = law.eval(q_t * (1.0 + 1e-12));
            assert!((h_in - h_out).abs() <= 1e-9 * h_out.abs());
            assert!((g_in - g_out).abs() <= 1e-6 * g_out);
            for k in 0..=100 {
                let q = q_t * k as f64 / 100.0;
                let (h, g) = law.eval(q);
                assert!(g > 0.0, "gradient must stay positive");
                // the cubic never deviates from the physical law by more than H_REG
                assert!((h - r * q.powf(n)).abs() <= H_REG_BAR * (1.0 + 1e-9));
            }
            // g(0) = a = (3 − n)/(2n)·g(q_t)
            assert!((law.eval(0.0).1 - (3.0 - n) / (2.0 * n) * g_out).abs() <= 1e-9 * g_out);
        }
    }

    #[test]
    fn transition_flows_are_hydraulically_small() {
        // 1 m DN25 (ID 27.2 mm) and 1 m DN600 (ID 585 mm), C = 120.
        for (d, max_q_t) in [(27.2, 0.2), (585.0, 400.0)] {
            let r = laws::hw_loss_bar(1.0, 1.0, 120.0, d, HwForm::Vds);
            let Law::Power { cubic, .. } = Law::power(r, 1.85) else {
                unreachable!()
            };
            assert!(cubic.q_t < max_q_t, "DN{d}: q_t = {}", cubic.q_t);
        }
        let e = EmitterLaw::new(80.0, 0.5);
        assert!(e.cubic.q_t < 0.03);
    }

    #[test]
    fn single_pipe_matches_hand_computed_pressure() {
        let net = HydNetwork {
            emitters: Vec::new(),
            nodes: vec![supply(5.0), demand(100.0)],
            links: vec![hw(0, 1, 20.0, 0.0533)],
        };
        let sol = solve_checked(&net, &SolverOptions::default()).expect("solve");
        let dp = laws::hw_loss_bar(20.0, 100.0, 120.0, 53.3, HwForm::Vds);
        assert!((sol.node_pressure_pa[1] - (5.0 - dp) * 1e5).abs() < 1e-3);
        assert!((sol.link_flow_m3s[0] * 60_000.0 - 100.0).abs() < 1e-6);
        assert!(sol.iterations <= 10, "{} iterations", sol.iterations);
    }

    #[test]
    fn initial_flow_seed_is_validated() {
        let net = HydNetwork {
            emitters: Vec::new(),
            nodes: vec![supply(5.0), demand(100.0)],
            links: vec![hw(0, 1, 20.0, 0.0533)],
        };
        let mut o = SolverOptions {
            initial_flows_m3s: Some(vec![0.0, 0.0]),
            ..SolverOptions::default()
        };
        assert!(matches!(solve(&net, &o), Err(HydError::InvalidInput(_))));
        o.initial_flows_m3s = Some(vec![f64::NAN]);
        assert!(matches!(solve(&net, &o), Err(HydError::InvalidInput(_))));
        o.initial_flows_m3s = Some(vec![-1.0]);
        let sol = solve_checked(&net, &o).expect("solve from a reversed seed");
        assert!((sol.link_flow_m3s[0] * 60_000.0 - 100.0).abs() < 1e-6);
    }

    #[test]
    fn invalid_inputs_are_rejected() {
        let mut net = HydNetwork {
            emitters: Vec::new(),
            nodes: vec![supply(5.0), demand(100.0)],
            links: vec![hw(0, 1, 20.0, 0.0533)],
        };
        let o = SolverOptions {
            density_kg_m3: f64::NAN,
            ..SolverOptions::default()
        };
        assert!(matches!(solve(&net, &o), Err(HydError::InvalidInput(_))));
        if let LinkLaw::Pipe { friction, .. } = &mut net.links[0].law {
            *friction = FrictionModel::HazenWilliams {
                c: f64::NAN,
                form: HwForm::Vds,
            };
        }
        assert!(matches!(
            solve(&net, &SolverOptions::default()),
            Err(HydError::InvalidInput(_))
        ));
    }

    fn junction() -> HydNode {
        demand(0.0)
    }

    #[test]
    fn listed_outlets_with_different_laws_share_a_node() {
        // One node, a K 80 sprinkler (n = 0.5) and a K 30 nozzle (n = 0.4): each discharges its
        // own law at the common pressure, and the reported discharges close the balance exactly.
        let net = HydNetwork {
            nodes: vec![supply(3.0), junction()],
            links: vec![hw(0, 1, 15.0, 0.0272)],
            emitters: vec![
                crate::types::HydEmitter::metric(1, 80.0, 0.5),
                crate::types::HydEmitter::metric(1, 30.0, 0.4),
            ],
        };
        let sol = solve_checked(&net, &SolverOptions::default()).expect("solve");
        let p_bar = sol.node_pressure_pa[1] / 1e5;
        let q_sprinkler = sol.emitter_flow_m3s[0] * 60_000.0;
        let q_nozzle = sol.emitter_flow_m3s[1] * 60_000.0;
        assert!(
            (q_sprinkler - 80.0 * p_bar.powf(0.5)).abs() < 1e-6,
            "{q_sprinkler}"
        );
        assert!(
            (q_nozzle - 30.0 * p_bar.powf(0.4)).abs() < 1e-6,
            "{q_nozzle}"
        );
        let q_pipe = sol.link_flow_m3s[0] * 60_000.0;
        assert!((q_pipe - q_sprinkler - q_nozzle).abs() < 1e-7, "{q_pipe}");
        // The pipe loss matches the hand formula at that flow.
        let dp = laws::hw_loss_bar(15.0, q_pipe, 120.0, 27.2, HwForm::Vds);
        assert!((3.0 - p_bar - dp).abs() < 1e-9);
    }

    #[test]
    fn listed_outlet_equals_the_node_kind_shorthand() {
        let listed = HydNetwork {
            nodes: vec![supply(2.0), junction()],
            links: vec![hw(0, 1, 30.0, 0.0360)],
            emitters: vec![crate::types::HydEmitter::metric(1, 115.0, 0.5)],
        };
        let shorthand = HydNetwork {
            nodes: vec![supply(2.0), HydNode::sprinkler(0.0, 115.0, 0.5, 0.5)],
            links: vec![hw(0, 1, 30.0, 0.0360)],
            emitters: Vec::new(),
        };
        let a = solve_checked(&listed, &SolverOptions::default()).expect("listed");
        let b = solve_checked(&shorthand, &SolverOptions::default()).expect("shorthand");
        assert_eq!(a.node_pressure_pa, b.node_pressure_pa);
        assert_eq!(a.emitter_flow_m3s[0], b.node_emitter_flow_m3s[1]);
    }

    #[test]
    fn an_outlet_on_a_fixed_head_node_is_rejected() {
        let net = HydNetwork {
            nodes: vec![supply(2.0), junction()],
            links: vec![hw(0, 1, 30.0, 0.0360)],
            emitters: vec![crate::types::HydEmitter::metric(0, 80.0, 0.5)],
        };
        assert!(matches!(
            solve(&net, &SolverOptions::default()),
            Err(HydError::InvalidInput(_))
        ));
    }

    #[test]
    fn non_finite_values_are_a_numerical_failure() {
        assert!(check_finite(3, "x", &[1.0, 2.0]).is_ok());
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(matches!(
                check_finite(3, "x", &[1.0, bad]),
                Err(HydError::NumericalFailure { iteration: 3, .. })
            ));
        }
        assert!(nan_max(0.0, f64::NAN).is_nan());
    }
}
