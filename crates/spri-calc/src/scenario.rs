//! Calculation scenarios (Rechenlauf): run-input overlays and the solve mode
//! of one calculation run.
//!
//! An imported file carries the **master network**; a *calculation run* — one
//! printed report — adds inputs the file formats do not
//! store:
//!
//! * **design-area activation** (Wirkfläche): which sprinklers flow in the
//!   run — `.SPR` stores no per-run membership (importer note
//!   `design-area-membership-not-stored`);
//! * **Sonderlänge** (special length) per run — `.SPR` stores one stale
//!   value while every printed run carries its own;
//! * **sprinkler type assignment** (K-factor) per run — the project file references
//!   three types per zone, while many runs used other types on
//!   the same junctions.
//!
//! [`CalcScenario`] collects those overlays plus a [`CalcMode`] and hands
//! them to [`solve_scenario`]. The regression test
//! maps a printed report into a scenario, so
//! the test keeps only report mapping and comparison.
//!
//! German: *Wirkfläche* (design area), *Sonderlänge* (special length),
//! *Einspeisepunkt* (feed point), *Druck am Sprinkler* (pressure at the
//! sprinkler).

use std::collections::{BTreeMap, BTreeSet};

use spri_model::ids::{EmitterId, PipeId};
use spri_model::network::SupplyKind;
use spri_model::results::Results;
use spri_model::units::{KFactor, Length, Pressure};
use spri_model::Project;

use crate::options::CalcOptions;
use crate::solve::solve_project;
use crate::CalcError;

/// First upper bracket bound of the [`CalcMode::RequiredSupplyPressure`]
/// search, in **bar**: the bracket starts at `hi = 0.25` bar and doubles
/// until the sprinkler-side criterion is met.
const BRACKET_START_BAR: f64 = 0.25;

/// Upper bound of that bracket in **bar**: when no feed pressure ≤ this
/// value reaches the prescribed sprinkler pressure, the criterion is
/// reported unreachable ([`CalcError::TargetUnreachable`]).
const BRACKET_MAX_BAR: f64 = 400.0;

/// Bracket tolerance on the supply pressure in **bar**: the Illinois search
/// narrows the bracket until it is narrower than this (or a residual is
/// below `RESIDUAL_TOLERANCE_BAR`), so the returned supply pressure
/// sits within `1e-6` bar of the true crossing (the solver's own head
/// tolerance is `1e-6` bar, `spri-hydraulics` `SolverOptions::default`, so
/// the two are of the same order).
pub const SUPPLY_PRESSURE_TOLERANCE_BAR: f64 = 1.0e-6;

/// Stop the search once a bracket end's sprinkler-pressure residual is below
/// this (bar): far below the solver's own head tolerance.
const RESIDUAL_TOLERANCE_BAR: f64 = 1.0e-9;

/// Iteration cap of the bracket search: 40 halvings shrink the largest possible
/// bracket (`400` bar) to `400/2^40 ≈ 3.6e-10` bar, well below
/// [`SUPPLY_PRESSURE_TOLERANCE_BAR`], so the cap is never the binding
/// constraint before the tolerance is reached.
pub const SUPPLY_PRESSURE_MAX_ITERATIONS: u32 = 40;

/// One calculation run: the run inputs an imported master file does not
/// carry (overlays) plus the mode the run was calculated in.
///
/// The scenario never mutates the caller's project: [`solve_scenario`]
/// applies it to a copy and returns that copy inside [`ScenarioSolution`].
///
/// ```
/// use spri_calc::{CalcMode, CalcScenario, MinPressureAtEmitters};
///
/// let scenario = CalcScenario {
///     mode: CalcMode::RequiredSupplyPressure {
///         target: MinPressureAtEmitters::from_bar(1.2656),
///     },
///     ..CalcScenario::default()
/// };
/// assert!(matches!(scenario.mode, CalcMode::RequiredSupplyPressure { .. }));
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CalcScenario {
    /// Design-area activation (Wirkfläche): `Some(set)` keeps only these
    /// emitters — every other emitter is *removed* from the copy, which is
    /// hydraulically identical to a closed sprinkler (`q = 0` either way),
    /// while closing by `K := 0` would poison the solver (NaN emitter head).
    /// `None` = all emitters flow.
    pub active_emitters: Option<BTreeSet<EmitterId>>,

    /// Per-run Sonderlänge (special length) overrides, **metres**, keyed by
    /// pipe: the value replaces [`Pipe::extra_equivalent_length`](spri_model::Pipe::extra_equivalent_length)
    /// for that pipe (`L = L_geom + (Σ count·eq)·k_C + Sonderlänge`).
    pub extra_length_overrides: BTreeMap<PipeId, Length>,

    /// Per-run sprinkler type assignment: `(K-factor, Mindestdruck)` per
    /// emitter — the `K-Faktor` column of the run's printed sprinkler rows
    /// (`Q = K·p^n`). The optional second element overrides
    /// [`Emitter::min_pressure`](spri_model::Emitter::min_pressure) when the
    /// run prescribes one; `None` leaves it as imported.
    pub emitter_overrides: BTreeMap<EmitterId, (KFactor, Option<Pressure>)>,

    /// How the supply boundary of the run is determined (see [`CalcMode`]).
    pub mode: CalcMode,
}

impl CalcScenario {
    /// Applies the scenario's overlays to `project` **in place**.
    ///
    /// [`solve_scenario`] calls this on its own copy; it is public for
    /// callers that need the prepared project for report-side comparisons
    /// (the regression tests compare the printed hydraulic lengths against the
    /// prepared pipes).
    ///
    /// Order: validate every id against the incoming project, then the
    /// emitter overrides, then the Sonderlänge overrides, then the design
    /// area (emitters outside [`CalcScenario::active_emitters`] are removed
    /// last so the overrides above are validated against the same network
    /// the caller passed in).
    ///
    /// # Errors
    /// [`CalcError::UnknownScenarioElement`] when an override id or an id of
    /// [`CalcScenario::active_emitters`] is not in `project` — a scenario
    /// element typo fails loudly instead of being dropped silently.
    pub fn apply(&self, project: &mut Project) -> Result<(), CalcError> {
        for &pipe_id in self.extra_length_overrides.keys() {
            if !project.network.pipes.contains_key(&pipe_id) {
                return Err(CalcError::UnknownScenarioElement {
                    kind: "pipe",
                    id: pipe_id.to_string(),
                });
            }
        }
        for &emitter_id in self.emitter_overrides.keys() {
            if !project.network.emitters.contains_key(&emitter_id) {
                return Err(CalcError::UnknownScenarioElement {
                    kind: "emitter",
                    id: emitter_id.to_string(),
                });
            }
        }
        if let Some(active) = &self.active_emitters {
            for &emitter_id in active {
                if !project.network.emitters.contains_key(&emitter_id) {
                    return Err(CalcError::UnknownScenarioElement {
                        kind: "active emitter",
                        id: emitter_id.to_string(),
                    });
                }
            }
        }
        if let CalcMode::RequiredPressureAtEmitter { emitter, .. } = &self.mode {
            if !project.network.emitters.contains_key(emitter) {
                return Err(CalcError::UnknownScenarioElement {
                    kind: "prescribed emitter",
                    id: emitter.to_string(),
                });
            }
        }

        for (&emitter_id, &(k_factor, min_pressure)) in &self.emitter_overrides {
            // Invariant: every id was checked against `project` above.
            let emitter = project
                .network
                .emitters
                .get_mut(&emitter_id)
                .expect("override emitter exists");
            emitter.k_factor = k_factor;
            if let Some(pressure) = min_pressure {
                emitter.min_pressure = Some(pressure);
            }
        }
        for (&pipe_id, &length) in &self.extra_length_overrides {
            // Invariant: every id was checked against `project` above.
            let pipe = project
                .network
                .pipes
                .get_mut(&pipe_id)
                .expect("override pipe exists");
            pipe.extra_equivalent_length = length;
        }
        if let Some(active) = &self.active_emitters {
            // Design-area activation closes sprinklers/nozzles, but hydrants
            // and external fixed demands are not part of any area and must
            // stay in the run (dropping them lost their flow).
            project.network.emitters.retain(|emitter_id, emitter| {
                active.contains(emitter_id)
                    || matches!(
                        emitter.kind,
                        spri_model::network::EmitterKind::Hydrant
                            | spri_model::network::EmitterKind::External
                    )
            });
        }
        Ok(())
    }
}

/// The sprinkler-side criterion of [`CalcMode::RequiredSupplyPressure`]:
/// the cover calculated-for checkbox `Druck am Sprinkler` — the run *prescribes*
/// the pressure at the binding sprinkler and *computes* `Druck am
/// Einspeisepunkt` (the feed pressure), which is what this mode solves for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinPressureAtEmitters {
    /// Prescribed minimum pressure at every active emitter (bar-scale
    /// [`Pressure`]).
    pub min_pressure: Pressure,
}

impl MinPressureAtEmitters {
    /// The criterion as a pressure in **bar**.
    pub fn from_bar(bar: f64) -> Self {
        Self {
            min_pressure: Pressure::from_bar(bar),
        }
    }
}

