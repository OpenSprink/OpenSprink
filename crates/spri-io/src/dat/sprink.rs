//! `Sprink.dat` — the calculation network input file (German:
//! *Übergabedatei*).
//!
//! The drawing add-in writes it and the calculation program reads it. The file
//! has no section markers: sections are delimited purely by line shape.
//!
//! ```text
//!  1      Version=2.01
//!  2–16   15 × project strings (free-form)
//!  17     %5i%5i%5i%5i%5i%10.3lf
//!  18–21  5 × "%10.3lf" ×5   Regelschutz (rule-protection) rows
//!  22–25  5 × "%5i" ×5
//!  26     "%10.3lf" ×5
//!  27     %5i×6 %10.3lf×2
//!  28     key-node line (5 fields in the older layout, 7 in the newer)
//!  29     gitter line — verbatim first line of `pumpeakt.dat` (may be empty)
//!  30–32  3 empty lines
//!  ≥33    pipe records (P) then sprinkler records (S)
//! ```
//!
//! Two writer generations are supported ([`SprinkVariant`]); the differences
//! are in the key-node line and the record tails.
//!
//! German: *Knoten* (node), *Strangrohr* (branch pipe), *Zuleitung* (supply
//! pipe), *Regelschutz* (rule-based protection), *Wirkfläche* (design area),
//! *Mindestdruck* (minimum pressure), *Kennlinie* (pump curve).

use crate::dat::fields::{
    read_double, read_double_checked, read_int, read_water_checked, w_double, w_int, w_water,
};
use crate::dat::{decode_text, encode_text};
use crate::dat::{malformed, DatError, Encoding, Result};

/// Which writer generation produced a `Sprink.dat` file.
///
/// The reader decides from the length of the key-node line (line 28): the
/// older writer stops after field 5 (30 characters), the newer writer emits
/// all 7 fields (40 characters).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SprinkVariant {
    /// Older generation: key-node line has 5 fields, format A ends at
    /// column 93, format C at column 98.
    V2009,
    /// Newer generation: key-node line has 7 fields, format A ends at 103
    /// (9 spaces + `%s`), format C at 100 (`%5i` + `" "` + `%s`).
    V523,
}

/// The 15 free-form project strings of lines 2–16.
///
/// They are stored verbatim (including any trailing blanks) so a rewrite is
/// byte-exact; the reader trims trailing blanks on read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectStrings {
    /// Projekt-Nr. (project number).
    pub projektnummer: String,
    /// Bauvorhaben 1 (construction project 1).
    pub bauvorhaben1: String,
    /// Bauvorhaben 2.
    pub bauvorhaben2: String,
    /// Bauvorhaben 3.
    pub bauvorhaben3: String,
    /// Objekt (facility / site).
    pub objekt: String,
    /// Gebäude (building).
    pub gebaeude: String,
    /// Datum (date), free text.
    pub datum: String,
    /// Sachbearbeiter (clerk in charge).
    pub sachbearbeiter: String,
    /// Sprühwasser-Bezeichnung (sprinkler-water designation).
    pub sprueh_wasser_bezeichnung: String,
    /// Sprühwasser-Größe (sprinkler-water size).
    pub sprueh_wasser_groesse: String,
    /// Brandgefahr (fire-hazard class).
    pub brandgefahr: String,
    /// Lagergut (stored goods).
    pub lagergut: String,
    /// Rohrrauigkeit (pipe roughness string printed by the report; the
    /// hydraulic C value travels per pipe record — the relation between the
    /// two is open).
    pub rohrrauigkeit: String,
    /// Rohre nach DIN (pipes per DIN).
    pub rohre_nach_din: String,
    /// Wassermenge für Hydrant (water amount for the hydrant).
    pub wassermenge_fuer_hydrant: String,
}

impl ProjectStrings {
    /// The 15 strings in writer order.
    pub fn as_slice(&self) -> [&String; 15] {
        [
            &self.projektnummer,
            &self.bauvorhaben1,
            &self.bauvorhaben2,
            &self.bauvorhaben3,
            &self.objekt,
            &self.gebaeude,
            &self.datum,
            &self.sachbearbeiter,
            &self.sprueh_wasser_bezeichnung,
            &self.sprueh_wasser_groesse,
            &self.brandgefahr,
            &self.lagergut,
            &self.rohrrauigkeit,
            &self.rohre_nach_din,
            &self.wassermenge_fuer_hydrant,
        ]
    }

    /// Builds the struct from the 15 strings in writer order.
    pub fn from_slice(values: [String; 15]) -> Self {
        Self {
            projektnummer: values[0].clone(),
            bauvorhaben1: values[1].clone(),
            bauvorhaben2: values[2].clone(),
            bauvorhaben3: values[3].clone(),
            objekt: values[4].clone(),
            gebaeude: values[5].clone(),
            datum: values[6].clone(),
            sachbearbeiter: values[7].clone(),
            sprueh_wasser_bezeichnung: values[8].clone(),
            sprueh_wasser_groesse: values[9].clone(),
            brandgefahr: values[10].clone(),
            lagergut: values[11].clone(),
            rohrrauigkeit: values[12].clone(),
            rohre_nach_din: values[13].clone(),
            wassermenge_fuer_hydrant: values[14].clone(),
        }
    }
}

/// Line 17 — hydrant / report-page / pump-curve line.
#[derive(Debug, Clone, PartialEq)]
pub struct Line17 {
    /// Rohr-Nr. Hydrant (hydrant pipe number).
    pub rohr_nr_hydrant: i32,
    /// Sprinkler-Nr. Hydrant (hydrant sprinkler number).
    pub sprinkler_nr_hydrant: i32,
    /// Startseite der Tabelle (report table start page, ≥ 1).
    pub nr_start_seite_tabelle: i32,
    /// Startseite der Rohrliste (pipe-list start page, ≥ 1).
    pub nr_start_seite_rohr_liste: i32,
    /// Pumpen-Kennlinie (pump-curve id, 0 = no curve; written only when the
    /// CAD's `calcPumpenKennlinie` flag is set).
    pub pumpen_kennlinie: i32,
    /// Grenzwert der Pumpen-Kennlinie (pump-curve limit; unit not stated in
    /// the format documentation).
    pub grenzwert_pumpen_kennlinie: f64,
}

