//! Loss laws (Verlustgesetze) as pure functions.
//!
//! # Units
//! Unless a function name says otherwise, the parameters and results of this module are in the
//! **native metric of the calculation**: pressure **bar**, flow **l/min**,
//! diameter **mm**, length **m**. SI helpers ([`static_head_bar`], [`velocity_si`],
//! [`emitter_flow_si`], [`hw_loss_si`]) are named `_si`/`_bar` accordingly. Every formula cites
//! its public source.
//!
//! The exponents used verbatim:
//! * `1/1.85 = 0.5405405405405405`
//! * `4.87/1.85 = 2.632432432432432`

use crate::profile::CompatProfile;
use crate::types::{Fluid, HwForm};

/// NaN-aware upper clamp: propagates NaN (unlike `f64::min`, which returns the other
/// operand when one is NaN), so a non-finite gradient can never be masked into a finite one.
pub(crate) fn clamp_max_nan(x: f64, max: f64) -> f64 {
    if x.is_nan() {
        f64::NAN
    } else {
        x.min(max)
    }
}

/// NaN-aware lower floor (see [`clamp_max_nan`]).
pub(crate) fn floor_nan(x: f64, floor: f64) -> f64 {
    if x.is_nan() {
        f64::NAN
    } else {
        x.max(floor)
    }
}

/// Hazen–Williams flow exponent `1/1.85`.
pub const HW_EXP_FLOW: f64 = 1.0 / 1.85; // 0.5405405405405405
/// Hazen–Williams diameter exponent `4.87/1.85`.
pub const HW_EXP_DIA: f64 = 4.87 / 1.85; // 2.632432432432432
/// Floor for the head argument of the pipe-head-loss **derivative**, in bar.
///
/// The Hazen–Williams derivative `dQ/dΔp ∝ |Δp|^(1/1.85 − 1)` is unbounded as `Δp → 0`
/// (the low-flow/zero-headloss pathology EPANET faces in its gradient coefficient).
/// We floor the derivative's head argument at `1e-4` bar so the node conductance matrix stays
/// well conditioned (a dead pipe gets a large but *finite* conductance, enforcing ψ ≈ 0 as
/// physics demands). The **flow law itself stays exact** — only the Jacobian is regularised,
/// which changes the iteration path, not the converged solution.
///
/// A common alternative floors only an *exactly* zero head loss at `0.68971` bar
/// (`if (d == 0.0) { d = 0.68971; }`) — sufficient for a 0.1 l/min tolerance but
/// not for ours, and discontinuous at 0; see [`HEADLOSS_DERIV_REGULARISER_BAR`] for
/// that literal (kept for reference/regression).
pub const HEADLOSS_DERIV_HEAD_FLOOR_BAR: f64 = 1.0e-9;
/// Upper bound for any link's conductance `∂q/∂ψ` in l/min per bar.
///
/// The HW/Darcy derivative grows without bound as `ψ → 0` (see
/// [`HEADLOSS_DERIV_HEAD_FLOOR_BAR`]); instead of freezing it at a fixed head — which makes
/// the Jacobian *wrong by a large factor* for every link near zero and turns convergence into
/// a slow linear crawl — we keep the **exact** derivative everywhere and only saturate it at
/// `1e8` l/min/bar. A link is exact while `g_raw < 1e8` (i.e. down to ψ ≈ 1e-10…1e-12 bar
/// depending on the pipe) and becomes a stiff-but-finite "rigid" link below that, which is the
/// correct physical limit (a dead pipe constrains ψ ≈ 0). The cap must stay within ~2 orders
/// of the *true* derivative at roundoff-level ψ (~1e10–1e11), otherwise the mode conflict
/// between dead and live links forces vanishing line-search steps; `1e8` keeps the node-matrix
/// condition number around 1e6 at worst — safe in double precision for the flows involved.
pub const MAX_LINK_CONDUCTANCE_LPM_PER_BAR: f64 = 1.0e8;
/// The exact-zero regulariser for the head-loss derivative, in bar.
/// Superseded by [`HEADLOSS_DERIV_HEAD_FLOOR_BAR`] in this engine (see there);
/// kept as a compatibility literal.
pub const HEADLOSS_DERIV_REGULARISER_BAR: f64 = 0.68971;
/// Floor for the emitter pressure argument of the discharge **derivative**, in bar.
///
/// A fixed implementation sets the emitter derivative to 0 below 0.01 bar — a Jacobian
/// hole exactly where the low-pressure emitters need the most correction, invisible at a
/// 0.1 l/min tolerance.
/// We instead evaluate the exact `K·n·p^(n−1)` for `p > 0`, saturating at
/// [`MAX_LINK_CONDUCTANCE_LPM_PER_BAR`] (exact down to p ≈ 1e-9 bar), and `0` for `p ≤ 0`
/// (the flat clamp region — the exact derivative there); again only the Jacobian is affected.
pub const EMITTER_DERIV_PRESSURE_FLOOR_BAR: f64 = 1.0e-6;

