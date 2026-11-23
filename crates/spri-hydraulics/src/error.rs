//! Error type of the hydraulic engine.

use thiserror::Error;

/// Errors of the hydraulic solver (Fehler).
#[derive(Debug, Error, Clone, PartialEq)]
pub enum HydError {
    /// A node index of a link points outside `HydNetwork::nodes`.
    #[error("link endpoint node index {node} out of range (network has {len} nodes)")]
    NodeIndexOutOfRange {
        /// The out-of-range index.
        node: usize,
        /// Number of nodes in the network.
        len: usize,
    },

    /// The network contains no `FixedHead` node, so pressures are only defined up to a constant
    /// (the node equations are singular).
    #[error("network has no fixed-head water supply node; pressures are undetermined")]
    NoSupply,

    /// Structural input check failed (negative length/diameter, bad exponent, …).
    #[error("invalid network input: {0}")]
    InvalidInput(String),

    /// The reduced node system could not be factorised even after diagonal (Levenberg–Marquardt)
    /// regularisation — usually a disconnected component or an isolated node.
    #[error("node system is singular (disconnected component or all links to a node closed)")]
    Singular,

    /// A non-finite value (NaN or ±∞) appeared in the solver state — node heads, link
    /// flows, emitter flows or node residuals. The iteration is aborted immediately; a
    /// non-finite state is **never** reported as convergence (the `f64::max`-style
    /// reductions would otherwise ignore NaN: `0.0.max(NaN) = 0.0`).
    #[error("numerical failure at iteration {iteration}: {what} became non-finite (NaN/inf)")]
    NumericalFailure {
        /// Iteration in which the non-finite state was detected (1-based count of completed
        /// iterations).
        iteration: usize,
        /// Which quantity went non-finite (e.g. `"node heads"`).
        what: String,
    },

    /// Newton did not reach the tolerances within `SolverOptions::max_iterations`.
    ///
    /// Note: [`crate::solve`] itself returns `Ok` with
    /// [`HydSolution::converged`](crate::HydSolution::converged) `= false` when this happens;
    /// use [`HydError::NotConverged`] via [`crate::solver::solve_checked`] if a hard error is
    /// preferred.
    #[error(
        "network did not converge in {iterations} iterations (max residual {max_residual_lpm:.6e} l/min)"
    )]
    NotConverged {
        /// Iterations performed.
        iterations: usize,
        /// Largest absolute node mass-balance residual, in l/min.
        max_residual_lpm: f64,
    },
}