impl Default for Line17 {
    fn default() -> Self {
        Self {
            rohr_nr_hydrant: 0,
            sprinkler_nr_hydrant: 0,
            nr_start_seite_tabelle: 1,
            nr_start_seite_rohr_liste: 1,
            pumpen_kennlinie: 0,
            grenzwert_pumpen_kennlinie: 0.0,
        }
    }
}

/// One row of the five Regelschutz slots: Deckenschutz (ceiling protection)
/// then Regalschutz 1–4 (rack protection).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RegelschutzRow<T> {
    /// Deckenschutz (ceiling protection).
    pub deckenschutz: T,
    /// Regalschutz 1.
    pub regalschutz1: T,
    /// Regalschutz 2.
    pub regalschutz2: T,
    /// Regalschutz 3.
    pub regalschutz3: T,
    /// Regalschutz 4.
    pub regalschutz4: T,
}

impl<T> RegelschutzRow<T> {
    /// Creates a row from the five slots in writer order.
    pub fn new(values: [T; 5]) -> Self
    where
        T: Copy,
    {
        Self {
            deckenschutz: values[0],
            regalschutz1: values[1],
            regalschutz2: values[2],
            regalschutz3: values[3],
            regalschutz4: values[4],
        }
    }

    /// The five slots in writer order.
    pub fn as_array(&self) -> [T; 5]
    where
        T: Copy,
    {
        [
            self.deckenschutz,
            self.regalschutz1,
            self.regalschutz2,
            self.regalschutz3,
            self.regalschutz4,
        ]
    }
}

/// Lines 18–26: the nine Regelschutz rows × 5 slots.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RegelschutzRows {
    /// Lagerhöhen [m] (storage heights).
    pub lagerhoehen_m: RegelschutzRow<f64>,
    /// Wasserbeaufschlagung [l/(min·m²)] (minimum water application rate).
    pub wasser_beaufschlagung_l_min_m2: RegelschutzRow<f64>,
    /// Wirkfläche [m²] (design/operating area).
    pub wirkflaeche_m2: RegelschutzRow<f64>,
    /// Max. Schutzfläche [m²] (max. protection area per sprinkler).
    pub max_schutzflaeche_m2: RegelschutzRow<f64>,
    /// Anzahl Sprinkler in der Wirkfläche (sprinklers per design area).
    pub anz_sprinkler_in_wirkflaeche: RegelschutzRow<i32>,
    /// Anzahl zusätzlicher Sprinkler (additional sprinklers per design area).
    pub anz_zusaetzlicher_sprinkler: RegelschutzRow<i32>,
    /// Anzahl Sprinkler in der Hydrant-Berechnung (sprinklers counted for the
    /// hydrant calculation).
    pub anz_sprinkler_hydrant_berechnung: RegelschutzRow<i32>,
    /// Anzahl geschlossener Ebenen (protected floor levels).
    pub anz_geschlossener_ebenen: RegelschutzRow<i32>,
    /// Max. Sprinklerabstand [m] (max. sprinkler spacing).
    pub max_sprinkler_abstand_m: RegelschutzRow<f64>,
}

impl RegelschutzRows {
    /// The nine rows in **file order** (lines 18–26) already formatted:
    /// rows 18–21 and 26 use `%10.3lf` ×5, rows 22–25 use `%5i` ×5.
    fn in_file_order(&self) -> [String; 9] {
        [
            format_double_row(&self.lagerhoehen_m),
            format_double_row(&self.wasser_beaufschlagung_l_min_m2),
            format_double_row(&self.wirkflaeche_m2),
            format_double_row(&self.max_schutzflaeche_m2),
            format_int_row(&self.anz_sprinkler_in_wirkflaeche),
            format_int_row(&self.anz_zusaetzlicher_sprinkler),
            format_int_row(&self.anz_sprinkler_hydrant_berechnung),
            format_int_row(&self.anz_geschlossener_ebenen),
            format_double_row(&self.max_sprinkler_abstand_m),
        ]
    }
}

/// Line 27 — system settings.
///
/// Note the **semantic change in the later format revision**: field 6 is read
/// as `Method` (0=Hazen-Williams, 1=Darcy, 2=power law) instead of
/// `schaumLoeschAnlage`, and a premix id follows column 50. The reader/writer
/// keep the 50-column line unchanged and carry the premix id as
/// [`Line27::premix_id`].
#[derive(Debug, Clone, PartialEq)]
pub struct Line27 {
    /// Anlagenart (system type; the reader clamps it to 1..6, `−1` → 0-based
    /// 0..5).
    pub anlagenart: i32,
    /// Umrechnungstabellen-Id (conversion-table id, 1-based index).
    pub conversion_table_id: i32,
    /// Legacy column 3, written as constant `0`; it is used only as the
    /// `conversionTableID` override when field 2 is 4.
    pub legacy_field3: i32,
    /// Wirkfläche (design-area flag).
    pub wirkflaeche: i32,
    /// Nr. der aktiven Wirkfläche (active design-area number).
    pub nr_wirkflaeche: i32,
    /// `Schaumlöschanlage` 0/1 flag; the **later format revision reads this
    /// column as `Method`** (0 = Hazen–Williams, 1 = Darcy, 2 = power law).
    /// Use [`Line27::method`] / [`Line27::set_method`] for the typed view.
    pub schaum_loesch_anlage: i32,
    /// Fluid-Dichte [kg/m³] (fluid density; written 0 unless foam).
    pub fluid_dichte: f64,
    /// Viskosität [mm²/s] (kinematic viscosity; written 0 unless foam).
    pub viskositaet: f64,
    /// Premix id (line 27 field 9, column 50), used when [`Line27::method`]
    /// is 2. `None` on a 50-column line.
    pub premix_id: Option<i32>,
}

