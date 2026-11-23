//! Project-owned table snapshots: the **used subset** of every catalog a
//! calculation reads.
//!
//! Design rule: a project file is self-contained. The library
//! is only the source of a value when the user first picks it; after that the
//! value lives here and the solver never consults a library.
//!
//! The types are deliberately data-only (no file I/O, no `spri-catalog`
//! dependency). `spri-catalog` converts its parsed tables/curves into these
//! snapshots, and `spri-ocs` fills/migrates them.
//!
//! Change detection uses a stable 64-bit FNV-1a over canonical JSON.
//! It is not a security hash.

use crate::network::{CurvePoint, FittingKind, ValveKind};
use crate::premix::{PremixPoint, PremixRef};
use crate::units::{KFactor, Length, Pressure};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// Schema version written inside [`ProjectTables`].
pub const TABLES_SCHEMA_VERSION: u32 = 1;

/// One project-owned table set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectTables {
    /// Schema version of this section.
    #[serde(default = "current_tables_schema")]
    pub schema_version: u32,
    /// The selected equivalent-length/diameter table (whole table).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equivalent_length: Option<EquivalentTableSnapshot>,
    /// The selected pipe-size variants (whole row sets).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pipe_variants: Vec<PipeVariantSnapshot>,
    /// The curves of the pumps used by this project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pumps: Vec<PumpSnapshot>,
    /// The premix agents used by this project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub premix: Vec<PremixSnapshot>,
    /// The named sprinkler types used by this project (forward-compatible;
    /// today the emitter already stores the values).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sprinkler_types: Vec<SprinklerTypeSnapshot>,
    /// The resolved design basis used by the standards checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard_basis: Option<StandardBasisSnapshot>,
    /// References that could not be resolved at import/migration time. A
    /// non-empty list blocks calculation until the user chooses a source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<UnresolvedTable>,
    /// One-time migration record; `None` on new projects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated: Option<MigrationRecord>,
}

fn current_tables_schema() -> u32 {
    TABLES_SCHEMA_VERSION
}

impl Default for ProjectTables {
    fn default() -> Self {
        Self {
            schema_version: TABLES_SCHEMA_VERSION,
            equivalent_length: None,
            pipe_variants: Vec::new(),
            pumps: Vec::new(),
            premix: Vec::new(),
            sprinkler_types: Vec::new(),
            standard_basis: None,
            unresolved: Vec::new(),
            migrated: None,
        }
    }
}

impl ProjectTables {
    /// Aggregate hash over every entry's value hash, in a fixed order. Used to
    /// mark stored results stale after a table update.
    pub fn content_hash(&self) -> String {
        let mut bytes = Vec::new();
        if let Some(table) = &self.equivalent_length {
            bytes.extend_from_slice(table.provenance.content_hash.as_bytes());
        }
        for variant in &self.pipe_variants {
            bytes.extend_from_slice(variant.provenance.content_hash.as_bytes());
        }
        for pump in &self.pumps {
            bytes.extend_from_slice(pump.provenance.content_hash.as_bytes());
        }
        for premix in &self.premix {
            bytes.extend_from_slice(premix.provenance.content_hash.as_bytes());
        }
        for sprinkler in &self.sprinkler_types {
            bytes.extend_from_slice(sprinkler.provenance.content_hash.as_bytes());
        }
        if let Some(basis) = &self.standard_basis {
            bytes.extend_from_slice(basis.provenance.content_hash.as_bytes());
        }
        format!("{:016x}", fnv1a64(&bytes))
    }

    /// The project's equivalent-length/diameter table row for `dn`.
    pub fn equivalent_row(&self, dn: i32) -> Option<&EquivalentRow> {
        self.equivalent_length.as_ref()?.row(dn)
    }

    /// Inner diameter (mm) from the project equivalent table.
    pub fn inner_diameter_mm(&self, dn: i32) -> Option<f64> {
        self.equivalent_length.as_ref()?.inner_diameter_mm(dn)
    }

    /// Inner diameter from the project equivalent table.
    pub fn inner_diameter(&self, dn: i32) -> Option<Length> {
        self.inner_diameter_mm(dn).map(Length::from_mm)
    }

