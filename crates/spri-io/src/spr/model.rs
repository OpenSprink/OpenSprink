//! Typed, lossless model of a `.SPR` project.
//!
//! One struct per stream and per MFC record class; every byte the decoder
//! reads is kept here — nothing is dropped. Fields whose meaning is still
//! open keep their raw value with an `unknown_` name; known fields carry the
//! German term next to the English one.
//!
//! The model follows the file-format documentation: the container grammar,
//! the version gates, the object header, the record framing and the field
//! lists of all streams.
//!
//! Mapping onto `spri-model` is a separate layer; this module has no
//! dependency on it.

use serde::Serialize;

use super::reader::{FieldLog, StreamLog};

// The decode field log is compared as part of the typed model (the encoder
// tests assert `read(write(read(f))) == read(f)`). `PartialEq` is implemented
// here — not next to the type in `reader.rs` — so the comparison stays with
// the typed model.
impl PartialEq for FieldLog {
    fn eq(&self, other: &Self) -> bool {
        self.off == other.off
            && self.name == other.name
            && self.typ == other.typ
            && self.value == other.value
    }
}

impl PartialEq for StreamLog {
    fn eq(&self, other: &Self) -> bool {
        self.end_offset == other.end_offset && self.fields == other.fields
    }
}

/// Object header record (`CBaseTreeObj`): `u16 hdr`, `string title`, then
/// `w1` always, `w2` when `hdr > 6`, `w3` when `hdr > 7`.
///
/// `hdr` is the per-stream layout tag (7 in files with an older header
/// layout, 8 in the newer ones).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ObjHeader {
    /// Layout tag (`hdr`): 7 → two WORDs follow the title, 8 → three.
    pub hdr: u16,
    /// Title of the section or element (Abschnittstitel), CP1252.
    pub title: String,
    /// The trailing `uint16` fields: `w1` always, `w2` iff `hdr > 6`,
    /// `w3` iff `hdr > 7`. Count = `words.len()`.
    pub words: Vec<u16>,
}

/// Reference from one network element to another (the `ref` structures of
/// `CRohrObj` and `CSubRohr`): `string name`, `int32 i1`, `int32 i2`.
///
/// The `.SPR` network is an element graph, not a node graph:
/// * `element_index` (`i1`) is the 0-based index of the referenced element
///   inside its role (`R19 → 18`, `E0 → −1`);
/// * `role_code` (`i2`) is the role of the referenced element:
///   1 = sprinkler (Sprinkler), 2 = R, 3 = F, 4 = V, 5 = H, 6 = Z,
///   7 = external source (externe Quelle, `E0`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SprRef {
    /// Name of the referenced element (`R19`, `S6`, `E0`, …), CP1252.
    pub element_name: String,
    /// `i1`: 0-based index of the referenced element inside its role.
    pub element_index: i32,
    /// `i2`: role code of the referenced element (1 sprinkler … 7 external).
    pub role_code: i32,
}

/// A field that is an `int32` below file version 103 and a `double` from
/// 103 on (as in the K-factor of `CSpriObj` and the value block of
/// `CExtElObj`): below 103 the floored value is stored as an integer.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum IntOrDouble {
    /// Value as stored in files with file version < 103.
    Int(i32),
    /// Value as stored in files with file version ≥ 103.
    Double(f64),
}

// ==========================================================================
// Projektdaten: CProjDat + CGittMax + CSprinkProj tail
// ==========================================================================

/// `Projektdaten` stream (`CSprinkProj` layout): stream header (title =
/// project name), then the
/// embedded `CProjDat` (own header + fields), then `CGittMax` (file version
/// > 413) and the tail array (file version > 105).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjektdatenStream {
    /// Stream header written by `CSprinkProj` (title = the
    /// project name, e.g. `---` in some files).
    pub header: ObjHeader,
    /// Project master data (`CProjDat`, header #2 + the base fields).
    pub proj: CProjDat,
    /// `CGittMax` grid-limit block, present iff file version > 413
    /// (66 bytes).
    pub gittmax: Option<CGittMax>,
    /// `CSprinkProj` tail (`int32`, `count` rows, optional trailing `int32`),
    /// present iff file version > 105.
    pub tail: Option<ProjektdatenTail>,
    /// Stream length in bytes — a plain field, independent of the optional
    /// field log.
    pub size: usize,
    /// Field log: `Some` only when decoded with `ReadOptions
    /// { field_log: true }` (the differential test / `decode_report_json`);
    /// production decodes carry `None` and never allocate per-field data.
    pub log: Option<StreamLog>,
}