impl Line27 {
    /// `Method` (field 6): 0 = Hazen–Williams, 1 = Darcy–Weisbach,
    /// 2 = power law. The older layout wrote the same column as the foam
    /// 0/1 flag.
    pub fn method(&self) -> i32 {
        self.schaum_loesch_anlage
    }

    /// Writes `Method` (clamped to the documented 0/1/2 range so a corrupt
    /// caller cannot emit a value the reader would silently drop).
    pub fn set_method(&mut self, method: i32) {
        self.schaum_loesch_anlage = method.clamp(0, 2);
    }
}

impl Default for Line27 {
    fn default() -> Self {
        Self {
            anlagenart: 1,
            conversion_table_id: 1,
            legacy_field3: 0,
            wirkflaeche: 0,
            nr_wirkflaeche: 1,
            schaum_loesch_anlage: 0,
            fluid_dichte: 0.0,
            viskositaet: 0.0,
            premix_id: None,
        }
    }
}

/// Line 28 — key-node / feeding-point line.
///
/// The older writer emits only fields 1–5 (30 characters); fields 6 and 7 are
/// then `None` and the length-guarded reads see `0`, which is post-processed
/// to `valve_no → start node` and `0 → −1`.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyNode {
    /// 1-based index of the **feeding point** (Einspeisepunkt / supply node);
    /// the reader stores it as the start node.
    pub feeding_point: i32,
    /// `berechnungsart + 1` (calculation-mode selector): 1 = Berechnung,
    /// 2 = …, 3 = ….
    pub berechnungsart_plus1: i32,
    /// Key-node index, only written when `berechnungsart` is neither 0 nor 1
    /// (else the CAD writes 0). `None` on a 5-field older line.
    pub key_node_index: Option<i32>,
    /// Pump pressure at the feeding point [bar] (`druckAnPumpe`).
    pub pump_pressure_bar: f64,
    /// Sprinkler flow-time id (0 → the reader stores −1).
    pub sprinkler_fliesszeit_id: i32,
    /// Valve / nearest-pipe number (0 → the start node is substituted).
    /// `None` on a 5-field older line.
    pub valve_or_nearest_pipe: Option<i32>,
    /// Mode flag, written as constant `2` (0 → −1). `None` on a 5-field older
    /// line.
    pub mode_flag: Option<i32>,
}

impl KeyNode {
    /// The 5-field shape the older writer emits.
    pub fn new(feeding_point: i32, berechnungsart_plus1: i32, pump_pressure_bar: f64) -> Self {
        Self {
            feeding_point,
            berechnungsart_plus1,
            key_node_index: Some(0),
            pump_pressure_bar,
            sprinkler_fliesszeit_id: 0,
            valve_or_nearest_pipe: None,
            mode_flag: None,
        }
    }
}

/// Pipe type letter (RohrTyp) of a *regular* pipe record — format C.
///
/// The letters and their meanings come from the shipped legend strings; the
/// reader maps them to role ids `R→2, F→3, V→4, H→5, Z→6` and everything else
/// to 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegularRole {
    /// `F` — Fall- / Steigrohr (drop and riser pipe).
    FallSteigrohr,
    /// `V` — Verteilerleitung (distribution pipe).
    Verteilerleitung,
    /// `H` — Hauptleitung (main pipe).
    Hauptleitung,
    /// `Z` — Zuleitung (supply pipe).
    Zuleitung,
}

impl RegularRole {
    /// The letter as written at column 77.
    pub fn letter(self) -> char {
        match self {
            RegularRole::FallSteigrohr => 'F',
            RegularRole::Verteilerleitung => 'V',
            RegularRole::Hauptleitung => 'H',
            RegularRole::Zuleitung => 'Z',
        }
    }

    /// Maps a letter to its role; `None` for anything read as role 0 (`S`,
    /// `E`, `X`, `U`, space).
    pub fn from_letter(letter: char) -> Option<Self> {
        match letter {
            'F' => Some(RegularRole::FallSteigrohr),
            'V' => Some(RegularRole::Verteilerleitung),
            'H' => Some(RegularRole::Hauptleitung),
            'Z' => Some(RegularRole::Zuleitung),
            _ => None,
        }
    }
}

/// The four record shapes of a pipe line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipeKind {
    /// Format A — Strangrohr (branch pipe), literal `R` at column 77.
    Branch,
    /// Format B — Zuleitung stub (sprinkler supply stub); `R` at column 77
    /// plus the trailing `* ` tail. The older input files contain none of
    /// them.
    SupplyStub,
    /// Format C — regular pipe, letter `F`/`V`/`H`/`Z` at column 77.
    Regular(RegularRole),
    /// Format D — zero-filled reverse duplicate of an already written pipe;
    /// space/NUL at column 77, no total-length or fitting-type field (line
    /// ends at column 83).
    Stub,
}

impl PipeKind {
    /// The role id derived from the type letter (`R→2, F→3, V→4, H→5, Z→6`,
    /// `S`/space → 0).
    pub fn v5_role_id(self) -> i32 {
        match self {
            PipeKind::Branch | PipeKind::SupplyStub => 2,
            PipeKind::Regular(RegularRole::FallSteigrohr) => 3,
            PipeKind::Regular(RegularRole::Verteilerleitung) => 4,
            PipeKind::Regular(RegularRole::Hauptleitung) => 5,
            PipeKind::Regular(RegularRole::Zuleitung) => 6,
            PipeKind::Stub => 0,
        }
    }

    /// The type letter at column 77 (`'R'`, `'F'`, …, or `' '` for format D).
    pub fn letter(self) -> char {
        match self {
            PipeKind::Branch | PipeKind::SupplyStub => 'R',
            PipeKind::Regular(role) => role.letter(),
            PipeKind::Stub => ' ',
        }
    }
}

