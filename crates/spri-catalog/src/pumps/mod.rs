//! Pump catalogs (Pumpenkennlinien-Katalog): typed `PUMPKENN.dat` records,
//! editing, merging/importing and the native JSON format.
//!
//! Pumps are **not** stored in `.SPR` project files; they live in the catalog
//! `PUMPKENN.dat`, one `[PUMP_ii]` section per pump holding a plain list of
//! `(flow, pressure)` curve points — no polynomial coefficients; the EXEs fit
//! the curve at run time. Units of the file record:
//! flow `W_*` = Wassermenge (water flow) in **l/min**, pressure `D_*` =
//! Druck/Förderhöhe (delivery pressure) in **bar** (`Q : %6.1f [l/min] ; P :
//! %5.2f [bar]`).
//!
//! | legacy key | field | meaning |
//! |---|---|---|
//! | `ID` | [`PumpEntry::id`] | record id (Kennung), unique per file |
//! | `Name_0` | [`PumpEntry::notes`] | Pumpenname (pump name), free text line 1 |
//! | `Name2_0` | [`PumpEntry::approval`] | VdS-/Anerkennungs-Nr. (approval no.), may be empty |
//! | `Anzahl` | `curve.len()` | Anzahl Punkte (point count) |
//! | `W_00`,`W_01`,… | [`PumpEntry::curve`] `.flow` | flow points, 10 per block, **l/min at the file boundary** |
//! | `D_00`,`D_01`,… | [`PumpEntry::curve`] `.pressure` | pressure points, 10 per block, **bar at the file boundary** |
//! | `Z_01` | [`PumpEntry::duty_point`] | Betriebspunkt (duty point) as one `(flow, pressure)` point; the second coordinate is `0.00` in the distributed records (open question) |
//! | `GroupNr` | [`PumpEntry::group_nr`] | Gruppe → `[GROUPS] G_%02i`; the group label is *manufacturer + series*, the only manufacturer index in the file |
//!
//! Every quantity that has a [`spri_model`] unit type is carried as that
//! type: [`PumpCurvePoint`] ([`Flow`] m³/s, [`Pressure`] Pa) for the curve
//! and the duty point, [`Length`] (m) for NPSH. In memory and in the native
//! JSON these are **SI** — the unit types are serde-transparent, so a JSON
//! number is m³/s / Pa / m — and [`pump_file`] converts the
//! **l/min + bar** exactly at the file boundary (byte-exact round-trip
//! preserved). The remaining enrichment numbers (`speed_rpm` [1/min],
//! `power_kw` in kW) have no unit type in `spri_model` and stay `f64`.
//!
//! [`PumpEntry::manufacturer`] is derived from the first word of that group
//! label; `model`, `speed_rpm`, `npsh_m`,
//! `power_kw` and `source` are **not** file fields — they are optional
//! enrichment stored in the native JSON format only (see [`PumpEntry`]).
//!
//! The file dialects are reproduced **byte-exactly** by [`pump_file::write`]:
//! CP1252/UTF-8+BOM encoding, CRLF, key padding
//! and the per-record number style of the distributed files. Producer quirks that
//! a canonical rendering cannot express (full-precision curve points,
//! unusual integer widths, comment/blank lines inside `[GROUPS]`, the
//! comment header of an update payload) are preserved verbatim in
//! [`Provenance::numeric_text`] and [`PumpCatalog::groups_raw`] and reused
//! while the typed data is unchanged. The renderer and the
//! parser live in [`pump_file`]; the schema-versioned JSON codec lives here.
//!
//! German: *Pumpenkennlinie* (pump characteristic curve), *Förderhöhe*
//! (delivery head), *Betriebspunkt* (duty point), *Gruppe* (group).

pub mod pump_file;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use spri_model::{Flow, Length, Pressure, Severity};

/// Schema version of the native JSON format written by [`PumpCatalog::to_json`].
///
/// Bump when the JSON shape changes incompatibly; [`PumpCatalog::from_json`]
/// rejects every other value ([`PumpError::SchemaVersion`]).
///
/// * **v2** (current): curve points, the duty point and NPSH are
///   serde-transparent [`spri_model`] unit types, so the JSON numbers are
///   **SI** (flow in m³/s, pressure in Pa, length in m) instead of the legacy
///   l/min/bar pair; [`PumpCurvePoint`] serialises as
///   `{"flow": …, "pressure": …}`. The byte-exact legacy round-trip
///   provenance is part of v2 too ([`Provenance::numeric_text`],
///   [`PumpCatalog::groups_raw`] / `allgem_numeric_text` / `header_lines` /
///   `blank_lines_at_eof` — all optional with defaults).
/// * v1: bare `f64` pairs in legacy units (l/min, bar).
pub const SCHEMA_VERSION: u32 = 2;