    /// Equivalent length of a fitting from the project equivalent table.
    pub fn equivalent_length(&self, dn: i32, fitting: FittingKind) -> Option<Length> {
        self.equivalent_length
            .as_ref()?
            .equivalent_length(dn, fitting)
    }

    /// Valve column from the project equivalent table.
    pub fn alarm_valve(&self, dn: i32, valve: ValveKind) -> Option<Length> {
        self.equivalent_length.as_ref()?.alarm_valve(dn, valve)
    }

    /// The selected pipe-size variant for `series` (canonical id), if any.
    pub fn pipe_variant(&self, series: &str) -> Option<&PipeVariantSnapshot> {
        let series = series.trim();
        if series.is_empty() || series.eq_ignore_ascii_case("DIN") {
            return None;
        }
        self.pipe_variants
            .iter()
            .find(|variant| variant.series.eq_ignore_ascii_case(series))
    }

    /// A variant of `standard` that has a row for `dn`, for error hints.
    pub fn variant_with_dn(&self, standard: &str, dn: i32) -> Option<&PipeVariantSnapshot> {
        self.pipe_variants.iter().find(|variant| {
            variant.standard.eq_ignore_ascii_case(standard) && variant.row(dn).is_some()
        })
    }

    /// The one inner-diameter resolution for a pipe:
    /// an explicit series resolves **only** from its project variant; a pipe
    /// with no series resolves **only** from the project equivalent table.
    pub fn pipe_inner_diameter_mm(&self, material: Option<&str>, dn: i32) -> Option<f64> {
        if let Some(series) = material.filter(|value| {
            let value = value.trim();
            !value.is_empty() && !value.eq_ignore_ascii_case("DIN")
        }) {
            return self.pipe_variant(series)?.inner_diameter_mm(dn);
        }
        self.inner_diameter_mm(dn)
    }

    /// Equivalent length for a pipe: an explicit series resolves only from its
    /// variant; otherwise the project table is the only source.
    pub fn pipe_equivalent_length(
        &self,
        material: Option<&str>,
        dn: i32,
        fitting: FittingKind,
    ) -> Option<Length> {
        if let Some(series) = material.filter(|value| {
            let value = value.trim();
            !value.is_empty() && !value.eq_ignore_ascii_case("DIN")
        }) {
            return self.pipe_variant(series)?.equivalent_length(dn, fitting);
        }
        self.equivalent_length(dn, fitting)
    }

    /// Valve equivalent length for a pipe, same source rule.
    pub fn pipe_alarm_valve(
        &self,
        material: Option<&str>,
        dn: i32,
        valve: ValveKind,
    ) -> Option<Length> {
        if let Some(series) = material.filter(|value| {
            let value = value.trim();
            !value.is_empty() && !value.eq_ignore_ascii_case("DIN")
        }) {
            return self.pipe_variant(series)?.alarm_valve(dn, valve);
        }
        self.alarm_valve(dn, valve)
    }

    /// Add or replace the selected equivalent-length table.
    pub fn set_equivalent_table(&mut self, table: EquivalentTableSnapshot) {
        self.equivalent_length = Some(table);
    }

    /// Add or replace one pipe-size variant.
    pub fn set_pipe_variant(&mut self, variant: PipeVariantSnapshot) {
        if let Some(existing) = self
            .pipe_variants
            .iter_mut()
            .find(|existing| existing.series.eq_ignore_ascii_case(&variant.series))
        {
            *existing = variant;
        } else {
            self.pipe_variants.push(variant);
        }
    }

    /// Add or replace one pump curve, keyed by catalog id.
    pub fn set_pump(&mut self, pump: PumpSnapshot) {
        if let Some(existing) = self
            .pumps
            .iter_mut()
            .find(|existing| !pump.pump_id.is_empty() && existing.pump_id == pump.pump_id)
        {
            *existing = pump;
        } else {
            self.pumps.push(pump);
        }
    }

    /// Add or replace one premix entry, keyed by catalog id.
    pub fn set_premix(&mut self, premix: PremixSnapshot) {
        if let Some(existing) = self
            .premix
            .iter_mut()
            .find(|existing| existing.reference.id == premix.reference.id)
        {
            *existing = premix;
        } else {
            self.premix.push(premix);
        }
    }