/// `CProjDat` — project master data (Stammdaten). All 13 base strings and
/// the gated fields of the version-gate table are kept verbatim.
///
/// Field names are established where the meaning is known (all 11 header
/// strings matched the stored calculation reports); everything else keeps an
/// `unknown_` name.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CProjDat {
    /// Second object header inside the stream (title `Projektdaten`).
    pub header: ObjHeader,
    /// `s01`: project number (Projekt-Nr.).
    pub project_number: String,
    /// `s02`: operator / company (Firma, Betreiber).
    pub operator: String,
    /// `s03`: operator street (Straße).
    pub operator_street: String,
    /// `s04`: operator city (Ort).
    pub operator_city: String,
    /// `s05`: object / site (Objekt).
    pub object: String,
    /// `s06`: building (Gebäude).
    pub building: String,
    /// `s07`: date (Datum), `DD.MM.YY`.
    pub date: String,
    /// `s08`: clerk (Sachbearbeiter).
    pub clerk: String,
    /// `s09`: part of the storage-type/BG pair — the format documents
    /// disagree which of `s09`/`s10` is `BG 4.X` vs `Regal`; raw kept.
    pub unknown_s09: String,
    /// `s10`: the other half of the storage-type/BG pair —
    /// ordering disputed, see [`unknown_s09`](Self::unknown_s09).
    pub unknown_s10: String,
    /// `s11`: C-Wert (Hazen-Williams roughness) as text, e.g. `120`.
    pub c_wert_text: String,
    /// `s12`: pipe standard (Rohre nach DIN …), e.g. `2448/2458`.
    pub pipe_din: String,
    /// `s13`: hydrant water note (Versorgung von Hydranten …).
    pub hydrant_water: String,
    /// `i`: flag/count — candidates `anlagenart`/`berechnungsart`,
    /// mapping open.
    pub unknown_obj_0x98: i32,
    /// `i`: flag/count, meaning open.
    pub unknown_obj_0x9c: i32,
    /// `i`: enum-like count (1/135/32/42 observed; candidate
    /// `wirkflaeche`), meaning open.
    pub unknown_obj_0xb0: i32,
    /// `s14`: extra string, meaning open (address-duplicate candidate).
    pub unknown_s14: String,
    /// `s15`: extra string, meaning open (address-duplicate candidate).
    pub unknown_s15: String,
    /// `i`: present iff file version > 101.
    pub unknown_obj_0xa8: Option<i32>,
    /// `i`: present iff file version > 102.
    pub unknown_obj_0xa0: Option<i32>,
    /// `i`: present iff file version > 102.
    pub unknown_obj_0xa4: Option<i32>,
    /// `d`: present iff file version > 103.
    pub unknown_double_0xb8: Option<f64>,
    /// `i`: present iff file version > 104.
    pub unknown_obj_0xb4: Option<i32>,
    /// `s16`: operator-name duplicate, present from file version 206 on.
    pub operator_name_dup: Option<String>,
    /// `s17`: operator-street duplicate, iff file version > 205.
    pub operator_street_dup: Option<String>,
    /// `s18`: operator-city duplicate, iff file version > 205.
    pub operator_city_dup: Option<String>,
    /// `i`: present iff file version ≥ 412.
    pub unknown_obj_0x54: Option<i32>,
    /// `i`: present iff file version ≥ 300.
    pub unknown_obj_0xac: Option<i32>,
}

/// `CGittMax` — grid-limit block (Gittergrenzen) inside `Projektdaten`,
/// written iff file version > 413 (66 bytes).
///
/// The remaining values are design defaults whose semantics are open.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CGittMax {
    /// `u16`: layout/version word of the block, meaning open.
    pub unknown_u16_0x4: u16,
    /// `d`: grid/limit value (12000.0 observed), meaning open.
    pub unknown_grid_0x10: f64,
    /// `d`: minimum water density (Mindest-Wasserbeaufschlagung)
    /// in mm/min (10.0 in a stored calculation report).
    pub min_water_density_mm_per_min: f64,
    /// `d`: limit value, meaning open.
    pub unknown_grid_0x20: f64,
    /// `d`: limit value, meaning open.
    pub unknown_grid_0x28: f64,
    /// `d`: max-area-like limit (500.0 observed), meaning open.
    pub unknown_grid_0x30: f64,
    /// `d`: limit value (1.0 observed), meaning open.
    pub unknown_grid_0x38: f64,
    /// `i`: meaning open.
    pub unknown_obj_0x40: i32,
    /// `i`: floors (Ebenen) — 1 in a stored calculation report.
    pub floors: i32,
    /// `u16`: flag, meaning open.
    pub unknown_u16_0x48: u16,
    /// `u16`: flag, meaning open.
    pub unknown_u16_0x4c: u16,
    /// `u16`: flag, meaning open.
    pub unknown_u16_0x50: u16,
    /// `u8`: flag, meaning open.
    pub unknown_u8_0x54: u8,
    /// `u8`: flag, meaning open.
    pub unknown_u8_0x58: u8,
}

/// `CSprinkProj` tail of the `Projektdaten` stream, present iff file version
/// > 105.
///
/// The `int32` values of [`rows`](Self::rows) look DN-like
/// (0,40,…,300 observed) → likely a per-DN reference table; the four doubles
/// per row are unexplained.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjektdatenTail {
    /// `i`: value 40/36/1/1 observed, meaning open.
    pub unknown_obj_0x179c: i32,
    /// The `count` reference rows (the stored `count` field).
    pub rows: Vec<ProjTailRow>,
    /// `i`: present iff file version > 299, meaning open.
    pub unknown_obj_0x17a0: Option<i32>,
}