/// Number of curve points per `W_`/`D_` block in `PUMPKENN.dat`
/// (10 values per block; `AEQUIVAL.dat` uses the same
/// block layout).
pub const BLOCK_LEN: usize = 10;

/// Text encoding of a catalog file.
///
/// The older file is CP1252 without BOM, the extended file is UTF-8 with
/// BOM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encoding {
    /// Windows-1252 (CP1252), no BOM — the older format.
    Cp1252,
    /// UTF-8 without BOM (accepted for completeness).
    Utf8,
    /// UTF-8 with BOM — the extended format.
    Utf8Bom,
}

/// Line layout dialect of a catalog file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dialect {
    /// Older style `<padded key>=<value>`: keys are left-aligned and space-padded
    /// to the longest key of their own section.
    Legacy,
    /// Extended style `<key> = <value>`: whitespace around `=` is normalised, keys
    /// are not padded.
    Spaced,
}

/// Line terminator of a catalog file (CRLF in the distributed files).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineEnding {
    /// `\r\n` — every distributed file.
    CrLf,
    /// `\n` (accepted on read, written back verbatim).
    Lf,
}

/// Number formatting style of one pump record in the file format.
///
/// Two producers exist: most records write the first
/// list element and the integer fields unpadded, one record
/// `[PUMP_910]` writes them with `%8.2f` / `%3i`. Both styles are
/// preserved per record so the round-trip stays byte-exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NumberStyle {
    /// First element / integers written with `%.2f` / plain decimal.
    Unpadded,
    /// First element / integers written with `%8.2f` / `%3i` — the style
    /// the writer produces for new records.
    Padded,
}

/// Provenance of a [`PumpEntry`]: where it came from and the layout details
/// the byte-exact legacy writer needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provenance {
    /// Source the entry was read from (file path or logical name), if any.
    #[serde(default)]
    pub source: Option<String>,
    /// Legacy section index of `[PUMP_%02i]` as read (informational; the
    /// writer renumbers sections by position).
    /// Note that `PumpeAkt.DAT` points at a curve by *position* (index + 1),
    /// not by [`PumpEntry::id`].
    #[serde(default)]
    pub section_index: Option<usize>,
    /// Number style of this record in the legacy file (see [`NumberStyle`]).
    #[serde(default = "default_number_style")]
    pub number_style: NumberStyle,
    /// Blank lines written before this record's section header. The distributed
    /// file uses 1 between sections but 2 before `[PUMP_00]` and
    /// `[PUMP_247]`; keeping the value preserves the file byte-for-byte.
    #[serde(default = "default_blank_lines")]
    pub blank_lines_before: usize,
    /// Original key order of the record's lines as read (pump files in
    /// circulation use several orders). `None` = canonical order on write.
    #[serde(default)]
    pub key_order: Option<Vec<String>>,
    /// Original text of every numeric field (`Anzahl`, `ID`, `GroupNr`,
    /// `Z_01`, `W_*`, `D_*`) as read, as `(key, value-text)` pairs. The
    /// writer re-emits the stored text **iff it still parses back to the
    /// entry's typed values** (bit-identical conversions), so records with
    /// producer quirks — full-precision curve points (`24.25337`), unusual
    /// integer widths (`GroupNr= 2`) — round-trip byte-for-byte; once a
    /// value is edited the field falls back to the canonical rendering.
    /// `None` = always render canonically (fresh entries).
    #[serde(default)]
    pub numeric_text: Option<Vec<(String, String)>>,
}

impl Default for Provenance {
    fn default() -> Self {
        Self {
            source: None,
            section_index: None,
            number_style: default_number_style(),
            blank_lines_before: default_blank_lines(),
            key_order: None,
            numeric_text: None,
        }
    }
}

fn default_number_style() -> NumberStyle {
    // New records use the padded %8.2f/%3i style.
    NumberStyle::Padded
}

fn default_blank_lines() -> usize {
    1
}

fn default_dialect() -> Dialect {
    Dialect::Spaced
}

fn default_encoding() -> Encoding {
    Encoding::Utf8Bom
}

fn default_line_ending() -> LineEnding {
    LineEnding::CrLf
}