    /// Add or replace one named sprinkler type.
    pub fn set_sprinkler_type(&mut self, sprinkler: SprinklerTypeSnapshot) {
        if let Some(existing) = self
            .sprinkler_types
            .iter_mut()
            .find(|existing| existing.name == sprinkler.name)
        {
            *existing = sprinkler;
        } else {
            self.sprinkler_types.push(sprinkler);
        }
    }

    /// Set the resolved standards basis.
    pub fn set_standard_basis(&mut self, basis: StandardBasisSnapshot) {
        self.standard_basis = Some(basis);
    }
}

// ---------------------------------------------------------------------------
// Provenance
// ---------------------------------------------------------------------------

/// Where one project-owned table came from, when, and with which value hash.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableProvenance {
    /// Stable source description.
    pub source: TableSource,
    /// Human name at the time it was taken.
    pub name: String,
    /// File version / edition / `"built-in"`.
    pub version: String,
    /// 64-bit FNV-1a of the canonical value JSON.
    pub content_hash: String,
    /// Date it was taken (Unix seconds; the UI formats it).
    pub taken_at_unix_s: u64,
    /// Who/what took it (e.g. import, `update from library`, …).
    pub taken_by: String,
    /// The library difference the user acknowledged, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acknowledged: Option<Acknowledgement>,
}

impl TableProvenance {
    /// New provenance for a source; `content_hash` is filled by the snapshot's
    /// `refresh_hash()`.
    pub fn new(
        source: TableSource,
        name: impl Into<String>,
        version: impl Into<String>,
        taken_by: impl Into<String>,
    ) -> Self {
        Self {
            source,
            name: name.into(),
            version: version.into(),
            content_hash: String::new(),
            taken_at_unix_s: now_unix_s(),
            taken_by: taken_by.into(),
            acknowledged: None,
        }
    }

    /// Clear a previous acknowledgement (a value changed).
    pub fn clear_acknowledgement(&mut self) {
        self.acknowledged = None;
    }
}

/// A “library differs” notice the user chose to keep.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Acknowledgement {
    /// `content_hash` of the project entry at the time.
    pub project_hash: String,
    /// Hash of the library entry seen at the time.
    pub library_hash: String,
    /// Unix seconds.
    pub at_unix_s: u64,
}

/// Stable source description of a snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum TableSource {
    /// A legacy `AEQUIVAL.dat` table, identified by its `ID`.
    Aequival {
        /// File name/path as read (provenance only).
        file: String,
        /// Legacy table `ID` (not a 1-based index).
        table_id: i32,
    },
    /// A published open table (`data/equivalent_lengths/*.toml`).
    OpenTable {
        /// File name.
        file: String,
        /// Stable slug.
        slug: String,
        /// Numeric table id.
        id: i32,
    },
    /// The built-in default table.
    BuiltIn {
        /// Table id.
        table_id: i32,
    },
    /// A selectable pipe-size variant.
    PipeVariant {
        /// Pipe standard label.
        standard: String,
        /// Canonical series id (`sch40`, `en10255`, …).
        series: String,
    },
    /// A pump catalog entry.
    PumpCatalog {
        /// Catalog file/logical name.
        file: String,
        /// Catalog pump id.
        pump_id: String,
    },
    /// A premix catalog entry.
    PremixCatalog {
        /// Catalog file/logical name.
        file: String,
        /// Legacy premix id.
        premix_id: u32,
    },
    /// A resolved standards basis.
    Standard {
        /// Standard label.
        standard: String,
        /// Hazard class label/key.
        hazard_class: String,
    },
    /// A named sprinkler type (future catalog).
    SprinklerCatalog {
        /// Type name.
        name: String,
    },
    /// A value typed by the user or imported without a catalog source.
    Manual {
        /// Human note.
        note: String,
    },
}

/// A reference that could not be filled at import/migration time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnresolvedTable {
    /// What was referenced.
    pub source: TableSource,
    /// Why it could not be resolved.
    pub reason: String,
}

