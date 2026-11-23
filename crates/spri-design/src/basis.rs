//! Design basis (Auslegungsgrundlage): the per-standard requirements table.
//!
//! Every value here comes from the cited public standard (VdS CEA 4001,
//! NFPA 13, FM DS 3-0); the `sources` map on [`DesignBasis`] records the
//! table/section for each field. Where a standard does not state a value, the
//! field stays `None` (an *open value*) instead of being guessed.
//! Project-header values and explicit `design.*` persisted keys override the
//! table lookup (user overrides win).
//!
//! German: *Auslegungsdichte* (design density), *Wirkfläche* (operating area),
//! *Mindestdruck* (minimum pressure), *Betriebszeit* (duration),
//! *Schlauchwasser* (hose allowance).

use std::collections::BTreeMap;

use spri_model::units::{L_MIN_PER_M3_S, M3_S_PER_GPM, M_PER_FT, PA_PER_BAR, PA_PER_PSI};
use spri_model::Project;

use crate::error::DesignError;
use crate::standard::Standard;

/// 1 gpm/ft² in mm/min: `1 gpm = 3.785411784 l/min` (US liquid gallon,
/// NIST SP 811) over `1 ft² = 0.09290304 m²` (international foot, 1959);
/// `1 l/m² = 1 mm`. Value: 40.745833333… mm/min.
pub const MM_MIN_PER_GPM_FT2: f64 = M3_S_PER_GPM * L_MIN_PER_M3_S / (M_PER_FT * M_PER_FT);

/// 1 ft² in m² (international foot, 1959): 0.09290304 exactly.
pub const M2_PER_FT2: f64 = M_PER_FT * M_PER_FT;

/// 1 psi in bar (NIST SP 811): 0.06894757293168361 bar.
pub const BAR_PER_PSI: f64 = PA_PER_PSI / PA_PER_BAR;

/// 1 gpm in l/min (US liquid gallon, NIST SP 811): 3.785411784.
pub const L_MIN_PER_GPM: f64 = M3_S_PER_GPM * L_MIN_PER_M3_S;

/// Sprinkler-system type (Anlagenart) as far as the design tables need it:
/// VdS Table 6.01 has separate wet and dry columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SystemType {
    /// Wet-pipe or pre-action system (Nassanlage / Vorsteueranlage).
    Wet,
    /// Dry-pipe system (Trockenanlage).
    Dry,
}