/// One row of the `CSprinkProj` tail reference table
/// (`count × { int32, double, [v>207] double, [v>214] 2×double }`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjTailRow {
    /// `int32`: DN-like key (likely a per-DN table).
    pub unknown_dn_like: i32,
    /// First value of the row (unexplained).
    pub unknown_d1: f64,
    /// Second value, present iff file version > 207.
    pub unknown_d2: Option<f64>,
    /// Third value, present iff file version > 214.
    pub unknown_d3: Option<f64>,
    /// Fourth value, present iff file version > 214.
    pub unknown_d4: Option<f64>,
}

// ==========================================================================
// Pipe lists: CRohrObj + CSubRohr
// ==========================================================================

/// One of the five pipe-list streams (`Strangrohre`/`Zuleitung`/
/// `Verteilerleitungen`/`Fall- und Steigrohre`/`Hauptverteilerleitungen`) =
/// `CRohrList` layout: header + two `int32` list fields + `u16 count` +
/// `count` records.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PipeListStream {
    /// Stream header (title = section name, e.g. `Strangrohre`).
    pub header: ObjHeader,
    /// First list field (`f1`); semantics open, recorded verbatim (pipe
    /// lists show `count = f1+1`).
    pub list_field1: i32,
    /// Second list field (`f2`), pipe lists only.
    pub list_field2: i32,
    /// Number of top-level records that follow (= `pipes.len()`).
    /// MFC count: WORD, `0xFFFF` → DWORD follows.
    pub count: u32,
    /// The pipes (Rohre) of this section, in file order.
    pub pipes: Vec<CRohrObj>,
    /// Stream length in bytes — a plain field, independent of the optional
    /// field log.
    pub size: usize,
    /// Field log: `Some` only when decoded with `ReadOptions
    /// { field_log: true }` (the differential test / `decode_report_json`);
    /// production decodes carry `None` and never allocate per-field data.
    pub log: Option<StreamLog>,
}

/// `CRohrObj` — a pipe element (Rohr) of one role: branch pipe (Strangrohr,
/// R), drop/riser (Fall-/Steigrohr, F), distribution main
/// (Verteilerleitung, V), main distribution (Hauptverteilerleitung, H) or
/// supply (Zuleitung, Z).
///.
///
/// Semantics as documented for the format.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CRohrObj {
    /// Object header; its title is the element name as displayed
    /// (e.g. `Zuleitung_1`).
    pub header: ObjHeader,
    /// `i`: 0/1 flag, meaning open.
    pub unknown_obj_0x78: i32,
    /// `i`: 0-based pipe number (Anzahl index — report number is
    /// `number_zero_based + 1`).
    pub number_zero_based: i32,
    /// `i`: role code — 2 = R, 3 = F, 4 = V, 5 = H, 6 = Z (the `.SPR` role
    /// code is the DWG `rohrTyp` value + 1).
    pub role_code: i32,
    /// `d`: C-Wert (Hazen-Williams roughness), 120.0 in the known files.
    pub c_wert: f64,
    /// `s`: element name (`R1`, `V3`, …), CP1252.
    pub element_name: String,
    /// `s`: role letter (`R`/`F`/`V`/`H`/`Z`).
    pub role_letter: String,
    /// `s`: second copy of the element name — both string fields map to the
    /// element name.
    pub element_name_copy: String,
    /// `i`: present iff file version > 101, meaning open.
    pub unknown_obj_0x58: Option<i32>,
    /// `ref`: element this pipe starts at.
    pub ref_from: SprRef,
    /// `ref`: element this pipe ends at.
    pub ref_to: SprRef,
    /// Number of sub-pipe segments that follow (`subList.count`), equal to
    /// `sub_pipes.len()` in every known file. MFC count: WORD, `0xFFFF` →
    /// DWORD follows.
    pub sub_count: u32,
    /// The segments (Teilrohre) of this pipe.
    pub sub_pipes: Vec<CSubRohr>,
}

/// `CSubRohr` — one segment (Teilrohr) of a pipe; no object header.
///
/// Semantics established from the stored calculation reports.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CSubRohr {
    /// `i`: 0-based segment index within its pipe (report `n` in
    /// `R n-m`).
    pub segment_index: i32,
    /// `d`: C-Wert (roughness) of the segment.
    pub c_wert: f64,
    /// `i`: 2 observed, meaning open.
    pub unknown_obj_0x18: i32,
    /// `i`: nominal diameter DN.
    pub dn: i32,
    /// `i`: section/node-group id; **−1 = not connected** to the
    /// calculated network (⇔ `total_length_m == 0`).
    pub section_group_id: i32,
    /// `d`: per-pipe design value, constant per pipe, equal to
    /// `BerechnungRow.design_value`; semantics open.
    pub unknown_design_value_0x28: f64,
    /// `d`: pipe length without fittings (`rohr_laenge`), in m.
    pub length_m: f64,
    /// `d`: length including fittings (`laenge_gesamt`), in m —
    /// 0 for unconnected segments.
    pub total_length_m: f64,
    /// `d`: height difference along the segment (`Höhe`), in m.
    pub height_m: f64,
    /// `d`: 0 observed, meaning open.
    pub unknown_double_0x48: f64,
    /// `i`: meaning open (read but not part of the calculated context;
    /// kept raw).
    pub unknown_obj_0x50: i32,
    /// `i`: elbow count (Bogen, `Einbauten` code `B`).
    pub elbow_count: i32,
    /// `i`: tee count (T-Stück, code `T`).
    pub tee_count: i32,
    /// `i`: fitting count, code `W`/`TAV`/`NAV`? — open.
    pub unknown_fitting_0x5c: i32,
    /// `i`: gate-valve count (Schieber, code `S`).
    pub gate_valve_count: i32,
    /// `i`: check-valve count (Klappe, code `K`).
    pub check_valve_count: i32,
    /// `i`: valve count (Ventil, code `V`).
    pub valve_count: i32,
    /// `i`: always 0/1 in the known files → a flag, not a count; open.
    pub unknown_flag_0x8c: i32,
    /// `s`: present iff file version > 102, usually `" "`;
    /// meaning open.
    pub unknown_label_0x90: Option<String>,
    /// `ref`: element this segment starts at (kind 1 = sprinkler here —
    /// sprinkler instances exist only as such refs).
    pub ref_from: SprRef,
    /// `ref`: element this segment ends at.
    pub ref_to: SprRef,
}