/// One-time record of a schema-1 project migration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MigrationRecord {
    /// Source model schema version.
    pub from_schema: u32,
    /// Unix seconds.
    pub at_unix_s: u64,
    /// Sources captured.
    pub sources: Vec<String>,
    /// Non-fatal warnings (unresolved references, built-in default, …).
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// Equivalent-length / diameter table
// ---------------------------------------------------------------------------

/// Complete project copy of one equivalent-length table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EquivalentTableSnapshot {
    /// Source, name, version, hash and date.
    pub provenance: TableProvenance,
    /// All rows, in source order.
    pub rows: Vec<EquivalentRow>,
}

impl EquivalentTableSnapshot {
    /// New snapshot; call [`Self::refresh_hash`] after construction.
    pub fn new(provenance: TableProvenance, rows: Vec<EquivalentRow>) -> Self {
        Self { provenance, rows }
    }

    /// Recompute the content hash over the values (not the provenance).
    pub fn refresh_hash(&mut self) {
        #[derive(Serialize)]
        struct Payload<'a> {
            source: &'a TableSource,
            name: &'a str,
            rows: &'a [EquivalentRow],
        }
        let payload = Payload {
            source: &self.provenance.source,
            name: &self.provenance.name,
            rows: &self.rows,
        };
        self.provenance.content_hash = hash_json(&payload);
    }

    /// Row for exact `dn` (never interpolated).
    pub fn row(&self, dn: i32) -> Option<&EquivalentRow> {
        self.rows.iter().find(|row| row.dn == dn)
    }

    /// Inner diameter (mm) for `dn`.
    pub fn inner_diameter_mm(&self, dn: i32) -> Option<f64> {
        self.row(dn).map(|row| row.inner_diameter_mm)
    }

    /// Inner diameter for `dn`.
    pub fn inner_diameter(&self, dn: i32) -> Option<Length> {
        self.inner_diameter_mm(dn).map(Length::from_mm)
    }

    /// Fitting equivalent length from this table.
    pub fn equivalent_length(&self, dn: i32, fitting: FittingKind) -> Option<Length> {
        let row = self.row(dn)?;
        let metres = match fitting {
            FittingKind::TStueck => row.tee_m,
            FittingKind::Bogen => row.elbow_welded_m,
            FittingKind::Bogen45 => row
                .elbow_45_m
                .filter(|metres| *metres > 0.0)
                .unwrap_or(row.elbow_welded_m),
            FittingKind::Winkel => row.elbow_screwed_m,
            FittingKind::Schieber => row.gate_m,
            FittingKind::Klappe => row.check_m,
            FittingKind::Ventil => return None,
            FittingKind::Reducer => 0.0,
            FittingKind::Sonstiges | FittingKind::Other(_) => return None,
        };
        Some(Length::from_m(metres))
    }

    /// Valve column from this table.
    pub fn alarm_valve(&self, dn: i32, valve: ValveKind) -> Option<Length> {
        let row = self.row(dn)?;
        let metres = match valve {
            ValveKind::WetAlarm => row.wet_alarm_m,
            ValveKind::DryAlarm => row.dry_alarm_m,
            ValveKind::Deluge => row.deluge_m,
            ValveKind::Gate => row.gate_m,
            ValveKind::Butterfly | ValveKind::Check => row.check_m,
            ValveKind::Globe | ValveKind::NoColumn => return None,
        };
        Some(Length::from_m(metres))
    }
}

/// One project-owned equivalent-length row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EquivalentRow {
    /// Nominal diameter DN (mm).
    pub dn: i32,
    /// Pipe inner diameter (mm), legacy `U_`.
    pub inner_diameter_mm: f64,
    /// Tee, flow through branch, legacy `T_`.
    pub tee_m: f64,
    /// 90° welded elbow, legacy `B_`.
    pub elbow_welded_m: f64,
    /// 90° screwed elbow, legacy `W_`.
    pub elbow_screwed_m: f64,
    /// 45° elbow when the source has a separate column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elbow_45_m: Option<f64>,
    /// Gate valve, legacy `S_`.
    pub gate_m: f64,
    /// Check valve, legacy `K_`.
    pub check_m: f64,
    /// Wet alarm valve, legacy `N_`.
    pub wet_alarm_m: f64,
    /// Dry alarm valve, legacy `R_`.
    pub dry_alarm_m: f64,
    /// Deluge valve, legacy `P_`.
    pub deluge_m: f64,
}