impl SystemType {
    /// Reads the persisted plugin setting the panel uses
    /// (`project.legacy["ocs.plugin_settings"]["system"]`, written by
    /// `SPRI_PROJECT`). Dry and pre-action systems use the dry table column;
    /// wet and deluge use the wet column.
    fn from_project(project: &Project) -> Self {
        let system = project
            .legacy
            .get("ocs.plugin_settings")
            .and_then(|settings| settings.get("system"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        if system == "dry" || system == "preaction" {
            SystemType::Dry
        } else {
            SystemType::Wet
        }
    }
}

/// The complete design basis for one standard and hazard class.
///
/// SI internally: density `mm/min`, area `m²`, pressure `bar`, flow `l/min`.
/// The US customary values are kept alongside (`*_gpm_ft2`, `*_ft2`) so the
/// report can print both, e.g. `0.20 gpm/ft² (8.15 mm/min)`.
#[derive(Debug, Clone, PartialEq)]
pub struct DesignBasis {
    /// The applied standard.
    pub standard: Standard,
    /// Hazard / occupancy class exactly as resolved from the tables
    /// (e.g. `OH2`, `Ordinary Group 2`, `HC-1`).
    pub hazard_class: String,
    /// Wet or dry system type (VdS column choice).
    pub system_type: SystemType,
    /// Design density in **mm/min** (VdS native; NFPA/FM converted from
    /// gpm/ft² with [`MM_MIN_PER_GPM_FT2`]).
    pub design_density_mm_min: Option<f64>,
    /// The same density in **gpm/ft²** when the source states it in US units
    /// (NFPA/FM); `None` for VdS.
    pub design_density_gpm_ft2: Option<f64>,
    /// Operating / design area in **m²**.
    pub design_area_m2: Option<f64>,
    /// The same area in **ft²** when the source states it in US units.
    pub design_area_ft2: Option<f64>,
    /// Maximum protected area per sprinkler in **m²** (VdS Table 11.01).
    pub max_area_per_sprinkler_m2: Option<f64>,
    /// Minimum pressure at the hydraulically most unfavourable sprinkler in
    /// **bar**.
    pub min_end_head_pressure_bar: Option<f64>,
    /// Total hose-stream allowance in **l/min** (inside + outside).
    pub hose_allowance_l_min: Option<f64>,
    /// Inside-hose part of [`Self::hose_allowance_l_min`] in **l/min**.
    pub inside_hose_l_min: Option<f64>,
    /// Outside-hose part of [`Self::hose_allowance_l_min`] in **l/min**.
    pub outside_hose_l_min: Option<f64>,
    /// Required water-supply duration in **min**.
    pub duration_min: Option<f64>,
    /// Maximum allowed pressure at a sprinkler in **bar**, where the standard
    /// states one.
    pub max_system_pressure_bar: Option<f64>,
    /// Maximum flow velocity in **m/s** away from valves/flow meters, where
    /// the standard states one.
    pub max_velocity_m_s: Option<f64>,
    /// Maximum flow velocity in **m/s** through valves/flow-monitoring
    /// devices, where the standard states one.
    pub max_valve_velocity_m_s: Option<f64>,
    /// Minimum sprinkler K-factor in **l/min·bar⁻⁰·⁵** where the standard
    /// sets one.
    pub min_k_factor_l_min_bar: Option<f64>,
    /// Minimum nominal pipe diameter **DN (mm)** where the standard sets one.
    pub min_nominal_dn: Option<i32>,
    /// Source citation for every field (field name → clause/file).
    pub sources: BTreeMap<String, String>,
}

impl DesignBasis {
    /// Source citation for one field (e.g. `"design_density_mm_min"`).
    pub fn source(&self, field: &str) -> Option<&str> {
        self.sources.get(field).map(String::as_str)
    }

    /// Sets a field's source citation (internal helper).
    fn cite(&mut self, field: &'static str, source: impl Into<String>) {
        self.sources.insert(field.to_string(), source.into());
    }

    /// Human-readable density with both unit systems when available.
    pub fn density_text(&self) -> String {
        match (self.design_density_mm_min, self.design_density_gpm_ft2) {
            (Some(mm), Some(gpm)) => format!("{gpm:.3} gpm/ft² ({mm:.2} mm/min)"),
            (Some(mm), None) => format!("{mm:.2} mm/min"),
            (None, Some(gpm)) => format!("{gpm:.3} gpm/ft² (SI value unavailable)"),
            (None, None) => "not stated (open value)".to_string(),
        }
    }

    /// Human-readable design area with both unit systems when available.
    pub fn area_text(&self) -> String {
        match (self.design_area_m2, self.design_area_ft2) {
            (Some(m2), Some(ft2)) => format!("{ft2:.0} ft² ({m2:.2} m²)"),
            (Some(m2), None) => format!("{m2:.2} m²"),
            (None, Some(ft2)) => format!("{ft2:.0} ft² (SI value unavailable)"),
            (None, None) => "not stated (open value)".to_string(),
        }
    }
}

/// Looks up the design basis for `standard` from `project`.
///
/// Precedence: the standard's table row first, then explicit user overrides
/// from [`spri_model::ProjectHeader`] (`design_density_mm_min`,
/// `design_area_m2`, `design_duration_min`, `hose_allowance_l_min`) and from
/// `project.legacy` keys `design.*` (see the module docs). A user override
/// replaces the value and records a `"user override"` source.
///
/// # Errors
/// [`DesignError::MissingHazardClass`], [`DesignError::UnknownHazardClass`],
/// [`DesignError::DryDesignNotPermitted`], or [`DesignError::InvalidValue`]
/// for a non-finite table value.
pub fn design_basis(standard: Standard, project: &Project) -> Result<DesignBasis, DesignError> {
    // The project-owned snapshot wins when present (the project
    // project copy is the calculation source, not the compiled-in table).
    if let Some(snapshot) = &project.tables.standard_basis {
        if let Some(basis) = snapshot_to_basis(snapshot) {
            if basis.standard == standard {
                return Ok(basis);
            }
        }
    }
    let mut basis = match standard {
        Standard::VdsCea4001 => vds_basis(project)?,
        Standard::Nfpa13_2025 => nfpa_basis(project)?,
        Standard::FmDs3_0 => fm_basis(project)?,
    };
    apply_overrides(&mut basis, project);
    Ok(basis)
}

/// Hazard/occupancy classes of `standard`, in table order, as the canonical
/// strings [`design_basis`] accepts (`LH`, `OH1`, …, `Light`,
/// `Ordinary Group 1`, …, `HC-1`).
///
/// Used by the project dialog to offer a validated class choice and to
/// pre-fill the design density/area/duration/hose values.
pub fn hazard_classes(standard: Standard) -> Vec<&'static str> {
    match standard {
        Standard::VdsCea4001 => VDS_ROWS.iter().map(|row| row.class).collect(),
        Standard::Nfpa13_2025 => NFPA_ROWS.iter().map(|row| row.label).collect(),
        Standard::FmDs3_0 => FM_ROWS.iter().map(|row| row.label).collect(),
    }
}

// ---------------------------------------------------------------------------
// VdS CEA 4001
// ---------------------------------------------------------------------------

/// One row of the VdS hazard-class design table (consolidating VdS
/// Tables 6.01, 11.01, G.05 and §7.1.1).
struct VdsRow {
    class: &'static str,
    density_mm_min: Option<f64>,
    wet_area_m2: Option<f64>,
    dry_area_m2: Option<f64>,
    min_pressure_bar: Option<f64>,
    duration_min: Option<f64>,
    max_area_per_sprinkler_m2: Option<f64>,
    min_k_factor_l_min_bar: Option<f64>,
    source: &'static str,
}

/// VdS CEA 4001:2024-01 (08) hazard-class rows.
///
/// * Table 6.01 — water density and operating area.
/// * Table 11.01 — max protected area per sprinkler.
/// * Table G.05 — minimum pressure.
/// * §7.1.1 — duration.
/// * Table 12.01 — ceiling K-factor by hazard.
const VDS_ROWS: &[VdsRow] = &[
    VdsRow {
        class: "LH",
        density_mm_min: Some(2.25),
        wet_area_m2: Some(84.0),
        dry_area_m2: None, // "not permitted - design per OH1"
        min_pressure_bar: Some(0.7),
        duration_min: Some(30.0),
        max_area_per_sprinkler_m2: Some(21.0),
        min_k_factor_l_min_bar: Some(57.0),
        source: "VdS CEA 4001 Tables 6.01, 11.01, G.05, 12.01; §7.1.1 (LH)",
    },
    VdsRow {
        class: "OH1",
        density_mm_min: Some(5.0),
        wet_area_m2: Some(72.0),
        dry_area_m2: Some(90.0),
        min_pressure_bar: Some(0.35),
        duration_min: Some(40.0),
        max_area_per_sprinkler_m2: Some(12.0),
        min_k_factor_l_min_bar: Some(80.0),
        source: "VdS CEA 4001 Tables 6.01, 11.01, G.05, 12.01; §7.1.1 (OH1)",
    },
    VdsRow {
        class: "OH2",
        density_mm_min: Some(5.0),
        wet_area_m2: Some(144.0),
        dry_area_m2: Some(180.0),
        min_pressure_bar: Some(0.35),
        duration_min: Some(40.0),
        max_area_per_sprinkler_m2: Some(12.0),
        min_k_factor_l_min_bar: Some(80.0),
        source: "VdS CEA 4001 Tables 6.01, 11.01, G.05, 12.01; §7.1.1 (OH2)",
    },
    VdsRow {
        class: "OH3",
        density_mm_min: Some(5.0),
        wet_area_m2: Some(216.0),
        dry_area_m2: Some(270.0),
        min_pressure_bar: Some(0.35),
        duration_min: Some(40.0),
        max_area_per_sprinkler_m2: Some(12.0),
        min_k_factor_l_min_bar: Some(80.0),
        source: "VdS CEA 4001 Tables 6.01, 11.01, G.05, 12.01; §7.1.1 (OH3)",
    },
    VdsRow {
        class: "OH4",
        density_mm_min: Some(5.0),
        wet_area_m2: Some(360.0),
        dry_area_m2: None, // "not permitted - design per HHP1"
        min_pressure_bar: Some(0.35),
        duration_min: Some(40.0),
        max_area_per_sprinkler_m2: Some(12.0),
        min_k_factor_l_min_bar: Some(80.0),
        source: "VdS CEA 4001 Tables 6.01, 11.01, G.05, 12.01; §7.1.1 (OH4)",
    },
    VdsRow {
        class: "HHP1",
        density_mm_min: Some(7.5),
        wet_area_m2: Some(260.0),
        dry_area_m2: Some(325.0),
        min_pressure_bar: Some(0.5),
        duration_min: Some(60.0),
        max_area_per_sprinkler_m2: Some(9.0),
        min_k_factor_l_min_bar: Some(80.0),
        source: "VdS CEA 4001 Tables 6.01, 11.01, G.05, 12.01; §7.1.1 (HHP1)",
    },
    VdsRow {
        class: "HHP2",
        density_mm_min: Some(10.0),
        wet_area_m2: Some(260.0),
        dry_area_m2: Some(325.0),
        min_pressure_bar: Some(0.5),
        duration_min: Some(60.0),
        max_area_per_sprinkler_m2: Some(9.0),
        min_k_factor_l_min_bar: Some(80.0),
        source: "VdS CEA 4001 Tables 6.01, 11.01, G.05, 12.01; §7.1.1 (HHP2)",
    },
    VdsRow {
        class: "HHP3",
        density_mm_min: Some(12.5),
        wet_area_m2: Some(260.0),
        dry_area_m2: Some(325.0),
        min_pressure_bar: Some(0.5),
        duration_min: Some(60.0),
        max_area_per_sprinkler_m2: Some(9.0),
        min_k_factor_l_min_bar: Some(115.0),
        source: "VdS CEA 4001 Tables 6.01, 11.01, G.05, 12.01; §7.1.1 (HHP3)",
    },
    VdsRow {
        class: "HHP4",
        density_mm_min: None, // "special considerations required"
        wet_area_m2: None,
        dry_area_m2: None,
        min_pressure_bar: Some(0.5),
        duration_min: Some(60.0),
        max_area_per_sprinkler_m2: Some(9.0),
        min_k_factor_l_min_bar: Some(115.0),
        source: "VdS CEA 4001 Tables 6.01, 11.01, G.05, 12.01; §7.1.1 (HHP4)",
    },
    VdsRow {
        class: "HHS1",
        density_mm_min: None, // grid 7.5…30.0 mm/min, Table 6.02/6.03
        wet_area_m2: None,    // grid 260…300 m²
        dry_area_m2: None,
        min_pressure_bar: Some(0.5),
        duration_min: Some(60.0),
        max_area_per_sprinkler_m2: Some(9.0),
        min_k_factor_l_min_bar: Some(80.0),
        source:
            "VdS CEA 4001 Tables 6.02/6.03 (density/area grid), 11.01, G.05, 12.01; §7.1.1 (HHS1)",
    },
    VdsRow {
        class: "HHS2",
        density_mm_min: None,
        wet_area_m2: None,
        dry_area_m2: None,
        min_pressure_bar: Some(0.5),
        duration_min: Some(90.0),
        max_area_per_sprinkler_m2: Some(9.0),
        min_k_factor_l_min_bar: Some(80.0),
        source:
            "VdS CEA 4001 Tables 6.02/6.03 (density/area grid), 11.01, G.05, 12.01; §7.1.1 (HHS2)",
    },
    VdsRow {
        class: "HHS3",
        density_mm_min: None,
        wet_area_m2: None,
        dry_area_m2: None,
        min_pressure_bar: Some(0.5),
        duration_min: Some(90.0),
        max_area_per_sprinkler_m2: Some(9.0),
        min_k_factor_l_min_bar: Some(80.0),
        source:
            "VdS CEA 4001 Tables 6.02/6.03 (density/area grid), 11.01, G.05, 12.01; §7.1.1 (HHS3)",
    },
    VdsRow {
        class: "HHS4",
        density_mm_min: None,
        wet_area_m2: None,
        dry_area_m2: None,
        min_pressure_bar: Some(0.5),
        duration_min: Some(90.0),
        max_area_per_sprinkler_m2: Some(9.0),
        min_k_factor_l_min_bar: Some(80.0),
        source:
            "VdS CEA 4001 Tables 6.02/6.03 (density/area grid), 11.01, G.05, 12.01; §7.1.1 (HHS4)",
    },
];

fn vds_basis(project: &Project) -> Result<DesignBasis, DesignError> {
    let hazard = require_hazard(project)?;
    let key = normalize_hazard(&hazard);
    // `OH`/`HHP`/`HHS` without a group number name the first group.
    let key = match key.as_str() {
        "OH" => "OH1".to_string(),
        "HHP" => "HHP1".to_string(),
        "HHS" => "HHS1".to_string(),
        other => other.to_string(),
    };
    let row = VDS_ROWS
        .iter()
        .find(|row| row.class == key.as_str())
        .ok_or_else(|| DesignError::UnknownHazardClass {
            standard: Standard::VdsCea4001,
            hazard_class: hazard.clone(),
        })?;

    let system_type = SystemType::from_project(project);
    let area_m2 = match system_type {
        SystemType::Wet => row.wet_area_m2,
        SystemType::Dry => {
            if row.dry_area_m2.is_none() {
                return Err(DesignError::DryDesignNotPermitted {
                    standard: Standard::VdsCea4001,
                    hazard_class: row.class.to_string(),
                });
            }
            row.dry_area_m2
        }
    };

    let mut basis = DesignBasis {
        standard: Standard::VdsCea4001,
        hazard_class: row.class.to_string(),
        system_type,
        design_density_mm_min: row.density_mm_min,
        design_density_gpm_ft2: None,
        design_area_m2: area_m2,
        design_area_ft2: None,
        max_area_per_sprinkler_m2: row.max_area_per_sprinkler_m2,
        min_end_head_pressure_bar: row.min_pressure_bar,
        // VdS has no flat hose-stream allowance in the design table; hydrant
        // loads are project inputs per §7.2.2 / F-20 (open value).
        hose_allowance_l_min: None,
        inside_hose_l_min: None,
        outside_hose_l_min: None,
        duration_min: row.duration_min,
        max_system_pressure_bar: Some(12.0), // §6.4.2
        max_velocity_m_s: Standard::VdsCea4001.velocity_limit_m_s(), // Annex G.1.3
        max_valve_velocity_m_s: Standard::VdsCea4001.valve_velocity_limit_m_s(), // Annex G.1.3
        min_k_factor_l_min_bar: row.min_k_factor_l_min_bar,
        // G.3.5: DN 20 for LH, DN 25 for all other hazard families.
        min_nominal_dn: Some(if row.class == "LH" { 20 } else { 25 }),
        sources: BTreeMap::new(),
    };
    let src = row.source;
    basis.cite("hazard_class", format!("Table 6.01 hazard row {src}"));
    basis.cite("design_density_mm_min", src);
    basis.cite("design_area_m2", src);
    basis.cite(
        "max_area_per_sprinkler_m2",
        "VdS CEA 4001 Table 11.01 (§11.2)",
    );
    basis.cite(
        "min_end_head_pressure_bar",
        "VdS CEA 4001 Table G.05 (G.3.4)",
    );
    basis.cite("duration_min", "VdS CEA 4001 §7.1.1");
    basis.cite(
        "hose_allowance_l_min",
        "VdS CEA 4001 §7.2.2 / F-20: hydrant load is a project input (open value)",
    );
    basis.cite("max_system_pressure_bar", "VdS CEA 4001 §6.4.2");
    basis.cite("max_velocity_m_s", "VdS CEA 4001 Annex G.1.3");
    basis.cite("max_valve_velocity_m_s", "VdS CEA 4001 Annex G.1.3");
    basis.cite(
        "min_k_factor_l_min_bar",
        "VdS CEA 4001 Table 12.01 / hazard_classes.csv k_factor_ceiling",
    );
    basis.cite("min_nominal_dn", "VdS CEA 4001 G.3.5");
    Ok(basis)
}

// ---------------------------------------------------------------------------
// NFPA 13 (2025)
// ---------------------------------------------------------------------------

/// One row of NFPA 13 (2025) Table 19.2.3.1.1 plus its Table 19.2.3.1.2
/// hose/duration values.
struct NfpaRow {
    labels: &'static [&'static str],
    label: &'static str,
    /// First column: design area not required to be 3000 ft².
    density_gpm_ft2: f64,
    area_ft2: f64,
    /// Second column: 3000 ft² column for unsprinklered concealed spaces
    /// (19.2.3.1.5).
    density_3000_gpm_ft2: f64,
    area_3000_ft2: f64,
    hose_l_min: f64,
    duration_min: f64,
    high_pressure_limit: bool,
    source: &'static str,
}