// ==========================================================================
// Sprinkler type list: CSpriObj
// ==========================================================================

/// `Sprinkler` stream = `CSpriList`: header + `int32 f1` + `u16 count` +
/// `CSpriObj` records. The stream is the **type catalogue**, not instances.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SprinklerStream {
    /// Stream header (title `Sprinkler-Liste`).
    pub header: ObjHeader,
    /// `int32 f1`: list field; equals `count` in every known file.
    pub list_field1: i32,
    /// Number of sprinkler-type records (= `records.len()`). MFC count:
    /// WORD, `0xFFFF` → DWORD follows.
    pub count: u32,
    /// The sprinkler types (Sprinklertypen).
    pub records: Vec<CSpriObj>,
    /// Stream length in bytes — a plain field, independent of the optional
    /// field log.
    pub size: usize,
    /// Field log: `Some` only when decoded with `ReadOptions
    /// { field_log: true }` (the differential test / `decode_report_json`);
    /// production decodes carry `None` and never allocate per-field data.
    pub log: Option<StreamLog>,
}

/// `CSpriObj` — a sprinkler type (Sprinklertyp) of the catalogue.
///
/// The K-factor, area, density, rate, label and minimum pressure all match
/// the stored calculation reports.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CSpriObj {
    /// Object header; title = type name as displayed.
    pub header: ObjHeader,
    /// Legacy `int32` present iff file version < 223, meaning open.
    pub unknown_legacy_i32: Option<i32>,
    /// `s`: type name (`S1`…`S12`; upper-cased on load).
    pub name: String,
    /// `d1`: value 0 in all known files, meaning open.
    pub unknown_d1: f64,
    /// `d2`: present iff file version > 213, 0 in all known files, meaning open.
    pub unknown_d2: Option<f64>,
    /// `d3`: value 0 in all known files, meaning open.
    pub unknown_d3: f64,
    /// `d4`: value 0 in all known files, meaning open.
    pub unknown_d4: f64,
    /// `i`: 15 observed, meaning open.
    pub unknown_obj_0x88: i32,
    /// `i`: meaning open.
    pub unknown_obj_0x8c: i32,
    /// `i`: meaning open.
    pub unknown_obj_0x90: i32,
    /// `i`: meaning open.
    pub unknown_obj_0x98: i32,
    /// `i`: meaning open.
    pub unknown_obj_0x9c: i32,
    /// `i`: meaning open.
    pub unknown_obj_0xa0: i32,
    /// `d`: protection area per sprinkler (Schutzfläche), in m². Stored
    /// before the density field.
    pub design_area_m2: f64,
    /// `d`: water application density (Wasserbeaufschlagung),
    /// in mm/min.
    pub water_density_mm_per_min: f64,
    /// `d`: negative water outflow rate (−WasserAusflussRate), in l/min —
    /// bit-exact `−(design_area_m2 × water_density_mm_per_min)`.
    pub negative_water_outflow_rate: f64,
    /// `d/i`: K-factor (K-Faktor) of the type; stored as `int32`
    /// below file version 103 (floored), as `double` from 103 on.
    pub k_factor: IntOrDouble,
    /// `i`: meaning open.
    pub unknown_obj_0xd8: i32,
    /// `s`: present iff file version > 102 — label/description
    /// (Beschreibung, e.g. `Sprinkler S1 Produktion`).
    pub label: Option<String>,
    /// `d`: present iff file version > 102 — minimum pressure
    /// (Mindestdruck), in bar (0.5 for S1 in the stored report).
    pub min_pressure_bar: Option<f64>,
    /// First extra double iff file version > 221 (16.0 observed; is copied
    /// into `Berechnung` sprinkler rows) — meaning open.
    pub unknown_extra_d1: Option<f64>,
    /// Second extra double iff file version > 221 (120.0 observed) —
    /// meaning open.
    pub unknown_extra_d2: Option<f64>,
}

// ==========================================================================
// External elements: CExtElObj
// ==========================================================================