// ---------------------------------------------------------------------------
// Pipe-size variants
// ---------------------------------------------------------------------------

/// Complete project copy of one selectable pipe-size series.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipeVariantSnapshot {
    /// Source, name, version, hash and date.
    pub provenance: TableProvenance,
    /// Pipe standard label.
    pub standard: String,
    /// Canonical series id (`sch40`, `en10255`, …).
    pub series: String,
    /// All rows in DN order.
    pub rows: Vec<VariantRow>,
}

impl PipeVariantSnapshot {
    /// New snapshot; call [`Self::refresh_hash`] after construction.
    pub fn new(
        provenance: TableProvenance,
        standard: impl Into<String>,
        series: impl Into<String>,
        rows: Vec<VariantRow>,
    ) -> Self {
        Self {
            provenance,
            standard: standard.into(),
            series: series.into(),
            rows,
        }
    }

    /// Recompute the content hash over the values.
    pub fn refresh_hash(&mut self) {
        #[derive(Serialize)]
        struct Payload<'a> {
            source: &'a TableSource,
            standard: &'a str,
            series: &'a str,
            rows: &'a [VariantRow],
        }
        let payload = Payload {
            source: &self.provenance.source,
            standard: &self.standard,
            series: &self.series,
            rows: &self.rows,
        };
        self.provenance.content_hash = hash_json(&payload);
    }

    /// Row for exact `dn`.
    pub fn row(&self, dn: i32) -> Option<&VariantRow> {
        self.rows.iter().find(|row| row.dn == dn)
    }

    /// Display series name (`Sch40`, `EN 10255`, …), matching the catalog
    /// spelling used in error messages.
    pub fn series_name(&self) -> &str {
        match self.series.as_str() {
            "sch40" => "Sch40",
            "sch30" => "Sch30",
            "sch10" => "Sch10",
            "en10255" => "EN 10255",
            "en10217" => "EN 10217",
            other => other,
        }
    }

    /// Inner diameter (mm).
    pub fn inner_diameter_mm(&self, dn: i32) -> Option<f64> {
        self.row(dn).map(|row| row.inner_diameter_mm)
    }

    /// Fitting equivalent length.
    pub fn equivalent_length(&self, dn: i32, fitting: FittingKind) -> Option<Length> {
        let row = self.row(dn)?;
        let metres = match fitting {
            FittingKind::TStueck => row.tee_m,
            FittingKind::Bogen => row.elbow90_m,
            // 0 = the source has no separate 45° value (`VariantRow::elbow45_m`).
            // Return `None` so the solver's documented fallback to the
            // variant's own 90° bend fires instead of pricing the bend at 0 m.
            FittingKind::Bogen45 => {
                if row.elbow45_m > 0.0 {
                    row.elbow45_m
                } else {
                    return None;
                }
            }
            FittingKind::Winkel => row.elbow90_screwed_m,
            FittingKind::Schieber => row.gate_m,
            FittingKind::Klappe => row.check_m,
            FittingKind::Ventil => return None,
            FittingKind::Reducer => 0.0,
            FittingKind::Sonstiges | FittingKind::Other(_) => return None,
        };
        Some(Length::from_m(metres))
    }

    /// Valve equivalent length.
    pub fn alarm_valve(&self, dn: i32, valve: ValveKind) -> Option<Length> {
        let row = self.row(dn)?;
        let metres = match valve {
            ValveKind::WetAlarm => row.wet_alarm_m,
            ValveKind::DryAlarm => row.dry_alarm_m,
            ValveKind::Deluge => row.deluge_m,
            ValveKind::Gate => row.gate_m,
            ValveKind::Butterfly | ValveKind::Check => row.check_m,
            ValveKind::Globe | ValveKind::NoColumn => return None,
        };
        Some(Length::from_m(metres))
    }
}