/// The flow-law constant of the Hazen–Williams law for a given standard form:
/// `Q [l/min] = k_hw · C · D[mm]^2.632432… · Δp[bar]^0.540540… / L[m]^0.540540…`.
///
/// * [`HwForm::Vds`] / [`HwForm::Nfpa`] → `605000^(-1/1.85)`, the exact −1/1.85 power of the
///   standards' SI constant `6.05·10⁵` (VdS F-01, NFPA 27.2.2.1.2; FM F-10 with A-01).
/// * the compatibility form → the truncated literal `0.00074942`
///   (3.6 ppm below the exact value).
pub fn hw_flow_constant(form: HwForm) -> f64 {
    match form {
        HwForm::Vds | HwForm::Nfpa => 605_000f64.powf(-1.0 / 1.85),
        HwForm::TruncatedConstant => 0.00074942,
        HwForm::GgaComparison => epanet_gga_loss_constant().powf(-1.0 / 1.85),
    }
}

/// The SI loss constant implied by the GGA/EPANET pipe law:
/// `4.727 · 0.0981 · 304.8^4.87 / 1699.0107956^1.85`
/// (EPANET's `4.727`, mm→ft `304.8`, l/min→cfs `1699.0107956`, 0.0981 bar per m water
/// column; the length's m→ft factor cancels against head ft→m). ≈ 613 119 = 1.0134 × 6.05·10⁵.
pub fn epanet_gga_loss_constant() -> f64 {
    4.727 * 0.0981 * 304.8f64.powf(4.87) / 1_699.010_795_6_f64.powf(1.85)
}

/// The loss-law constant of the Hazen–Williams law for a given standard form:
/// `Δp [bar] = k_loss · L · Q^1.85 / (C^1.85 · D^4.87)` (Q l/min, D mm, L m).
///
/// * [`HwForm::Vds`] / [`HwForm::Nfpa`] → `6.05·10⁵`, the standards' SI constant
///   (VdS F-01, NFPA 27.2.2.1.2; FM F-10 with A-01).
/// * the compatibility form → `0.00074942^(-1.85)`, the constant implied by the
///   flow-form literal (3.6 ppm · 1.85 above 6.05·10⁵).
///
/// Exactly the inverse of [`hw_flow_constant`]: `k_loss = k_flow^(-1.85)`.
pub fn hw_loss_constant(form: HwForm) -> f64 {
    hw_flow_constant(form).powf(-1.85)
}

/// Hazen–Williams friction loss (Reibungsverlust) `Δp` in bar.
///
/// `p = 6.05·10⁵ · L · Q^1.85 / (C^1.85 · d^4.87)` (VdS F-01, NFPA 27.2.2.1.2, FM F-10),
/// p bar, Q l/min (taken absolute), d mm, L m (geometric + equivalent length).
/// Returns 0 for a degenerate pipe (`L ≤ 0` or `d ≤ 0`).
pub fn hw_loss_bar(length_m: f64, q_lpm: f64, c: f64, d_mm: f64, form: HwForm) -> f64 {
    if length_m <= 0.0 || d_mm <= 0.0 || c <= 0.0 {
        return 0.0;
    }
    let q = q_lpm.abs();
    hw_loss_constant(form) * length_m * q.powf(1.85) / (c.powf(1.85) * d_mm.powf(4.87))
}

/// Inverse of [`hw_loss_bar`]: signed flow `Q` in l/min for a head loss `dp_bar` (≥ 0).
pub fn hw_flow_lpm(dp_bar: f64, length_m: f64, c: f64, d_mm: f64, form: HwForm) -> f64 {
    if length_m <= 0.0 || d_mm <= 0.0 || c <= 0.0 || dp_bar <= 0.0 {
        return 0.0;
    }
    let magnitude = hw_flow_constant(form)
        * (dp_bar * c.powf(1.85) * d_mm.powf(4.87) / length_m).powf(HW_EXP_FLOW);
    magnitude.copysign(dp_bar)
}

/// Derivative `dQ/d(Δp)` of the Hazen–Williams law in l/min per bar, for the Newton solver.
///
/// Exact derivative of [`hw_loss_bar`]'s inverse: `K·D^2.6324·0.540540·|Δp|^(-0.459459)`,
/// with the head argument floored at [`HEADLOSS_DERIV_HEAD_FLOOR_BAR`] (module docs — the
/// low-flow treatment; a common alternative floors only an exact 0 at 0.68971 and uses the
/// *rounded* exponents 2.63/0.54/0.46; we use the exact exponents, which
/// changes only the iteration path, not the converged result).
pub fn hw_dq_ddp_lpm_per_bar(dp_bar: f64, length_m: f64, c: f64, d_mm: f64, form: HwForm) -> f64 {
    if length_m <= 0.0 || d_mm <= 0.0 || c <= 0.0 {
        return 0.0;
    }
    let d = floor_nan(dp_bar.abs(), HEADLOSS_DERIV_HEAD_FLOOR_BAR);
    clamp_max_nan(
        hw_flow_constant(form)
            * length_m.powf(-HW_EXP_FLOW)
            * c
            * d_mm.powf(HW_EXP_DIA)
            * HW_EXP_FLOW
            * d.powf(HW_EXP_FLOW - 1.0),
        MAX_LINK_CONDUCTANCE_LPM_PER_BAR,
    )
}

/// Hazen–Williams friction loss in **SI** (Pa) from SI inputs: `hw_loss_bar` with
/// Q in m³/s → l/min, d in m → mm, Δp bar → Pa (SI form).
pub fn hw_loss_si(length_m: f64, q_m3s: f64, c: f64, d_m: f64, form: HwForm) -> f64 {
    hw_loss_bar(length_m, q_m3s * 60_000.0, c, d_m * 1_000.0, form) * 1e5
}