/// `ExtElem` stream = `CExtElList`: header, `int32 f1`, `u16 count`, then
/// `CExtElObj` records (external elements, externe Elemente — hydrant
/// groups in the known files).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExtElemStream {
    /// Stream header (title `Externes Element`-style).
    pub header: ObjHeader,
    /// `int32 f1`: list field; equals `count` in the known files.
    pub list_field1: i32,
    /// Number of external-element records (= `elements.len()`). MFC count:
    /// WORD, `0xFFFF` → DWORD follows.
    pub count: u32,
    /// The external elements.
    pub elements: Vec<CExtElObj>,
    /// Stream length in bytes — a plain field, independent of the optional
    /// field log.
    pub size: usize,
    /// Field log: `Some` only when decoded with `ReadOptions
    /// { field_log: true }` (the differential test / `decode_report_json`);
    /// production decodes carry `None` and never allocate per-field data.
    pub log: Option<StreamLog>,
}

/// `CExtElObj` — one external element (externes Element). Observed: `X1`–`X3`
/// hydrant groups (`Innenhydranten`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CExtElObj {
    /// Object header; title = element name as displayed.
    pub header: ObjHeader,
    /// Legacy `int32` present iff file version < 223 (index field),
    /// meaning open.
    pub unknown_legacy_i32: Option<i32>,
    /// `s`: element id (`X1`…`X3`), CP1252.
    pub id: String,
    /// `d1`: value 0 observed, meaning open.
    pub unknown_d1: f64,
    /// `d2`: value 0 observed, meaning open.
    pub unknown_d2: f64,
    /// `d3`: value 0 observed, meaning open.
    pub unknown_d3: f64,
    /// `d4`: value 0 observed, meaning open.
    pub unknown_d4: f64,
    /// `i`: 25 observed for `X2`, meaning open.
    pub unknown_obj_0xa4: i32,
    /// `i`: 1 observed for `X2`, meaning open.
    pub unknown_obj_0xa0: i32,
    /// `d5`: geometry-like value (`√5` observed), meaning open.
    pub unknown_d5: f64,
    /// `d6`: geometry-like value (`√5` observed), meaning open.
    pub unknown_d6: f64,
    /// `d7`: geometry-like value (−335.41 observed), meaning open.
    pub unknown_d7: f64,
    /// `d/i`: `int32` below file version 103, `double` from 103 on
    /// (150.0 observed), meaning open.
    pub unknown_0x60: IntOrDouble,
    /// `s`: present iff file version ≥ 103 — label (e.g.
    /// `Innenhydranten`).
    pub label: Option<String>,
}

// ==========================================================================
// Stempelfeld: CAnlageDat
// ==========================================================================

/// `Stempelfeld` stream — title block / stamp sheet (Schriftfeld der
/// Arbeitsweise), `CAnlageDat` layout for file version ≥ 200.
///
/// These are print/stamp settings, not network data; all number semantics
/// are open.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CAnlageDat {
    /// Object header (title `Arbeitsweise` in every known file).
    pub header: ObjHeader,
    /// `i`: stamp-sheet value, meaning open.
    pub unknown_obj_0x48: i32,
    /// Legacy dummy `int32` present iff file version < 202 (discarded on
    /// load), meaning open.
    pub unknown_legacy_dummy: Option<i32>,
    /// `i`: stamp-sheet value, meaning open.
    pub unknown_obj_0x50: i32,
    /// `i`: stamp-sheet value, meaning open.
    pub unknown_obj_0xc0: i32,
    /// `d`: 10.0/20.0 observed — print scale? — open.
    pub unknown_double_0x58: f64,
    /// `i`: stamp-sheet value, meaning open.
    pub unknown_obj_0xc4: i32,
    /// `i`: stamp-sheet value, meaning open.
    pub unknown_obj_0xc8: i32,
    /// `i`: stamp-sheet value, meaning open.
    pub unknown_obj_0xcc: i32,
    /// `d`: stamp-sheet value, meaning open.
    pub unknown_double_0xd0: f64,
    /// `d`: stamp-sheet value, meaning open.
    pub unknown_double_0xd8: f64,
    /// `i`: stamp-sheet value, meaning open.
    pub unknown_obj_0xe0: i32,
    /// `i[4]`: first int block (7 entries above file version 503),
    /// meaning open.
    pub unknown_blk1: Vec<i32>,
    /// `i[4]`: second int block (7 entries above file version 503),
    /// meaning open.
    pub unknown_blk2: Vec<i32>,
    /// Stream length in bytes — a plain field, independent of the optional
    /// field log.
    pub size: usize,
    /// Field log: `Some` only when decoded with `ReadOptions
    /// { field_log: true }` (the differential test / `decode_report_json`);
    /// production decodes carry `None` and never allocate per-field data.
    pub log: Option<StreamLog>,
}

// ==========================================================================
// Schutz: CSchutzObj
// ==========================================================================

