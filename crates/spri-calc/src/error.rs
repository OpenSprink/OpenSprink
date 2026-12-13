//! Error type of the calculation orchestration (Fehler).

use spri_hydraulics::HydError;
use thiserror::Error;

/// One pipe series/nominal-diameter combination with no catalog row.
///
/// The plugin turns each entry into one localized command-line error; a plain
/// `spri-calc` caller sees [`CalcError::InnerDiameterMissing`]'s English text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingSeriesRow {
    /// Nominal diameter in millimetres without a row.
    pub dn: i32,
    /// Series name as stored/displayed (`Sch30`, `EN 10217`, unknown text).
    pub series: String,
    /// Presentation numbers of the affected pipes (empty before numbering).
    pub pipes: Vec<String>,
    /// Series of the same standard that has a row for `dn` (`Sch40`).
    pub suggestion: String,
}

/// Errors of [`crate::build_hyd_network`] / [`crate::solve_project`].
#[derive(Debug, Error, Clone, PartialEq)]
pub enum CalcError {
    /// A pipe carries fitting counts whose DN has no row in the selected
    /// equivalent-length table ("…Äquivalentlängentabelle ist nicht vorhanden!").
    #[error(
        "DN {dn} on pipe '{context}': no equivalent-length table entry \
         (Äquivalentlängentabelle ist nicht vorhanden)"
    )]
    EquivalentLengthMissing {
        /// The nominal diameter that is missing.
        dn: i32,
        /// Which pipe needed the lookup (presentation number).
        context: String,
    },

    /// A pipe series has no catalog row for a nominal diameter and the model
    /// has no explicit inner diameter (column `U_`).
    /// One entry per affected series/DN, naming every pipe of that group.
    #[error("{}", missing_series_rows_message(.problems))]
    InnerDiameterMissing {
        /// The affected series/DN groups.
        problems: Vec<MissingSeriesRow>,
    },

    /// The project cannot be represented as a solver network (structural
    /// problem in the model data, not in the solver).
    #[error("invalid network: {0}")]
    InvalidNetwork(String),

    /// A valve cannot be placed in the solver network (code
    /// `valve-not-inline`): it sits neither on its own `from`/`to` link nor on
    /// a single node between exactly two pipes, or its DN/adjacent pipe is
    /// unknown. Named explicitly so no valve is silently skipped.
    #[error("valve '{valve}' is not inline (valve-not-inline): {reason}")]
    ValveNotInline {
        /// Presentation number of the valve.
        valve: String,
        /// Why the valve cannot be placed.
        reason: String,
    },

    /// A check valve's direction is ambiguous because its ends are connected
    /// through an alternative path (a loop). Code `check-valve-in-loop`.
    #[error(
        "check valve '{valve}' has an ambiguous flow direction (check-valve-in-loop: \
         its ends are already connected through pipes)"
    )]
    CheckValveInLoop {
        /// Presentation number of the valve.
        valve: String,
    },

    /// A check valve's direction cannot be told: both of its sides (or neither) lead to a
    /// water supply, and neither side is free of sprinklers. Code `check-valve-direction`.
    #[error(
        "check valve '{valve}' has an ambiguous flow direction (check-valve-direction: \
         both of its sides, or neither, lead to a water supply and to sprinklers; place it \
         between one supply or pump train and the system)"
    )]
    CheckValveDirection {
        /// Presentation number of the valve.
        valve: String,
    },

    /// A [`CalcScenario`](crate::CalcScenario) element (pipe, emitter, active
    /// emitter) is not in the project — a scenario typo fails loudly instead
    /// of being dropped silently.
    #[error("unknown {kind} {id} in the scenario")]
    UnknownScenarioElement {
        /// What kind of element was addressed (`"pipe"`, `"emitter"`,
        /// `"active emitter"`).
        kind: &'static str,
        /// The unknown id, as reported by `spri-model`'s id types.
        id: String,
    },

    /// `CalcMode::RequiredSupplyPressure` needs a fixed-pressure supply to
    /// bisect; the prepared project has none (only curve/tank supplies).
    #[error("required supply pressure: the project has no fixed-pressure supply to search")]
    NoFixedSupply,

    /// The run has no emitters to evaluate the sprinkler-side criterion on
    /// (an empty [`CalcScenario::active_emitters`](crate::CalcScenario)
    /// set, or a project without emitters).
    #[error("required supply pressure: the run has no active emitters")]
    NoActiveEmitters,

    /// An active emitter of the scenario produced no result — the scenario
    /// and the solved network disagree (should not happen: the scenario is
    /// validated against the project first).
    #[error("required supply pressure: no result for active emitter {id}")]
    MissingEmitterResult {
        /// The emitter id without a result.
        id: String,
    },

    /// The bisection of the inverse modes ran past `max_supply_bar` without
    /// reaching the prescribed criterion.
    #[error(
        "required supply pressure: {target} is unreachable (no feed pressure up to \
         {max_supply_bar} bar satisfies it{})",
        bottleneck.as_deref().map(|emitter| format!("; emitter '{emitter}' cannot reach its requirement")).unwrap_or_default()
    )]
    TargetUnreachable {
        /// The prescribed requirement in its **own unit**: `"prescribed
        /// 90.000 l/min at the sprinklers"` for the per-emitter flow mode,
        /// `"prescribed 1.500 bar at the sprinklers"` for the pressure modes
        /// (never print a flow as bar).
        target: String,
        /// The bracket's upper bound the search gave up at, in bar.
        max_supply_bar: f64,
        /// The emitter with the worst residual at the upper bound, if known
        /// (names the element that makes the target unreachable).
        bottleneck: Option<String>,
    },

    /// An imported drawing carries a feed-in whose supply value was never
    /// entered: no pressure, pump curve or tank level.
    #[error(
        "no supply pressure/pump entered for {count} feed-in(s): set the supply first \
         (Kein Versorgungsdruck/Kennlinie eingegeben)"
    )]
    SupplyNotSet {
        /// Number of supplies still marked not set.
        count: usize,
    },

    /// The GGA solver rejected or failed to solve the assembled network.
    #[error("solver: {0}")]
    Solver(#[from] HydError),
}

impl CalcError {
    /// Stable machine-readable code for callers/tests (`None` for generic
    /// errors). Valve-placement failures use the codes from the shared catalogue.
    pub fn code(&self) -> Option<&'static str> {
        match self {
            CalcError::ValveNotInline { .. } => Some("valve-not-inline"),
            CalcError::CheckValveInLoop { .. } => Some("check-valve-in-loop"),
            CalcError::CheckValveDirection { .. } => Some("check-valve-direction"),
            CalcError::SupplyNotSet { .. } => Some("supply-not-set"),
            _ => None,
        }
    }
}

/// English text for one or more missing series rows (the plugin localizes the
/// same data with its catalog keys).
fn missing_series_rows_message(problems: &[MissingSeriesRow]) -> String {
    problems
        .iter()
        .map(|problem| {
            let pipes = if problem.pipes.is_empty() {
                "the drawing".to_string()
            } else {
                problem.pipes.join(", ")
            };
            format!(
                "pipe series {} has no catalog row for DN {} (pipe(s) {}): choose a series \
                 that has this DN, e.g. {}",
                problem.series, problem.dn, pipes, problem.suggestion
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}