/// A pipe record (`Rohr`) of `Sprink.dat`.
#[derive(Debug, Clone, PartialEq)]
pub struct PipeRecord {
    /// Start node number (1-based).
    pub start_node: i32,
    /// End node number (1-based).
    pub end_node: i32,
    /// Water field of format C (`%7.7s`): Σ sprinkler flow
    /// × 1.2 [l/min], only present on the pipe that touches the key node;
    /// `None` elsewhere (and structurally absent in formats A/B).
    pub water_l_min: Option<f64>,
    /// C value / roughness at columns 36–42 (Hazen-Williams C, default 120).
    pub c_value: f64,
    /// z of the end node [m] (elevation).
    pub z_end_m: f64,
    /// Packed fitting counts #1 = `cnt(6/7/10)·10000 + cnt3·100 + cnt2`.
    pub fitting_packed1: i64,
    /// Packed fitting counts #2 = `cnt1·10000 + cnt5·100 + cnt4`.
    pub fitting_packed2: i64,
    /// Nominal diameter DN [mm] (rounded to the nearest integer).
    pub dn: i32,
    /// `*` marker at column 68: either end node carries an active sprinkler.
    /// Always false for format C/D in the known files (their column 68 is a
    /// literal space); the value is written back as stored.
    pub sprinkler_marker: bool,
    /// 3-D pipe length [m] (`|nodeB − nodeA| / scale`).
    pub len3d_m: f64,
    /// Which of the four record shapes this line has.
    pub kind: PipeKind,
    /// Pipe number (Nummer), columns 78–81.
    pub nummer: i32,
    /// Sub-number (UnterNummer), columns 82–83.
    pub unter_nummer: i32,
    /// Extra length [m] at columns 84–92. Despite the historic name, this is an
    /// **extra length added on top of** `len3d_m` (a Sonderlänge (special
    /// length), e.g. `SL: 48,00`, often 0): the total is
    /// `L = len3d + this + Σ eq(fitting counts)`. Format D has no such field;
    /// the value is ignored when writing D.
    pub total_len_m: f64,
    /// Fitting-type id at columns 93–97 (format C only; `0` elsewhere): the
    /// id of the pipe's fittings with a zero secondary key, `0` if none.
    pub fitting_type_id: i32,
}

impl PipeRecord {
    /// Unpacks the six fitting counts out of the two packed fields.
    ///
    /// Returns `(type1, type2, type3, type4, type5, type6_7_10)`.
    pub fn fitting_counts(&self) -> (i32, i32, i32, i32, i32, i32) {
        let p1 = self.fitting_packed1;
        let p2 = self.fitting_packed2;
        (
            (p2 / 10_000) as i32,
            (p1 % 100) as i32,
            ((p1 / 100) % 100) as i32,
            (p2 % 100) as i32,
            ((p2 / 100) % 100) as i32,
            (p1 / 10_000) as i32,
        )
    }

    /// Total number of fittings of all six counted kinds.
    pub fn fitting_total(&self) -> i64 {
        let (t1, t2, t3, t4, t5, t6710) = self.fitting_counts();
        i64::from(t1 + t2 + t3 + t4 + t5 + t6710)
    }

    /// The `Kennung` (designation) the `Rohre.dat` report prints, e.g. `Z 3-1`.
    pub fn kennung(&self) -> String {
        format!(
            "{} {}-{}",
            self.kind.letter(),
            self.nummer,
            self.unter_nummer
        )
    }
}

/// A sprinkler record (format E) of `Sprink.dat`.
#[derive(Debug, Clone, PartialEq)]
pub struct SprinklerRecord {
    /// Node the sprinkler hangs on (1-based).
    pub node: i32,
    /// Internal id: `5001 + n` (0-based counter). It is written twice
    /// (columns 5–8 and 76–79); the reader ignores both and recomputes ids,
    /// so the two copies are modelled as one field and re-emitted at both
    /// positions.
    pub internal_id: i32,
    /// Sprinkler number (`S%3i`).
    pub nummer: i32,
    /// Design flow [l/min], **negative** as written by the CAD (the reader
    /// normalises it to `−K·√p`).
    pub flow_l_min: f64,
    /// K factor [l/(min·√bar)].
    pub k_factor: f64,
    /// Mindestdruck (minimum pressure) [bar].
    pub mindestdruck_bar: f64,
    /// Lechler nozzle flag (`1.0`/`0.0` written as `%4.0lf`).
    pub lechler: bool,
    /// DN of the sprinkler supply pipe (dNWertZuleitung) [mm].
    pub dn_zuleitung: i32,
    /// Curve name (Bezeichnung), free text from column 81 to the end of the
    /// line. The reader reads only 20 characters; this reader keeps the whole
    /// remainder so a rewrite is byte-exact.
    pub curve_name: String,
}

/// One record line of `Sprink.dat`.
#[derive(Debug, Clone, PartialEq)]
pub enum Record {
    /// `P` record at column 10 (pipe).
    Pipe(PipeRecord),
    /// `S` record at column 10 (sprinkler).
    Sprinkler(SprinklerRecord),
}

impl Record {
    /// The pipe payload, if this is a pipe record.
    pub fn pipe(&self) -> Option<&PipeRecord> {
        match self {
            Record::Pipe(p) => Some(p),
            Record::Sprinkler(_) => None,
        }
    }

    /// The sprinkler payload, if this is a sprinkler record.
    pub fn sprinkler(&self) -> Option<&SprinklerRecord> {
        match self {
            Record::Pipe(_) => None,
            Record::Sprinkler(s) => Some(s),
        }
    }
}