/// Darcy–Weisbach friction factor: laminar `64/Re` up to `Re = 2350`, above it the
/// full **Colebrook–White** equation for every turbulent flow ([`colebrook_friction_factor`]).
///
/// A common textbook approximation splits the turbulent range
/// into a smooth-pipe law below `65·D/ε` and a fully-rough law above `1300·D/ε`. That
/// approximation jumps by +15…25 % at `65·D/ε` for sprinkler pipe and under-predicts the loss
/// below it (14 % on a DN50 case). Colebrook–White is continuous, contains both
/// limits and is the Moody chart the standards refer to, so it is used throughout.
///
/// * `d_over_e` is `D/ε` (both in mm). `f64::INFINITY` is a hydraulically smooth pipe (ε = 0).
///   `D/ε ≤ 0` is not a physical pipe and gives `NaN`, so the solver reports it instead of
///   pricing the pipe without friction.
/// * Returns the guard value `10.0` for `Re = 0`.
pub fn darcy_friction_factor(re: f64, d_over_e: f64) -> f64 {
    if re.is_nan() || d_over_e.is_nan() || d_over_e <= 0.0 {
        return f64::NAN; // non-finite / non-physical input propagates (never a finite factor)
    }
    if re == 0.0 {
        return 10.0; // guard value for Re = 0 (no flow)
    }
    if re <= 2350.0 {
        return 64.0 / re;
    }
    colebrook_friction_factor(re, d_over_e)
}

/// Smooth-pipe branch of [`darcy_friction_factor`]: fixed-point iteration on
/// `f = (2·log10(√f·Re/2.51))⁻²` with relative tolerance 1e-3, ≤ 100 iterations
/// (guard `f = 0.0` after 100 iterations).
pub fn smooth_pipe_friction_factor(re: f64) -> f64 {
    if re.is_nan() {
        return f64::NAN;
    }
    let mut f: f64 = 0.02;
    for i in 0..100 {
        let t = (f.sqrt() * re / 2.51).log10();
        let f2 = 1.0 / ((t + t) * (t + t));
        if (f2 - f).abs() / f < 0.001 {
            return f2;
        }
        f = (f + f2) * 0.5;
        if i > 99 {
            return 0.0;
        }
    }
    0.0
}

/// Full Colebrook–White equation `1/√f = −2·log10(ε/(3.71·D) + 2.51/(Re·√f))`
/// (`d_over_e = D/ε`; `f64::INFINITY` gives the smooth-pipe Prandtl law).
///
/// Damped fixed-point iteration to a relative change of 1e-12 (a 1e-3 tolerance
/// leaves up to 0.1 % in `f`). If the cap of 200 iterations is reached, the last iterate is
/// returned: never `0`, which would price the pipe without friction.
pub fn colebrook_friction_factor(re: f64, d_over_e: f64) -> f64 {
    if re.is_nan() || d_over_e.is_nan() || d_over_e <= 0.0 {
        return f64::NAN;
    }
    let mut f: f64 = 0.02;
    for _ in 0..200 {
        let t = (2.51 / (f.sqrt() * re) + 1.0 / (d_over_e * 3.71)).log10();
        let f2 = 1.0 / ((t * -2.0) * (t * -2.0));
        if (f2 - f).abs() / f < 1.0e-12 {
            return f2;
        }
        f = (f + f2) * 0.5;
    }
    f
}

/// Reynolds number `Re = v·D/ν` from the native-unit quantities (`v` computed exactly here).
pub fn reynolds(q_lpm: f64, d_mm: f64, nu_m2_s: f64) -> f64 {
    if nu_m2_s <= 0.0 || d_mm <= 0.0 {
        return 0.0;
    }
    let q_m3s = q_lpm / 60_000.0;
    let d_m = d_mm / 1_000.0;
    let area = std::f64::consts::PI * d_m * d_m / 4.0;
    let v = q_m3s / area;
    v * d_m / nu_m2_s
}

/// Darcy–Weisbach friction loss (Reibungsverlust) in bar for a native-unit flow.
///
/// Uses the native flow form: with
/// `k_darcy = [`CompatProfile::darcy_constant`]` (0.3·π),
/// `Δp [bar] = f · 2·L·ρ · Q² / (k_darcy² · d⁵)` — algebraically identical to
/// `Δp = f·(L/d)·ρv²/2` (verified: Q l/min, d mm, ρ kg/m³, L m).
/// `f` follows [`darcy_friction_factor`] at the flow's own Reynolds number.
pub fn darcy_loss_bar(
    q_lpm: f64,
    length_m: f64,
    d_mm: f64,
    roughness_m: f64,
    fluid: Fluid,
    profile: CompatProfile,
) -> f64 {
    if length_m <= 0.0 || d_mm <= 0.0 || q_lpm == 0.0 {
        return 0.0;
    }
    let d_over_e = d_mm / (roughness_m * 1_000.0); // D / ε (ε = 0 → D/ε = ∞ → smooth pipe)
    let f = darcy_friction_factor(
        reynolds(q_lpm, d_mm, fluid.kinematic_viscosity_m2_s),
        d_over_e,
    );
    let k = profile.darcy_constant();
    f * 2.0 * length_m * fluid.density_kg_m3 * q_lpm * q_lpm / (k * k * d_mm.powi(5))
}