fn default_version() -> String {
    "6.00".to_string()
}

fn default_active_index() -> usize {
    0
}

/// One point of a pump characteristic curve, or the duty point
/// (Wertepaar, flow/pressure pair).
///
/// Carries [`spri_model`] unit types, so in memory and in the native JSON
/// the numbers are **SI**: `flow` in **m³/s** ([`Flow`], serde-transparent),
/// `pressure` in **Pa** ([`Pressure`], serde-transparent). The file
/// boundary uses l/min + bar and converts exactly — see [`pump_file`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PumpCurvePoint {
    /// Volume flow (Wassermenge) in m³/s; l/min in the legacy file.
    pub flow: Flow,
    /// Delivery pressure / head (Druck/Förderhöhe) in Pa; bar in the legacy
    /// file.
    pub pressure: Pressure,
}

/// Published source of one manufacturer pump record.
///
/// The manufacturer data files under `data/pumps/` are transcribed from
/// public datasheets. The citation is JSON-only enrichment like
/// [`PumpEntry::model`]; the legacy `PUMPKENN.dat` has no source columns and
/// never writes it. All fields are free text because manufacturers use
/// different revision and table labels; [`PumpSource::url`] is the public
/// document URL and [`PumpSource::retrieved`] the retrieval date
/// (`YYYY-MM-DD`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PumpSource {
    /// Public URL of the manufacturer document.
    pub url: String,
    /// Retrieval date (`YYYY-MM-DD`).
    #[serde(default)]
    pub retrieved: String,
    /// Document title.
    #[serde(default)]
    pub document: String,
    /// Document revision / edition.
    #[serde(default)]
    pub revision: String,
    /// How the curve was obtained (`table` or `digitised`).
    #[serde(default)]
    pub method: String,
    /// Printed page number (digitised curves).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// Printed table name (tabulated curves).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    /// How the values were read / any transcription caveat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl PumpSource {
    /// One-line citation for read-only display in the pump dialog:
    /// `document — revision — url` (empty parts are omitted). The pump
    /// dialog shows this verbatim; the data itself is never edited there.
    pub fn citation(&self) -> String {
        [
            self.document.as_str(),
            self.revision.as_str(),
            self.url.as_str(),
        ]
        .into_iter()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" — ")
    }
}

/// One pump record of a [`PumpCatalog`] (Pumpe, `PUMPKENN.dat` `[PUMP_ii]`).
///
/// Every field of the file record is kept: the structured fields below map
/// the keys (see the module table), and any key this model does
/// not know is preserved verbatim in [`PumpEntry::raw_fields`] so nothing is
/// lost. `manufacturer` is derived from the group label (first word)
/// and `model`, `speed_rpm`, `npsh_m`,
/// `power_kw` and `source` are optional enrichment that exists in the native
/// JSON format only — the file has no such columns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PumpEntry {
    /// Record id (`ID`, "Kennung"; unique per file). Editing APIs address
    /// entries by this id.
    pub id: u32,
    /// Manufacturer, derived from the group label's first word on
    /// import. Not written to the file (kept via
    /// [`PumpEntry::group_nr`]); set freely in JSON.
    #[serde(default)]
    pub manufacturer: Option<String>,
    /// Model designation. Not a file field (`Name_0` holds the free-text
    /// name); JSON-only enrichment, `None` on import.
    #[serde(default)]
    pub model: Option<String>,
    /// Nominal speed in 1/min (rpm). Not a file field; JSON-only
    /// enrichment, `None` on import.
    #[serde(default)]
    pub speed_rpm: Option<f64>,
    /// Characteristic curve (Kennlinie) as [`PumpCurvePoint`]s, in file
    /// order (the distributed curves are strictly increasing) — `W_*` (flow)
    /// / `D_*` (pressure). Stored **SI**
    /// (m³/s, Pa); [`pump_file`] converts l/min + bar at the file boundary.
    pub curve: Vec<PumpCurvePoint>,
    /// NPSH required ([`Length`], metres; JSON number in m). Not a file
    /// field; JSON-only enrichment.
    #[serde(default)]
    pub npsh_m: Option<Length>,
    /// Driver/shaft power in kW. Not a file field; JSON-only enrichment.
    /// (`spri_model` has no power unit type, hence a plain `f64`.)
    #[serde(default)]
    pub power_kw: Option<f64>,
    /// Published source of this record (public manufacturer document).
    /// Not a file field; JSON-only enrichment so a re-export keeps the
    /// citation. `None` for built-in and manually entered pumps.
    #[serde(default)]
    pub source: Option<PumpSource>,
    /// Pump name, `Name_0` (Pumpenname, pump name line 1) — the
    /// free-text note line of the record.
    pub notes: String,
    /// Approval no., `Name2_0` (VdS-/Anerkennungs-Nr.); may be empty.
    #[serde(default)]
    pub approval: String,
    /// Group index, `GroupNr` → `[GROUPS] G_%02i` (manufacturer +
    /// series). Resolve labels via
    /// [`PumpCatalog::group_label`].
    pub group_nr: u32,
    /// Duty point (Betriebspunkt), `Z_01`, as one [`PumpCurvePoint`];
    /// the pressure coordinate is `0.00` bar in the distributed records
    /// (the meaning of field 2 is an open question). Stored SI
    /// like the curve; l/min + bar in the file.
    pub duty_point: PumpCurvePoint,
    /// Legacy keys this model does not know, as raw `(key, value)` strings in
    /// file order — round-tripped verbatim so nothing is lost.
    #[serde(default)]
    pub raw_fields: Vec<(String, String)>,
    /// Provenance + layout details for byte-exact writing.
    #[serde(default)]
    pub provenance: Provenance,
    /// Marked as a favourite in the catalogue. JSON only; the
    /// `PUMPKENN.dat` format has no field for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favourite: bool,
}