/// How [`solve_scenario`] determines the supply boundary of a run.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum CalcMode {
    /// The project's own fixed supply pressure is the run's input and stays
    /// untouched (the caller writes the printed feed pressure into the
    /// project first; exchange files carry no pump curve).
    #[default]
    GivenSupplyPressure,
    /// The run is solved at a caller-supplied feed pressure, ignoring the
    /// project's own supply kind. This is the *Druckvorgabe am
    /// Einspeisepunkt* (`berechnungsart = 1`) and the
    /// first pass of the two-pass worst-sprinkler search.
    PrescribedSupplyPressure {
        /// Feed pressure the run is solved at, in **bar**.
        supply_bar: f64,
    },
    /// Invert the mode: solve for the feed pressure that makes the binding
    /// (minimum-pressure) active emitter sit at `target` — a bisection on
    /// the supply pressure with [`SUPPLY_PRESSURE_TOLERANCE_BAR`] tolerance
    /// and [`SUPPLY_PRESSURE_MAX_ITERATIONS`] iteration cap (the report
    /// prints the same number as `Druck am Einspeisepunkt`).
    RequiredSupplyPressure {
        /// The prescribed pressure at the active emitters.
        target: MinPressureAtEmitters,
    },
    /// Invert the mode against **one prescribed sprinkler** (*Vorgabe des
    /// ungünstigsten Sprinklers*, `berechnungsart = 2`): solve for the feed
    /// pressure at which that sprinkler sits at `target`, regardless of the
    /// other active sprinklers. The second pass of the two-pass search uses
    /// this mode.
    RequiredPressureAtEmitter {
        /// The user-prescribed governing sprinkler (maßgebender Sprinkler).
        emitter: EmitterId,
        /// The prescribed pressure at that sprinkler.
        target: MinPressureAtEmitters,
    },
    /// Invert the mode against **every** active emitter's own requirement:
    /// solve for the feed pressure at which the binding emitter (smallest
    /// `q / q_required`, [`emitter_required_flow_l_min`]) delivers exactly
    /// its required flow and every other one at least its own.
    ///
    /// This is the calculated-for rule of the run — each sprinkler type
    /// has its own `Mindestdruck`/`Ausflussrate`, so a type that asks for
    /// 0.5 bar is not
    /// lifted to another type's 0.66 bar. Unlike the two-pass
    /// [`search_worst_sprinkler`] it needs no pass-1 feed pressure, so the
    /// answer is a property of the network alone.
    RequiredSupplyForRequiredFlows,
}

/// Outcome of [`solve_scenario`]: the solved results plus what the mode
/// determined.
#[derive(Debug, Clone)]
pub struct ScenarioSolution {
    /// Solved results of the final probe ([`Results`]).
    pub results: Results,
    /// The project the final probe ran with: a copy of the caller's project
    /// with [`CalcScenario::apply`] applied — report-side comparisons need
    /// the prepared pipes (e.g. the overridden Sonderlänge in
    /// `hydraulische Gesamtlänge`).
    pub project: Project,
    /// Minimum pressure over the scenario's active emitters in `results`
    /// (all emitters when [`CalcScenario::active_emitters`] is `None`).
    pub min_emitter_pressure: Pressure,
    /// The supply pressure the final probe ran with — `Some` only in
    /// [`CalcMode::RequiredSupplyPressure`] mode, where the scenario solved
    /// for it; `None` in [`CalcMode::GivenSupplyPressure`] mode, where the
    /// project's own supplies were used unchanged.
    pub supply_pressure: Option<Pressure>,
    /// Number of probe solves behind the answer (bracket doublings,
    /// bisection halvings and the final solve); `0` in
    /// [`CalcMode::GivenSupplyPressure`] mode.
    pub iterations: u32,
}

/// Applies `scenario` to a copy of `project` and solves it.
///
/// The overlays are applied exactly once, to the copy returned in
/// [`ScenarioSolution::project`]; the caller's `project` is not touched.
///
/// * [`CalcMode::GivenSupplyPressure`] — one solve of the prepared project
///   (identical to [`crate::solve_project`] on that copy).
/// * [`CalcMode::RequiredSupplyPressure`] — every fixed-pressure supply of
///   the prepared project is set to the trial value and bisected until the
///   minimum pressure over the active emitters reaches
///   [`MinPressureAtEmitters::min_pressure`] (monotone in the feed
///   pressure: more feed pressure can only raise every downstream pressure).
///
/// # Errors
/// [`CalcError`] from [`CalcScenario::apply`] (unknown scenario element),
/// from the underlying solve, or the mode-specific
/// [`CalcError::NoFixedSupply`] / [`CalcError::NoActiveEmitters`] /
/// [`CalcError::TargetUnreachable`] / [`CalcError::MissingEmitterResult`].
pub fn solve_scenario(
    project: &Project,
    opts: &CalcOptions,
    scenario: &CalcScenario,
) -> Result<ScenarioSolution, CalcError> {
    let mut prepared = project.clone();
    scenario.apply(&mut prepared)?;

    match scenario.mode {
        CalcMode::GivenSupplyPressure => {
            let results = solve_project(&prepared, opts)?;
            let min_emitter_pressure =
                min_emitter_pressure(&results, scenario.active_emitters.as_ref())?;
            Ok(ScenarioSolution {
                results,
                project: prepared,
                min_emitter_pressure,
                supply_pressure: None,
                iterations: 0,
            })
        }
        CalcMode::PrescribedSupplyPressure { supply_bar } => {
            force_fixed_supply(&mut prepared, supply_bar);
            let results = solve_project(&prepared, opts)?;
            let min_emitter_pressure =
                min_emitter_pressure(&results, scenario.active_emitters.as_ref())?;
            Ok(ScenarioSolution {
                results,
                project: prepared,
                min_emitter_pressure,
                supply_pressure: Some(Pressure::from_bar(supply_bar)),
                iterations: 1,
            })
        }
        CalcMode::RequiredSupplyPressure { target } => {
            solve_required_supply_pressure(prepared, opts, scenario, target)
        }
        CalcMode::RequiredPressureAtEmitter { emitter, target } => {
            solve_required_pressure_at_emitter(prepared, opts, scenario, emitter, target)
        }
        CalcMode::RequiredSupplyForRequiredFlows => {
            solve_required_supply_for_required_flows(prepared, opts, scenario)
        }
    }
}

/// Sets every supply of `project` to the same fixed feed pressure; the
/// prescribed-supply and bisection modes start from this boundary.
fn force_fixed_supply(project: &mut Project, supply_bar: f64) {
    for supply in project.network.supplies.values_mut() {
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(supply_bar));
    }
}

/// The emitters a supply can feed at all: those still connected at the bracket limit, where
/// every check valve on a fed path is open. `None` when that solve fails; the caller then
/// treats every cut-off emitter as an island (the previous rule).
fn feedable_emitters(prepared: &mut Project, opts: &CalcOptions) -> Option<BTreeSet<EmitterId>> {
    let before: Vec<(spri_model::SupplyId, SupplyKind)> = prepared
        .network
        .supplies
        .iter()
        .map(|(id, supply)| (*id, supply.kind.clone()))
        .collect();
    force_fixed_supply(prepared, BRACKET_MAX_BAR);
    let solved = solve_project(prepared, opts).ok();
    for (id, kind) in before {
        if let Some(supply) = prepared.network.supplies.get_mut(&id) {
            supply.kind = kind;
        }
    }
    let results = solved?;
    Some(
        results
            .emitter
            .iter()
            .filter(|(_, result)| result.connected)
            .map(|(id, _)| *id)
            .collect(),
    )
}

/// Why [`search_supply`] stopped without an answer.
enum SearchFailure {
    /// No feed pressure within ±[`BRACKET_MAX_BAR`] meets the criterion; the residual at the
    /// limit that was hit is attached (for the error message).
    Unreachable { limit_bar: f64 },
    /// A probe failed.
    Calc(CalcError),
}

impl From<CalcError> for SearchFailure {
    fn from(error: CalcError) -> Self {
        SearchFailure::Calc(error)
    }
}