/// Inverse of [`darcy_loss_bar`] by Picard (fixed-point) iteration on the flow-dependent friction
/// factor: `Q ← k_darcy/√(2Lρ) · √(d⁵·Δp/f(Q))`, starting from `q_guess_lpm`
/// (the same scheme across Newton iterations — `f` is evaluated at the
/// flow of the previous iteration). Returns 0 for `Δp ≤ 0`.
pub fn darcy_flow_lpm(
    dp_bar: f64,
    length_m: f64,
    d_mm: f64,
    roughness_m: f64,
    fluid: Fluid,
    profile: CompatProfile,
    q_guess_lpm: f64,
) -> f64 {
    if length_m <= 0.0 || d_mm <= 0.0 || dp_bar <= 0.0 {
        return 0.0;
    }
    let k = profile.darcy_constant() / (2.0 * length_m * fluid.density_kg_m3).sqrt();
    let d_over_e = d_mm / (roughness_m * 1_000.0); // D/ε (ε = 0 → ∞ → smooth pipe)
    let nu = fluid.kinematic_viscosity_m2_s;
    let mut q = q_guess_lpm.abs();
    if q == 0.0 {
        q = 1.0;
    }
    for _ in 0..100 {
        let f = darcy_friction_factor(reynolds(q, d_mm, nu), d_over_e);
        if f <= 0.0 {
            return 0.0;
        }
        let q_new = k * (d_mm.powi(5) * dp_bar / f).sqrt();
        if (q_new - q).abs() <= 1e-12 * q.max(1.0) {
            return q_new;
        }
        q = q_new;
    }
    q
}

/// Newton derivative `dQ/d(Δp)` of the Darcy law in l/min per bar:
/// `deriv = sqrt(d⁵/((s·d)·f)) · K · 0.5`, i.e. `Q/(2·Δp)`, with the same zero-headloss
/// regulariser as the HW derivative.
pub fn darcy_dq_ddp_lpm_per_bar(
    dp_bar: f64,
    length_m: f64,
    d_mm: f64,
    roughness_m: f64,
    fluid: Fluid,
    profile: CompatProfile,
    q_guess_lpm: f64,
) -> f64 {
    let d = floor_nan(dp_bar.abs(), HEADLOSS_DERIV_HEAD_FLOOR_BAR);
    let q = darcy_flow_lpm(d, length_m, d_mm, roughness_m, fluid, profile, q_guess_lpm);
    if q == 0.0 {
        return 0.0;
    }
    // q = k·√(d⁵·d/f) with k = k_darcy/√(2Lρ)  →  dq/dd = q/(2d)
    clamp_max_nan(q / (2.0 * d), MAX_LINK_CONDUCTANCE_LPM_PER_BAR)
}

/// Power-law (Metzner–Reed) friction factor: generalized Reynolds number
/// `Re = v^(2−n)·ρ·8·D^n / ((2(3n+1)/n)^n · K)` and a smooth/blended fit
/// `f = (s/d_blend + (16/Re)(1−s))·4` with the constants 875/2100 (blend), 0.0682, 2.39, 1.87,
/// 1.79·10⁻⁴, 0.757, 0.414. Returns the guard `10.0` for `q = 0`.
///
/// `n = 1.0` (Newtonian) falls back to an effective kinematic viscosity and the Darcy factor.
pub fn power_law_friction_factor(
    q_lpm: f64,
    d_mm: f64,
    flow_index_n: f64,
    consistency_pa_s_n: f64,
    density_kg_m3: f64,
) -> f64 {
    if q_lpm == 0.0 {
        return 10.0; // guard value for no flow
    }
    let d_m = d_mm / 1_000.0;
    let area = std::f64::consts::PI * d_m * d_m / 4.0;
    let v = (q_lpm / 60_000.0) / area;
    if flow_index_n == 1.0 {
        // Newtonian fall-through: ν_eff = k/ρ (spec formula with n = 1), then Darcy.
        let nu_eff = consistency_pa_s_n / density_kg_m3;
        // A premix pipe has no roughness input: a smooth pipe is D/ε = ∞ (0 would
        // mean infinitely rough and gave f = 0, i.e. no friction at all).
        return darcy_friction_factor(v * d_m / nu_eff, f64::INFINITY);
    }
    if consistency_pa_s_n <= 0.0 || density_kg_m3 <= 0.0 {
        return 10.0;
    }
    let n = flow_index_n;
    let re = (v.powf(2.0 - n) * density_kg_m3 * 8.0 * d_m.powf(n))
        / (((2.0 * (3.0 * n + 1.0) / n).powf(n)) * consistency_pa_s_n);
    if re <= 0.0 {
        return 10.0;
    }
    let s = 1.0 / (4f64.powf(-(re - ((1.0 - n) * 875.0 + 2100.0))) + 1.0);
    let a = ((n.powf(-0.5) * 0.0682) / re.powf(1.0 / (n * 2.39 + 1.87))).powf(-8.0);
    let b = (std::f64::consts::E.powf(n * -5.24) * 1.79e-4 * re.powf(n * 0.757 + 0.414)).powf(-8.0);
    let d_blend = (a + b).powf(0.125);
    (s / d_blend + (16.0 / re) * (1.0 - s)) * 4.0
}

/// Power-law friction loss in bar: the same resistance form as [`darcy_loss_bar`] with the
/// Metzner–Reed factor (model 1 and model 2 share the `K`).
pub fn power_law_loss_bar(
    q_lpm: f64,
    length_m: f64,
    d_mm: f64,
    flow_index_n: f64,
    consistency_pa_s_n: f64,
    density_kg_m3: f64,
    profile: CompatProfile,
) -> f64 {
    if length_m <= 0.0 || d_mm <= 0.0 || q_lpm == 0.0 {
        return 0.0;
    }
    let f = power_law_friction_factor(q_lpm, d_mm, flow_index_n, consistency_pa_s_n, density_kg_m3);
    let k = profile.darcy_constant();
    f * 2.0 * length_m * density_kg_m3 * q_lpm * q_lpm / (k * k * d_mm.powi(5))
}

