//! Typed topology error/warning catalogue
//! (codes `SPRI-E-TOP-…` / `SPRI-W-TOP-…`).

use serde::{Deserialize, Serialize};
use spri_model::Severity;
use std::fmt;

/// Catalogue code of a [`TopoIssue`].
///
/// The string code ([`TopoCode::as_str`]) is the stable, user-facing one;
/// the Rust variant names are for exhaustive handling in the plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TopoCode {
    /// `SPRI-E-TOP-001` — pipe end not connected.
    PipeEndNotConnected,
    /// `SPRI-E-TOP-002` — no supply in the network.
    NoSupply,
    /// `SPRI-E-TOP-003` — no sprinklers in a design area.
    NoSprinklers,
    /// `SPRI-E-TOP-004` — component not connected to the supply.
    ComponentNotConnected,
    /// `SPRI-E-TOP-005` — zero-length pipe.
    ZeroLengthPipe,
    /// `SPRI-E-TOP-006` — crossing without fitting.
    CrossingWithoutFitting,
    /// `SPRI-E-TOP-007` — pipe has no DN.
    PipeWithoutDn,
    /// `SPRI-E-TOP-008` — sprinkler not on a pipe.
    SprinklerNotOnPipe,
    /// `SPRI-E-TOP-009` — duplicate/overlapping pipe.
    DuplicatePipe,
    /// `SPRI-E-TOP-010` — invalid diameter / negative length.
    InvalidDiameter,
    /// `SPRI-W-TOP-011` — dead-end pipe.
    DeadEndPipe,
    /// `SPRI-W-TOP-012` — two supplies.
    TwoSupplies,
    /// `SPRI-W-TOP-013` — open design-area boundary.
    OpenDesignArea,
    /// `SPRI-W-TOP-014` — pipe elevation assumed 0.
    ElevationAssumedZero,
    /// `SPRI-W-TOP-015` — two nodes one above the other within the height tolerance, not
    /// connected (the height-comparison tolerance, German
    /// "Toleranz bei Vergleich der Höhenkoordinaten").
    HeightNearMiss,
}

impl TopoCode {
    /// Every code in catalogue order.
    pub const ALL: [TopoCode; 15] = [
        TopoCode::PipeEndNotConnected,
        TopoCode::NoSupply,
        TopoCode::NoSprinklers,
        TopoCode::ComponentNotConnected,
        TopoCode::ZeroLengthPipe,
        TopoCode::CrossingWithoutFitting,
        TopoCode::PipeWithoutDn,
        TopoCode::SprinklerNotOnPipe,
        TopoCode::DuplicatePipe,
        TopoCode::InvalidDiameter,
        TopoCode::DeadEndPipe,
        TopoCode::TwoSupplies,
        TopoCode::OpenDesignArea,
        TopoCode::ElevationAssumedZero,
        TopoCode::HeightNearMiss,
    ];

    /// Stable catalogue string, e.g. `"SPRI-E-TOP-006"`.
    pub const fn as_str(self) -> &'static str {
        match self {
            TopoCode::PipeEndNotConnected => "SPRI-E-TOP-001",
            TopoCode::NoSupply => "SPRI-E-TOP-002",
            TopoCode::NoSprinklers => "SPRI-E-TOP-003",
            TopoCode::ComponentNotConnected => "SPRI-E-TOP-004",
            TopoCode::ZeroLengthPipe => "SPRI-E-TOP-005",
            TopoCode::CrossingWithoutFitting => "SPRI-E-TOP-006",
            TopoCode::PipeWithoutDn => "SPRI-E-TOP-007",
            TopoCode::SprinklerNotOnPipe => "SPRI-E-TOP-008",
            TopoCode::DuplicatePipe => "SPRI-E-TOP-009",
            TopoCode::InvalidDiameter => "SPRI-E-TOP-010",
            TopoCode::DeadEndPipe => "SPRI-W-TOP-011",
            TopoCode::TwoSupplies => "SPRI-W-TOP-012",
            TopoCode::OpenDesignArea => "SPRI-W-TOP-013",
            TopoCode::ElevationAssumedZero => "SPRI-W-TOP-014",
            TopoCode::HeightNearMiss => "SPRI-W-TOP-015",
        }
    }

    /// Severity from the catalogue table.
    pub const fn severity(self) -> Severity {
        match self {
            TopoCode::DeadEndPipe
            | TopoCode::TwoSupplies
            | TopoCode::OpenDesignArea
            | TopoCode::ElevationAssumedZero
            | TopoCode::HeightNearMiss => Severity::Warning,
            _ => Severity::Error,
        }
    }

    /// Catalog description (English; the plugin catalogs translate the codes).
    pub const fn description(self) -> &'static str {
        match self {
            TopoCode::PipeEndNotConnected => "Pipe end not connected",
            TopoCode::NoSupply => "No water supply in the network",
            TopoCode::NoSprinklers => "No sprinklers in a design area",
            TopoCode::ComponentNotConnected => {
                "Part of the network not connected to the water supply"
            }
            TopoCode::ZeroLengthPipe => "Zero-length pipe",
            TopoCode::CrossingWithoutFitting => "Crossing without fitting",
            TopoCode::PipeWithoutDn => "Pipe has no nominal size",
            TopoCode::SprinklerNotOnPipe => "Sprinkler not on a pipe",
            TopoCode::DuplicatePipe => "Duplicate/overlapping pipe",
            TopoCode::InvalidDiameter => "Invalid diameter/negative length",
            TopoCode::DeadEndPipe => "Dead-end pipe",
            TopoCode::TwoSupplies => "Two water supplies",
            TopoCode::OpenDesignArea => "Open design area boundary",
            TopoCode::ElevationAssumedZero => "Pipe elevation assumed 0",
            TopoCode::HeightNearMiss => {
                "Points one above the other within the height tolerance are not connected"
            }
        }
    }
}