/// NFPA 13 (2025) Table 19.2.3.1.1 rows and Table 19.2.3.1.2
/// hose/duration values.
///
/// The 2019/2022 density/area curves are deliberately not used: the 2025
/// edition makes Table 19.2.3.1.1 authoritative for new systems.
const NFPA_ROWS: &[NfpaRow] = &[
    NfpaRow {
        labels: &["LIGHT", "LH", "LIGHTHAZARD"],
        label: "Light",
        density_gpm_ft2: 0.10,
        area_ft2: 1500.0,
        density_3000_gpm_ft2: 0.07,
        area_3000_ft2: 3000.0,
        hose_l_min: 100.0 * L_MIN_PER_GPM,
        duration_min: 30.0,
        high_pressure_limit: false,
        source: "NFPA 13 (2025) Table 19.2.3.1.1 (Light); Table 19.2.3.1.2",
    },
    NfpaRow {
        labels: &[
            "ORDINARYGROUP1",
            "ORDINARYHAZARDGROUP1",
            "OH1",
            "ORD1",
            "ORDINARY1",
            "ORDINARY",
            "OH",
        ],
        label: "Ordinary Group 1",
        density_gpm_ft2: 0.15,
        area_ft2: 1500.0,
        density_3000_gpm_ft2: 0.12,
        area_3000_ft2: 3000.0,
        // 60 or 90 min; the lower value needs supervised alarm devices
        // (19.2.3.1.3), so the base value is the conservative 90.
        hose_l_min: 250.0 * L_MIN_PER_GPM,
        duration_min: 90.0,
        high_pressure_limit: false,
        source: "NFPA 13 (2025) Table 19.2.3.1.1 (Ordinary Group 1); Table 19.2.3.1.2",
    },
    NfpaRow {
        labels: &[
            "ORDINARYGROUP2",
            "ORDINARYHAZARDGROUP2",
            "OH2",
            "ORD2",
            "ORDINARY2",
        ],
        label: "Ordinary Group 2",
        density_gpm_ft2: 0.20,
        area_ft2: 1500.0,
        density_3000_gpm_ft2: 0.17,
        area_3000_ft2: 3000.0,
        hose_l_min: 250.0 * L_MIN_PER_GPM,
        duration_min: 90.0,
        high_pressure_limit: false,
        source: "NFPA 13 (2025) Table 19.2.3.1.1 (Ordinary Group 2); Table 19.2.3.1.2",
    },
    NfpaRow {
        labels: &[
            "EXTRAHAZARDGROUP1",
            "EXTRAHAZARD",
            "EH1",
            "EH",
            "EXTRA1",
            "EXTRAHAZARD1",
            "EXTRA",
        ],
        label: "Extra Hazard Group 1",
        density_gpm_ft2: 0.30,
        area_ft2: 2500.0,
        density_3000_gpm_ft2: 0.28,
        area_3000_ft2: 3000.0,
        hose_l_min: 500.0 * L_MIN_PER_GPM,
        duration_min: 120.0,
        high_pressure_limit: true,
        source: "NFPA 13 (2025) Table 19.2.3.1.1 (Extra Hazard Group 1); Table 19.2.3.1.2",
    },
    NfpaRow {
        labels: &["EXTRAHAZARDGROUP2", "EH2", "EXTRA2", "EXTRAHAZARD2"],
        label: "Extra Hazard Group 2",
        density_gpm_ft2: 0.40,
        area_ft2: 2500.0,
        density_3000_gpm_ft2: 0.38,
        area_3000_ft2: 3000.0,
        hose_l_min: 500.0 * L_MIN_PER_GPM,
        duration_min: 120.0,
        high_pressure_limit: true,
        source: "NFPA 13 (2025) Table 19.2.3.1.1 (Extra Hazard Group 2); Table 19.2.3.1.2",
    },
];