/// Inverse of [`power_law_loss_bar`] (Picard on the flow-dependent factor, like
/// [`darcy_flow_lpm`]). Returns 0 for `Δp ≤ 0`.
///
/// (Unit-heavy signature, one parameter per physical quantity — kept flat on purpose.)
#[allow(clippy::too_many_arguments)]
pub fn power_law_flow_lpm(
    dp_bar: f64,
    length_m: f64,
    d_mm: f64,
    flow_index_n: f64,
    consistency_pa_s_n: f64,
    density_kg_m3: f64,
    profile: CompatProfile,
    q_guess_lpm: f64,
) -> f64 {
    if length_m <= 0.0 || d_mm <= 0.0 || dp_bar <= 0.0 {
        return 0.0;
    }
    let k = profile.darcy_constant() / (2.0 * length_m * density_kg_m3).sqrt();
    let mut q = q_guess_lpm.abs();
    if q == 0.0 {
        q = 1.0;
    }
    for _ in 0..100 {
        let f = power_law_friction_factor(q, d_mm, flow_index_n, consistency_pa_s_n, density_kg_m3);
        if f <= 0.0 {
            return 0.0;
        }
        let q_new = k * (d_mm.powi(5) * dp_bar / f).sqrt();
        if (q_new - q).abs() <= 1e-12 * q.max(1.0) {
            return q_new;
        }
        q = q_new;
    }
    q
}

/// Emitter (sprinkler/nozzle) discharge `Q = K·p^n` in l/min for `p` in bar and a native
/// coefficient `k` in (l/min)/barⁿ (VdS F-05).
/// Negative pressure does not discharge (clamped at 0).
pub fn emitter_flow_lpm(p_bar: f64, k: f64, exponent: f64) -> f64 {
    if p_bar <= 0.0 {
        return 0.0;
    }
    k * p_bar.powf(exponent)
}

/// Emitter discharge in SI: `q [m³/s] = k · p[Pa]^n` with `k` from [`HydNodeKind::Emitter`](crate::types::HydNodeKind::Emitter).
pub fn emitter_flow_si(p_pa: f64, k_si: f64, exponent: f64) -> f64 {
    if p_pa <= 0.0 {
        return 0.0;
    }
    k_si * p_pa.powf(exponent)
}

/// Derivative `dQ/dp` of [`emitter_flow_lpm`] in l/min per bar, for the Newton solver.
///
/// Mathematically exact `K·n·p^(n-1)` with the pressure floored at
/// [`EMITTER_DERIV_PRESSURE_FLOOR_BAR`] (see the constant for why we differ from the
/// zero-below-0.01-bar rule). A fixed implementation hard-codes `p^0.6` in the denominator
/// (exact only for `n = 0.4`); we use the exact exponent — this changes only the iteration path.
pub fn emitter_dq_dp_lpm_per_bar(p_bar: f64, k: f64, exponent: f64) -> f64 {
    if p_bar <= 0.0 {
        // Flat clamp region: q = 0 identically for p ≤ 0 (no inflow from the atmosphere),
        // so the exact derivative is 0 — using anything else (e.g. a floored p) makes the
        // Newton step vanish while the residual cannot move (stagnation).
        return 0.0;
    }
    clamp_max_nan(
        k * exponent * p_bar.powf(exponent - 1.0),
        MAX_LINK_CONDUCTANCE_LPM_PER_BAR,
    )
}

/// Static head (Statikkopf / Höhendifferenz) in bar for a height difference `dz_m` in m and a
/// fluid density `rho_kg_m3`: `Δp = dz · 9.81 · ρ / 10⁵`.
/// For ρ = 1000 this is exactly `0.0981` bar/m.
pub fn static_head_bar(dz_m: f64, rho_kg_m3: f64) -> f64 {
    dz_m * 9.81 * rho_kg_m3 / 100_000.0
}

/// Flow velocity `v [m/s] = |Q [l/min]| · k_vel / D[mm]²` with the profile's velocity constant.
/// No velocity limit is applied here (NFPA 27.2.1.4;
/// VdS F-03 limits are design-layer checks).
pub fn velocity_mps(q_lpm: f64, d_mm: f64, profile: CompatProfile) -> f64 {
    if d_mm == 0.0 {
        return 0.0;
    }
    q_lpm.abs() * profile.velocity_constant() / (d_mm * d_mm)
}

/// Exact SI velocity `v = q/A` in m/s (F-08 / VdS P-08) — cross-check for [`velocity_mps`].
pub fn velocity_si(q_m3s: f64, d_m: f64) -> f64 {
    if d_m == 0.0 {
        return 0.0;
    }
    let area = std::f64::consts::PI * d_m * d_m / 4.0;
    q_m3s.abs() / area
}

/// C-correction factor for equivalent lengths, `k_C = (C/120)^1.85` (FM F-13/Table 13,
/// NFPA 27.2.3.2.1, VdS table footnote). Applied by the model→solver conversion layer
/// when it assembles `equiv_length_m`; provided here because it is part of the loss law set.
pub fn equivalent_length_c_factor(c: f64) -> f64 {
    (c / 120.0).powf(1.85)
}

