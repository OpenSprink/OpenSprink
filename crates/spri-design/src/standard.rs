//! Design standard identifiers and header-text parsing.
//!
//! The project header stores the applied standard as free text
//! ([`spri_model::ProjectHeader::standard`]) because the legacy `.SPR` format
//! does too. [`Standard`] is the typed view used by the rule engine.

use serde::{Deserialize, Serialize};
use std::fmt;

/// The three standards implemented by this crate.
///
/// Clause numbers in this crate are edition-specific:
/// * VdS CEA 4001:2024-01 (08).
/// * NFPA 13 **2025** (authoritative for NFPA; the 2019/2022 curves are
///   only for existing systems).
/// * FM Global Data Sheet 3-0 (with the DS 3-26 design demands and DS 2-0
///   installation rules it references).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Standard {
    /// VdS CEA 4001 (German sprinkler standard).
    VdsCea4001,
    /// NFPA 13, 2025 edition.
    Nfpa13_2025,
    /// FM Global Data Sheet 3-0.
    FmDs3_0,
}

impl Standard {
    /// Parses the free-text standard from a project header.
    ///
    /// Recognizes the spellings used by persisted project files:
    /// `VdS CEA 4001`, `VdS 4001`, `CEA 4001`, `NFPA 13` (any edition suffix is
    /// ignored — the 2025 edition is authoritative), `FM DS 3-0`, `FM 3-0`,
    /// `FM Global`. Matching is case-insensitive and tolerant of punctuation,
    /// so `NFPA-13`, `fm ds3-0` and `VDS_CEA_4001` all parse.
    ///
    /// Returns `None` when the text names no supported standard; callers
    /// surface that as [`crate::DesignError::UnknownStandard`].
    pub fn parse(text: &str) -> Option<Self> {
        let s = text.to_ascii_lowercase();
        // Normalize separators so `ds 3-0`, `ds3-0` and `ds_3_0` agree.
        let compact: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).collect();

        // NFPA is checked first: `nfpa 13` never contains the other markers.
        if compact.contains("nfpa13") {
            return Some(Standard::Nfpa13_2025);
        }
        if compact.contains("fmds30")
            || compact.contains("fm30")
            || (compact.contains("fm") && compact.contains("global"))
        {
            return Some(Standard::FmDs3_0);
        }
        if compact.contains("vds") || compact.contains("cea4001") || compact.contains("4001") {
            return Some(Standard::VdsCea4001);
        }
        None
    }

    /// Parses [`spri_model::ProjectHeader::standard`] from `project`.
    pub fn from_project(project: &spri_model::Project) -> Option<Self> {
        Self::parse(&project.header.standard)
    }

    /// Short human-readable name used in report titles.
    pub fn as_str(self) -> &'static str {
        match self {
            Standard::VdsCea4001 => "VdS CEA 4001",
            Standard::Nfpa13_2025 => "NFPA 13 (2025)",
            Standard::FmDs3_0 => "FM DS 3-0",
        }
    }

    /// Advisory flow-velocity limit away from valves/flow meters, in **m/s**;
    /// `None` when the standard states no limit.
    ///
    /// One table for the calculation warnings and the standard check:
    /// VdS CEA 4001 Annex G.1.3 = 10 m/s; NFPA 13
    /// 27.2.1.4 and FM DS 3-0 state none.
    pub fn velocity_limit_m_s(self) -> Option<f64> {
        match self {
            Standard::VdsCea4001 => Some(10.0),
            Standard::Nfpa13_2025 | Standard::FmDs3_0 => None,
        }
    }

    /// Pressure rating of standard system components, in **bar**: the
    /// warning threshold wherever the design basis sets no stricter
    /// maximum system pressure. NFPA 13 (2025) §7.1.1 (components rated
    /// not less than 175 psi; FM DS 3-0 follows the same rating);
    /// VdS CEA 4001 §6.4.2 = 12 bar.
    pub fn component_pressure_rating_bar(self) -> f64 {
        match self {
            Standard::VdsCea4001 => 12.0,
            Standard::Nfpa13_2025 | Standard::FmDs3_0 => 175.0 * crate::basis::BAR_PER_PSI,
        }
    }

    /// Flow-velocity limit through valves/flow-monitoring devices, in
    /// **m/s**; `None` when the standard states no limit.
    ///
    /// VdS CEA 4001 Annex G.1.3 = 6 m/s; NFPA/FM state none.
    pub fn valve_velocity_limit_m_s(self) -> Option<f64> {
        match self {
            Standard::VdsCea4001 => Some(6.0),
            Standard::Nfpa13_2025 | Standard::FmDs3_0 => None,
        }
    }
}

impl fmt::Display for Standard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_header_spellings() {
        for text in [
            "VdS CEA 4001",
            "VdS 4001",
            "CEA 4001",
            "VDS_CEA_4001",
            "vds cea 4001:2024-01",
        ] {
            assert_eq!(Standard::parse(text), Some(Standard::VdsCea4001), "{text}");
        }
        for text in ["NFPA 13", "NFPA-13", "nfpa 13 (2025)", "NFPA 13 2025"] {
            assert_eq!(Standard::parse(text), Some(Standard::Nfpa13_2025), "{text}");
        }
        for text in ["FM DS 3-0", "FM DS3-0", "FM 3-0", "FM Global DS 3-0"] {
            assert_eq!(Standard::parse(text), Some(Standard::FmDs3_0), "{text}");
        }
        assert_eq!(Standard::parse("DIN 14462"), None);
        assert_eq!(Standard::parse(""), None);
    }

    #[test]
    fn display_names_are_stable() {
        assert_eq!(Standard::VdsCea4001.to_string(), "VdS CEA 4001");
        assert_eq!(Standard::Nfpa13_2025.to_string(), "NFPA 13 (2025)");
        assert_eq!(Standard::FmDs3_0.to_string(), "FM DS 3-0");
    }
}
