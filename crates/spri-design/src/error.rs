//! Errors of the design-check engine (Fehler der Auslegungspruefung).

use crate::standard::Standard;
use thiserror::Error;

/// Errors returned by [`crate::design_basis`] and [`crate::check()`].
#[derive(Debug, Error, Clone, PartialEq)]
pub enum DesignError {
    /// The project header names no standard, or names one this crate does not
    /// implement. The text is preserved verbatim for the report.
    #[error("unsupported design standard '{0}' (expected VdS CEA 4001, NFPA 13 or FM DS 3-0)")]
    UnknownStandard(String),

    /// The header's `standard` field is empty.
    #[error("project header has no design standard (header.standard is empty)")]
    MissingStandard,

    /// The header's `hazard_class` field is empty.
    #[error("project header has no hazard/occupancy class (header.hazard_class is empty)")]
    MissingHazardClass,

    /// The standard has no table row for the project's hazard text.
    #[error("{standard} has no table row for hazard/occupancy class '{hazard_class}'")]
    UnknownHazardClass {
        /// The applied standard.
        standard: Standard,
        /// The text found in the project header.
        hazard_class: String,
    },

    /// A dry-pipe design was requested for a hazard class whose dry column is
    /// "not permitted" (VdS CEA 4001 Table 6.01: LH and OH4).
    #[error("{standard}: a dry system is not permitted for hazard class '{hazard_class}'")]
    DryDesignNotPermitted {
        /// The applied standard.
        standard: Standard,
        /// The hazard class.
        hazard_class: String,
    },

    /// The project has no calculation results; the checks need a solved run.
    #[error("project has no calculation results (run spri_calc::solve_project first)")]
    MissingResults,

    /// The results contain no sprinkler/nozzle with a positive discharge.
    #[error("the calculation results contain no active sprinkler or nozzle")]
    NoActiveSprinklers,

    /// A table value was not finite or was otherwise unusable.
    #[error("invalid value for {field}: {value}")]
    InvalidValue {
        /// Field or table cell name.
        field: &'static str,
        /// The offending value.
        value: f64,
    },
}

impl DesignError {
    /// Stable machine-readable code for callers (same convention as
    /// `CalcError::code`).
    pub fn code(&self) -> &'static str {
        match self {
            DesignError::UnknownStandard(_) => "unknown-standard",
            DesignError::MissingStandard => "missing-standard",
            DesignError::MissingHazardClass => "missing-hazard-class",
            DesignError::UnknownHazardClass { .. } => "unknown-hazard-class",
            DesignError::DryDesignNotPermitted { .. } => "dry-design-not-permitted",
            DesignError::MissingResults => "missing-results",
            DesignError::NoActiveSprinklers => "no-active-sprinklers",
            DesignError::InvalidValue { .. } => "invalid-value",
        }
    }
}
