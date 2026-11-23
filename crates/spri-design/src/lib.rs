//! `spri-design` — standards requirements and pass/fail checks for a solved
//! sprinkler calculation.
//!
//! The crate answers the designer's question *"does this calculation satisfy
//! the applied standard, requirement by requirement?"* rather than only
//! reporting pipe flows. It takes a [`spri_model::Project`] (header with the
//! standard, hazard class and design area(s)) plus a solved
//! [`spri_model::Results`] and returns a structured [`DesignReport`].
//!
//! # Standards and sources
//! Every value cites its table or clause; nothing is guessed:
//! * VdS CEA 4001:2024-01 (08) — design and calculation rules.
//! * NFPA 13 **2025** — Table 19.2.3.1.1 single-point design is used for new
//!   systems; the old density/area curves are not.
//! * FM Global DS 3-0 with DS 3-26 design demands and DS 2-0 installation
//!   minima.
//!
//! Where a standard does not state a value, the field is `None` and the
//! report lists it as an open value instead of inventing a number.
//!
//! # Units
//! SI internally: density `mm/min`, area `m²`, pressure `bar`, flow `l/min`,
//! velocity `m/s`. NFPA/FM US values are converted with the exact NIST/1959
//! factors in [`basis`] and both unit systems are kept in the report text.
//!
//! # Example
//! ```no_run
//! use spri_design::{check_project, Standard, SupplyBoundary};
//!
//! # fn run(project: &spri_model::Project) -> Result<(), Box<dyn std::error::Error>> {
//! let supply = SupplyBoundary {
//!     required_bar: None,
//!     available_bar: None,
//!     reserve_bar: None,
//! };
//! let report = check_project(project, &supply)?;
//! println!("{} — passed: {}", report.standard, report.passed());
//! for failure in report.failures() {
//!     println!("{}: {} ({})", failure.id, failure.actual, failure.clause);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! German: *Auslegungsgrundlage* (design basis), *Prüfung* (check),
//! *Wirkfläche* (operating area), *Einspeisung* (water supply).
#![forbid(unsafe_code)]

pub mod basis;
pub mod check;
pub mod error;
pub mod standard;

pub use basis::{design_basis, snapshot_to_basis, DesignBasis, SystemType};
pub use check::{
    check, check_project, ids, is_warning, model_data_gaps, Check, DesignReport, SupplyBoundary,
    SupplyDemand,
};
pub use error::DesignError;
pub use standard::Standard;