/// The one supply-pressure search behind every inverse mode.
///
/// Every supply of `prepared` is set to the trial feed pressure, the project is solved, and
/// `residual` maps the results to a number that is **monotone increasing** in the feed pressure
/// and crosses zero at the answer (more feed pressure can only raise every downstream pressure
/// and flow). The search brackets the crossing (growing upwards from [`BRACKET_START_BAR`]; when
/// 0 bar already meets the criterion, e.g. behind a pump, downwards into negative feed
/// pressures), narrows it with the Illinois method and finishes with bisection until the bracket
/// is narrower than [`SUPPLY_PRESSURE_TOLERANCE_BAR`] (or a residual is below
/// [`RESIDUAL_TOLERANCE_BAR`]), then solves once more at the answer.
///
/// Returns the feed pressure, its results and the number of probes after bracketing.
fn search_supply(
    prepared: &mut Project,
    opts: &CalcOptions,
    mut residual: impl FnMut(&Results) -> Result<f64, CalcError>,
) -> Result<(f64, Results, u32), SearchFailure> {
    let mut probe =
        |prepared: &mut Project, supply_bar: f64| -> Result<(f64, Results), CalcError> {
            force_fixed_supply(prepared, supply_bar);
            let results = solve_project(prepared, opts)?;
            Ok((residual(&results)?, results))
        };

    let mut hi = BRACKET_START_BAR;
    let mut f_hi = probe(prepared, hi)?.0;
    while f_hi < 0.0 {
        hi *= 2.0;
        if hi > BRACKET_MAX_BAR {
            return Err(SearchFailure::Unreachable {
                limit_bar: BRACKET_MAX_BAR,
            });
        }
        f_hi = probe(prepared, hi)?.0;
    }
    let mut lo = 0.0;
    let mut f_lo = probe(prepared, lo)?.0;
    if f_lo >= 0.0 {
        hi = 0.0;
        f_hi = f_lo;
        lo = -BRACKET_START_BAR;
        f_lo = probe(prepared, lo)?.0;
        while f_lo >= 0.0 {
            lo *= 2.0;
            if lo < -BRACKET_MAX_BAR {
                return Err(SearchFailure::Unreachable {
                    limit_bar: -BRACKET_MAX_BAR,
                });
            }
            f_lo = probe(prepared, lo)?.0;
        }
    }

    // Illinois (modified regula falsi) keeping f(lo) < 0 ≤ f(hi): the residual is nearly linear
    // in the feed pressure, so a handful of probes suffice. The weights scale only the
    // interpolation values; f_lo/f_hi stay the true residuals.
    let mut iterations = 0u32;
    let (mut weight_lo, mut weight_hi) = (1.0_f64, 1.0_f64);
    let mut last_side = 0i8;
    while hi - lo > SUPPLY_PRESSURE_TOLERANCE_BAR && iterations < SUPPLY_PRESSURE_MAX_ITERATIONS {
        let (g_lo, g_hi) = (f_lo * weight_lo, f_hi * weight_hi);
        let denominator = g_hi - g_lo;
        let mut mid = if denominator.abs() > f64::EPSILON {
            hi - g_hi * (hi - lo) / denominator
        } else {
            0.5 * (lo + hi)
        };
        if !(mid > lo && mid < hi) {
            mid = 0.5 * (lo + hi);
        }
        let f_mid = probe(prepared, mid)?.0;
        iterations += 1;
        if f_mid < 0.0 {
            lo = mid;
            f_lo = f_mid;
            weight_lo = 1.0;
            if last_side == -1 {
                weight_hi *= 0.5;
            }
            last_side = -1;
        } else {
            hi = mid;
            f_hi = f_mid;
            weight_hi = 1.0;
            if last_side == 1 {
                weight_lo *= 0.5;
            }
            last_side = 1;
        }
        if f_lo.abs().min(f_hi.abs()) < RESIDUAL_TOLERANCE_BAR {
            break;
        }
    }
    // The Illinois step can stall on a residual that is noisy at the solver tolerance; plain
    // bisection always halves the bracket, so the documented accuracy is always reached.
    while hi - lo > SUPPLY_PRESSURE_TOLERANCE_BAR && iterations < SUPPLY_PRESSURE_MAX_ITERATIONS {
        let mid = 0.5 * (lo + hi);
        let f_mid = probe(prepared, mid)?.0;
        iterations += 1;
        if f_mid < 0.0 {
            lo = mid;
            f_lo = f_mid;
        } else {
            hi = mid;
            f_hi = f_mid;
        }
        if f_lo.abs().min(f_hi.abs()) < RESIDUAL_TOLERANCE_BAR {
            break;
        }
    }
    let supply_bar = if hi - lo <= SUPPLY_PRESSURE_TOLERANCE_BAR {
        0.5 * (lo + hi)
    } else if f_lo.abs() < f_hi.abs() {
        lo
    } else {
        hi
    };
    let (_, results) = probe(prepared, supply_bar)?;
    Ok((supply_bar, results, iterations + 1))
}

/// The solution of an inverse mode at the feed pressure the search found.
fn searched_solution(
    prepared: Project,
    scenario: &CalcScenario,
    (supply_bar, results, iterations): (f64, Results, u32),
) -> Result<ScenarioSolution, CalcError> {
    let min_emitter_pressure = min_emitter_pressure(&results, scenario.active_emitters.as_ref())?;
    Ok(ScenarioSolution {
        results,
        project: prepared,
        min_emitter_pressure,
        supply_pressure: Some(Pressure::from_bar(supply_bar)),
        iterations,
    })
}

/// [`CalcMode::RequiredSupplyPressure`]: the feed pressure at which the lowest active emitter
/// pressure equals `target`.
fn solve_required_supply_pressure(
    mut prepared: Project,
    opts: &CalcOptions,
    scenario: &CalcScenario,
    target: MinPressureAtEmitters,
) -> Result<ScenarioSolution, CalcError> {
    if prepared.network.supplies.is_empty() {
        return Err(CalcError::NoFixedSupply);
    }
    let target_bar = target.min_pressure.bar();
    let active = scenario.active_emitters.clone();
    let found = search_supply(&mut prepared, opts, |results| {
        Ok(min_emitter_pressure(results, active.as_ref())?.bar() - target_bar)
    });
    match found {
        Ok(found) => searched_solution(prepared, scenario, found),
        Err(SearchFailure::Calc(error)) => Err(error),
        Err(SearchFailure::Unreachable { .. }) => Err(CalcError::TargetUnreachable {
            target: format!("prescribed {target_bar:.3} bar at the sprinklers"),
            max_supply_bar: BRACKET_MAX_BAR,
            bottleneck: None,
        }),
    }
}

/// [`CalcMode::RequiredPressureAtEmitter`]: the feed pressure at which `emitter` sits at
/// `target`.
fn solve_required_pressure_at_emitter(
    mut prepared: Project,
    opts: &CalcOptions,
    scenario: &CalcScenario,
    emitter: EmitterId,
    target: MinPressureAtEmitters,
) -> Result<ScenarioSolution, CalcError> {
    if prepared.network.supplies.is_empty() {
        return Err(CalcError::NoFixedSupply);
    }
    let target_bar = target.min_pressure.bar();
    let found = search_supply(&mut prepared, opts, |results| {
        let pressure = results
            .emitter
            .get(&emitter)
            .map(|result| result.pressure.bar())
            .ok_or_else(|| CalcError::MissingEmitterResult {
                id: emitter.to_string(),
            })?;
        Ok(pressure - target_bar)
    });
    match found {
        Ok(found) => searched_solution(prepared, scenario, found),
        Err(SearchFailure::Calc(error)) => Err(error),
        Err(SearchFailure::Unreachable { .. }) => Err(CalcError::TargetUnreachable {
            target: format!("prescribed {target_bar:.3} bar at the sprinklers"),
            max_supply_bar: BRACKET_MAX_BAR,
            bottleneck: None,
        }),
    }
}

/// [`CalcMode::RequiredSupplyForRequiredFlows`]: the feed pressure at which the binding active
/// emitter reaches its own requirement.
///
/// Residual: `min(ratio) − 1` over the active sprinklers/nozzles (flow / required flow,
/// [`emitter_required_flow_l_min`]) and the hydrants/external elements with a minimum pressure
/// (pressure / minimum). A fixed-demand element is not ranked by its flow: the solver withdraws
/// its prescribed flow by construction. Emitters not connected to a supply are skipped; when no
/// requirement is ever connected, the selection is a disconnected part.
fn solve_required_supply_for_required_flows(
    mut prepared: Project,
    opts: &CalcOptions,
    scenario: &CalcScenario,
) -> Result<ScenarioSolution, CalcError> {
    if prepared.network.supplies.is_empty() {
        return Err(CalcError::NoFixedSupply);
    }
    let mut requirements: BTreeMap<EmitterId, f64> = BTreeMap::new();
    let mut pressure_requirements: BTreeMap<EmitterId, f64> = BTreeMap::new();
    for (&id, emitter) in &prepared.network.emitters {
        if scenario
            .active_emitters
            .as_ref()
            .is_some_and(|set| !set.contains(&id))
        {
            continue;
        }
        match emitter.kind {
            spri_model::network::EmitterKind::Sprinkler
            | spri_model::network::EmitterKind::Nozzle => {
                if let Some(required) = emitter_required_flow_l_min(&prepared, emitter) {
                    requirements.insert(id, required);
                }
            }
            spri_model::network::EmitterKind::Hydrant
            | spri_model::network::EmitterKind::External => {
                if let Some(minimum) = emitter
                    .min_pressure
                    .map(Pressure::bar)
                    .filter(|bar| bar.is_finite() && *bar > 0.0)
                {
                    pressure_requirements.insert(id, minimum);
                }
            }
        }
    }
    if requirements.is_empty() && pressure_requirements.is_empty() {
        return Err(CalcError::NoActiveEmitters);
    }
    // An emitter can be cut off for two reasons: it sits on an island no supply reaches, or a
    // check valve stays closed at a low trial pressure (the riser's static head is not yet
    // overcome). Only the first is skipped; the second simply has no flow yet. At the bracket
    // limit every valve on a fed path opens, so the emitters still cut off there are the islands.
    let feedable = feedable_emitters(&mut prepared, opts);
    let can_be_fed = |id: &EmitterId| feedable.as_ref().is_some_and(|set| set.contains(id));
    let connected_seen = std::cell::Cell::new(false);
    let found = search_supply(&mut prepared, opts, |results| {
        let mut ratio = f64::INFINITY;
        for (&id, required) in &requirements {
            let result = results
                .emitter
                .get(&id)
                .ok_or_else(|| CalcError::MissingEmitterResult { id: id.to_string() })?;
            if result.connected {
                connected_seen.set(true);
                ratio = ratio.min(result.flow.l_min().max(0.0) / required);
            } else if can_be_fed(&id) {
                connected_seen.set(true);
                ratio = ratio.min(0.0);
            }
        }
        for (&id, minimum) in &pressure_requirements {
            let result = results
                .emitter
                .get(&id)
                .ok_or_else(|| CalcError::MissingEmitterResult { id: id.to_string() })?;
            if result.connected {
                connected_seen.set(true);
                ratio = ratio.min(result.pressure.bar().max(0.0) / minimum);
            } else if can_be_fed(&id) {
                connected_seen.set(true);
                ratio = ratio.min(0.0);
            }
        }
        Ok(ratio - 1.0)
    });
    match found {
        Ok(found) => searched_solution(prepared, scenario, found),
        Err(SearchFailure::Calc(error)) => Err(error),
        Err(SearchFailure::Unreachable { limit_bar }) => {
            if !connected_seen.get() {
                return Err(CalcError::NoActiveEmitters);
            }
            force_fixed_supply(&mut prepared, limit_bar);
            let results = solve_project(&prepared, opts)?;
            let (bottleneck, target) =
                binding_requirement(&prepared, &results, &requirements, &pressure_requirements);
            Err(CalcError::TargetUnreachable {
                target,
                max_supply_bar: BRACKET_MAX_BAR,
                bottleneck,
            })
        }
    }
}