impl fmt::Display for TopoCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One topology finding. Carries the catalogue code, severity, the entity
/// handle(s) involved and the world point (metres) when the problem is
/// localized (§3.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopoIssue {
    /// Catalogue code.
    pub code: TopoCode,
    /// Severity (copied from the code so consumers do not have to match).
    pub severity: Severity,
    /// CAD entity handle(s) involved (`LINE` / `INSERT` handles).
    pub entities: Vec<u64>,
    /// World point `[x, y, z]` in metres, when localized.
    pub point: Option<[f64; 3]>,
    /// Human-readable message (English, with the German catalogue phrase).
    pub message: String,
    /// `SPRI-E-TOP-004`: the closest pair of points between the unsupplied part
    /// (first) and the supplied network (second), metres: where the two most
    /// likely should meet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<([f64; 3], [f64; 3])>,
}

impl TopoIssue {
    /// Build an issue; severity and default text come from the code.
    pub fn new(
        code: TopoCode,
        entities: Vec<u64>,
        point: Option<[f64; 3]>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code,
            severity: code.severity(),
            entities,
            point,
            message: message.into(),
            gap: None,
        }
    }

    /// Convenience: build with the catalogue description as the message.
    pub fn from_code(code: TopoCode, entities: Vec<u64>, point: Option<[f64; 3]>) -> Self {
        Self::new(code, entities, point, code.description())
    }
}

impl fmt::Display for TopoIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}]: {}", self.code, self.severity, self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_codes_strings_and_severities() {
        assert_eq!(TopoCode::ALL.len(), 15);
        assert_eq!(TopoCode::HeightNearMiss.as_str(), "SPRI-W-TOP-015");
        assert_eq!(TopoCode::PipeEndNotConnected.as_str(), "SPRI-E-TOP-001");
        assert_eq!(TopoCode::InvalidDiameter.as_str(), "SPRI-E-TOP-010");
        assert_eq!(TopoCode::DeadEndPipe.as_str(), "SPRI-W-TOP-011");
        assert_eq!(TopoCode::ElevationAssumedZero.as_str(), "SPRI-W-TOP-014");
        for code in TopoCode::ALL {
            let expected_error = !matches!(
                code,
                TopoCode::DeadEndPipe
                    | TopoCode::TwoSupplies
                    | TopoCode::OpenDesignArea
                    | TopoCode::ElevationAssumedZero
                    | TopoCode::HeightNearMiss
            );
            assert_eq!(
                code.severity() == Severity::Error,
                expected_error,
                "severity of {code}"
            );
        }
    }
}

/// Fatal input/option error: the geometry cannot be interpreted at all.
///
/// Non-fatal drawing problems are reported as [`TopoIssue`]s in
/// [`crate::TopologyResult::issues`] and still produce a network.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TopoError {
    /// The options are unusable (e.g. non-positive/non-finite tolerance).
    #[error("invalid topology options: {0}")]
    InvalidOptions(String),
    /// One input entity carries data the builder cannot use (non-finite
    /// coordinate, symbol kind/payload mismatch, …).
    #[error("invalid input entity {entity}: {message}")]
    InvalidInput {
        /// Offending entity handle.
        entity: u64,
        /// What is wrong.
        message: String,
    },
}