/// A parsed `Sprink.dat` file.
#[derive(Debug, Clone, PartialEq)]
pub struct SprinkDat {
    /// Which writer generation produced the file (controls the record tails).
    pub variant: SprinkVariant,
    /// The text after `Version=` (e.g. `"2.01"`). Use
    /// [`SprinkDat::version_x100`] for the `floor(atof·100 + 0.001)`
    /// interpretation.
    pub version: String,
    /// The 15 project strings of lines 2–16.
    pub project: ProjectStrings,
    /// Line 17.
    pub line17: Line17,
    /// Lines 18–26, the nine Regelschutz rows.
    pub regelschutz: RegelschutzRows,
    /// Line 27.
    pub line27: Line27,
    /// Line 28, the key-node line.
    pub key_node: KeyNode,
    /// Line 29 — verbatim first line of `pumpeakt.dat` (the CAD's
    /// `gitterDefinition`). **Free-form**: the reader parses it as 10
    /// fixed-width fields (3×`%10.2f`, 2×`%5i`, 3×`%10.2f`, 2×`%5i`) but the
    /// CAD writer emits it with `fwprintf` *as the format string*, so its
    /// content is whatever `pumpeakt.dat` held; an empty line is legal and
    /// common in the known files.
    pub gitter_line: String,
    /// The record section (file order: pipes first, then sprinklers, as the
    /// writers emit them; the reader accepts any order).
    pub records: Vec<Record>,
    /// Non-fatal diagnostics collected while parsing: numeric fields whose
    /// text was not a number and therefore got `atof`'s `0` (compatible, but
    /// suspicious). The importer turns these into
    /// [`ImportReport`](crate::import::report::ImportReport) notes.
    pub field_diagnostics: Vec<String>,
}

impl SprinkDat {
    /// Reads `Sprink.dat` from raw file bytes.
    ///
    /// Only the `Version ≥ 2.00` header layout is supported; a legacy
    /// `Version ≤ 1.99` file (whose sub-parsers are not fully mapped) is
    /// rejected with [`DatError::Malformed`].
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let text = decode_text(bytes);
        let lines = split_lines(&text);
        if lines.len() < 32 {
            return Err(DatError::Truncated("Sprink.dat header (32 lines)"));
        }

        let version = lines[0]
            .strip_prefix("Version=")
            .map(|v| v.to_string())
            .ok_or_else(|| {
                malformed(
                    1,
                    "Sprink.dat version line",
                    format!("expected `Version=x.xx`, found {:?}", lines[0]),
                )
            })?;

        let project = ProjectStrings::from_slice(string_array(&lines, 1));
        let line17 = parse_line17(lines[16], 17)?;
        let regelschutz = parse_regelschutz(&lines[17..26])?;
        let line27 = parse_line27(lines[26], 27)?;
        let key_node = parse_key_node(lines[27], 28)?;
        let gitter_line = lines[28].to_string();
        // Lines 30–32 are the three empty lines the writer always emits; they
        // carry no data and are re-created on write.

        let variant = if lines[27].trim_end().chars().count() >= 40 {
            SprinkVariant::V523
        } else {
            SprinkVariant::V2009
        };

        let mut records = Vec::new();
        let mut field_diagnostics = Vec::new();
        for (index, line) in lines.iter().enumerate().skip(32) {
            if line.trim_end().is_empty() {
                // The reader stops the record section at the first blank line.
                break;
            }
            let line_no = index + 1;
            let chars: Vec<char> = line.chars().collect();
            records.push(parse_record_reporting(
                &chars,
                line_no,
                Some(variant),
                &mut field_diagnostics,
            )?);
        }

        Ok(Self {
            variant,
            version,
            project,
            line17,
            regelschutz,
            line27,
            key_node,
            gitter_line,
            records,
            field_diagnostics,
        })
    }

    /// Version number: `floor(atof(text) · 100 + 0.001)`, e.g. `"2.01"` →
    /// `201`.
    ///
    /// # Errors
    /// [`DatError::Malformed`] when the version text is not a finite number
    /// (the old `i32::MIN` sentinel made corrupt text look like an ancient
    /// file instead of failing).
    pub fn version_x100(&self) -> Result<i32> {
        let text = self.version.trim().replace(',', ".");
        let value: f64 = text.parse().map_err(|_| {
            malformed(
                1,
                "Sprink.dat version",
                format!("`Version={}` is not a number", self.version),
            )
        })?;
        if !value.is_finite() {
            return Err(malformed(
                1,
                "Sprink.dat version",
                format!("`Version={}` is not finite", self.version),
            ));
        }
        Ok((value * 100.0 + 0.001).floor() as i32)
    }

    /// All pipe records in file order.
    pub fn pipes(&self) -> impl Iterator<Item = &PipeRecord> {
        self.records.iter().filter_map(Record::pipe)
    }

    /// All sprinkler records in file order.
    pub fn sprinklers(&self) -> impl Iterator<Item = &SprinklerRecord> {
        self.records.iter().filter_map(Record::sprinkler)
    }

    /// Serialises back to file bytes (CRLF line endings).
    ///
    /// Uses [`Encoding::Cp850`]; see [`SprinkDat::to_bytes_with`] for the
    /// ANSI code page.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.to_bytes_with(Encoding::Cp850)
    }

    /// Serialises back to file bytes with an explicit code page for the free
    /// text fields (project strings, curve names, gitter line).
    pub fn to_bytes_with(&self, encoding: Encoding) -> Result<Vec<u8>> {
        let mut out = String::new();
        out.push_str("Version=");
        out.push_str(&self.version);
        out.push_str("\r\n");
        for value in self.project.as_slice() {
            out.push_str(value);
            out.push_str("\r\n");
        }
        out.push_str(&format_line17(&self.line17));
        out.push_str("\r\n");
        for row in self.regelschutz.in_file_order() {
            out.push_str(&row);
            out.push_str("\r\n");
        }
        out.push_str(&format_line27(&self.line27));
        out.push_str("\r\n");
        out.push_str(&format_key_node(&self.key_node, self.variant));
        out.push_str("\r\n");
        out.push_str(&self.gitter_line);
        out.push_str("\r\n");
        out.push_str("\r\n\r\n\r\n"); // lines 30–32
        for record in &self.records {
            out.push_str(&format_record(record, self.variant));
            out.push_str("\r\n");
        }
        encode_text(&out, encoding)
    }
}