fn nfpa_basis(project: &Project) -> Result<DesignBasis, DesignError> {
    let hazard = require_hazard(project)?;
    let key = normalize_hazard(&hazard);
    let row = NFPA_ROWS
        .iter()
        .find(|row| row.labels.contains(&key.as_str()))
        .ok_or_else(|| DesignError::UnknownHazardClass {
            standard: Standard::Nfpa13_2025,
            hazard_class: hazard.clone(),
        })?;

    // 19.2.3.1.5: the 3000 ft² column applies to unsprinklered combustible
    // concealed spaces. `design.density_area_column` = "3000" selects it.
    let use_3000 = legacy_str(project, &["design.density_area_column"])
        .map(|text| text.contains("3000"))
        .unwrap_or(false)
        || legacy_bool(project, &["design.unsprinklered_concealed_space"]) == Some(true);

    let (density_gpm, area_ft2) = if use_3000 {
        (row.density_3000_gpm_ft2, row.area_3000_ft2)
    } else {
        (row.density_gpm_ft2, row.area_ft2)
    };
    let density_mm_min = density_gpm * MM_MIN_PER_GPM_FT2;
    let area_m2 = area_ft2 * M2_PER_FT2;

    let mut basis = DesignBasis {
        standard: Standard::Nfpa13_2025,
        hazard_class: row.label.to_string(),
        system_type: SystemType::Wet,
        design_density_mm_min: Some(density_mm_min),
        design_density_gpm_ft2: Some(density_gpm),
        design_area_m2: Some(area_m2),
        design_area_ft2: Some(area_ft2),
        // Ch. 9 spacing/coverage tables are not captured in the source file;
        // an emitter's own coverage_area_m2 or area/N is used instead.
        max_area_per_sprinkler_m2: None,
        min_end_head_pressure_bar: Some(7.0 * BAR_PER_PSI),
        hose_allowance_l_min: Some(row.hose_l_min),
        // No inside hose assumed unless the project supplies it; the table
        // value is the total combined inside + outside allowance.
        inside_hose_l_min: Some(0.0),
        outside_hose_l_min: Some(row.hose_l_min),
        duration_min: Some(row.duration_min),
        // 28.2.4.12: 175 psi for extra hazard and Ch. 20–26 (storage)
        // designs; no general limit for light/ordinary.
        max_system_pressure_bar: if row.high_pressure_limit {
            Some(175.0 * BAR_PER_PSI)
        } else {
            None
        },
        // 28.2.1.4: NFPA 13 has no velocity limit.
        max_velocity_m_s: Standard::Nfpa13_2025.velocity_limit_m_s(),
        max_valve_velocity_m_s: Standard::Nfpa13_2025.valve_velocity_limit_m_s(),
        min_k_factor_l_min_bar: None,
        // 28.2.1.2: 25 mm steel / 20 mm copper etc.; material-specific, so
        // this needs model data and stays open.
        min_nominal_dn: None,
        sources: BTreeMap::new(),
    };
    let src = row.source;
    basis.cite("hazard_class", src);
    basis.cite("design_density_mm_min", src);
    basis.cite("design_area_m2", src);
    basis.cite(
        "max_area_per_sprinkler_m2",
        "NFPA 13 (2025) Ch. 9 coverage tables — needs model data (open value)",
    );
    basis.cite("min_end_head_pressure_bar", "NFPA 13 (2025) §28.2.4.11.1");
    basis.cite("hose_allowance_l_min", "NFPA 13 (2025) Table 19.2.3.1.2");
    basis.cite(
        "duration_min",
        "NFPA 13 (2025) Table 19.2.3.1.2 / §19.2.3.1.3",
    );
    basis.cite("max_system_pressure_bar", "NFPA 13 (2025) §28.2.4.12");
    basis.cite("max_velocity_m_s", "NFPA 13 (2025) §28.2.1.4 (no limit)");
    basis.cite(
        "min_k_factor_l_min_bar",
        "NFPA 13 (2025) Ch. 21 (storage only) — open",
    );
    basis.cite(
        "min_nominal_dn",
        "NFPA 13 (2025) §28.2.1.2 (material-specific)",
    );
    Ok(basis)
}