/// `Schutz` stream — decken-/Regalschutz (ceiling/rack coverage = design
/// areas, Wirkflächen), `CSchutzObj`
///. Row *j* = coverage column *j*
/// (`Deckenschutz`, `Regalschutz1..4`), the nine fields of a row are the
/// nine rows of the `Regelschutz` table.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CSchutzObj {
    /// Object header (title `Decken-/Regalschutz`).
    pub header: ObjHeader,
    /// The coverage rows (the writers store the constant count 5).
    pub rows: Vec<SchutzRow>,
    /// Stream length in bytes — a plain field, independent of the optional
    /// field log.
    pub size: usize,
    /// Field log: `Some` only when decoded with `ReadOptions
    /// { field_log: true }` (the differential test / `decode_report_json`);
    /// production decodes carry `None` and never allocate per-field data.
    pub log: Option<StreamLog>,
}

/// One coverage column of `Schutz` (Deckenschutz / Regalschutz n), fields as
/// identified in the stored calculation reports.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SchutzRow {
    /// `d`: storage height (Lagerhöhe), in m.
    pub storage_height_m: f64,
    /// `d`: minimum water density (Mindest-Wasserbeaufschlagung),
    /// in mm/min.
    pub min_water_density_mm_per_min: f64,
    /// `d`: design area (Wirkfläche), in m².
    pub design_area_m2: f64,
    /// `d`: maximum protection area (max. Schutzfläche), in m².
    pub max_protection_area_m2: f64,
    /// `i`: sprinklers inside the design area (Anzahl Sprinkler).
    pub sprinklers_in_design_area: i32,
    /// `i`: additional sprinklers (Anzahl Zusatz-Sprinkler).
    pub additional_sprinklers: i32,
    /// `i`: of which hydrants (davon Hydranten).
    pub hydrants_count: i32,
    /// `i`: floors (Anzahl Geschossebenen).
    pub floors: i32,
    /// `d`: maximum sprinkler spacing (max. Sprinklerabstand),
    /// in m.
    pub max_sprinkler_spacing_m: f64,
}

// ==========================================================================
// Kennungen: COutFlagsArray
// ==========================================================================

/// `Kennungen` stream — output identifiers/flags (Ausgabekennungen),
/// `COutFlagsArray` — **no object header**
///: `u16 count` + count `[len][chars]`
/// strings, then `u16 count` + count `u16` flags.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct COutFlagsArray {
    /// The protocol names (12 in every known file: `Ausgabe-Protokolle:`,
    /// `Pumpenkennlinien Tabelle`, …).
    pub strings: Vec<String>,
    /// The flag words aligned with `strings` (12 in every known file).
    pub flags: Vec<u16>,
    /// Stream length in bytes — a plain field, independent of the optional
    /// field log.
    pub size: usize,
    /// Field log: `Some` only when decoded with `ReadOptions
    /// { field_log: true }` (the differential test / `decode_report_json`);
    /// production decodes carry `None` and never allocate per-field data.
    pub log: Option<StreamLog>,
}

// ==========================================================================
// Druckseiten: print pages
// ==========================================================================

/// `Druckseiten` stream — print pages (Druckseiten): header, a `u16 count`,
/// then count object headers (`CPrintPageRec` does not override
/// `CPrintPageRec`; its payload is exactly a `CBaseTreeObj` header). Present
/// only in the oldest files (`count = 0`, 20 bytes each).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DruckseitenStream {
    /// Stream header (title `Druckseiten`).
    pub header: ObjHeader,
    /// Number of print pages (= `pages.len()`). MFC count: WORD, `0xFFFF` →
    /// DWORD follows.
    pub count: u32,
    /// One object header per print page.
    pub pages: Vec<ObjHeader>,
    /// Stream length in bytes — a plain field, independent of the optional
    /// field log.
    pub size: usize,
    /// Field log: `Some` only when decoded with `ReadOptions
    /// { field_log: true }` (the differential test / `decode_report_json`);
    /// production decodes carry `None` and never allocate per-field data.
    pub log: Option<StreamLog>,
}

// ==========================================================================
// Berechnung: CSprinkCalc
// ==========================================================================

/// `Berechnung` stream — stored calculation results (Ergebnisse),
/// `CSprinkCalc` — **no object header**
///.
///
/// The stored rows are cached values of the last calculation run; the
/// replacement re-runs its own solver.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CSprinkCalc {
    /// `i`: group value (356 observed), meaning open.
    pub unknown_obj_0x1e0: i32,
    /// `d`: group value (0.5), meaning open.
    pub unknown_double_0x1e8: f64,
    /// `d`: group value (20.45), meaning open.
    pub unknown_double_0x1f0: f64,
    /// `i[4]`: element-count bookkeeping, 7 entries above file version 503;
    /// semantics open.
    pub unknown_blk_a: Vec<i32>,
    /// `i[4]`: element-count bookkeeping, 7 entries above file
    /// version 503; semantics open.
    pub unknown_blk_b: Vec<i32>,
    /// `i`: group value (356 observed), meaning open.
    pub unknown_obj_0x4d8: i32,
    /// `s`: present iff file version ≥ 418 (empty in the known files).
    pub unknown_label_0x4b4: Option<String>,
    /// `s`: present iff file version ≥ 418 (e.g. `" R 61- S6"`).
    pub unknown_label_0x4d4: Option<String>,
    /// `d`: group value (0.5), meaning open.
    pub unknown_double_0x8c0: f64,
    /// `i`: first record-count-ish field (395 observed), meaning open.
    pub unknown_count1_0x41c: i32,
    /// The record-group header before the rows.
    pub group: BerechnungGroup,
    /// The result rows. Count = `group.last_index + 1` — the writer's loop
    /// runs `i = 0..count` inclusive (the stored record count is
    /// `stored+1`).
    pub rows: Vec<BerechnungRow>,
    /// Stream length in bytes — a plain field, independent of the optional
    /// field log.
    pub size: usize,
    /// Field log: `Some` only when decoded with `ReadOptions
    /// { field_log: true }` (the differential test / `decode_report_json`);
    /// production decodes carry `None` and never allocate per-field data.
    pub log: Option<StreamLog>,
}