/// Splits decoded text into lines, dropping the empty element a trailing
/// newline produces and stripping `\r` (text-mode line reading).
pub(crate) fn split_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
        .into_iter()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// Collects 15 consecutive lines into an owned array (missing lines become
/// empty strings, which is what a truncated header degrades to).
fn string_array(lines: &[&str], start: usize) -> [String; 15] {
    std::array::from_fn(|index| lines.get(start + index).copied().unwrap_or("").to_string())
}

fn parse_line17(line: &str, line_no: usize) -> Result<Line17> {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() < 35 {
        return Err(malformed(
            line_no,
            "Sprink.dat line 17",
            format!("expected 35 characters, found {}", chars.len()),
        ));
    }
    Ok(Line17 {
        rohr_nr_hydrant: read_int(&chars, 0, 5),
        sprinkler_nr_hydrant: read_int(&chars, 5, 5),
        nr_start_seite_tabelle: read_int(&chars, 10, 5),
        nr_start_seite_rohr_liste: read_int(&chars, 15, 5),
        pumpen_kennlinie: read_int(&chars, 20, 5),
        grenzwert_pumpen_kennlinie: read_double(&chars, 25, 10),
    })
}

fn format_line17(value: &Line17) -> String {
    format!(
        "{}{}{}{}{}{}",
        w_int(value.rohr_nr_hydrant, 5),
        w_int(value.sprinkler_nr_hydrant, 5),
        w_int(value.nr_start_seite_tabelle, 5),
        w_int(value.nr_start_seite_rohr_liste, 5),
        w_int(value.pumpen_kennlinie, 5),
        w_double(value.grenzwert_pumpen_kennlinie, 10, 3),
    )
}

fn read_double_row(line: &str) -> RegelschutzRow<f64> {
    let chars: Vec<char> = line.chars().collect();
    RegelschutzRow::new([
        read_double(&chars, 0, 10),
        read_double(&chars, 10, 10),
        read_double(&chars, 20, 10),
        read_double(&chars, 30, 10),
        read_double(&chars, 40, 10),
    ])
}

fn read_int_row(line: &str) -> RegelschutzRow<i32> {
    let chars: Vec<char> = line.chars().collect();
    RegelschutzRow::new([
        read_int(&chars, 0, 5),
        read_int(&chars, 5, 5),
        read_int(&chars, 10, 5),
        read_int(&chars, 15, 5),
        read_int(&chars, 20, 5),
    ])
}

fn format_double_row(row: &RegelschutzRow<f64>) -> String {
    row.as_array()
        .iter()
        .map(|v| w_double(*v, 10, 3))
        .collect::<String>()
}

fn format_int_row(row: &RegelschutzRow<i32>) -> String {
    row.as_array()
        .iter()
        .map(|v| w_int(*v, 5))
        .collect::<String>()
}

fn parse_regelschutz(lines: &[&str]) -> Result<RegelschutzRows> {
    if lines.len() < 9 {
        return Err(DatError::Truncated("Sprink.dat Regelschutz rows (18–26)"));
    }
    Ok(RegelschutzRows {
        lagerhoehen_m: read_double_row(lines[0]),
        wasser_beaufschlagung_l_min_m2: read_double_row(lines[1]),
        wirkflaeche_m2: read_double_row(lines[2]),
        max_schutzflaeche_m2: read_double_row(lines[3]),
        anz_sprinkler_in_wirkflaeche: read_int_row(lines[4]),
        anz_zusaetzlicher_sprinkler: read_int_row(lines[5]),
        anz_sprinkler_hydrant_berechnung: read_int_row(lines[6]),
        anz_geschlossener_ebenen: read_int_row(lines[7]),
        max_sprinkler_abstand_m: read_double_row(lines[8]),
    })
}

fn parse_line27(line: &str, line_no: usize) -> Result<Line27> {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() < 50 {
        return Err(malformed(
            line_no,
            "Sprink.dat line 27",
            format!("expected 50 characters, found {}", chars.len()),
        ));
    }
    Ok(Line27 {
        anlagenart: read_int(&chars, 0, 5),
        conversion_table_id: read_int(&chars, 5, 5),
        legacy_field3: read_int(&chars, 10, 5),
        wirkflaeche: read_int(&chars, 15, 5),
        nr_wirkflaeche: read_int(&chars, 20, 5),
        schaum_loesch_anlage: read_int(&chars, 25, 5),
        fluid_dichte: read_double(&chars, 30, 10),
        viskositaet: read_double(&chars, 40, 10),
        // The later revision adds the premix id at column 50; a 50-column
        // line ends after the viscosity column.
        premix_id: (chars.len() >= 55).then(|| read_int(&chars, 50, 5)),
    })
}

fn format_line27(value: &Line27) -> String {
    let mut out = format!(
        "{}{}{}{}{}{}{}{}",
        w_int(value.anlagenart, 5),
        w_int(value.conversion_table_id, 5),
        w_int(value.legacy_field3, 5),
        w_int(value.wirkflaeche, 5),
        w_int(value.nr_wirkflaeche, 5),
        w_int(value.schaum_loesch_anlage, 5),
        w_double(value.fluid_dichte, 10, 3),
        w_double(value.viskositaet, 10, 3),
    );
    if let Some(premix_id) = value.premix_id {
        out.push_str(&w_int(premix_id, 5));
    }
    out
}