/// One project-owned pipe-variant row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VariantRow {
    /// Nominal diameter DN (mm).
    pub dn: i32,
    /// Inner diameter (mm).
    pub inner_diameter_mm: f64,
    /// Tee.
    pub tee_m: f64,
    /// 90° welded elbow.
    pub elbow90_m: f64,
    /// 90° screwed elbow.
    pub elbow90_screwed_m: f64,
    /// 45° elbow (0 = source has no separate value).
    #[serde(default)]
    pub elbow45_m: f64,
    /// Gate valve.
    pub gate_m: f64,
    /// Check valve.
    pub check_m: f64,
    /// Wet alarm valve.
    pub wet_alarm_m: f64,
    /// Dry alarm valve.
    pub dry_alarm_m: f64,
    /// Deluge valve.
    pub deluge_m: f64,
}

// ---------------------------------------------------------------------------
// Pump / premix / sprinkler / standard
// ---------------------------------------------------------------------------

/// Project copy of one pump curve.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PumpSnapshot {
    /// Source, name, version, hash and date.
    pub provenance: TableProvenance,
    /// Catalog pump id, or empty for a manual curve.
    pub pump_id: String,
    /// Human name.
    pub name: String,
    /// Base curve points, SI (m³/s, m).
    pub curve: Vec<CurvePoint>,
    /// Duty point, when the source defines one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duty_point: Option<CurvePoint>,
}

impl PumpSnapshot {
    /// Recompute the content hash.
    pub fn refresh_hash(&mut self) {
        #[derive(Serialize)]
        struct Payload<'a> {
            source: &'a TableSource,
            pump_id: &'a str,
            name: &'a str,
            curve: &'a [CurvePoint],
            duty_point: &'a Option<CurvePoint>,
        }
        let payload = Payload {
            source: &self.provenance.source,
            pump_id: &self.pump_id,
            name: &self.name,
            curve: &self.curve,
            duty_point: &self.duty_point,
        };
        self.provenance.content_hash = hash_json(&payload);
    }
}

/// Project copy of one premix agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PremixSnapshot {
    /// Source, name, version, hash and date.
    pub provenance: TableProvenance,
    /// Fitted values the solver uses.
    pub reference: PremixRef,
    /// Measured points (audit/re-fit only; never read by the solver).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<PremixPoint>,
}

impl PremixSnapshot {
    /// Recompute the content hash.
    pub fn refresh_hash(&mut self) {
        #[derive(Serialize)]
        struct Payload<'a> {
            source: &'a TableSource,
            reference: &'a PremixRef,
            points: &'a [PremixPoint],
        }
        let payload = Payload {
            source: &self.provenance.source,
            reference: &self.reference,
            points: &self.points,
        };
        self.provenance.content_hash = hash_json(&payload);
    }
}

/// Project copy of one named sprinkler type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SprinklerTypeSnapshot {
    /// Source, name, version, hash and date.
    pub provenance: TableProvenance,
    /// Type name.
    pub name: String,
    /// Discharge coefficient.
    pub k_factor: KFactor,
    /// Minimum operating pressure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_pressure: Option<Pressure>,
    /// Coverage area (m²).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage_area_m2: Option<f64>,
    /// Discharge density (mm/min).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density_mm_min: Option<f64>,
    /// Lechler nozzle flag.
    #[serde(default)]
    pub lechler: bool,
}

impl SprinklerTypeSnapshot {
    /// Recompute the content hash.
    pub fn refresh_hash(&mut self) {
        #[derive(Serialize)]
        struct Payload<'a> {
            source: &'a TableSource,
            name: &'a str,
            k_factor: &'a KFactor,
            min_pressure: &'a Option<Pressure>,
            coverage_area_m2: &'a Option<f64>,
            density_mm_min: &'a Option<f64>,
            lechler: bool,
        }
        let payload = Payload {
            source: &self.provenance.source,
            name: &self.name,
            k_factor: &self.k_factor,
            min_pressure: &self.min_pressure,
            coverage_area_m2: &self.coverage_area_m2,
            density_mm_min: &self.density_mm_min,
            lechler: self.lechler,
        };
        self.provenance.content_hash = hash_json(&payload);
    }
}

