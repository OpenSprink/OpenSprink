//! `spri-hydraulics` — the hydraulic engine of the sprinkler calculation.
//!
//! One formulation — the **Global Gradient Algorithm** (GGA, Todini–Pilati 1988) — solves trees,
//! loops, grids, pumps and pressure-dependent emitters alike. Friction
//! laws (Reibungsverlust-Modelle) are pure functions with units documented per parameter, so they
//! can be tested against the standards' worked examples and against independent hand calculations.
//!
//! # Units
//! * `HydNetwork` inputs and `HydSolution` outputs are **SI**: Pa, m³/s, m/s, m, kg/m³.
//! * The loss laws ([`laws`]) are written in the **native metric of the calculation** (bar,
//!   l/min, mm, m) so every constant (e.g. the Hazen–Williams `0.00074942`) appears
//!   verbatim; the solver ([`solver`]) converts at its boundary.
//!
//! # Modules
//! * [`types`] — solver-level network input/output types (no dependency on `spri-model`).
//! * [`laws`] — loss laws: Hazen–Williams, Darcy–Weisbach with Colebrook–White, power-law fluids
//!   (Metzner–Reed), emitters, static head, velocity.
//! * [`pump`] — pump-curve model and interpolation.
//! * [`profile`] — [`profile::CompatProfile`]: production, historical comparison and exact.
//! * [`solver`] — the GGA solver.
//! * [`error`] — error type ([`thiserror`]).
#![forbid(unsafe_code)]
// Docs: units are stated in every public item (see module docs above).

pub mod error;
pub mod laws;
pub mod profile;
pub mod pump;
pub mod solver;
pub mod types;

pub use error::HydError;
pub use profile::CompatProfile;
pub use pump::{curve_crosses_system_line, PumpCurve};
pub use solver::{solve, solve_checked, SolverOptions};
pub use types::{
    Fluid, FrictionModel, HwForm, HydEmitter, HydLink, HydNetwork, HydNode, HydNodeKind,
    HydSolution, LinkLaw,
};