fn parse_key_node(line: &str, line_no: usize) -> Result<KeyNode> {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() < 30 {
        return Err(malformed(
            line_no,
            "Sprink.dat key-node line",
            format!("expected at least 30 characters, found {}", chars.len()),
        ));
    }
    let width = line.trim_end().chars().count();
    Ok(KeyNode {
        feeding_point: read_int(&chars, 0, 5),
        berechnungsart_plus1: read_int(&chars, 5, 5),
        key_node_index: Some(read_int(&chars, 10, 5)),
        pump_pressure_bar: read_double(&chars, 15, 10),
        sprinkler_fliesszeit_id: read_int(&chars, 25, 5),
        // The older writer stops after field 5; the length-guarded reads then
        // see 0 for fields 6 and 7.
        valve_or_nearest_pipe: (width >= 35).then(|| read_int(&chars, 30, 5)),
        mode_flag: (width >= 40).then(|| read_int(&chars, 35, 5)),
    })
}

fn format_key_node(value: &KeyNode, variant: SprinkVariant) -> String {
    let mut out = format!(
        "{}{}{}{}{}",
        w_int(value.feeding_point, 5),
        w_int(value.berechnungsart_plus1, 5),
        w_int(value.key_node_index.unwrap_or(0), 5),
        w_double(value.pump_pressure_bar, 10, 3),
        w_int(value.sprinkler_fliesszeit_id, 5),
    );
    if variant == SprinkVariant::V523 {
        out.push_str(&w_int(value.valve_or_nearest_pipe.unwrap_or(0), 5));
        // The writer emits the constant 2 here.
        out.push_str(&w_int(value.mode_flag.unwrap_or(2), 5));
    }
    out
}

/// Classifies a pipe line by its type letter at column 77 and its tail.
pub(crate) fn classify_pipe(line: &[char], variant: Option<SprinkVariant>) -> Option<PipeKind> {
    let letter = if line.len() > 77 { line[77] } else { ' ' };
    match letter {
        'R' | 'r' => {
            // Format B carries a `*` in its tail; format A does not. In a
            // newer file an input format-B record is exactly 93 characters
            // long (no tail), while every format A record has the 103-char
            // tail.
            let tail_star = line.len() > 93 && line[93..].contains(&'*');
            let short = line.len() <= 93;
            Some(
                if tail_star || (short && variant == Some(SprinkVariant::V523)) {
                    PipeKind::SupplyStub
                } else {
                    PipeKind::Branch
                },
            )
        }
        ' ' | '\0' => Some(PipeKind::Stub),
        other => RegularRole::from_letter(other).map(PipeKind::Regular),
    }
}

/// Parses one pipe line using the column table.
#[cfg(test)]
pub(crate) fn parse_pipe(
    line: &[char],
    line_no: usize,
    variant: Option<SprinkVariant>,
) -> Result<PipeRecord> {
    let mut diagnostics = Vec::new();
    parse_pipe_reporting(line, line_no, variant, &mut diagnostics)
}

/// [`parse_pipe`] with a diagnostics sink for non-numeric numeric fields.
fn parse_pipe_reporting(
    line: &[char],
    line_no: usize,
    variant: Option<SprinkVariant>,
    diagnostics: &mut Vec<String>,
) -> Result<PipeRecord> {
    let number = |off: usize, width: usize, field: &str, sink: &mut Vec<String>| -> f64 {
        let (value, ok) = read_double_checked(line, off, width);
        if !ok {
            sink.push(format!(
                "line {line_no}: pipe field `{field}` at columns {off}..{} is not numeric \
                 (a non-numeric field reads as 0)",
                off + width
            ));
        }
        value
    };
    let kind = classify_pipe(line, variant).ok_or_else(|| {
        malformed(
            line_no,
            "Sprink.dat pipe record",
            format!(
                "unknown type letter {:?} at column 77",
                line.get(77).copied().unwrap_or(' ')
            ),
        )
    })?;
    let water = match kind {
        // Formats A/B have 24 literal spaces at columns 12–35 (no water field).
        PipeKind::Branch | PipeKind::SupplyStub => None,
        PipeKind::Regular(_) | PipeKind::Stub => {
            let (water, ok) = read_water_checked(line);
            if !ok {
                diagnostics.push(format!(
                    "line {line_no}: pipe field `water_l_min` at columns 16..24 is not numeric \
                     (a non-numeric field reads as 0)"
                ));
            }
            water
        }
    };
    Ok(PipeRecord {
        start_node: read_int(line, 0, 4),
        end_node: read_int(line, 5, 4),
        water_l_min: water,
        c_value: number(36, 7, "c_value", diagnostics),
        z_end_m: number(43, 8, "z_end_m", diagnostics),
        fitting_packed1: i64::from(read_int(line, 52, 6)),
        fitting_packed2: i64::from(read_int(line, 58, 6)),
        dn: read_int(line, 64, 3),
        sprinkler_marker: line.len() > 68 && line[68] == '*',
        len3d_m: number(69, 8, "len3d_m", diagnostics),
        kind,
        nummer: read_int(line, 78, 4),
        unter_nummer: read_int(line, 82, 2),
        total_len_m: if matches!(kind, PipeKind::Stub) {
            0.0
        } else {
            number(84, 9, "total_len_m", diagnostics)
        },
        fitting_type_id: if matches!(kind, PipeKind::Regular(_)) && line.len() > 93 {
            read_int(line, 93, 5)
        } else {
            0
        },
    })
}

/// Parses one sprinkler line (format E).
#[cfg(test)]
pub(crate) fn parse_sprinkler(line: &[char], line_no: usize) -> Result<SprinklerRecord> {
    let mut diagnostics = Vec::new();
    parse_sprinkler_reporting(line, line_no, &mut diagnostics)
}