/// Project copy of the resolved design basis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StandardBasisSnapshot {
    /// Source, name, version, hash and date.
    pub provenance: TableProvenance,
    /// Standard label.
    pub standard: String,
    /// Hazard class label/key.
    pub hazard_class: String,
    /// Wet/dry system column (`wet`/`dry`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub system_type: String,
    /// Design density (mm/min).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design_density_mm_min: Option<f64>,
    /// Design area (m²).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design_area_m2: Option<f64>,
    /// Discharge duration (min).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_min: Option<f64>,
    /// Hose allowance (l/min).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hose_allowance_l_min: Option<f64>,
    /// Minimum end-head pressure (bar).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_end_head_pressure_bar: Option<f64>,
    /// Minimum K factor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_k_factor: Option<f64>,
    /// Maximum protected area per sprinkler (m²).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_area_per_sprinkler_m2: Option<f64>,
    /// Maximum sprinkler spacing (m), when a source states one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_spacing_m: Option<f64>,
    /// Inside-hose allowance (l/min).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside_hose_l_min: Option<f64>,
    /// Outside-hose allowance (l/min).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside_hose_l_min: Option<f64>,
    /// Maximum system pressure (bar).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_system_pressure_bar: Option<f64>,
    /// Maximum flow velocity (m/s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_velocity_m_s: Option<f64>,
    /// Maximum valve flow velocity (m/s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_valve_velocity_m_s: Option<f64>,
    /// Minimum nominal diameter (DN mm).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_nominal_dn: Option<i32>,
    /// Field-level citations from the standard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub citations: Vec<BasisCitation>,
}

impl StandardBasisSnapshot {
    /// Recompute the content hash.
    pub fn refresh_hash(&mut self) {
        #[derive(Serialize)]
        struct Payload<'a> {
            source: &'a TableSource,
            standard: &'a str,
            hazard_class: &'a str,
            system_type: &'a str,
            design_density_mm_min: &'a Option<f64>,
            design_area_m2: &'a Option<f64>,
            duration_min: &'a Option<f64>,
            hose_allowance_l_min: &'a Option<f64>,
            min_end_head_pressure_bar: &'a Option<f64>,
            min_k_factor: &'a Option<f64>,
            max_area_per_sprinkler_m2: &'a Option<f64>,
            max_spacing_m: &'a Option<f64>,
            inside_hose_l_min: &'a Option<f64>,
            outside_hose_l_min: &'a Option<f64>,
            max_system_pressure_bar: &'a Option<f64>,
            max_velocity_m_s: &'a Option<f64>,
            max_valve_velocity_m_s: &'a Option<f64>,
            min_nominal_dn: &'a Option<i32>,
            citations: &'a [BasisCitation],
        }
        let payload = Payload {
            source: &self.provenance.source,
            standard: &self.standard,
            hazard_class: &self.hazard_class,
            system_type: &self.system_type,
            design_density_mm_min: &self.design_density_mm_min,
            design_area_m2: &self.design_area_m2,
            duration_min: &self.duration_min,
            hose_allowance_l_min: &self.hose_allowance_l_min,
            min_end_head_pressure_bar: &self.min_end_head_pressure_bar,
            min_k_factor: &self.min_k_factor,
            max_area_per_sprinkler_m2: &self.max_area_per_sprinkler_m2,
            max_spacing_m: &self.max_spacing_m,
            inside_hose_l_min: &self.inside_hose_l_min,
            outside_hose_l_min: &self.outside_hose_l_min,
            max_system_pressure_bar: &self.max_system_pressure_bar,
            max_velocity_m_s: &self.max_velocity_m_s,
            max_valve_velocity_m_s: &self.max_valve_velocity_m_s,
            min_nominal_dn: &self.min_nominal_dn,
            citations: &self.citations,
        };
        self.provenance.content_hash = hash_json(&payload);
    }
}

/// One field → source citation of a standard basis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BasisCitation {
    /// Field name.
    pub field: String,
    /// Source text.
    pub source: String,
}

// ---------------------------------------------------------------------------
// Hash helpers
// ---------------------------------------------------------------------------

/// Stable 64-bit FNV-1a.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// FNV-1a over compact canonical JSON; `0` on serialization failure (the
/// value types here are always serializable, so this is a safety net).
pub fn hash_json<T: Serialize>(value: &T) -> String {
    match serde_json::to_vec(value) {
        Ok(bytes) => format!("{:016x}", fnv1a64(&bytes)),
        Err(_) => "0000000000000000".to_string(),
    }
}