impl PumpEntry {
    /// A new pump with default provenance (padded number style — the style
    /// new records use; blank line count 1;
    /// canonical line order).
    ///
    /// `curve` points are [`PumpCurvePoint`]s (SI: m³/s, Pa).
    pub fn new(id: u32, notes: impl Into<String>, curve: Vec<PumpCurvePoint>) -> Self {
        Self {
            id,
            manufacturer: None,
            model: None,
            speed_rpm: None,
            curve,
            npsh_m: None,
            power_kw: None,
            source: None,
            notes: notes.into(),
            approval: String::new(),
            group_nr: 0,
            duty_point: PumpCurvePoint {
                flow: Flow::zero(),
                pressure: Pressure::zero(),
            },
            raw_fields: Vec::new(),
            provenance: Provenance::default(),
            favourite: false,
        }
    }

    /// The usable solver-curve points **in the solver's documented units**
    /// (`(flow l/min, head bar)`), applying the truncation rule: the
    /// first point with flow == 0 that *follows* non-zero data ends the curve.
    ///
    /// `spri-catalog` is pure data (no `spri-hydraulics` edge);
    /// `spri-calc` feeds these pairs into `spri_hydraulics::pump::PumpCurve`,
    /// which validates finiteness and strictly increasing flows.
    pub fn curve_points_l_min_bar(&self) -> Vec<(f64, f64)> {
        let mut points = Vec::with_capacity(self.curve.len());
        let mut seen_nonzero = false;
        for point in &self.curve {
            let q = point.flow.l_min();
            let p = point.pressure.bar();
            if q == 0.0 && seen_nonzero {
                break; // first zero flow after the data ends the curve.
            }
            if q != 0.0 {
                seen_nonzero = true;
            }
            points.push((q, p));
        }
        points
    }
}

/// Severity-tagged finding of [`PumpCatalog::validate`].
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationIssue {
    /// Id ([`PumpEntry::id`]) of the offending pump; `u32::MAX` for
    /// catalog-level findings.
    pub id: u32,
    /// How bad it is.
    pub severity: Severity,
    /// Human-readable description of the problem.
    pub message: String,
}

/// Errors of the pump-catalog module (I/O-free; file encoding errors included).
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PumpError {
    /// The file bytes are not decodable in the detected encoding.
    #[error("PUMPKENN.dat is not decodable text: {0}")]
    Encoding(String),

    /// A structural problem at a line of the file.
    #[error("PUMPKENN.dat line {line_no}: {message}")]
    Parse {
        /// 1-based line number.
        line_no: usize,
        /// What is wrong.
        message: String,
    },

    /// A required section or key is absent.
    #[error("PUMPKENN.dat: missing {what}")]
    Missing {
        /// What is missing (e.g. "section `[GROUPS]`").
        what: String,
    },

    /// [`PumpCatalog::add`] was called with an id that already exists.
    #[error("duplicate pump id {id}")]
    DuplicateId {
        /// The conflicting id.
        id: u32,
    },

    /// [`PumpCatalog::replace`] / [`PumpCatalog::remove`] found no such id.
    #[error("no pump with id {id}")]
    UnknownId {
        /// The requested id.
        id: u32,
    },

    /// [`PumpCatalog::add`] / [`PumpCatalog::replace`] rejected the entry
    /// (the same checks as [`PumpCatalog::validate`], first errors joined).
    #[error("invalid pump {id}: {message}")]
    InvalidEntry {
        /// Id of the rejected entry.
        id: u32,
        /// Why it was rejected.
        message: String,
    },

    /// JSON serialisation/deserialisation failed.
    #[error("pump catalog JSON: {0}")]
    Json(String),

    /// The JSON document has a different schema version.
    #[error("unsupported pump catalog schema version {found} (supported: {supported})")]
    SchemaVersion {
        /// Version found in the document.
        found: u32,
        /// Version this build supports.
        supported: u32,
    },
}