/// The record-group header of `Berechnung` (3 doubles, `[v>215]` 2 doubles,
/// 4 doubles, an `i32` group value, and the last row index).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BerechnungGroup {
    /// `d`: group value, meaning open.
    pub unknown_d_0x1a8: f64,
    /// `d`: group value, meaning open.
    pub unknown_d_0x1b0: f64,
    /// `d`: group value, meaning open.
    pub unknown_d_0x1b8: f64,
    /// `d`: present iff file version > 215, meaning open.
    pub unknown_d_0x1c0: Option<f64>,
    /// `d`: present iff file version > 215, meaning open.
    pub unknown_d_0x1c8: Option<f64>,
    /// `d`: group value, meaning open.
    pub unknown_d_0x890: f64,
    /// `d`: group value, meaning open.
    pub unknown_d_0x898: f64,
    /// `d`: group value, meaning open.
    pub unknown_d_0x8a0: f64,
    /// `d`: group value, meaning open.
    pub unknown_d_0x8a8: f64,
    /// `i`: group value, meaning open.
    pub unknown_i_0x1d0: i32,
    /// `i`: 0-based **last** row index (the row count is this + 1).
    pub last_index: i32,
}

/// One `Berechnung` result row (segment rows + reverse duplicates +
/// sprinkler row + one empty row).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BerechnungRow {
    /// `s1`: segment label (`R 1- 1`, …; `""`/`" "` on the empty row).
    pub s1: String,
    /// `s2`: second label field (empty in the known files).
    pub s2: String,
    /// `s3`: present iff file version > 102 — third label field (`" "`).
    pub s3: Option<String>,
    /// `i` (ctx `i1`): meaning open.
    pub unknown_obj_0x268: i32,
    /// `d` (ctx `d1`): per-pipe design value — equal to
    /// `CSubRohr.unknown_design_value_0x28`; semantics open.
    pub design_value: f64,
    /// `i` (ctx `i2`): node number in the `.SPR`'s own sequential numbering
    /// (from/to pairing open).
    pub node_i2: i32,
    /// `i` (ctx `i3`): node number (pairing open).
    pub node_i3: i32,
    /// `i` (ctx `i4`): node number (pairing open).
    pub node_i4: i32,
    /// `i` (ctx `i5`): node number (pairing open).
    pub node_i5: i32,
    /// `d` (ctx `d2`): result of the stored (unarchived)
    /// calculation run — pressures/flows/velocities, open.
    pub unknown_result_d2: f64,
    /// `d`: read (and logged) but overwritten in the calculated context by
    /// ctx `d3`; kept raw for losslessness.
    pub unknown_obj_0x58c: f64,
    /// `i` (ctx `i6`): nominal diameter DN.
    pub dn: i32,
    /// `d` (ctx `d3`): pipe length (`rohr_laenge`), in m.
    pub length_m: f64,
    /// `d` (ctx `d4`): length incl. fittings (`laenge_gesamt`), in m.
    pub total_length_m: f64,
    /// `d` (ctx `d5`): stored-run result, open.
    pub unknown_result_d5: f64,
    /// `d` (ctx `d6`): stored-run result, open.
    pub unknown_result_d6: f64,
    /// `d` (ctx `d7`): stored-run result, open.
    pub unknown_result_d7: f64,
    /// `d` (ctx `d8`): stored-run result, open.
    pub unknown_result_d8: f64,
    /// `d` (ctx `d9`): stored-run result, open.
    pub unknown_result_d9: f64,
    /// `d` (ctx `d10`): stored-run result, open.
    pub unknown_result_d10: f64,
    /// `d` (ctx `d11`): C-Wert — present iff file version > 214.
    pub c_wert: Option<f64>,
}

// ==========================================================================
// Remaining stream types
// ==========================================================================

/// `Version` stream (`PROJEKT i/VERSION/Version`, 8 bytes) —
/// `CSprinkProj` version stream
///.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VersionStream {
    /// File version as `major*100 + minor` (216, 418, 425, …). A missing
    /// stream means the baseline version 101.
    pub data_version: i32,
    /// Human-readable version text (`"216"`) — write-only decoration, never
    /// read back.
    pub version_text: String,
    /// Stream length in bytes — a plain field, independent of the optional
    /// field log.
    pub size: usize,
    /// Field log: `Some` only when decoded with `ReadOptions
    /// { field_log: true }` (the differential test / `decode_report_json`);
    /// production decodes carry `None` and never allocate per-field data.
    pub log: Option<StreamLog>,
}