/// Name of the emitter with the worst requirement ratio and its requirement in
/// its **own unit**, for the `TargetUnreachable` message (never blame "the
/// model" without naming the element; never print a flow requirement as
/// bar).
fn binding_requirement(
    project: &Project,
    results: &Results,
    flows: &BTreeMap<EmitterId, f64>,
    pressures: &BTreeMap<EmitterId, f64>,
) -> (Option<String>, String) {
    let mut worst: Option<(f64, EmitterId, Option<f64>, Option<f64>)> = None;
    for (&id, required) in flows {
        let Some(result) = results.emitter.get(&id) else {
            continue;
        };
        if !result.connected {
            continue;
        }
        let ratio = result.flow.l_min().max(0.0) / required;
        if worst
            .as_ref()
            .map_or(true, |(current, _, _, _)| ratio < *current)
        {
            worst = Some((ratio, id, Some(*required), None));
        }
    }
    for (&id, minimum) in pressures {
        let Some(result) = results.emitter.get(&id) else {
            continue;
        };
        if !result.connected {
            continue;
        }
        let ratio = result.pressure.bar().max(0.0) / minimum;
        if worst
            .as_ref()
            .map_or(true, |(current, _, _, _)| ratio < *current)
        {
            worst = Some((ratio, id, None, Some(*minimum)));
        }
    }
    match worst {
        Some((_, id, Some(required), _)) => (
            project
                .network
                .emitters
                .get(&id)
                .map(|emitter| emitter.number.clone()),
            format!("prescribed {required:.3} l/min at the sprinklers"),
        ),
        Some((_, id, _, Some(minimum))) => (
            project
                .network
                .emitters
                .get(&id)
                .map(|emitter| emitter.number.clone()),
            format!("prescribed {minimum:.3} bar at the hydrant/external element"),
        ),
        Some((_, _, None, None)) | None => (
            None,
            "the required supply pressure at the sprinklers".to_string(),
        ),
    }
}

/// One sprinkler's position in the worst-sprinkler order.
#[derive(Debug, Clone, PartialEq)]
pub struct WorstSprinkler {
    /// The emitter with the largest relative flow deficit.
    pub emitter: EmitterId,
    /// `(q_actual − q_required) / q_required` (negative = shortfall).
    pub deviation: f64,
    /// Solved discharge in **l/min**.
    pub actual_flow_l_min: f64,
    /// Discharge required at the sprinkler's minimum pressure, **l/min**.
    pub required_flow_l_min: f64,
    /// Solved pressure at the sprinkler, **bar**.
    pub pressure_bar: f64,
    /// Effective requirement pressure at the sprinkler, **bar**:
    /// `(required_flow_l_min / K)^(1/n)`, the pressure that delivers
    /// [`WorstSprinkler::required_flow_l_min`] — not the raw `Mindestdruck`
    /// ([`emitter_required_pressure_bar`]).
    pub required_pressure_bar: f64,
}

// The per-emitter requirement is model-level data shared with `spri-design`
// (the `SPRI_CHECK` verdict) — one source per figure. Re-exported under the
// historical `spri_calc` path.
pub use spri_model::requirements::{
    emitter_required_flow_l_min, emitter_required_pressure_bar, DEFAULT_MIN_SPRINKLER_PRESSURE_BAR,
};

/// Relative flow deficit `(q_actual − q_required) / q_required` of one solved
/// emitter.
///
/// This is the **single** worst-sprinkler metric used by the two-pass search,
/// the labels, the panel and the report. Negative means the emitter
/// delivers less than required. `None` when the requirement is not usable
/// (§[`emitter_required_flow_l_min`]), i.e. the emitter cannot be ranked.
pub fn emitter_relative_deficit(
    project: &Project,
    emitter: &spri_model::network::Emitter,
    result: &spri_model::results::EmitterResult,
) -> Option<f64> {
    let required = emitter_required_flow_l_min(project, emitter)?;
    let actual = result.flow.l_min().max(0.0);
    actual.is_finite().then_some((actual - required) / required)
}

/// Hydraulically worst sprinkler of a solved run:
/// the minimum of `(q_actual − q_required) / q_required` with
/// `q_required = max(K · p_required^n, |q_input|, coverage · density)`
/// ([`emitter_required_flow_l_min`]). The reported
/// [`WorstSprinkler::required_pressure_bar`] is the **effective** requirement
/// `(q_required / K)^(1/n)` ([`emitter_required_pressure_bar`]), so pass 2
/// prescribes the pressure that actually delivers the requirement.
///
/// Emitters without a solved result are skipped; `None` when no sprinkler
/// flowed. This is the *ungünstigster Sprinkler* criterion used by the
/// two-pass mode.
pub fn worst_sprinkler(
    project: &Project,
    results: &Results,
    active: Option<&BTreeSet<EmitterId>>,
) -> Option<WorstSprinkler> {
    let mut worst: Option<WorstSprinkler> = None;
    for (id, emitter) in &project.network.emitters {
        if !matches!(
            emitter.kind,
            spri_model::network::EmitterKind::Sprinkler | spri_model::network::EmitterKind::Nozzle
        ) {
            continue;
        }
        if active.is_some_and(|set| !set.contains(id)) {
            continue;
        }
        let Some(result) = results.emitter.get(id) else {
            continue;
        };
        // An emitter on a floating island has no physical pressure and flow:
        // it must not win the ranking, or pass 2 would
        // ask for a pressure it can never reach. Its warning names the
        // element. A *connected* starved head remains rankable below.
        if !result.connected {
            continue;
        }
        // A starved head (flow = 0) is the worst one, not a reason to skip it:
        // its relative deficit is -100 %, worse than any head
        // that still flows. Only a genuinely missing/non-finite result is
        // skipped above.
        let actual = result.flow.l_min().max(0.0);
        if !actual.is_finite() {
            continue;
        }
        let Some(deviation) = emitter_relative_deficit(project, emitter, result) else {
            continue;
        };
        let required = emitter_required_flow_l_min(project, emitter).unwrap_or(0.0);
        // Prescribe the effective requirement: the
        // raw `Mindestdruck` undersizes the supply whenever the input-flow or
        // area × density term binds. Only a non-invertible K-law (degenerate
        // K) falls back to the stored minimum, where no effective pressure
        // exists.
        let required_pressure_bar =
            emitter_required_pressure_bar(project, emitter).unwrap_or_else(|| {
                emitter
                    .min_pressure
                    .map(Pressure::bar)
                    .filter(|bar| bar.is_finite() && *bar > 0.0)
                    .unwrap_or(DEFAULT_MIN_SPRINKLER_PRESSURE_BAR)
            });
        if worst
            .as_ref()
            .map_or(true, |current| deviation < current.deviation)
        {
            worst = Some(WorstSprinkler {
                emitter: *id,
                deviation,
                actual_flow_l_min: actual,
                required_flow_l_min: required,
                pressure_bar: result.pressure.bar(),
                required_pressure_bar,
            });
        }
    }
    worst
}

/// Result of the two-pass worst-sprinkler mode (*Berechnung des ungünstigsten
/// Sprinklers*): pass 1 at the user's upper-bound feed
/// pressure picks the worst sprinkler, pass 2 prescribes it and solves for the
/// required feed pressure.
#[derive(Debug, Clone)]
pub struct WorstSprinklerSearch {
    /// Feed pressure of pass 1 in **bar** (the user's upper bound).
    pub pass1_supply_bar: f64,
    /// Worst sprinkler picked from the pass-1 solve.
    pub worst: WorstSprinkler,
    /// Pass-2 solution with the worst sprinkler prescribed.
    pub solution: ScenarioSolution,
}