/// [`parse_sprinkler`] with a diagnostics sink for non-numeric numeric
/// fields.
fn parse_sprinkler_reporting(
    line: &[char],
    line_no: usize,
    diagnostics: &mut Vec<String>,
) -> Result<SprinklerRecord> {
    if line.len() < 48 {
        return Err(malformed(
            line_no,
            "Sprink.dat sprinkler record",
            format!("expected at least 48 characters, found {}", line.len()),
        ));
    }
    let number = |off: usize, width: usize, field: &str, sink: &mut Vec<String>| -> f64 {
        let (value, ok) = read_double_checked(line, off, width);
        if !ok {
            sink.push(format!(
                "line {line_no}: sprinkler field `{field}` at columns {off}..{} is not numeric \
                 (a non-numeric field reads as 0)",
                off + width
            ));
        }
        value
    };
    let curve_name = if line.len() > 81 {
        line[81..].iter().collect()
    } else {
        String::new()
    };
    Ok(SprinklerRecord {
        node: read_int(line, 0, 4),
        internal_id: read_int(line, 5, 4),
        nummer: read_int(line, 11, 3),
        flow_l_min: number(16, 8, "flow_l_min", diagnostics),
        k_factor: number(25, 7, "k_factor", diagnostics),
        mindestdruck_bar: number(33, 6, "mindestdruck_bar", diagnostics),
        lechler: number(39, 4, "lechler", diagnostics) != 0.0,
        dn_zuleitung: read_int(line, 44, 3),
        curve_name,
    })
}

/// Parses one record line (`P` or `S` at column 10).
pub(crate) fn parse_record(
    line: &[char],
    line_no: usize,
    variant: Option<SprinkVariant>,
) -> Result<Record> {
    let mut diagnostics = Vec::new();
    parse_record_reporting(line, line_no, variant, &mut diagnostics)
}

/// [`parse_record`] with a diagnostics sink.
fn parse_record_reporting(
    line: &[char],
    line_no: usize,
    variant: Option<SprinkVariant>,
    diagnostics: &mut Vec<String>,
) -> Result<Record> {
    let marker = line.get(10).copied();
    match marker {
        Some('P') => Ok(Record::Pipe(parse_pipe_reporting(
            line,
            line_no,
            variant,
            diagnostics,
        )?)),
        Some('S') => Ok(Record::Sprinkler(parse_sprinkler_reporting(
            line,
            line_no,
            diagnostics,
        )?)),
        other => Err(malformed(
            line_no,
            "Sprink.dat record",
            format!(
                "expected `P` or `S` at column 10, found {:?}",
                other
                    .map(String::from)
                    .unwrap_or_else(|| "<line too short>".into())
            ),
        )),
    }
}

/// Serialises one record line (no line terminator).
pub(crate) fn format_record(record: &Record, variant: SprinkVariant) -> String {
    match record {
        Record::Pipe(pipe) => format_pipe(pipe, variant),
        Record::Sprinkler(sprinkler) => format_sprinkler(sprinkler),
    }
}

/// DN field: `%3i` followed by a literal space (columns 64–67).
///
/// **Both** the known files *and* the newer writer's own re-serialisation
/// (`SPRINK.NEU`) print ` 32 ` / `125 ` / `  0 ` — right-aligned in three
/// columns with a trailing space. `atoi(Mid(64,4))` reads either shape, so the
/// observed one is reproduced. A DN ≥ 1000 would overflow the three columns
/// exactly as it does in the writer.
fn format_dn(dn: i32) -> String {
    format!("{} ", w_int(dn, 3))
}

pub(crate) fn format_pipe(record: &PipeRecord, variant: SprinkVariant) -> String {
    let mut out = String::with_capacity(110);
    out.push_str(&w_int(record.start_node, 4));
    out.push(' ');
    out.push_str(&w_int(record.end_node, 4));
    out.push_str(" P1");
    match record.kind {
        PipeKind::Branch | PipeKind::SupplyStub => {
            // Format A/B: 24 literal spaces (there is no water field).
            out.push_str("                        ");
        }
        PipeKind::Regular(_) | PipeKind::Stub => {
            out.push_str("     "); // columns 12–16
            out.push_str(&w_water(record.water_l_min)); // columns 17–23
            out.push_str("            "); // columns 24–35
        }
    }
    out.push_str(&w_double(record.c_value, 7, 2));
    out.push_str(&w_double(record.z_end_m, 8, 3));
    out.push(' ');
    out.push_str(&w_int(record.fitting_packed1 as i32, 6));
    out.push_str(&w_int(record.fitting_packed2 as i32, 6));
    out.push_str(&format_dn(record.dn));
    out.push(if record.sprinkler_marker { '*' } else { ' ' });
    out.push_str(&w_double(record.len3d_m, 8, 3));
    out.push(record.kind.letter());
    out.push_str(&w_int(record.nummer, 4));
    out.push_str(&w_int(record.unter_nummer, 2));
    if !matches!(record.kind, PipeKind::Stub) {
        out.push_str(&w_double(record.total_len_m, 9, 3));
        if let PipeKind::Regular(_) = record.kind {
            out.push_str(&w_int(record.fitting_type_id, 5));
        }
        if variant == SprinkVariant::V523 {
            // Format A: 9 literal spaces + `%s` (" "); format C: `" "` + `%s`;
            // format B has no tail at all (12 conversions, ends at column 92).
            out.push_str(match record.kind {
                PipeKind::Regular(_) => "  ",
                PipeKind::Branch => "          ",
                _ => "",
            });
        }
    }
    out
}

pub(crate) fn format_sprinkler(record: &SprinklerRecord) -> String {
    let mut out = String::with_capacity(96);
    out.push_str(&w_int(record.node, 4));
    out.push(' ');
    out.push_str(&w_int(record.internal_id, 4));
    out.push_str(" S");
    out.push_str(&w_int(record.nummer, 3));
    out.push_str("  ");
    out.push_str(&w_double(record.flow_l_min, 8, 1));
    out.push(' ');
    out.push_str(&w_double(record.k_factor, 7, 2));
    out.push(' ');
    out.push_str(&w_double(record.mindestdruck_bar, 6, 3));
    out.push_str(&w_double(if record.lechler { 1.0 } else { 0.0 }, 4, 0));
    out.push(' ');
    out.push_str(&format_dn(record.dn_zuleitung));
    out.push_str("                            "); // 28 spaces, columns 48–75
    out.push_str(&w_int(record.internal_id, 4));
    out.push(' ');
    out.push_str(&record.curve_name);
    out
}