/// Current Unix time in seconds.
pub fn now_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_hash_is_stable_and_changes_with_value() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_ne!(fnv1a64(b"a"), fnv1a64(b"b"));
        assert_eq!(hash_json(&vec![1, 2, 3]), hash_json(&vec![1, 2, 3]));
        assert_ne!(hash_json(&vec![1, 2, 3]), hash_json(&vec![1, 2, 4]));
    }

    fn variant_with_elbow45(elbow45_m: f64) -> PipeVariantSnapshot {
        PipeVariantSnapshot::new(
            TableProvenance::new(
                TableSource::BuiltIn { table_id: 1 },
                "test variant",
                "1",
                "test",
            ),
            "VdS CEA 4001",
            "en10255",
            vec![VariantRow {
                dn: 50,
                inner_diameter_mm: 53.0,
                tee_m: 2.91,
                elbow90_m: 0.69,
                elbow90_screwed_m: 1.46,
                elbow45_m,
                gate_m: 0.38,
                check_m: 2.42,
                wet_alarm_m: 8.5,
                dry_alarm_m: 0.0,
                deluge_m: 3.1,
            }],
        )
    }

    #[test]
    fn a_variant_without_a_45_column_returns_none_so_the_90_bend_fallback_fires() {
        // `elbow45_m == 0` means the source has no separate
        // 45° value; `Some(0)` would price the bend at 0 m instead of letting
        // the caller fall back to the variant's own 90° bend.
        let variant = variant_with_elbow45(0.0);
        assert_eq!(
            variant.equivalent_length(50, FittingKind::Bogen45),
            None,
            "a missing 45° column must not be priced as 0 m"
        );
        assert_eq!(
            variant.equivalent_length(50, FittingKind::Bogen),
            Some(Length::from_m(0.69))
        );
    }

    #[test]
    fn a_variant_with_a_45_column_uses_that_value() {
        let variant = variant_with_elbow45(0.38);
        assert_eq!(
            variant.equivalent_length(50, FittingKind::Bogen45),
            Some(Length::from_m(0.38))
        );
    }

    #[test]
    fn a_plain_table_with_a_zero_45_value_falls_back_to_the_90_bend() {
        // The no-series path must treat `Some(0.0)` like the
        // variant path (`None`/0 = no separate 45° value) and use the 90° bend.
        let table = EquivalentTableSnapshot::new(
            TableProvenance::new(
                TableSource::BuiltIn { table_id: 1 },
                "test table",
                "1",
                "test",
            ),
            vec![EquivalentRow {
                dn: 50,
                inner_diameter_mm: 53.0,
                tee_m: 2.91,
                elbow_welded_m: 0.69,
                elbow_screwed_m: 1.46,
                elbow_45_m: Some(0.0),
                gate_m: 0.38,
                check_m: 2.42,
                wet_alarm_m: 8.5,
                dry_alarm_m: 0.0,
                deluge_m: 3.1,
            }],
        );
        assert_eq!(
            table.equivalent_length(50, FittingKind::Bogen45),
            Some(Length::from_m(0.69)),
            "a hand-written 0 m 45° value is priced as the 90° bend"
        );
    }

    #[test]
    fn project_tables_hash_changes_with_a_row() {
        let mut table = EquivalentTableSnapshot::new(
            TableProvenance::new(TableSource::BuiltIn { table_id: 2 }, "t", "1", "test"),
            vec![EquivalentRow {
                dn: 50,
                inner_diameter_mm: 53.0,
                tee_m: 2.91,
                elbow_welded_m: 0.69,
                elbow_screwed_m: 1.46,
                elbow_45_m: None,
                gate_m: 0.38,
                check_m: 2.42,
                wet_alarm_m: 8.5,
                dry_alarm_m: 0.0,
                deluge_m: 3.1,
            }],
        );
        table.refresh_hash();
        let mut tables = ProjectTables::default();
        tables.set_equivalent_table(table);
        let before = tables.content_hash();
        tables.equivalent_length.as_mut().unwrap().rows[0].tee_m = 9.0;
        tables.equivalent_length.as_mut().unwrap().refresh_hash();
        assert_ne!(before, tables.content_hash());
    }
}