/// Runs the two-pass worst-sprinkler mode: pass 1 solves at
/// `upper_bound_bar`, picks the worst sprinkler by [`worst_sprinkler`];
/// pass 2 prescribes that sprinkler's **effective** requirement
/// ([`WorstSprinkler::required_pressure_bar`] =
/// `(required flow / K)^(1/n)`, [`emitter_required_pressure_bar`]) and returns
/// the required feed pressure. The raw type `Mindestdruck` is not enough: it
/// undersizes whenever `|q_input|` or `coverage · density` binds.
///
/// # Errors
/// [`CalcError::NoActiveEmitters`], [`CalcError::NoFixedSupply`],
/// [`CalcError::TargetUnreachable`] or a solver error.
pub fn search_worst_sprinkler(
    project: &Project,
    opts: &CalcOptions,
    active: Option<&BTreeSet<EmitterId>>,
    upper_bound_bar: f64,
) -> Result<WorstSprinklerSearch, CalcError> {
    let pass1 = solve_scenario(
        project,
        opts,
        &CalcScenario {
            active_emitters: active.cloned(),
            mode: CalcMode::PrescribedSupplyPressure {
                supply_bar: upper_bound_bar,
            },
            ..CalcScenario::default()
        },
    )?;
    let worst =
        worst_sprinkler(project, &pass1.results, active).ok_or(CalcError::NoActiveEmitters)?;
    let solution = solve_scenario(
        project,
        opts,
        &CalcScenario {
            active_emitters: active.cloned(),
            mode: CalcMode::RequiredPressureAtEmitter {
                emitter: worst.emitter,
                target: MinPressureAtEmitters::from_bar(worst.required_pressure_bar),
            },
            ..CalcScenario::default()
        },
    )?;
    Ok(WorstSprinklerSearch {
        pass1_supply_bar: upper_bound_bar,
        worst,
        solution,
    })
}

/// Required feed pressure for a design area, in **bar** — the inverse
/// (`CalcMode::RequiredSupplyForRequiredFlows`) calculation the plugin uses for
/// its verdict and the automatic area search uses to rank candidates.
///
/// Every active emitter must reach **its own** required flow
/// ([`emitter_required_flow_l_min`]) and the binding one sits exactly on it;
/// this is the calculation's rule: the run
/// adjusts the feed until the worst sprinkler meets its own
/// `max(K·√p, |q_input|)`, not the highest `p_min` of all types). Returns
/// [`CalcError::NoFixedSupply`] / [`CalcError::TargetUnreachable`] from the
/// engine when the inverse mode cannot be answered.
///
/// `fallback_target_bar` is the standard-based target for a degenerate model
/// where no active emitter has a usable requirement at all (no K, no
/// `min_flow`, no area × density): then there is nothing to bisect against and
/// the old fixed-target mode answers with that pressure.
pub fn required_supply_pressure_bar(
    project: &Project,
    opts: &CalcOptions,
    active: Option<&BTreeSet<EmitterId>>,
    fallback_target_bar: f64,
) -> Result<f64, CalcError> {
    let has_requirement = active_has_requirement(project, active);
    if !has_requirement {
        let target = if fallback_target_bar.is_finite() && fallback_target_bar > 0.0 {
            fallback_target_bar
        } else {
            DEFAULT_MIN_SPRINKLER_PRESSURE_BAR
        };
        return solve_required_supply(project, opts, active, target)?
            .supply_pressure
            .map(Pressure::bar)
            .ok_or(CalcError::NoFixedSupply);
    }
    solve_required_supply_for_flows(project, opts, active)?
        .supply_pressure
        .map(Pressure::bar)
        .ok_or(CalcError::NoFixedSupply)
}

/// Inverse solve for the design point of `active` — the one required-feed
/// calculation shared by the report/diagram and the area search.
///
/// Solves [`CalcMode::RequiredSupplyForRequiredFlows`] like
/// [`required_supply_pressure_bar`]: every active emitter at its own required
/// flow, the binding one exactly.
///
/// Returns `Ok(None)` when the selection has no pressure-dependent emitter
/// with a usable requirement (no K-factor, no `min_flow`, no area × density):
/// there is nothing to bisect against, so the report keeps its "no required
/// pressure" state instead of inventing one.
///
/// Emitters **without** an explicit `min_pressure` use the standard default in
/// [`emitter_required_flow_l_min`], exactly like
/// [`required_supply_pressure_bar`]: the report's design
/// point and the area search answer the same project the same way.
///
/// # Errors
/// [`CalcError::NoFixedSupply`] / [`CalcError::TargetUnreachable`] when the
/// engine cannot answer the inverse mode.
pub fn required_supply_solution(
    project: &Project,
    opts: &CalcOptions,
    active: Option<&BTreeSet<EmitterId>>,
) -> Result<Option<ScenarioSolution>, CalcError> {
    if !active_has_requirement(project, active) {
        return Ok(None);
    }
    solve_required_supply_for_flows(project, opts, active).map(Some)
}

/// Whether the selection carries an emitter requirement the inverse mode can
/// bisect against.
///
/// The same rule as [`solve_required_supply_for_required_flows`]: a
/// sprinkler/nozzle with a usable [`emitter_required_flow_l_min`] **or** a
/// hydrant/external element with an explicit positive `min_pressure`
/// (`Mindestdruck`). The old guard counted sprinklers/nozzles only, so a
/// hydrant-only selection silently fell back to the 0.5-bar search.
fn active_has_requirement(project: &Project, active: Option<&BTreeSet<EmitterId>>) -> bool {
    project.network.emitters.iter().any(|(id, emitter)| {
        if active.is_some_and(|set| !set.contains(id)) {
            return false;
        }
        match emitter.kind {
            spri_model::network::EmitterKind::Sprinkler
            | spri_model::network::EmitterKind::Nozzle => {
                emitter_required_flow_l_min(project, emitter).is_some()
            }
            spri_model::network::EmitterKind::Hydrant
            | spri_model::network::EmitterKind::External => emitter
                .min_pressure
                .is_some_and(|pressure| pressure.bar().is_finite() && pressure.bar() > 0.0),
        }
    })
}

/// [`CalcMode::RequiredSupplyForRequiredFlows`] for `active` — the one
/// per-emitter inverse solve behind both public required-supply entry points.
fn solve_required_supply_for_flows(
    project: &Project,
    opts: &CalcOptions,
    active: Option<&BTreeSet<EmitterId>>,
) -> Result<ScenarioSolution, CalcError> {
    let scenario = CalcScenario {
        active_emitters: active.cloned(),
        mode: CalcMode::RequiredSupplyForRequiredFlows,
        ..CalcScenario::default()
    };
    solve_scenario(project, opts, &scenario)
}

/// Inverse solve with an explicit target pressure, in **bar**.
fn solve_required_supply(
    project: &Project,
    opts: &CalcOptions,
    active: Option<&BTreeSet<EmitterId>>,
    target_bar: f64,
) -> Result<ScenarioSolution, CalcError> {
    let scenario = CalcScenario {
        active_emitters: active.cloned(),
        mode: CalcMode::RequiredSupplyPressure {
            target: MinPressureAtEmitters::from_bar(target_bar),
        },
        ..CalcScenario::default()
    };
    solve_scenario(project, opts, &scenario)
}