/// Convenience alias for this module.
pub type Result<T> = std::result::Result<T, PumpError>;

/// What to do when an imported pump's id already exists in the target
/// catalog (the `Ersetzen`/`Hinzufügen`/`Überspringen` choices of the
/// compare dialog).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MergePolicy {
    /// Keep the existing pump, ignore the imported one (Überspringen).
    Skip,
    /// Overwrite the existing pump with the imported one (Ersetzen).
    Replace,
    /// Keep both: the imported pump gets a fresh, unused id (Hinzufügen).
    Rename,
}

/// Action recorded for one id conflict of [`PumpCatalog::merge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeAction {
    /// Existing pump kept; imported one dropped ([`MergePolicy::Skip`]).
    Skip,
    /// Existing pump replaced by the imported one ([`MergePolicy::Replace`]).
    Replace,
    /// Imported pump kept under a new id ([`MergePolicy::Rename`]).
    Rename {
        /// The freshly assigned id.
        new_id: u32,
    },
}

/// One id conflict found by [`PumpCatalog::merge`].
#[derive(Debug, Clone, PartialEq)]
pub struct MergeConflict {
    /// The conflicting id (the imported pump's original id).
    pub id: u32,
    /// Pump name (`Name_0`) of the imported pump, for the report.
    pub name: String,
    /// What the merge did about it.
    pub action: MergeAction,
}

/// A pump catalog: the whole `PUMPKENN.dat` file as typed data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PumpCatalog {
    /// Line layout dialect used when writing this catalog back to legacy
    /// bytes (auto-detected by [`pump_file::read`]).
    #[serde(default = "default_dialect")]
    pub dialect: Dialect,
    /// Text encoding used when writing back (auto-detected).
    #[serde(default = "default_encoding")]
    pub encoding: Encoding,
    /// Line terminator used when writing back (auto-detected).
    #[serde(default = "default_line_ending")]
    pub line_ending: LineEnding,
    /// `[VERSION] Version` — file format version string.
    #[serde(default = "default_version")]
    pub version: String,
    /// `[VERSION] Charset` — present in the extended files only (`"UTF-8"`).
    #[serde(default)]
    pub charset: Option<String>,
    /// `[ALLGEM] Aktuell` — index kept as the "current" record
    /// (an update payload ships
    /// `0` with 248 records, so this is a *selection*, not a count — it is
    /// preserved verbatim, never recomputed).
    #[serde(default = "default_active_index")]
    pub active_index: usize,
    /// Blank lines before `[ALLGEM]` (1 in the distributed files).
    #[serde(default = "default_blank_lines")]
    pub blank_before_allgem: usize,
    /// Blank lines before `[GROUPS]` (1 in the distributed files).
    #[serde(default = "default_blank_lines")]
    pub blank_before_groups: usize,
    /// `[GROUPS] G_00..` labels in index order (`G_00` = "Alle").
    #[serde(default)]
    pub groups: Vec<String>,
    /// The pump records, in file (section) order.
    #[serde(default)]
    pub pumps: Vec<PumpEntry>,
    /// Verbatim lines of the `[GROUPS]` section as read (keys, plus comment
    /// and blank lines some files carry inside the section). Written back **iff** parsing them
    /// yields exactly [`PumpCatalog::groups`] (i.e. no group was added or
    /// renamed); otherwise the labels are rendered canonically.
    /// `None` = render canonically (fresh catalogs).
    #[serde(default)]
    pub groups_raw: Option<Vec<String>>,
    /// Original text of the `[ALLGEM]` integers `(Aktuell, AnzDatSatz)` as
    /// read — files mix padded (`= 26`) and unpadded (`=0`)
    /// renderings. Written back iff each still parses to
    /// [`PumpCatalog::active_index`] / `pumps.len()`; `None` = canonical.
    #[serde(default)]
    pub allgem_numeric_text: Option<(String, String)>,
    /// Lines before the first `[VERSION]` section (a `;` comment header),
    /// written back verbatim.
    #[serde(default)]
    pub header_lines: Vec<String>,
    /// Blank lines after the last section's final line (the writer's default
    /// is none).
    #[serde(default)]
    pub blank_lines_at_eof: usize,
}