// ---------------------------------------------------------------------------
// FM Global DS 3-0 / DS 3-26
// ---------------------------------------------------------------------------

/// One density/area cell from FM DS 3-26 Table 2.3.1.10.
type FmCell = Option<(f64, f64)>; // (gpm/ft², ft²)

/// One hazard category of FM DS 3-26 Table 2.3.1.10.
///
/// Columns are ceiling-height bands 30/45/60/100 ft (9/13.5/18/30 m), wet and
/// dry. Cells are `(density gpm/ft², demand area ft²)`.
struct FmRow {
    labels: &'static [&'static str],
    label: &'static str,
    wet: [FmCell; 4],
    dry: [FmCell; 4],
    hose_l_min: f64,
    source: &'static str,
}

/// FM DS 3-26 Table 2.3.1.10 (CSV
/// `fm_design_tables/FMDS0326_02_table-2-3-1-10-sprinkler-design-demands-for-hazard-categories.csv`).
///
/// Hose/duration: DS 3-26 §2.3.1.10 — 250 gpm (HC-1/HC-2), 500 gpm (HC-3),
/// 60 min for all categories. Minimum pressure: DS 3-26 §2.3.1.11 /
/// DS 2-0 §2.5.1.1.2 — 7 psi (0.5 bar).
const FM_ROWS: &[FmRow] = &[
    FmRow {
        labels: &["HC1", "HC1OCCUPANCY"],
        label: "HC-1",
        wet: [
            Some((0.1, 1500.0)),
            Some((0.2, 2500.0)),
            Some((0.2, 2500.0)),
            Some((0.6, 1200.0)),
        ],
        dry: [
            Some((0.1, 1500.0)),
            Some((0.2, 3500.0)),
            Some((0.2, 3500.0)),
            None,
        ],
        hose_l_min: 250.0 * L_MIN_PER_GPM,
        source: "FM DS 3-26 Table 2.3.1.10 (HC-1, wet/dry ceiling-height columns)",
    },
    FmRow {
        labels: &["HC2"],
        label: "HC-2",
        wet: [
            Some((0.2, 2500.0)),
            Some((0.2, 2500.0)),
            Some((0.2, 2500.0)),
            Some((0.6, 1200.0)),
        ],
        dry: [
            Some((0.2, 3500.0)),
            Some((0.2, 3500.0)),
            Some((0.2, 3500.0)),
            None,
        ],
        hose_l_min: 250.0 * L_MIN_PER_GPM,
        source: "FM DS 3-26 Table 2.3.1.10 (HC-2, wet/dry ceiling-height columns)",
    },
    FmRow {
        labels: &["HC3"],
        label: "HC-3",
        wet: [
            Some((0.3, 2500.0)),
            Some((0.3, 3600.0)),
            Some((0.5, 3000.0)),
            Some((0.6, 1200.0)),
        ],
        dry: [
            Some((0.3, 3500.0)),
            Some((0.3, 4600.0)),
            Some((0.5, 4000.0)),
            None,
        ],
        hose_l_min: 500.0 * L_MIN_PER_GPM,
        source: "FM DS 3-26 Table 2.3.1.10 (HC-3, wet/dry ceiling-height columns)",
    },
];