/// The root `Contents` stream: present in every known file, always 0 bytes.
/// Carries no field log — it is returned before parsing anything.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ContentsStream {}

/// A decoded stream inside one project, with its full OLE path (the path is
/// kept verbatim so the differential report is byte-faithful even for
/// layouts not seen before).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectStream {
    /// Full OLE path, e.g. `PROJEKTE/PROJEKT 1/STRANGROHRE/Strangrohre`.
    pub path: String,
    /// The typed payload.
    pub kind: StreamKind,
}

/// Dispatched payload of one section stream (the 14+1 stream names).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind")]
pub enum StreamKind {
    /// Root/project `Contents` (must be empty).
    Contents(super::model::ContentsStream),
    /// `VERSION/Version`.
    Version(VersionStream),
    /// `Projektdaten` (boxed: by far the largest variant — clippy
    /// `large_enum_variant`).
    Projektdaten(Box<ProjektdatenStream>),
    /// `ANLAGE/Stempelfeld`.
    Stempelfeld(CAnlageDat),
    /// `REGALSCHUTZ/Schutz`.
    Schutz(CSchutzObj),
    /// `SPRINKLER/Sprinkler` (type catalogue).
    Sprinkler(SprinklerStream),
    /// `EXTELEM/ExtElem`.
    ExtElem(ExtElemStream),
    /// One of the five pipe lists.
    PipeList(PipeListStream),
    /// `DRUCKSEITEN/Kennungen`.
    Kennungen(COutFlagsArray),
    /// `DRUCKSEITEN/Druckseiten`.
    Druckseiten(DruckseitenStream),
    /// `ERGEBNISSE/Berechnung`.
    Berechnung(CSprinkCalc),
    /// A 0-byte stream: recorded as empty and never dispatched on its name
    /// (lossless: an empty stream has no fields to lose).
    Empty,
}

impl StreamKind {
    /// The field log of this stream, if it was captured: `None` for
    /// `Contents`/`Empty` (which never carry one) and
    /// for any stream decoded without `ReadOptions { field_log: true }`.
    pub fn log(&self) -> Option<&StreamLog> {
        match self {
            StreamKind::Contents(_) | StreamKind::Empty => None,
            StreamKind::Version(s) => s.log.as_ref(),
            StreamKind::Projektdaten(s) => s.log.as_ref(),
            StreamKind::Stempelfeld(s) => s.log.as_ref(),
            StreamKind::Schutz(s) => s.log.as_ref(),
            StreamKind::Sprinkler(s) => s.log.as_ref(),
            StreamKind::ExtElem(s) => s.log.as_ref(),
            StreamKind::PipeList(s) => s.log.as_ref(),
            StreamKind::Kennungen(s) => s.log.as_ref(),
            StreamKind::Druckseiten(s) => s.log.as_ref(),
            StreamKind::Berechnung(s) => s.log.as_ref(),
        }
    }

    /// Stream length in bytes (0 for `Contents`/`Empty`, which are always
    /// empty). Plain field — does not depend on the optional field log.
    pub fn size(&self) -> usize {
        match self {
            StreamKind::Contents(_) | StreamKind::Empty => 0,
            StreamKind::Version(s) => s.size,
            StreamKind::Projektdaten(s) => s.size,
            StreamKind::Stempelfeld(s) => s.size,
            StreamKind::Schutz(s) => s.size,
            StreamKind::Sprinkler(s) => s.size,
            StreamKind::ExtElem(s) => s.size,
            StreamKind::PipeList(s) => s.size,
            StreamKind::Kennungen(s) => s.size,
            StreamKind::Druckseiten(s) => s.size,
            StreamKind::Berechnung(s) => s.size,
        }
    }
}

/// One `PROJEKT n` storage of the document.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SprProject {
    /// Storage name (`PROJEKT 1`, …).
    pub name: String,
    /// File version of this project (from `VERSION/Version`; baseline 101
    /// when the stream is missing or shorter than 4 bytes).
    pub file_version: i32,
    /// All streams of this project, in directory order, each with its full
    /// OLE path.
    pub streams: Vec<ProjectStream>,
}

impl SprProject {
    /// First stream whose path's last component is `name`
    /// (e.g. `"Strangrohre"`).
    pub fn stream_by_name(&self, name: &str) -> Option<&ProjectStream> {
        self.streams
            .iter()
            .find(|s| s.path.rsplit('/').next() == Some(name))
    }
}

/// A fully decoded, lossless `.SPR` file: every stream of every project,
/// consumed exactly byte-for-byte.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SprFile {
    /// Root `Contents` stream (always empty when present).
    pub root_contents: Option<ContentsStream>,
    /// The `PROJEKT n` storages, sorted by storage name.
    pub projects: Vec<SprProject>,
}

impl SprFile {
    /// Iterates all decoded streams of all projects together with their
    /// full OLE paths: `(path, file_version, kind)`.
    pub fn all_streams(&self) -> impl Iterator<Item = (&str, i32, &StreamKind)> {
        self.projects.iter().flat_map(|p| {
            p.streams
                .iter()
                .map(move |s| (s.path.as_str(), p.file_version, &s.kind))
        })
    }
}