impl Default for PumpCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl PumpCatalog {
    /// A new empty catalog in the current extended style: UTF-8 + BOM, CRLF,
    /// `Spaced` dialect, the current format version, the standard
    /// `G_00 = Alle` group.
    pub fn new() -> Self {
        Self {
            dialect: Dialect::Spaced,
            encoding: Encoding::Utf8Bom,
            line_ending: LineEnding::CrLf,
            version: default_version(),
            charset: Some("UTF-8".to_string()),
            active_index: 0,
            blank_before_allgem: 1,
            blank_before_groups: 1,
            groups: vec!["Alle".to_string()],
            pumps: Vec::new(),
            groups_raw: None,
            allgem_numeric_text: None,
            header_lines: Vec::new(),
            blank_lines_at_eof: 0,
        }
    }

    /// An empty catalog that adopts the file layout of `other` (dialect,
    /// encoding, line endings, version, charset) — used by the CLI to create
    /// a missing `--into` target that looks like the file being imported.
    pub fn empty_like(other: &PumpCatalog) -> Self {
        Self {
            dialect: other.dialect,
            encoding: other.encoding,
            line_ending: other.line_ending,
            version: other.version.clone(),
            charset: other.charset.clone(),
            active_index: 0,
            blank_before_allgem: 1,
            blank_before_groups: 1,
            groups: Vec::new(),
            pumps: Vec::new(),
            groups_raw: None,
            allgem_numeric_text: None,
            header_lines: Vec::new(),
            blank_lines_at_eof: 0,
        }
    }

    /// The pump with this id, if any.
    pub fn get(&self, id: u32) -> Option<&PumpEntry> {
        self.pumps.iter().find(|p| p.id == id)
    }

    /// The `[GROUPS]` label of the pump's `GroupNr`, if the index is valid.
    pub fn group_label(&self, entry: &PumpEntry) -> Option<&str> {
        self.groups.get(entry.group_nr as usize).map(String::as_str)
    }

    /// Append a new pump. Fails on a duplicate id or an invalid entry
    /// (the [`PumpCatalog::validate`] error checks).
    pub fn add(&mut self, entry: PumpEntry) -> Result<()> {
        if self.get(entry.id).is_some() {
            return Err(PumpError::DuplicateId { id: entry.id });
        }
        self.check_entry(&entry)?;
        self.pumps.push(entry);
        Ok(())
    }

    /// Replace the pump with the same id (keeping its position). Fails if no
    /// such pump exists or the new entry is invalid.
    pub fn replace(&mut self, entry: PumpEntry) -> Result<()> {
        let pos = self
            .pumps
            .iter()
            .position(|p| p.id == entry.id)
            .ok_or(PumpError::UnknownId { id: entry.id })?;
        self.check_entry(&entry)?;
        self.pumps[pos] = entry;
        Ok(())
    }

    /// Remove the pump with this id, returning it.
    pub fn remove(&mut self, id: u32) -> Result<PumpEntry> {
        let pos = self
            .pumps
            .iter()
            .position(|p| p.id == id)
            .ok_or(PumpError::UnknownId { id })?;
        Ok(self.pumps.remove(pos))
    }