// ---------------------------------------------------------------------------
// US-unit forms (NFPA 13 / FM DS 3-0 are published in US units).
// ---------------------------------------------------------------------------

/// US Hazen–Williams friction loss per foot in psi/ft: `4.52·Q^1.85/(C^1.85·d^4.87)`
/// (FM F-10 US, NFPA 27.2.2.1.1; Q in gpm, d in inches).
pub fn hw_loss_us_psi_per_ft(q_gpm: f64, c: f64, d_in: f64) -> f64 {
    4.52 * q_gpm.abs().powf(1.85) / (c.powf(1.85) * d_in.powf(4.87))
}

/// US Hazen–Williams friction loss in psi over `l_ft` feet (FM F-10 US form).
pub fn hw_loss_us_psi(q_gpm: f64, l_ft: f64, c: f64, d_in: f64) -> f64 {
    hw_loss_us_psi_per_ft(q_gpm, c, d_in) * l_ft
}

/// US Darcy–Weisbach friction loss in psi: `0.000216 · f · L · ρ · Q² / d⁵`
/// (FM F-20 US; Q gpm, L ft, ρ lb/ft³, d inches). The NFPA 13 Handbook example
/// uses this with `f = 0.044` and expects 14.9 psi.
pub fn darcy_loss_us_psi(q_gpm: f64, l_ft: f64, rho_lb_ft3: f64, d_in: f64, f: f64) -> f64 {
    0.000216 * f * l_ft * rho_lb_ft3 * q_gpm.abs().powi(2) / d_in.powi(5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;

    // ---- VdS test vectors (derived from F-01/F-02/F-05) ----

    #[test]
    fn vds_tv04_hw_loss() {
        // TV-04: DN 50, ID 55.7 mm, C = 120, L = 10 m, Q = 500 l/min → p = 0.2667 bar.
        let p = hw_loss_bar(10.0, 500.0, 120.0, 55.7, HwForm::Vds);
        assert_relative_eq!(p, 0.2667, max_relative = 2e-3);
    }

    #[test]
    fn vds_tv05_hw_loss() {
        // TV-05: DN 100, ID 107.9 mm, C = 120, L = 100 m, Q = 1500 l/min → p = 0.8133 bar.
        let p = hw_loss_bar(100.0, 1500.0, 120.0, 107.9, HwForm::Vds);
        assert_relative_eq!(p, 0.8133, max_relative = 2e-3);
    }

    #[test]
    fn vds_tv06_hw_loss() {
        // TV-06: DN 25, ID 27.2 mm, C = 120, L = 3 m, Q = 100 l/min → p = 0.1337 bar.
        let p = hw_loss_bar(3.0, 100.0, 120.0, 27.2, HwForm::Vds);
        assert_relative_eq!(p, 0.1337, max_relative = 2e-3);
    }

    #[test]
    fn vds_tv07_static_head() {
        // TV-07: h = 45 m → 4.41 bar (VdS prints the 0.098 rounding of 0.0981).
        let p = static_head_bar(45.0, 1000.0);
        assert_relative_eq!(p, 0.0981 * 45.0, max_relative = 1e-12);
        assert_relative_eq!(p, 4.41, max_relative = 2e-3);
    }

    #[test]
    fn vds_tv08_emitter_discharge() {
        // TV-08: K = 80 at 0.50 bar → 56.57 l/min; K = 57 at 0.70 bar → 47.69;
        // K = 80 at 0.35 bar → 47.33; K = 115 at 1.0 bar → 115.00.
        assert_relative_eq!(
            emitter_flow_lpm(0.50, 80.0, 0.5),
            56.57,
            max_relative = 2e-3
        );
        assert_relative_eq!(
            emitter_flow_lpm(0.70, 57.0, 0.5),
            47.69,
            max_relative = 2e-3
        );
        assert_relative_eq!(
            emitter_flow_lpm(0.35, 80.0, 0.5),
            47.33,
            max_relative = 2e-3
        );
        assert_relative_eq!(
            emitter_flow_lpm(1.0, 115.0, 0.5),
            115.00,
            max_relative = 2e-3
        );
    }

    // ---- NFPA 13 / FM US-unit worked examples ----

    #[test]
    fn nfpa_handbook_hw_psi_per_ft() {
        // NFPA 13 Handbook velocity-pressure example: 39 gpm, C=120, d=1.049 in
        // → F = 0.448 psi/ft.
        let p = hw_loss_us_psi_per_ft(39.0, 120.0, 1.049);
        assert_relative_eq!(p, 0.448, max_relative = 2e-3);
    }

    #[test]
    fn nfpa_handbook_darcy_and_hw_psi() {
        // NFPA 13 Handbook Darcy example: 160 gpm, 10 ft, ρ = 66.3 lb/ft³,
        // d = 1.61 in, f = 0.044 → ΔP = 14.9 psi; HW comparison → 7.6 psi.
        let darcy = darcy_loss_us_psi(160.0, 10.0, 66.3, 1.61, 0.044);
        assert_relative_eq!(darcy, 14.9, max_relative = 5e-3);
        let hw = hw_loss_us_psi(160.0, 10.0, 120.0, 1.61);
        assert_relative_eq!(hw, 7.6, max_relative = 5e-3);
    }

    // ---- FM / NFPA / VdS C-correction of equivalent lengths ----

    #[test]
    fn c_correction_factors_match_standards() {
        // NFPA 27.2.3.2.1 row: 0.713 / 1.16 / 1.33 / 1.51 for C = 100/130/140/150
        // (FM Table 13 and VdS table footnote carry the same rule).
        assert_relative_eq!(
            equivalent_length_c_factor(100.0),
            0.713,
            max_relative = 5e-3
        );
        assert_relative_eq!(equivalent_length_c_factor(130.0), 1.16, max_relative = 5e-3);
        assert_relative_eq!(equivalent_length_c_factor(140.0), 1.33, max_relative = 5e-3);
        assert_relative_eq!(equivalent_length_c_factor(150.0), 1.51, max_relative = 5e-3);
        assert_relative_eq!(equivalent_length_c_factor(120.0), 1.0, max_relative = 1e-14);
    }

    // ---- internal consistency / round trips ----

    #[test]
    fn hw_loss_flow_roundtrip() {
        for (l, q, c, d) in [
            (10.0, 500.0, 120.0, 55.7),
            (37.5, 42.3, 100.0, 26.9),
            (120.0, 3000.0, 140.0, 107.1),
        ] {
            let p = hw_loss_bar(l, q, c, d, HwForm::Vds);
            let q2 = hw_flow_lpm(p, l, c, d, HwForm::Vds);
            assert_relative_eq!(q2, q, max_relative = 1e-12);
            // derivative consistency: dQ/dp ≈ finite difference
            let g = hw_dq_ddp_lpm_per_bar(p, l, c, d, HwForm::Vds);
            let eps = p * 1e-6;
            let g_fd = (hw_flow_lpm(p + eps, l, c, d, HwForm::Vds) - q) / eps;
            assert_relative_eq!(g, g_fd, max_relative = 1e-5);
        }
    }

    #[test]
    fn hw_flow_zero_head_is_regularised() {
        // At Δp = 0 the derivative must be finite (zero-flow treatment).
        let g = hw_dq_ddp_lpm_per_bar(0.0, 10.0, 120.0, 53.0, HwForm::Vds);
        assert!(g.is_finite() && g > 0.0, "g = {g}");
        assert_eq!(hw_flow_lpm(0.0, 10.0, 120.0, 53.0, HwForm::Vds), 0.0);
    }

    #[test]
    fn darcy_friction_factor_regimes() {
        // Laminar branch: 64/Re below 2350.
        assert_relative_eq!(
            darcy_friction_factor(1000.0, 20.0),
            64.0 / 1000.0,
            max_relative = 1e-14
        );
        // Colebrook satisfies its own equation everywhere above 2350.
        for (re, d_over_e) in [
            (1.0e7, 20.0),
            (1.0e5, 10_000.0),
            (1.0e5, 100.0),
            (6.0e4, 1060.0),
        ] {
            let f = darcy_friction_factor(re, d_over_e);
            let rhs = -2.0 * (1.0 / (d_over_e * 3.71) + 2.51 / (re * f.sqrt())).log10();
            assert_relative_eq!(1.0 / f.sqrt(), rhs, max_relative = 1e-10);
        }
        // Very high Re approaches the fully-rough limit (2·log10(3.71·D/ε))⁻².
        let rough = {
            let t = (20.0 * 3.71f64).log10();
            1.0 / ((t + t) * (t + t))
        };
        let f = darcy_friction_factor(1.0e9, 20.0);
        assert_relative_eq!(f, rough, max_relative = 1e-4);
        // DN50, ε = 0.05 mm, Re = 60 058. Colebrook in the 3.71 form
        // (the common German form); the 3.7 form gives
        // 0.023 284 979, 0.03 % higher.
        let f = darcy_friction_factor(60_058.0, 53.0 / 0.05);
        assert_relative_eq!(f, 0.023_277_494, max_relative = 1e-6);
        // No jump at the 65·D/ε boundary.
        let below = darcy_friction_factor(65.0 * 1060.0 * 0.999, 1060.0);
        let above = darcy_friction_factor(65.0 * 1060.0 * 1.001, 1060.0);
        assert!((above / below - 1.0).abs() < 1e-3, "{below} vs {above}");
        // A smooth pipe (D/ε = ∞) gets the Prandtl smooth-pipe value, never 0.
        let f = darcy_friction_factor(1.0e5, f64::INFINITY);
        assert!(f > 0.0179 && f < 0.0181, "f = {f}");
        // Non-physical D/ε is reported, not priced without friction.
        assert!(darcy_friction_factor(1.0e5, 0.0).is_nan());
    }

    #[test]
    fn newtonian_premix_in_turbulent_flow_has_friction() {
        // n = 1 falls through to Darcy as a smooth pipe. It used to pass D/ε = 0 and got
        // f = 0 (no friction at all) for every turbulent flow.
        let (q, d, k, rho) = (300.0, 53.0, 1.0e-3, 1000.0); // water-like, Re ≈ 1.2e5
        let f = power_law_friction_factor(q, d, 1.0, k, rho);
        let re = (q / 60_000.0) / (std::f64::consts::PI * 0.053 * 0.053 / 4.0) * 0.053 / 1.0e-6;
        assert_relative_eq!(
            f,
            colebrook_friction_factor(re, f64::INFINITY),
            max_relative = 1e-9
        );
        assert!(f > 0.015, "f = {f}");
    }

    #[test]
    fn darcy_loss_flow_roundtrip() {
        let fluid = Fluid::default();
        let profile = CompatProfile::Exact;
        for q in [10.0, 100.0, 1500.0] {
            let p = darcy_loss_bar(q, 25.0, 53.0, 0.05e-3, fluid, profile);
            let q2 = darcy_flow_lpm(p, 25.0, 53.0, 0.05e-3, fluid, profile, q);
            assert_relative_eq!(q2, q, max_relative = 1e-9);
        }
    }

    #[test]
    fn darcy_loss_matches_si_darcy_weisbach() {
        // Cross-check the native resistance form against the textbook SI formula
        // Δp = f·(L/D)·ρv²/2 (F-20 / NFPA 27.2.2.1.3).
        let fluid = Fluid::default();
        let profile = CompatProfile::Exact;
        let q = 1000.0; // l/min
        let d = 53.0; // mm
        let l = 10.0; // m
        let eps = 0.05e-3; // m
        let p_bar = darcy_loss_bar(q, l, d, eps, fluid, profile);
        let v = velocity_si(q / 60_000.0, d / 1000.0);
        let f = darcy_friction_factor(
            reynolds(q, d, fluid.kinematic_viscosity_m2_s),
            d / (eps * 1000.0),
        );
        let p_si = f * (l / (d / 1000.0)) * fluid.density_kg_m3 * v * v / 2.0 / 1e5; // bar
        assert_relative_eq!(p_bar, p_si, max_relative = 1e-12);
    }

    #[test]
    fn power_law_laminar_limit_is_64_over_re() {
        // Small generalized Re → blend weight s → 0 → f → 64/Re.
        let n = 0.8;
        let k = 0.05; // Pa·sⁿ
        let rho = 1000.0;
        let q = 5.0; // l/min, d = 25 mm → Re_MR ≈ 180 (well below the 2100+ blend centre)
        let f = power_law_friction_factor(q, 25.0, n, k, rho);
        let d_m = 0.025;
        let v = (q / 60_000.0) / (std::f64::consts::PI * d_m * d_m / 4.0);
        let re =
            (v.powf(2.0 - n) * rho * 8.0 * d_m.powf(n)) / ((2.0 * (3.0 * n + 1.0) / n).powf(n) * k);
        assert!(re < 500.0, "Re_MR = {re}");
        assert_relative_eq!(f, 64.0 / re, max_relative = 1e-3);
    }

    #[test]
    fn power_law_flow_loss_roundtrip() {
        let profile = CompatProfile::Exact;
        for q in [5.0, 200.0] {
            let p = power_law_loss_bar(q, 15.0, 40.0, 0.7, 0.1, 1000.0, profile);
            let q2 = power_law_flow_lpm(p, 15.0, 40.0, 0.7, 0.1, 1000.0, profile, q);
            assert_relative_eq!(q2, q, max_relative = 1e-8);
        }
    }

    #[test]
    fn velocity_constants_and_si_cross_check() {
        // v = |Q|·4000/(60π)/D² (Exact), v = |Q|·21.22065848840076/D² (compat).
        let q = 500.0;
        let d = 53.0;
        let exact = velocity_mps(q, d, CompatProfile::Exact);
        assert_relative_eq!(
            exact,
            q * 4000.0 / (60.0 * std::f64::consts::PI) / (d * d),
            max_relative = 1e-15
        );
        // Both profiles agree to < 3e-8 relative.
        let compat = velocity_mps(q, d, CompatProfile::Classic2009);
        assert!((compat / exact - 1.0).abs() < 3e-8);
        // Cross-check against exact SI v = q/A.
        let si = velocity_si(q / 60_000.0, d / 1000.0);
        assert_relative_eq!(exact, si, max_relative = 1e-9);
    }

    #[test]
    fn emitter_derivative_consistency() {
        let k = 7.155; // (l/min)/bar^0.5, ≈ K=80 sprinkler
        let p = 0.5;
        let g = emitter_dq_dp_lpm_per_bar(p, k, 0.5);
        let eps = 1e-6;
        let g_fd =
            (emitter_flow_lpm(p + eps, k, 0.5) - emitter_flow_lpm(p - eps, k, 0.5)) / (2.0 * eps);
        assert_relative_eq!(g, g_fd, max_relative = 1e-5);
        // Low pressure: bounded, exact derivative (our floor; module docs).
        let g_low = emitter_dq_dp_lpm_per_bar(0.005, k, 0.5);
        assert_relative_eq!(g_low, k * 0.5 * 0.005f64.powf(-0.5), max_relative = 1e-12);
        // The flat clamp region (p ≤ 0) has derivative 0 (module docs); just above it the
        // floored-but-large derivative applies.
        assert_eq!(emitter_dq_dp_lpm_per_bar(0.0, k, 0.5), 0.0);
        assert_eq!(emitter_dq_dp_lpm_per_bar(-1.0, k, 0.5), 0.0);
        let g_tiny = emitter_dq_dp_lpm_per_bar(1e-12, k, 0.5);
        assert!(g_tiny.is_finite() && g_tiny > g_low);
    }

    #[test]
    fn k_metric_conversion_roundtrip() {
        // q_si = k_metric(K, n)·p_pa^n  ⇔  q_lpm = K·p_bar^n
        let k_si = crate::types::k_metric(80.0, 0.5);
        let p_pa = 0.5e5;
        let q_si = emitter_flow_si(p_pa, k_si, 0.5);
        assert_relative_eq!(
            q_si * 60_000.0,
            emitter_flow_lpm(0.5, 80.0, 0.5),
            max_relative = 1e-12
        );
    }
}