/// Minimum pressure over the scenario's active emitters in `results` — the
/// binding sprinkler of the run (German: *maßgebender Sprinkler*).
///
/// A NaN pressure is returned as NaN instead of being skipped: `f64::min`
/// ignores NaN, which would hide a poisoned solution.
fn min_emitter_pressure(
    results: &Results,
    active: Option<&BTreeSet<EmitterId>>,
) -> Result<Pressure, CalcError> {
    let mut min_pa = f64::INFINITY;
    match active {
        Some(ids) => {
            if ids.is_empty() {
                return Err(CalcError::NoActiveEmitters);
            }
            for id in ids {
                let Some(result) = results.emitter.get(id) else {
                    return Err(CalcError::MissingEmitterResult { id: id.to_string() });
                };
                let pa = result.pressure.pa();
                if pa.is_nan() {
                    return Ok(Pressure::from_pa(f64::NAN));
                }
                min_pa = min_pa.min(pa);
            }
        }
        None => {
            if results.emitter.is_empty() {
                return Err(CalcError::NoActiveEmitters);
            }
            for result in results.emitter.values() {
                let pa = result.pressure.pa();
                if pa.is_nan() {
                    return Ok(Pressure::from_pa(f64::NAN));
                }
                min_pa = min_pa.min(pa);
            }
        }
    }
    Ok(Pressure::from_pa(min_pa))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        required_supply_pressure_bar_with_table, search_worst_sprinkler_with_table,
        solve_project_with_table, solve_scenario_with_table,
    };
    use spri_catalog::default_equivalent_table;
    use spri_model::ids::NodeId;
    use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply};
    use spri_model::units::Flow;

    /// A 20 m DN50 main from a 6 bar supply to two sprinklers on
    /// zero-length stubs — small enough to reason about by hand.
    fn two_sprinkler_project() -> Project {
        let mut project = Project::new();
        let feed = NodeId::new();
        let joint = NodeId::new();
        let target_1 = NodeId::new();
        let target_2 = NodeId::new();
        project.network.insert_node(Node::new(feed, "1"));
        project.network.insert_node(Node::new(joint, "2"));
        project.network.insert_node(Node::new(target_1, "3"));
        project.network.insert_node(Node::new(target_2, "4"));

        let mut main = Pipe::new(PipeId::new(), "Z 1-2", feed, joint, PipeRole::Zuleitung);
        main.nominal_dn = 50;
        main.inner_diameter = Length::from_mm(53.0);
        main.length = Length::from_m(20.0);
        main.c_factor = Some(120.0);
        project.network.insert_pipe(main);
        project.network.insert_pipe(Pipe::new(
            PipeId::new(),
            "stub 1",
            joint,
            target_1,
            PipeRole::Strangrohr,
        ));
        project.network.insert_pipe(Pipe::new(
            PipeId::new(),
            "stub 2",
            joint,
            target_2,
            PipeRole::Strangrohr,
        ));

        let mut sprinkler_1 =
            Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, target_1);
        sprinkler_1.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        project.network.insert_emitter(sprinkler_1);
        let mut sprinkler_2 =
            Emitter::new(EmitterId::new(), "S2", EmitterKind::Sprinkler, target_2);
        sprinkler_2.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        project.network.insert_emitter(sprinkler_2);

        let mut supply = Supply::new(spri_model::ids::SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(6.0));
        project.network.insert_supply(supply);
        project
    }

    /// The scenario of every test: no overlays, given supply pressure.
    fn plain_scenario() -> CalcScenario {
        CalcScenario::default()
    }

    #[test]
    fn required_supply_for_required_flows_lifts_only_the_binding_type() {
        // The run satisfies each sprinkler type's own
        // requirement (`max(area·density, K·p_min^n)`). A type
        // that needs 0.5 bar must not be lifted to a stricter type's pressure,
        // otherwise the whole network runs ~9 % too much water.
        let mut project = two_sprinkler_project();
        let emitters: Vec<EmitterId> = project.network.emitters.keys().copied().collect();
        assert_eq!(emitters.len(), 2);
        // S1 asks for 0.5 bar at K=80 (56.57 l/min), S2 for 1.0 bar (80 l/min).
        project
            .network
            .emitters
            .get_mut(&emitters[0])
            .expect("emitter")
            .min_pressure = Some(Pressure::from_bar(0.5));
        project
            .network
            .emitters
            .get_mut(&emitters[1])
            .expect("emitter")
            .min_pressure = Some(Pressure::from_bar(1.0));
        let scenario = CalcScenario {
            mode: CalcMode::RequiredSupplyForRequiredFlows,
            ..plain_scenario()
        };
        let solution =
            solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &scenario)
                .expect("solve");
        let required = |id: &EmitterId| {
            emitter_required_flow_l_min(&solution.project, &solution.project.network.emitters[id])
                .expect("requirement")
        };
        let ratio = |id: &EmitterId| {
            solution
                .results
                .emitter
                .get(id)
                .expect("emitter result")
                .flow
                .l_min()
                / required(id)
        };
        // The stricter type is the binding one: exactly at its requirement.
        assert!(
            (ratio(&emitters[1]) - 1.0).abs() < 1e-3,
            "binding ratio {}",
            ratio(&emitters[1])
        );
        // The easier type sits above its own requirement.
        assert!(
            ratio(&emitters[0]) > 1.02,
            "easy type ratio {} should be above its own requirement",
            ratio(&emitters[0])
        );
        // And never more water than the single-target answer, which lifts the lowest pressure to
        // 1.0 bar. (Here the stricter type is also the lowest one, so both answers coincide; the
        // comparison is up to the search tolerance.)
        let single = CalcScenario {
            mode: CalcMode::RequiredSupplyPressure {
                target: MinPressureAtEmitters::from_bar(1.0),
            },
            ..plain_scenario()
        };
        let lifted =
            solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &single)
                .expect("solve");
        assert!(
            solution.results.summary.total_demand.l_min()
                <= lifted.results.summary.total_demand.l_min() + 1e-6,
            "{} vs {}",
            solution.results.summary.total_demand.l_min(),
            lifted.results.summary.total_demand.l_min()
        );
    }

    #[test]
    fn given_supply_pressure_solves_like_solve_project_with_table() {
        let project = two_sprinkler_project();
        let catalog = default_equivalent_table();
        let opts = CalcOptions::default();
        let solution = solve_scenario_with_table(&project, &catalog, &opts, &plain_scenario())
            .expect("scenario solve");
        let direct = solve_project_with_table(&project, &catalog, &opts).expect("direct solve");

        assert_eq!(solution.results.summary, direct.summary);
        assert_eq!(solution.results.pipe, direct.pipe);
        assert_eq!(solution.results.emitter, direct.emitter);
        assert_eq!(solution.supply_pressure, None);
        assert_eq!(solution.iterations, 0);
        // The prepared project is the caller's project with no overlay
        // applied — identical network, untouched inputs.
        assert_eq!(
            solution.project.network.emitters.len(),
            project.network.emitters.len()
        );
        // min over both sprinklers (they are identical, so both pressures
        // are the same value).
        assert!(solution.min_emitter_pressure.bar() > 0.0);
        assert!(solution.min_emitter_pressure.bar() < 6.0);
    }

    #[test]
    fn design_area_activation_removes_the_inactive_emitters() {
        let project = two_sprinkler_project();
        let active: Vec<EmitterId> = project.network.emitters.keys().take(1).copied().collect();
        let active_set: BTreeSet<EmitterId> = active.iter().copied().collect();
        let scenario = CalcScenario {
            active_emitters: Some(active_set),
            ..plain_scenario()
        };

        let solution =
            solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &scenario)
                .expect("solve");

        // The caller's project is untouched …
        assert_eq!(project.network.emitters.len(), 2);
        // … the prepared copy carries only the active emitter …
        assert_eq!(solution.project.network.emitters.len(), 1);
        assert_eq!(solution.results.emitter.len(), 1);
        assert!(solution.results.emitter.contains_key(&active[0]));
        // … and the criterion is evaluated on it.
        assert_eq!(
            solution.min_emitter_pressure,
            solution.results.emitter[&active[0]].pressure
        );

        // Applying the same scenario to the prepared copy is idempotent: the
        // kept emitter is still there and the removed one is already gone.
        let mut prepared = solution.project.clone();
        scenario
            .apply(&mut prepared)
            .expect("re-applying the same scenario is idempotent");
        assert_eq!(prepared.network.emitters.len(), 1);
    }

    #[test]
    fn extra_length_overrides_change_the_prepared_project() {
        let project = two_sprinkler_project();
        // The 20 m main (every stub would work too, but the main keeps the
        // ideal-connector stubs out of the picture).
        let pipe_id = project
            .network
            .pipes
            .values()
            .find(|pipe| pipe.length.m() > 0.0)
            .expect("main pipe")
            .id;
        let scenario = CalcScenario {
            extra_length_overrides: BTreeMap::from([(pipe_id, Length::from_m(120.0))]),
            ..plain_scenario()
        };

        let solution =
            solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &scenario)
                .expect("solve");

        assert_eq!(
            solution.project.network.pipes[&pipe_id].extra_equivalent_length,
            Length::from_m(120.0)
        );
        // The caller's copy keeps the imported value …
        assert_eq!(
            project.network.pipes[&pipe_id].extra_equivalent_length,
            Length::zero()
        );
        // … and the longer pipe loses more pressure: the sprinklers sit
        // below the no-override solve.
        let reference = solve_scenario_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            &plain_scenario(),
        )
        .expect("reference solve");
        assert!(
            solution.min_emitter_pressure.bar() < reference.min_emitter_pressure.bar(),
            "{} vs {}",
            solution.min_emitter_pressure.bar(),
            reference.min_emitter_pressure.bar()
        );
    }

    #[test]
    fn emitter_overrides_change_k_and_min_pressure() {
        let project = two_sprinkler_project();
        let emitter_id = *project.network.emitters.keys().next().expect("emitter");
        let scenario = CalcScenario {
            emitter_overrides: BTreeMap::from([(
                emitter_id,
                (
                    KFactor::from_l_min_bar(160.0, 0.5),
                    Some(Pressure::from_bar(1.5)),
                ),
            )]),
            ..plain_scenario()
        };

        let solution =
            solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &scenario)
                .expect("solve");

        let prepared = &solution.project.network.emitters[&emitter_id];
        assert_eq!(prepared.k_factor.l_min_bar(), 160.0);
        assert_eq!(prepared.min_pressure, Some(Pressure::from_bar(1.5)));
        // The caller's copy is untouched.
        assert_eq!(
            project.network.emitters[&emitter_id].k_factor.l_min_bar(),
            80.0
        );
        assert!(project.network.emitters[&emitter_id].min_pressure.is_none());
        // Double K at (almost) the same pressure doubles the discharge: the
        // added flow lowers the joint pressure a little, so the ratio sits
        // at or just below 2.
        let reference = solve_scenario_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            &plain_scenario(),
        )
        .expect("reference solve");
        let doubled = solution.results.emitter[&emitter_id].flow.l_min();
        let base = reference.results.emitter[&emitter_id].flow.l_min();
        let ratio = doubled / base;
        assert!(
            (1.5..=2.000_1).contains(&ratio),
            "K 80 → 160 changed the discharge only {ratio}× ({doubled} vs {base} l/min)"
        );
    }

    #[test]
    fn required_supply_pressure_reaches_the_target() {
        let project = two_sprinkler_project();
        let catalog = default_equivalent_table();
        let opts = CalcOptions::default();
        let scenario = CalcScenario {
            mode: CalcMode::RequiredSupplyPressure {
                target: MinPressureAtEmitters::from_bar(2.0),
            },
            ..plain_scenario()
        };

        let solution =
            solve_scenario_with_table(&project, &catalog, &opts, &scenario).expect("solve");

        let supply = solution
            .supply_pressure
            .expect("required mode reports the supply pressure");
        // Bisection tolerance 1e-6 bar + solver head tolerance 1e-6 bar.
        assert!(
            (solution.min_emitter_pressure.bar() - 2.0).abs() < 1.0e-4,
            "achieved {} bar",
            solution.min_emitter_pressure.bar()
        );
        // The feed point sits above the sprinklers (friction + static head).
        assert!(
            supply.bar() > 2.0,
            "supply {} bar must exceed the target",
            supply.bar()
        );
        // The solved pressure is what the final probe ran with.
        let feed = *solution
            .project
            .network
            .supplies
            .keys()
            .next()
            .expect("supply");
        assert_eq!(
            solution.project.network.supplies[&feed].kind,
            SupplyKind::FixedPressure(supply)
        );
        assert!(solution.iterations > 0 && solution.iterations <= 60);
        // The caller's project keeps its own 6 bar supply.
        let caller_feed = *project.network.supplies.keys().next().expect("supply");
        assert_eq!(
            project.network.supplies[&caller_feed].kind,
            SupplyKind::FixedPressure(Pressure::from_bar(6.0))
        );
    }

    #[test]
    fn required_supply_pressure_is_independent_of_the_imported_supply() {
        // Same criterion from two different imported feed pressures → the
        // same solved supply (the project's own supply is only the starting
        // point of `GivenSupplyPressure` mode).
        let mut low = two_sprinkler_project();
        let mut high = two_sprinkler_project();
        for (project, bar) in [(&mut low, 3.0), (&mut high, 12.0)] {
            let feed = *project.network.supplies.keys().next().expect("supply");
            project
                .network
                .supplies
                .get_mut(&feed)
                .expect("supply")
                .kind = SupplyKind::FixedPressure(Pressure::from_bar(bar));
        }
        let scenario = CalcScenario {
            mode: CalcMode::RequiredSupplyPressure {
                target: MinPressureAtEmitters::from_bar(1.0),
            },
            ..plain_scenario()
        };
        let opts = CalcOptions::default();
        let a = solve_scenario_with_table(&low, &catalog(), &opts, &scenario).expect("low");
        let b = solve_scenario_with_table(&high, &catalog(), &opts, &scenario).expect("high");
        let pa = a.supply_pressure.expect("required").bar();
        let pb = b.supply_pressure.expect("required").bar();
        assert!((pa - pb).abs() < 1.0e-5, "{pa} vs {pb}");
    }

    #[test]
    fn required_mode_without_a_supply_is_an_error() {
        let mut project = two_sprinkler_project();
        project.network.supplies.clear();
        let scenario = CalcScenario {
            mode: CalcMode::RequiredSupplyPressure {
                target: MinPressureAtEmitters::from_bar(1.0),
            },
            ..plain_scenario()
        };
        let error =
            solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &scenario)
                .expect_err("no supply");
        assert!(matches!(error, CalcError::NoFixedSupply), "{error}");
    }

    #[test]
    fn required_mode_also_answers_for_a_tank_supply() {
        let mut project = two_sprinkler_project();
        let feed = *project.network.supplies.keys().next().expect("supply");
        project
            .network
            .supplies
            .get_mut(&feed)
            .expect("supply")
            .kind = SupplyKind::Tank {
            level_m: Length::from_m(2.0),
        };
        let scenario = CalcScenario {
            mode: CalcMode::RequiredSupplyPressure {
                target: MinPressureAtEmitters::from_bar(1.0),
            },
            ..plain_scenario()
        };
        let solution =
            solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &scenario)
                .expect("tank supply can be inverted");
        let required = solution.supply_pressure.expect("required pressure");
        assert!(required.bar().is_finite());
    }

    #[test]
    fn prescribed_supply_pressure_overrides_the_imported_supply() {
        let project = two_sprinkler_project();
        let scenario = CalcScenario {
            mode: CalcMode::PrescribedSupplyPressure { supply_bar: 8.0 },
            ..plain_scenario()
        };
        let solution =
            solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &scenario)
                .expect("solve");
        let feed = *solution
            .project
            .network
            .supplies
            .keys()
            .next()
            .expect("supply");
        assert_eq!(
            solution.project.network.supplies[&feed].kind,
            SupplyKind::FixedPressure(Pressure::from_bar(8.0))
        );
        assert_eq!(solution.supply_pressure, Some(Pressure::from_bar(8.0)));
        // The caller's imported 6 bar supply is untouched.
        let caller_feed = *project.network.supplies.keys().next().expect("supply");
        assert_eq!(
            project.network.supplies[&caller_feed].kind,
            SupplyKind::FixedPressure(Pressure::from_bar(6.0))
        );
    }

    #[test]
    fn required_pressure_at_one_emitter_reaches_that_emitter() {
        let project = two_sprinkler_project();
        let prescribed = project
            .network
            .emitters
            .values()
            .find(|emitter| emitter.number == "S2")
            .expect("S2")
            .id;
        let scenario = CalcScenario {
            mode: CalcMode::RequiredPressureAtEmitter {
                emitter: prescribed,
                target: MinPressureAtEmitters::from_bar(2.5),
            },
            ..plain_scenario()
        };
        let solution =
            solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &scenario)
                .expect("solve");
        let achieved = solution.results.emitter[&prescribed].pressure.bar();
        assert!((achieved - 2.5).abs() < 1.0e-3, "achieved {achieved} bar");
        assert!(solution.supply_pressure.expect("required").bar() > 2.5);
        // The other sprinkler is not the criterion; it sits elsewhere.
        assert_eq!(project.network.emitters.len(), 2);
    }

    #[test]
    fn worst_sprinkler_picks_the_largest_relative_shortfall() {
        let mut project = two_sprinkler_project();
        let s1 = project
            .network
            .emitters
            .values()
            .find(|emitter| emitter.number == "S1")
            .expect("S1")
            .id;
        let s2 = project
            .network
            .emitters
            .values()
            .find(|emitter| emitter.number == "S2")
            .expect("S2")
            .id;
        // S2 needs much more pressure than the run provides → worst.
        project
            .network
            .emitters
            .get_mut(&s2)
            .expect("S2")
            .min_pressure = Some(Pressure::from_bar(8.0));
        project
            .network
            .emitters
            .get_mut(&s1)
            .expect("S1")
            .min_pressure = Some(Pressure::from_bar(0.5));

        let solution = solve_scenario_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            &plain_scenario(),
        )
        .expect("solve");
        let worst = worst_sprinkler(&project, &solution.results, None).expect("worst");
        assert_eq!(worst.emitter, s2);
        assert!(worst.deviation < 0.0, "shortfall: {}", worst.deviation);
        assert!(worst.required_flow_l_min > worst.actual_flow_l_min);

        let search = search_worst_sprinkler_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            None,
            6.0,
        )
        .expect("two-pass search");
        assert_eq!(search.worst.emitter, s2);
        assert_eq!(search.pass1_supply_bar, 6.0);
        let pass2 = search
            .solution
            .supply_pressure
            .expect("pass-2 pressure")
            .bar();
        assert!(pass2 > 4.0, "required feed {pass2} bar");
        let achieved = search.solution.results.emitter[&s2].pressure.bar();
        assert!((achieved - 8.0).abs() < 1.0e-3, "achieved {achieved} bar");
    }

    #[test]
    fn worst_sprinkler_prescribes_the_effective_density_requirement() {
        // `q_req = max(K·p_min^n, |q_input|,
        // area·density)`. K 80, p_min 0.5 bar and 10 mm/min × 9 m² = 90 l/min:
        // the density term binds, so pass 2 must prescribe
        // (90/80)² = 1.265625 bar, not the raw 0.5 bar Mindestdruck.
        let mut project = two_sprinkler_project();
        for emitter in project.network.emitters.values_mut() {
            emitter.min_pressure = Some(Pressure::from_bar(0.5));
            emitter.density_mm_min = Some(10.0);
            emitter.coverage_area_m2 = Some(9.0);
        }
        let expected_pressure = (90.0_f64 / 80.0).powi(2);
        assert!((expected_pressure - 1.265_625).abs() < 1e-12);

        let search = search_worst_sprinkler_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            None,
            3.0,
        )
        .expect("two-pass search");
        assert!(
            (search.worst.required_flow_l_min - 90.0).abs() < 1e-9,
            "required flow {} l/min",
            search.worst.required_flow_l_min
        );
        assert!(
            (search.worst.required_pressure_bar - expected_pressure).abs() < 1e-9,
            "prescribed {} bar, expected {expected_pressure} bar",
            search.worst.required_pressure_bar
        );
        let prescribed = search.worst.emitter;
        let achieved = search.solution.results.emitter[&prescribed].pressure.bar();
        assert!(
            (achieved - expected_pressure).abs() < 1.0e-3,
            "pass 2 put the worst sprinkler at {achieved} bar"
        );
        // Every active sprinkler must reach at least its own requirement.
        for (id, emitter) in &search.solution.project.network.emitters {
            let result = search
                .solution
                .results
                .emitter
                .get(id)
                .expect("active emitter result");
            let required = emitter_required_flow_l_min(&search.solution.project, emitter)
                .expect("requirement");
            assert!(
                result.flow.l_min() + 1e-6 >= required,
                "sprinkler {} delivers {} l/min, needs {required} l/min",
                emitter.number,
                result.flow.l_min()
            );
        }
    }

    #[test]
    fn required_flow_is_the_max_of_k_law_and_input_flow() {
        // q_req = max(K·p_min^n, |q_input|).
        let mut emitter = Emitter::new(
            EmitterId::new(),
            "S1",
            EmitterKind::Sprinkler,
            NodeId::new(),
        );
        emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        emitter.min_pressure = Some(Pressure::from_bar(1.0)); // K·√1 = 80 l/min
        emitter.min_flow = Flow::from_l_min(120.0);
        let mut project = Project::new();
        project.header.design_density_mm_min = 0.0;
        assert_eq!(emitter_required_flow_l_min(&project, &emitter), Some(120.0));
        emitter.min_flow = Flow::from_l_min(60.0);
        assert_eq!(emitter_required_flow_l_min(&project, &emitter), Some(80.0));
        // The area × density term wins when larger.
        project.header.design_density_mm_min = 10.0;
        emitter.coverage_area_m2 = Some(12.0);
        assert_eq!(emitter_required_flow_l_min(&project, &emitter), Some(120.0));
        emitter.coverage_area_m2 = None;

        let result = spri_model::results::EmitterResult {
            flow: Flow::from_l_min(60.0),
            pressure: Pressure::from_bar(0.5),
            connected: true,
        };
        let deficit = emitter_relative_deficit(&project, &emitter, &result).expect("ranked");
        assert!((deficit - (60.0 - 80.0) / 80.0).abs() < 1e-12);
    }

    #[test]
    fn per_sprinkler_density_wins_over_area_and_header_density() {
        // The sprinkler's own Wasserbeaufschlagung is used
        // first, then the design area, then the project header.
        let mut emitter = Emitter::new(
            EmitterId::new(),
            "S1",
            EmitterKind::Sprinkler,
            NodeId::new(),
        );
        emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        emitter.min_pressure = Some(Pressure::from_bar(0.1)); // K·√0.1 ≈ 25.3
        emitter.coverage_area_m2 = Some(10.0);
        let mut project = Project::new();
        project.header.design_density_mm_min = 5.0;

        // Own density 12 mm/min → 120 l/min, not 50 (header).
        emitter.density_mm_min = Some(12.0);
        let flow = emitter_required_flow_l_min(&project, &emitter).expect("required");
        assert!((flow - 120.0).abs() < 1e-9, "{flow}");

        // Inherit: the design area (8 mm/min → 80 l/min) wins over the header.
        emitter.density_mm_min = None;
        let area = spri_model::DesignArea::new(spri_model::DesignAreaId::new(), "W1", 8.0, 100.0);
        emitter.design_area = Some(area.id);
        project.design_areas.push(area);
        let flow = emitter_required_flow_l_min(&project, &emitter).expect("required");
        assert!((flow - 80.0).abs() < 1e-9, "{flow}");

        // Still inherited and no design area → header density.
        emitter.design_area = None;
        let flow = emitter_required_flow_l_min(&project, &emitter).expect("required");
        assert!((flow - 50.0).abs() < 1e-9, "{flow}");
    }

    #[test]
    fn unknown_scenario_elements_are_errors() {
        let project = two_sprinkler_project();
        let unknown_pipe = CalcScenario {
            extra_length_overrides: BTreeMap::from([(PipeId::new(), Length::from_m(10.0))]),
            ..plain_scenario()
        };
        let error =
            solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &unknown_pipe)
                .expect_err("unknown pipe");
        assert!(
            matches!(
                error,
                CalcError::UnknownScenarioElement { kind: "pipe", .. }
            ),
            "{error}"
        );

        let unknown_emitter = CalcScenario {
            emitter_overrides: BTreeMap::from([(
                spri_model::EmitterId::new(),
                (KFactor::from_l_min_bar(80.0, 0.5), None),
            )]),
            ..plain_scenario()
        };
        let error = solve_scenario_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            &unknown_emitter,
        )
        .expect_err("unknown emitter");
        assert!(
            matches!(
                error,
                CalcError::UnknownScenarioElement {
                    kind: "emitter",
                    ..
                }
            ),
            "{error}"
        );

        let empty_active = CalcScenario {
            active_emitters: Some(BTreeSet::new()),
            ..plain_scenario()
        };
        let error =
            solve_scenario_with_table(&project, &catalog(), &CalcOptions::default(), &empty_active)
                .expect_err("no active emitters");
        assert!(matches!(error, CalcError::NoActiveEmitters), "{error}");
    }

    #[test]
    fn required_supply_pressure_solves_each_emitters_own_requirement() {
        // Item 2 of CONNECTION-HEIGHT: the public figure is the
        // `RequiredSupplyForRequiredFlows` answer, not the
        // old "highest min_pressure over all types" answer.
        let mut project = two_sprinkler_project();
        let active: BTreeSet<EmitterId> = project.network.emitters.keys().copied().collect();
        let (low, high) = {
            let mut ids = active.iter().copied();
            (ids.next().expect("first"), ids.next().expect("second"))
        };
        // Invariant: ids were just collected from the map.
        project
            .network
            .emitters
            .get_mut(&low)
            .expect("emitter exists")
            .min_pressure = Some(Pressure::from_bar(0.5));
        project
            .network
            .emitters
            .get_mut(&high)
            .expect("emitter exists")
            .min_pressure = Some(Pressure::from_bar(1.2));

        let bar = required_supply_pressure_bar_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            Some(&active),
            0.5,
        )
        .expect("required supply pressure");
        let direct = solve_scenario_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            &CalcScenario {
                active_emitters: Some(active),
                mode: CalcMode::RequiredSupplyForRequiredFlows,
                ..plain_scenario()
            },
        )
        .expect("reference solve")
        .supply_pressure
        .expect("inverse mode")
        .bar();
        assert!((bar - direct).abs() < SUPPLY_PRESSURE_TOLERANCE_BAR);
    }

    #[test]
    fn required_supply_pressure_uses_the_standard_default_without_a_min_pressure() {
        // No emitter carries a `min_pressure`, but the per-emitter requirement
        // still exists: `K · 0.5 bar^0.5` (`emitter_required_flow_l_min`,
        // `DEFAULT_MIN_SPRINKLER_PRESSURE_BAR`): `max(K·√p, |q_input|)` with the
        // standard design pressure.
        let project = two_sprinkler_project();
        assert!(project
            .network
            .emitters
            .values()
            .all(|emitter| emitter.min_pressure.is_none()));
        let bar = required_supply_pressure_bar_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            None,
            DEFAULT_MIN_SPRINKLER_PRESSURE_BAR,
        )
        .expect("standard default");
        let direct = solve_scenario_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            &CalcScenario {
                mode: CalcMode::RequiredSupplyForRequiredFlows,
                ..plain_scenario()
            },
        )
        .expect("reference solve")
        .supply_pressure
        .expect("inverse mode")
        .bar();
        assert!((bar - direct).abs() < SUPPLY_PRESSURE_TOLERANCE_BAR);
    }

    #[test]
    fn required_supply_pressure_falls_back_when_nothing_has_a_requirement() {
        // Degenerate model: no K, no min flow, no area × density. Nothing to
        // bisect against, so the caller's standard fallback is the answer.
        let mut project = two_sprinkler_project();
        for emitter in project.network.emitters.values_mut() {
            emitter.k_factor = KFactor::from_l_min_bar(0.0, 0.5);
            emitter.min_flow = spri_model::units::Flow::zero();
            emitter.coverage_area_m2 = None;
        }
        let bar = required_supply_pressure_bar_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            None,
            DEFAULT_MIN_SPRINKLER_PRESSURE_BAR,
        )
        .expect("fallback target");
        let direct = solve_scenario_with_table(
            &project,
            &catalog(),
            &CalcOptions::default(),
            &CalcScenario {
                mode: CalcMode::RequiredSupplyPressure {
                    target: MinPressureAtEmitters::from_bar(DEFAULT_MIN_SPRINKLER_PRESSURE_BAR),
                },
                ..plain_scenario()
            },
        )
        .expect("reference solve")
        .supply_pressure
        .expect("inverse mode")
        .bar();
        assert!((bar - direct).abs() < SUPPLY_PRESSURE_TOLERANCE_BAR);
    }

    /// The built-in catalog table — every test solves against
    /// it, exactly like the regression tests do with the distributed file.
    fn catalog() -> spri_catalog::EquivalentLengthTable {
        default_equivalent_table()
    }
}