    /// Checks for one entry (used by [`PumpCatalog::add`]/[`replace`]):
    /// reject if any issue has [`Severity::Error`].
    fn check_entry(&self, entry: &PumpEntry) -> Result<()> {
        let errors: Vec<String> = self
            .entry_issues(entry)
            .into_iter()
            .filter(|i| i.severity == Severity::Error)
            .map(|i| i.message)
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(PumpError::InvalidEntry {
                id: entry.id,
                message: errors.join("; "),
            })
        }
    }

    /// Per-entry checks of [`PumpCatalog::validate`].
    fn entry_issues(&self, entry: &PumpEntry) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();
        let error = |message: String| ValidationIssue {
            id: entry.id,
            severity: Severity::Error,
            message,
        };

        // ≥ 3 curve points (the distributed files show at least 5,
        // and up to 60 in the extended format).
        if entry.curve.len() < 3 {
            issues.push(error(format!(
                "curve has {} point(s), at least 3 required",
                entry.curve.len()
            )));
        }
        // Point sanity: finite, non-negative flow, non-negative pressure —
        // and the *positive values* requirement for pressures (zero-delivery
        // points are only suspicious: two distributed records contain one).
        // Units are checked in SI and reported in the file units (l/min,
        // bar) the UI and CLI display.
        let mut seen_nonzero_flow = false;
        for (i, point) in entry.curve.iter().enumerate() {
            let q_si = point.flow.m3_s();
            let p_si = point.pressure.pa();
            if !q_si.is_finite() || !p_si.is_finite() {
                issues.push(error(format!("curve point {i} is not finite")));
                continue;
            }
            if q_si < 0.0 {
                issues.push(error(format!(
                    "curve point {i} has negative flow {:.2} l/min",
                    point.flow.l_min()
                )));
            }
            if q_si == 0.0 && seen_nonzero_flow {
                // The curve is silently truncated here.
                issues.push(error(format!(
                    "curve point {i} is a zero flow after non-zero data \
                     (the stored value is truncated there)"
                )));
            }
            if q_si != 0.0 {
                seen_nonzero_flow = true;
            }
            if p_si < 0.0 {
                issues.push(error(format!(
                    "curve point {i} has negative pressure {:.2} bar",
                    point.pressure.bar()
                )));
            } else if p_si == 0.0 {
                issues.push(ValidationIssue {
                    id: entry.id,
                    severity: Severity::Warning,
                    message: format!("curve point {i} has zero pressure (bar)"),
                });
            }
        }
        // Monotone flow: PumpCurve requires strictly increasing flows
        // (spri-hydraulics::pump::PumpCurve::new), all shipped curves comply.
        for w in entry.curve.windows(2) {
            if w[1].flow.m3_s() <= w[0].flow.m3_s() {
                issues.push(error(format!(
                    "curve flows are not strictly increasing: {:.2} then {:.2} l/min",
                    w[0].flow.l_min(),
                    w[1].flow.l_min()
                )));
                break;
            }
        }
        // Group index must resolve to a label.
        if entry.group_nr as usize >= self.groups.len() {
            issues.push(error(format!(
                "GroupNr {} has no label ([GROUPS] has {} groups)",
                entry.group_nr,
                self.groups.len()
            )));
        }
        // Free text must not contain line breaks or the file would be
        // corrupted (one key = one line).
        for (field, text) in [("Name_0", &entry.notes), ("Name2_0", &entry.approval)] {
            if text.contains('\n') || text.contains('\r') {
                issues.push(error(format!(
                    "{field} contains a line break (legacy format is one line per key)"
                )));
            }
        }
        issues
    }

    /// Validate the whole catalog (monotone flow, ≥ 3
    /// points, positive values, unique ids — plus the checks the file format
    /// requires).
    ///
    /// The file format itself implies **no numeric sanity
    /// checks at all** — no min/max, no monotonicity, no point-count checks;
    /// the only numeric check it does is curve equality within an epsilon of
    /// 1e-5 when comparing two records, and it matches records by *name* —
    /// which is why a duplicate `Name_0` is reported here as a warning.
    pub fn validate(&self) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();
        for entry in &self.pumps {
            issues.extend(self.entry_issues(entry));
        }
        // Unique ids (task requirement).
        let mut by_id: BTreeMap<u32, usize> = BTreeMap::new();
        for entry in &self.pumps {
            *by_id.entry(entry.id).or_insert(0) += 1;
        }
        for (id, count) in by_id {
            if count > 1 {
                issues.push(ValidationIssue {
                    id,
                    severity: Severity::Error,
                    message: format!("id {id} used by {count} pumps (ids must be unique)"),
                });
            }
        }
        // Duplicate names confuse the match-by-name merge
        // → warning.
        let mut by_name: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        for entry in &self.pumps {
            by_name
                .entry(entry.notes.as_str())
                .or_default()
                .push(entry.id);
        }
        for (name, ids) in by_name {
            if ids.len() > 1 {
                issues.push(ValidationIssue {
                    id: ids[0],
                    severity: Severity::Warning,
                    message: format!(
                        "name `{name}` shared by pumps {ids:?} (matched by name, \
                         by name)"
                    ),
                });
            }
        }
        // `Aktuell` must point at an existing record.
        if !self.pumps.is_empty() && self.active_index >= self.pumps.len() {
            issues.push(ValidationIssue {
                id: u32::MAX,
                severity: Severity::Warning,
                message: format!(
                    "Aktuell = {} but the catalog has {} pump(s)",
                    self.active_index,
                    self.pumps.len()
                ),
            });
        }
        issues
    }

    /// Import `other` into this catalog (task: "import a catalog into an
    /// existing one").
    ///
    /// Pumps whose id does not exist here are appended; on id conflicts the
    /// `policy` decides (skip / replace / rename — the `Überspringen` /
    /// `Ersetzen` / `Hinzufügen` choices of the compare dialog).
    /// `GroupNr` values are remapped through the group *labels*:
    /// a label that exists here keeps its index, an unknown one is appended
    /// to `[GROUPS]`. Returns one [`MergeConflict`] per id conflict, in the
    /// imported catalog's order.
    pub fn merge(&mut self, other: &PumpCatalog, policy: MergePolicy) -> Vec<MergeConflict> {
        // Fresh ids for Rename must not collide with anything on either side.
        let mut next_id = self
            .pumps
            .iter()
            .map(|p| p.id)
            .chain(other.pumps.iter().map(|p| p.id))
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let mut conflicts = Vec::new();
        for imported in &other.pumps {
            let mut entry = imported.clone();
            entry.group_nr = self.remap_group(other, imported.group_nr);
            match self.pumps.iter().position(|p| p.id == entry.id) {
                None => self.pumps.push(entry),
                Some(pos) => {
                    let action = match policy {
                        MergePolicy::Skip => MergeAction::Skip,
                        MergePolicy::Replace => {
                            self.pumps[pos] = entry;
                            MergeAction::Replace
                        }
                        MergePolicy::Rename => {
                            entry.id = next_id;
                            next_id = next_id.saturating_add(1);
                            let action = MergeAction::Rename { new_id: entry.id };
                            self.pumps.push(entry);
                            action
                        }
                    };
                    conflicts.push(MergeConflict {
                        id: imported.id,
                        name: imported.notes.clone(),
                        action,
                    });
                }
            }
        }
        conflicts
    }

    /// Map an `other` catalog `GroupNr` onto this catalog's group index by
    /// label, appending unknown labels to `[GROUPS]` (an out-of-range source
    /// index is kept as-is and flagged by [`PumpCatalog::validate`]).
    fn remap_group(&mut self, other: &PumpCatalog, group_nr: u32) -> u32 {
        let Some(label) = other.groups.get(group_nr as usize) else {
            return group_nr;
        };
        if let Some(idx) = self.groups.iter().position(|g| g == label) {
            return idx as u32;
        }
        self.groups.push(label.clone());
        (self.groups.len() - 1) as u32
    }

    /// Serialise this catalog to the native JSON format: an object
    /// `{"schema_version": SCHEMA_VERSION, "catalog": {…}}`, lossless (the
    /// round trip `to_json` → [`PumpCatalog::from_json`] yields an equal
    /// catalog, provenance included). Numbers are **SI** — the unit types
    /// are serde-transparent, so flow is m³/s, pressure Pa and length m
    /// (see [`SCHEMA_VERSION`] for the schema history).
    pub fn to_json(&self) -> Result<String> {
        let value = serde_json::to_value(self).map_err(|e| PumpError::Json(e.to_string()))?;
        let document = serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "catalog": value,
        });
        serde_json::to_string_pretty(&document).map_err(|e| PumpError::Json(e.to_string()))
    }

    /// Parse the native JSON format written by [`PumpCatalog::to_json`].
    /// Rejects documents with a different `schema_version`.
    pub fn from_json(text: &str) -> Result<Self> {
        let root: serde_json::Value =
            serde_json::from_str(text).map_err(|e| PumpError::Json(e.to_string()))?;
        let found = root
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| PumpError::Missing {
                what: "JSON key `schema_version`".to_string(),
            })?;
        if found != SCHEMA_VERSION as u64 {
            return Err(PumpError::SchemaVersion {
                found: found as u32,
                supported: SCHEMA_VERSION,
            });
        }
        let catalog = root
            .get("catalog")
            .cloned()
            .ok_or_else(|| PumpError::Missing {
                what: "JSON key `catalog`".to_string(),
            })?;
        serde_json::from_value(catalog).map_err(|e| PumpError::Json(e.to_string()))
    }
}