fn fm_basis(project: &Project) -> Result<DesignBasis, DesignError> {
    let hazard = require_hazard(project)?;
    let key = normalize_hazard(&hazard);
    let row = FM_ROWS
        .iter()
        .find(|row| row.labels.contains(&key.as_str()))
        .ok_or_else(|| DesignError::UnknownHazardClass {
            standard: Standard::FmDs3_0,
            hazard_class: hazard.clone(),
        })?;

    let system_type = SystemType::from_project(project);
    // Ceiling height is not a typed header field; a project may supply it as
    // `design.ceiling_height_m`. Default: the table's 30 ft (9 m) column.
    let ceiling_m =
        legacy_f64(project, &["design.ceiling_height_m", "spr.ceilingHeight"]).unwrap_or(9.0);
    let column = if ceiling_m <= 9.0 {
        0
    } else if ceiling_m <= 13.5 {
        1
    } else if ceiling_m <= 18.0 {
        2
    } else if ceiling_m <= 30.0 {
        3
    } else {
        return Err(DesignError::InvalidValue {
            field: "design.ceiling_height_m (outside Table 2.3.1.10)",
            value: ceiling_m,
        });
    };

    let cell = match system_type {
        SystemType::Wet => row.wet[column],
        SystemType::Dry => row.dry[column],
    };
    let (density_gpm, area_ft2) = match cell {
        Some((density, area)) => (Some(density), Some(area)),
        None => (None, None),
    };
    let density_mm_min = density_gpm.map(|d| d * MM_MIN_PER_GPM_FT2);
    let area_m2 = area_ft2.map(|a| a * M2_PER_FT2);
    // DS 2-0 Table 2.5.2.1.1(b): density ≤0.30 gpm/ft² → K5.6 (K80),
    // >0.30 → K11.2 (K160).
    let min_k = density_gpm.map(|d| if d > 0.30 { 160.0 } else { 80.0 });

    let mut basis = DesignBasis {
        standard: Standard::FmDs3_0,
        hazard_class: row.label.to_string(),
        system_type,
        design_density_mm_min: density_mm_min,
        design_density_gpm_ft2: density_gpm,
        design_area_m2: area_m2,
        design_area_ft2: area_ft2,
        // DS 3-0/DS 2-0 spacing tables are not part of the captured design
        // demand table; emitter coverage_area_m2 or area/N is used instead.
        max_area_per_sprinkler_m2: None,
        min_end_head_pressure_bar: Some(7.0 * BAR_PER_PSI),
        hose_allowance_l_min: Some(row.hose_l_min),
        inside_hose_l_min: Some(0.0),
        outside_hose_l_min: Some(row.hose_l_min),
        duration_min: Some(60.0),
        // DS 3-0 states no maximum sprinkler pressure (open value).
        max_system_pressure_bar: None,
        // Velocity pressure is not used; DS 3-0 states no velocity limit.
        max_velocity_m_s: Standard::FmDs3_0.velocity_limit_m_s(),
        max_valve_velocity_m_s: Standard::FmDs3_0.valve_velocity_limit_m_s(),
        min_k_factor_l_min_bar: min_k,
        min_nominal_dn: None,
        sources: BTreeMap::new(),
    };
    let src = row.source;
    basis.cite("hazard_class", src);
    basis.cite("design_density_mm_min", src);
    basis.cite("design_area_m2", src);
    basis.cite(
        "max_area_per_sprinkler_m2",
        "FM DS 2-0 spacing tables — needs model data (open value)",
    );
    basis.cite(
        "min_end_head_pressure_bar",
        "FM DS 3-26 §2.3.1.11 / DS 2-0 §2.5.1.1.2 (7 psi default)",
    );
    basis.cite(
        "hose_allowance_l_min",
        "FM DS 3-26 §2.3.1.10 (250/500 gpm by category)",
    );
    basis.cite("duration_min", "FM DS 3-26 §2.3.1.10 (60 min)");
    basis.cite(
        "max_system_pressure_bar",
        "FM DS 3-0 — no limit stated (open value)",
    );
    basis.cite("max_velocity_m_s", "FM DS 3-0 §2 — no velocity limit");
    basis.cite(
        "min_k_factor_l_min_bar",
        "FM DS 2-0 Table 2.5.2.1.1(b) (K by density)",
    );
    basis.cite("min_nominal_dn", "FM DS 3-0/2-0 (open value)");
    Ok(basis)
}

// ---------------------------------------------------------------------------
// Header / legacy overrides
// ---------------------------------------------------------------------------

/// Applies project-level user overrides; a positive header value wins over
/// the table, and a `design.*` legacy key wins over both.
fn apply_overrides(basis: &mut DesignBasis, project: &Project) {
    let header = &project.header;

    if header.design_density_mm_min.is_finite() && header.design_density_mm_min > 0.0 {
        basis.design_density_mm_min = Some(header.design_density_mm_min);
        basis.design_density_gpm_ft2 = None;
        basis.cite(
            "design_density_mm_min",
            "project header design_density_mm_min (user override)",
        );
    }
    if header.design_area_m2.is_finite() && header.design_area_m2 > 0.0 {
        basis.design_area_m2 = Some(header.design_area_m2);
        basis.design_area_ft2 = None;
        basis.cite(
            "design_area_m2",
            "project header design_area_m2 (user override)",
        );
    }
    if header.design_duration_min.is_finite() && header.design_duration_min > 0.0 {
        basis.duration_min = Some(header.design_duration_min);
        basis.cite(
            "duration_min",
            "project header design_duration_min (user override)",
        );
    }
    if header.hose_allowance_l_min.is_finite() && header.hose_allowance_l_min > 0.0 {
        basis.hose_allowance_l_min = Some(header.hose_allowance_l_min);
        basis.inside_hose_l_min = None;
        basis.outside_hose_l_min = Some(header.hose_allowance_l_min);
        basis.cite(
            "hose_allowance_l_min",
            "project header hose_allowance_l_min (user override)",
        );
    }

    if let Some(value) = legacy_f64(project, &["design.density_mm_min"]) {
        if value.is_finite() && value > 0.0 {
            basis.design_density_mm_min = Some(value);
            basis.design_density_gpm_ft2 = None;
            basis.cite(
                "design_density_mm_min",
                "legacy design.density_mm_min (user override)",
            );
        }
    }
    if let Some(value) = legacy_f64(project, &["design.area_m2"]) {
        if value.is_finite() && value > 0.0 {
            basis.design_area_m2 = Some(value);
            basis.design_area_ft2 = None;
            basis.cite("design_area_m2", "legacy design.area_m2 (user override)");
        }
    }
    if let Some(value) = legacy_f64(project, &["design.duration_min"]) {
        if value.is_finite() && value > 0.0 {
            basis.duration_min = Some(value);
            basis.cite("duration_min", "legacy design.duration_min (user override)");
        }
    }
    if let Some(value) = legacy_f64(
        project,
        &[
            "design.min_end_head_pressure_bar",
            "design.min_pressure_bar",
        ],
    ) {
        if value.is_finite() && value >= 0.0 {
            basis.min_end_head_pressure_bar = Some(value);
            basis.cite(
                "min_end_head_pressure_bar",
                "legacy design.min_end_head_pressure_bar (user override)",
            );
        }
    }
    if let Some(value) = legacy_f64(project, &["design.max_area_per_sprinkler_m2"]) {
        if value.is_finite() && value > 0.0 {
            basis.max_area_per_sprinkler_m2 = Some(value);
            basis.cite(
                "max_area_per_sprinkler_m2",
                "legacy design.max_area_per_sprinkler_m2 (user override)",
            );
        }
    }
    if let Some(value) = legacy_f64(project, &["design.max_system_pressure_bar"]) {
        if value.is_finite() && value > 0.0 {
            basis.max_system_pressure_bar = Some(value);
            basis.cite(
                "max_system_pressure_bar",
                "legacy design.max_system_pressure_bar (user override)",
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn require_hazard(project: &Project) -> Result<String, DesignError> {
    let text = project.header.hazard_class.trim();
    if text.is_empty() {
        Err(DesignError::MissingHazardClass)
    } else {
        Ok(text.to_string())
    }
}

/// Uppercase, alphanumeric-only key (`OH 2` → `OH2`, `HC-1` → `HC1`).
fn normalize_hazard(text: &str) -> String {
    text.to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn legacy_value<'a>(project: &'a Project, keys: &[&str]) -> Option<&'a serde_json::Value> {
    keys.iter().find_map(|key| project.legacy.get(*key))
}

fn legacy_f64(project: &Project, keys: &[&str]) -> Option<f64> {
    legacy_value(project, keys).and_then(serde_json::Value::as_f64)
}

fn legacy_str<'a>(project: &'a Project, keys: &[&str]) -> Option<&'a str> {
    legacy_value(project, keys).and_then(serde_json::Value::as_str)
}

fn legacy_bool(project: &Project, keys: &[&str]) -> Option<bool> {
    legacy_value(project, keys).and_then(serde_json::Value::as_bool)
}

// ---------------------------------------------------------------------------
// Project-owned standard basis snapshot
// ---------------------------------------------------------------------------

use spri_model::{BasisCitation, StandardBasisSnapshot, TableProvenance, TableSource};

impl DesignBasis {
    /// Copy this resolved basis into the project record.
    pub fn to_snapshot(&self, taken_by: impl Into<String>) -> StandardBasisSnapshot {
        let mut snapshot = StandardBasisSnapshot {
            provenance: TableProvenance::new(
                TableSource::Standard {
                    standard: self.standard.as_str().to_string(),
                    hazard_class: self.hazard_class.clone(),
                },
                format!("{} {}", self.standard.as_str(), self.hazard_class),
                self.standard.as_str(),
                taken_by,
            ),
            standard: self.standard.as_str().to_string(),
            hazard_class: self.hazard_class.clone(),
            system_type: match self.system_type {
                SystemType::Wet => "wet".to_string(),
                SystemType::Dry => "dry".to_string(),
            },
            design_density_mm_min: self.design_density_mm_min,
            design_area_m2: self.design_area_m2,
            duration_min: self.duration_min,
            hose_allowance_l_min: self.hose_allowance_l_min,
            min_end_head_pressure_bar: self.min_end_head_pressure_bar,
            min_k_factor: self.min_k_factor_l_min_bar,
            max_area_per_sprinkler_m2: self.max_area_per_sprinkler_m2,
            max_spacing_m: None,
            inside_hose_l_min: self.inside_hose_l_min,
            outside_hose_l_min: self.outside_hose_l_min,
            max_system_pressure_bar: self.max_system_pressure_bar,
            max_velocity_m_s: self.max_velocity_m_s,
            max_valve_velocity_m_s: self.max_valve_velocity_m_s,
            min_nominal_dn: self.min_nominal_dn,
            citations: self
                .sources
                .iter()
                .map(|(field, source)| BasisCitation {
                    field: field.clone(),
                    source: source.clone(),
                })
                .collect(),
        };
        snapshot.refresh_hash();
        snapshot
    }
}

/// Rebuild a [`DesignBasis`] from the project-owned snapshot, or `None` when
/// the snapshot names an unknown standard.
pub fn snapshot_to_basis(snapshot: &StandardBasisSnapshot) -> Option<DesignBasis> {
    let standard = Standard::parse(&snapshot.standard)?;
    let system_type = if snapshot.system_type.eq_ignore_ascii_case("dry") {
        SystemType::Dry
    } else {
        SystemType::Wet
    };
    let mut sources = BTreeMap::new();
    for citation in &snapshot.citations {
        sources.insert(citation.field.clone(), citation.source.clone());
    }
    Some(DesignBasis {
        standard,
        hazard_class: snapshot.hazard_class.clone(),
        system_type,
        design_density_mm_min: snapshot.design_density_mm_min,
        design_density_gpm_ft2: None,
        design_area_m2: snapshot.design_area_m2,
        design_area_ft2: None,
        max_area_per_sprinkler_m2: snapshot.max_area_per_sprinkler_m2,
        min_end_head_pressure_bar: snapshot.min_end_head_pressure_bar,
        hose_allowance_l_min: snapshot.hose_allowance_l_min,
        inside_hose_l_min: snapshot.inside_hose_l_min,
        outside_hose_l_min: snapshot.outside_hose_l_min,
        duration_min: snapshot.duration_min,
        max_system_pressure_bar: snapshot.max_system_pressure_bar,
        max_velocity_m_s: snapshot.max_velocity_m_s,
        max_valve_velocity_m_s: snapshot.max_valve_velocity_m_s,
        min_k_factor_l_min_bar: snapshot.min_k_factor,
        min_nominal_dn: snapshot.min_nominal_dn,
        sources,
    })
}
