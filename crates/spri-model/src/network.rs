//! The network graph (Netz): nodes, pipes, emitters, pumps, supplies, valves.
//!
//! Storage is [`BTreeMap`] keyed by the stable id, so iteration order is
//! deterministic (sorted by UUID) — required for reproducible results and
//! snapshots.

use crate::ids::{DesignAreaId, EmitterId, NodeId, PipeId, PumpId, SupplyId, ValveId};
use crate::units::{Flow, KFactor, Length, Pressure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// Roles (Rohrtypen) — code map: R→2, F→3, V→4, H→5, Z→6, S→0
// ---------------------------------------------------------------------------

/// Pipe role (Rohrtyp) — the domain vocabulary kept as an enum
/// (German + English).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PipeRole {
    /// Branch line (Strangrohr), legacy letter `R`, code 2.
    Strangrohr,
    /// Distribution main (Verteilerleitung), legacy letter `V`, code 4.
    Verteilerleitung,
    /// Main distribution pipe (Hauptverteilerleitung), legacy letter `H`, code 5.
    Hauptverteilerleitung,
    /// Drop / riser pipe (Fall- und Steigrohr), legacy letter `F`, code 3.
    FallSteigrohr,
    /// Supply pipe (Zuleitung), legacy letter `Z`, code 6.
    Zuleitung,
    /// Any other legacy role letter (e.g. `S` sprinkler branch, `E` end,
    /// `X` external element, `U` unknown).
    Other(char),
}

impl PipeRole {
    /// The legacy key letter (Kennbuchstabe) for this role.
    ///
    /// R/F/V/H/Z; for [`PipeRole::Other`] the stored letter.
    pub fn legacy_letter(self) -> char {
        match self {
            PipeRole::Strangrohr => 'R',
            PipeRole::Verteilerleitung => 'V',
            PipeRole::Hauptverteilerleitung => 'H',
            PipeRole::FallSteigrohr => 'F',
            PipeRole::Zuleitung => 'Z',
            PipeRole::Other(c) => c,
        }
    }

    /// Role from a legacy key letter (case-insensitive).
    ///
    /// Unknown letters (including `S`, `E`, `X`, `U` and the space placeholder)
    /// become [`PipeRole::Other`] — one format maps `S`→0 (no role), another
    /// maps `S`→1; the letter is preserved either way.
    pub fn from_legacy_letter(letter: char) -> Self {
        match letter.to_ascii_uppercase() {
            'R' => PipeRole::Strangrohr,
            'V' => PipeRole::Verteilerleitung,
            'H' => PipeRole::Hauptverteilerleitung,
            'F' => PipeRole::FallSteigrohr,
            'Z' => PipeRole::Zuleitung,
            other => PipeRole::Other(other),
        }
    }

    /// The numeric role code used by the exchange files:
    /// R→2, F→3, V→4, H→5, Z→6, anything else → 0.
    pub fn legacy_code(self) -> i32 {
        match self {
            PipeRole::Strangrohr => 2,
            PipeRole::FallSteigrohr => 3,
            PipeRole::Verteilerleitung => 4,
            PipeRole::Hauptverteilerleitung => 5,
            PipeRole::Zuleitung => 6,
            PipeRole::Other(_) => 0,
        }
    }

    /// Role from a numeric role code (inverse of [`PipeRole::legacy_code`]).
    ///
    /// Codes 0 and unknown codes map to `Other(' ')`, matching the default
    /// "no role".
    pub fn from_legacy_code(code: i32) -> Self {
        match code {
            2 => PipeRole::Strangrohr,
            3 => PipeRole::FallSteigrohr,
            4 => PipeRole::Verteilerleitung,
            5 => PipeRole::Hauptverteilerleitung,
            6 => PipeRole::Zuleitung,
            _ => PipeRole::Other(' '),
        }
    }
}

/// Fitting kind (Einbau / Formstück) — the legacy fitting letters
/// `" BTWSKV"` (`O` is an additional extension letter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FittingKind {
    /// `B` — Bogen (90° elbow / bend).
    Bogen,
    /// 45° bend (Bogen 45°). NFPA 13 Table 28.2.3.1.1 has its own column;
    /// legacy `.SPR`/`AEQUIVAL` have none, so it uses a plugin-internal letter.
    Bogen45,
    /// `T` — T-Stück (tee).
    TStueck,
    /// `W` — Winkel (angle fitting); the `.SPR` slot semantics are open.
    Winkel,
    /// `S` — Schieber (gate valve).
    Schieber,
    /// `K` — Klappe (check / flap valve).
    Klappe,
    /// `V` — Ventil (valve).
    Ventil,
    /// `O` — Sonstiges (other), an extension fitting letter.
    Sonstiges,
    /// `R` — Reduzierstück (reducer/increaser) at a straight DN change.
    /// NFPA 13 28.2.4.8.1(10) exempts tapered reducers and the VdS table has
    /// no reducer row, so the catalog default equivalent length is 0.
    Reducer,
    /// An unrecognized letter, preserved verbatim (lossless import).
    Other(char),
}

impl FittingKind {
    /// The legacy fitting letter for this kind.
    pub fn legacy_letter(self) -> char {
        match self {
            FittingKind::Bogen => 'B',
            FittingKind::Bogen45 => '4',
            FittingKind::TStueck => 'T',
            FittingKind::Winkel => 'W',
            FittingKind::Schieber => 'S',
            FittingKind::Klappe => 'K',
            FittingKind::Ventil => 'V',
            FittingKind::Sonstiges => 'O',
            FittingKind::Reducer => 'R',
            FittingKind::Other(c) => c,
        }
    }

    /// Fitting kind from a legacy letter (case-insensitive).
    pub fn from_legacy_letter(letter: char) -> Self {
        match letter.to_ascii_uppercase() {
            'B' => FittingKind::Bogen,
            '4' => FittingKind::Bogen45,
            'T' => FittingKind::TStueck,
            'W' => FittingKind::Winkel,
            'S' => FittingKind::Schieber,
            'K' => FittingKind::Klappe,
            'V' => FittingKind::Ventil,
            'O' => FittingKind::Sonstiges,
            'R' => FittingKind::Reducer,
            other => FittingKind::Other(other),
        }
    }
}

/// User-defined fitting with a manual equivalent length (Sonderformstück).
///
/// Unlike [`FittingCount`] this carries its own length, so a fitting that is
/// not in AEQUIVAL/NFPA tables can be priced and appears by name in the
/// report and results window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomFitting {
    /// User-visible name (e.g. `SIHI valve DN50`).
    pub name: String,
    /// How many are installed on the pipe.
    pub count: u32,
    /// Equivalent length per fitting, metres.
    pub equivalent_length: Length,
}

impl CustomFitting {
    /// New custom fitting with a name, count and per-fitting equivalent length.
    pub fn new(name: impl Into<String>, count: u32, equivalent_length: Length) -> Self {
        Self {
            name: name.into(),
            count,
            equivalent_length,
        }
    }

    /// Total equivalent length contribution `count × length`, metres.
    pub fn total_length_m(&self) -> f64 {
        f64::from(self.count) * self.equivalent_length.m().max(0.0)
    }
}

/// Count of one fitting kind on a pipe (from legacy letters B/T/W/S/K/V).
/// Counts only — `.SPR` stores no per-fitting geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FittingCount {
    /// Which fitting (letter) is counted.
    pub kind: FittingKind,
    /// How many of them are installed on the pipe.
    pub count: u32,
}

impl FittingCount {
    /// New fitting count.
    pub fn new(kind: FittingKind, count: u32) -> Self {
        Self { kind, count }
    }
}

// ---------------------------------------------------------------------------
// Geometry provenance
// ---------------------------------------------------------------------------

/// Where an element's geometry came from.
///
/// `.SPR` holds no XY coordinates, so the importer synthesizes them; this flag
/// records which path produced the coordinates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GeometrySource {
    /// Coordinates were stored in the source file (e.g. native drawing objects).
    Stored,
    /// A deterministic shape rule generated the geometry; the payload names the
    /// rule (e.g. `vertical-offset`, `arm-over`).
    RuleGenerated(String),
    /// Geometry was synthesized (e.g. the zig-zag fallback for mains).
    /// Nothing is stored yet for a hand-built network
    /// until provenance is known.
    #[default]
    Synthesized,
}

// ---------------------------------------------------------------------------
// Elements
// ---------------------------------------------------------------------------

/// Junction node (Knoten).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    /// Stable id.
    pub id: NodeId,
    /// Presentation number/name (e.g. a node name from `.SPR`) — presentation
    /// only, regenerated or kept as the user prefers.
    pub number: String,
    /// Optional human label (Beschriftung) for display/reports.
    pub label: String,
    /// 3-D position `[x, y, z]` in meters; `None` when not yet laid out
    /// (`.SPR` import synthesizes XY).
    pub position: Option<[f64; 3]>,
    /// Elevation z in meters above the project datum (hydraulic height).
    pub elevation: Length,
    /// Floor reference (Geschoss), e.g. `ItFloor` name or a generated floor id.
    pub floor: Option<String>,
    /// Where this node's geometry came from.
    pub geometry_source: GeometrySource,
}

impl Node {
    /// New node with no position, zero elevation and `Synthesized` provenance.
    pub fn new(id: NodeId, number: impl Into<String>) -> Self {
        Self {
            id,
            number: number.into(),
            label: String::new(),
            position: None,
            elevation: Length::zero(),
            floor: None,
            geometry_source: GeometrySource::default(),
        }
    }
}

/// A pipe (Rohr) between two nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pipe {
    /// Stable id.
    pub id: PipeId,
    /// Presentation number (legacy pipe/segment number like `R1.2`).
    pub number: String,
    /// Sub-number within the branch (Unternummer), an integer segment index
    /// `1, 2, 3 …` within one pipe number (label `R12-1`), stored as text for
    /// legacy compatibility. Existing numeric text is canonicalised on load;
    /// other text is kept and reported by the check.
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        deserialize_with = "deserialize_sub_number"
    )]
    pub sub_number: String,
    /// Free-text remark (Bemerkungen), printed in the report's `Bemerkungen`
    /// column.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub remark: String,
    /// Optional human label.
    pub label: String,
    /// Start node.
    pub from: NodeId,
    /// End node.
    pub to: NodeId,
    /// Role (Strangrohr / Verteilerleitung / …).
    pub role: PipeRole,
    /// Nominal diameter DN in mm (nominal, not the hydraulic ID).
    pub nominal_dn: i32,
    /// Internal (hydraulic) diameter cache in meters, **derived** from the
    /// project table snapshot (`ProjectTables::pipe_inner_diameter_mm`) when
    /// loading/saving. It is deliberately not serialized: the snapshot is the
    /// one stored source. The solver and
    /// every report read the snapshot, not this field — except through
    /// [`Pipe::inner_diameter_override`], which is the *stored* per-element
    /// value a file carries.
    #[serde(default, skip_serializing)]
    pub inner_diameter: Length,
    /// Element-stored hydraulic diameter override in meters (`None` = the
    /// file stores none, the table decides).
    ///
    /// Set **only** where a file really stores a per-pipe diameter, or by the
    /// user in Properties. An import that fills the value from a table (a
    /// drawing that has only the DN) must leave this `None`: a fill is not
    /// element data. The calculation prefers the override over the series
    /// variant and the project table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inner_diameter_override: Option<Length>,
    /// Element-stored equivalent length of all fittings on the pipe
    /// (Äquivalentlänge der Einbauten) in meters, or `None` when the file
    /// stores none (the fitting counts are then priced from the table).
    ///
    /// The `.SPR` format stores it as
    /// (`laenge_gesamt − rohr_laenge − Sonderlänge`; on the corpus this
    /// remainder reproduces the stored run's hydraulic total length `d4` on
    /// every non-zero segment). A value stored **on an element always wins
    /// over the table**: when `Some`, the solver uses it
    /// instead of pricing [`Pipe::fittings`] from the equivalent-length table.
    ///
    /// The value is the run's **final** length: the C-factor correction
    /// (`k_C`) is already included, so the solver must not apply it again.
    ///
    /// **Rule while it is `Some`:** the value is the pipe's complete fitting
    /// loss. It already contains every priced count — including the `Ventil`
    /// (`valve_count`) and any `Reducer` — so the solver does not add a
    /// `Valve` element's equivalent length or `reducer_equivalent_length` on
    /// that pipe again, and the DAT exporter writes zero packed fitting counts
    /// with the override in the extra-length column.
    /// Custom fittings are not part of the stored total and stay additive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fittings_length_override: Option<Length>,
    /// Geometric pipe length in meters (without fitting equivalent lengths).
    pub length: Length,
    /// Fitting counts (Einbauten: B/T/W/S/K/V …).
    ///
    /// After [`crate::Pipe::manual_fittings`]'s source data has been gathered,
    /// this holds the **manual** counts from the pipe dialog/Properties plus
    /// the automatic counts derived from the drawn geometry. The
    /// automatic share is repeated in [`Pipe::derived_fittings`] so it can be
    /// shown read-only and removed again on the next gather.
    pub fittings: Vec<FittingCount>,
    /// Automatic fittings derived from the drawn geometry (Formstücke aus der
    /// Geometrie), separate from the manual dialog counts.
    ///
    /// Empty when [`Pipe::automatic_fittings`] is `false`; informational for
    /// the Properties/report rows, the solver uses the merged
    /// [`Pipe::fittings`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub derived_fittings: Vec<FittingCount>,
    /// Whether bends/tees/crosses are derived automatically for this pipe
    /// (Formstücke automatisch, default on).
    ///
    /// `false` means the calculation uses only the manual
    /// [`Pipe::fittings`]; legacy project records without the key stay on.
    #[serde(
        default = "default_automatic_fittings",
        skip_serializing_if = "is_true"
    )]
    pub automatic_fittings: bool,
    /// Extra equivalent length in meters (Sonderlänge), added on top of the
    /// catalog equivalent lengths.
    pub extra_equivalent_length: Length,
    /// User-defined fittings with manual equivalent lengths,
    /// summed into the pipe's equivalent length and shown by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_fittings: Vec<CustomFitting>,
    /// Equivalent length per reducer on this pipe, metres.
    /// `0` = use the project default
    /// ([`crate::project::ProjectHeader::reducer_equivalent_length_m`]).
    #[serde(default)]
    pub reducer_equivalent_length: Length,
    /// Hazen-Williams C-factor override; `None` = use project default.
    pub c_factor: Option<f64>,
    /// Absolute roughness ε in meters (Darcy-Weisbach) override;
    /// `None` = use catalog/project default.
    pub roughness: Option<Length>,
    /// Material/series catalog reference (e.g. `AEQUIVAL` table id or catalog
    /// series name) — a string id, resolved by `spri-catalog`.
    pub material: Option<String>,
    /// Creation order of the source element, ascending (legacy: the DWG
    /// handle order the import walks).
    ///
    /// The calculation stores the two pipe ends of a node in object
    /// creation order; the fitting rule prices the first entry, so the
    /// derivation needs that
    /// order. `0` when the source has no recorded order (new drawings).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub source_order: u64,
    /// Flow stored in the drawing by the last calculation
    /// (`ergebnisWasser`, l/min, sign = flow along the drawn direction).
    ///
    /// **Import diagnostic only.** The calculation reads this
    /// field because it writes the current
    /// run's result there; an imported drawing only carries the *last* run's
    /// value, so our solver must not orient tees from it.
    /// The fitting derivation uses the solved flow directions.
    /// `0` = not calculated yet.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub stored_flow_l_min: f64,
    /// Where this pipe's geometry came from.
    pub geometry_source: GeometrySource,
}

impl Pipe {
    /// New pipe with `Synthesized` provenance and no fittings.
    pub fn new(
        id: PipeId,
        number: impl Into<String>,
        from: NodeId,
        to: NodeId,
        role: PipeRole,
    ) -> Self {
        Self {
            id,
            number: number.into(),
            sub_number: String::new(),
            remark: String::new(),
            label: String::new(),
            from,
            to,
            role,
            nominal_dn: 0,
            inner_diameter: Length::zero(),
            inner_diameter_override: None,
            fittings_length_override: None,
            length: Length::zero(),
            fittings: Vec::new(),
            derived_fittings: Vec::new(),
            automatic_fittings: default_automatic_fittings(),
            extra_equivalent_length: Length::zero(),
            custom_fittings: Vec::new(),
            reducer_equivalent_length: Length::zero(),
            c_factor: None,
            roughness: None,
            material: None,
            source_order: 0,
            stored_flow_l_min: 0.0,
            geometry_source: GeometrySource::default(),
        }
    }

    /// Manual fitting counts only: [`Pipe::fittings`] minus the automatic
    /// share repeated in [`Pipe::derived_fittings`].
    ///
    /// Used by the Properties/report writers so an automatic result is never
    /// fed back into the pipe dialog or the stamp as a manual count.
    /// Kinds are returned in `FittingKind` order; zero counts are omitted.
    pub fn manual_fittings(&self) -> Vec<FittingCount> {
        let mut totals: BTreeMap<FittingKind, u32> = BTreeMap::new();
        for fitting in &self.fittings {
            if fitting.count > 0 {
                *totals.entry(fitting.kind).or_default() += fitting.count;
            }
        }
        for fitting in &self.derived_fittings {
            if let Some(total) = totals.get_mut(&fitting.kind) {
                *total = total.saturating_sub(fitting.count);
            }
        }
        totals
            .into_iter()
            .filter(|(_, count)| *count > 0)
            .map(|(kind, count)| FittingCount::new(kind, count))
            .collect()
    }

    /// The sub-number as an integer segment index (`1, 2, 3 …`), or `None`
    /// when it is empty, `0` or non-numeric text.
    pub fn sub_number_index(&self) -> Option<u32> {
        self.sub_number
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|index| *index > 0)
    }

    /// Sets the sub-number to the integer segment index `index` (1-based).
    pub fn set_sub_number_index(&mut self, index: u32) {
        self.sub_number = index.to_string();
    }
}

/// Canonicalises a stored sub-number: an integer parses to its decimal form
/// (legacy free text like `" 02 "` migrates to `"2"`); other text is kept
/// verbatim so the check can report it.
pub fn normalise_sub_number(text: &str) -> String {
    let trimmed = text.trim();
    match trimmed.parse::<u32>() {
        Ok(index) => index.to_string(),
        Err(_) => text.to_string(),
    }
}

/// Serde loader for [`Pipe::sub_number`] that migrates numeric legacy text.
fn deserialize_sub_number<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let text = String::deserialize(deserializer)?;
    Ok(normalise_sub_number(&text))
}

/// One duplicate `(number, sub_number)` group of pipes (check warning).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicatePipeSubNumber {
    /// Pipe number shared by the group (`Nummer`).
    pub number: String,
    /// Duplicate sub-number (`Unternummer`), as stored.
    pub sub_number: String,
    /// Pipes carrying the duplicate label, in id order.
    pub pipes: Vec<PipeId>,
}

impl Network {
    /// Pipes with more than one occurrence of the same `(number, sub_number)`
    /// pair.
    ///
    /// Groups are keyed by the trimmed number and sub-number; empty numbers or
    /// sub-numbers are ignored (they are auto-numbered, not labels).
    pub fn duplicate_pipe_sub_numbers(&self) -> Vec<DuplicatePipeSubNumber> {
        let mut groups: BTreeMap<(String, String), Vec<PipeId>> = BTreeMap::new();
        for (id, pipe) in &self.pipes {
            let number = pipe.number.trim();
            let sub_number = normalise_sub_number(pipe.sub_number.trim());
            if number.is_empty() || sub_number.is_empty() {
                continue;
            }
            groups
                .entry((number.to_string(), sub_number))
                .or_default()
                .push(*id);
        }
        groups
            .into_iter()
            .filter(|(_, pipes)| pipes.len() > 1)
            .map(|((number, sub_number), pipes)| DuplicatePipeSubNumber {
                number,
                sub_number,
                pipes,
            })
            .collect()
    }

    /// Pipes whose sub-number is non-empty but not an integer segment index
    /// (`1, 2, 3 …`). They are kept as text and reported by the check.
    pub fn non_integer_pipe_sub_numbers(&self) -> Vec<(PipeId, String, String)> {
        let mut found: Vec<(PipeId, String, String)> = self
            .pipes
            .iter()
            .filter(|(_, pipe)| {
                !pipe.sub_number.trim().is_empty() && pipe.sub_number_index().is_none()
            })
            .map(|(id, pipe)| (*id, pipe.number.clone(), pipe.sub_number.clone()))
            .collect();
        found.sort_by_key(|entry| entry.0);
        found
    }
}

/// Serde default for [`Pipe::automatic_fittings`]: drawings created before
/// the automatic-fittings feature (no key) use automatic fittings.
fn default_automatic_fittings() -> bool {
    true
}

/// Serde skip helper: `true` is the default and is not serialized, so old
/// project records stay byte-compatible.
fn is_true(value: &bool) -> bool {
    *value
}

/// Serde skip helper: `0` means "no recorded order" and is not serialized.
fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

/// Serde skip helper: an uncalculated pipe (`0`) emits no field.
fn is_zero_f64(value: &f64) -> bool {
    *value == 0.0
}

/// Serde skip helper: keep `false` out of stored records (old files and
/// drawings have no flag; `false` is the fixed-demand default).
fn is_false(value: &bool) -> bool {
    !*value
}

/// Emitter kind (Emitter-Art): what discharges water at a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EmitterKind {
    /// Sprinkler (Sprinkler) — `.SPR` kind-1 refs.
    Sprinkler,
    /// Nozzle (Düse), e.g. Lechler with exponent 0.4.
    Nozzle,
    /// Hydrant (Hydrant) — XML `<Hydrant>` element.
    Hydrant,
    /// External element (Externes Element, `E0`/`X`).
    External,
}

/// A sprinkler's short, undrawn connection pipe (Anschlussrohr / Arm-over).
///
/// A sprinkler is normally fed through a short arm-over pipe that is not drawn
/// as a separate `LINE`. Its pressure loss is modelled as an equivalent length
/// ([`EmitterConnection::equivalent_length_m`]) of a pipe with
/// [`EmitterConnection::nominal_dn`], in series between the drawn tee node and
/// the sprinkler head. `None` on [`Emitter::connection`] means "sprinkler at
/// the tee" (no extra loss).
///
/// A **zero** equivalent length is not "no connection": the undrawn
/// connection is a zero-length pipe element and the solver auto-fills
/// `L = 2.54e-06·D^2.17`, which reproduces the
/// printed hydrant head drop.
/// `CompatProfile::emitter_connection_is_pipe` decides whether the active
/// profile applies that rule or keeps the emitter on its node (the exact
/// profile).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmitterConnection {
    /// Equivalent length of the arm-over pipe in metres (Äquivalentlänge).
    ///
    /// Finite and ≥ 0. A zero length is a real zero-length connection: the
    /// historical profile auto-fills the pipe, the production/exact profile
    /// keeps it on the emitter without loss. The
    /// connection is absent only when [`Emitter::connection`] is `None`.
    pub equivalent_length_m: f64,
    /// Nominal diameter DN of the arm-over pipe in millimetres.
    ///
    /// Resolved to an inner diameter through the catalog like a drawn pipe.
    pub nominal_dn: u32,
    /// Hazen–Williams C-factor override for the arm-over pipe; `None` = the
    /// project default (`ProjectHeader::c_value_default`).
    pub c_factor: Option<f64>,
    /// Static head of the connection in metres, **positive = the sprinkler
    /// head sits above the tee** (Höhe des Anschlussrohrs).
    ///
    /// The legacy run stores the connection's static head `d5` in bar
    /// (`Berechnung` sprinkler row; `p_head = p_tee − d5 − d7`). Importers
    /// convert it with the run's density (`d5 / k_s`); the calculation places
    /// the virtual head node at `tee_z + height_m`, so the static term is
    /// exactly `d5`. `0` = the head shares the tee's elevation (old records).
    #[serde(default)]
    pub height_m: f64,
    /// Elbows in the arm-over (Bögen im Anschlussrohr), priced with the project's equivalent
    /// length of a 90° elbow for [`EmitterConnection::nominal_dn`].
    #[serde(default)]
    pub elbow_count: u32,
    /// Pipe standard (series id) of the arm-over; `None` = the project's default table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
}

/// Emitter (sprinkler, nozzle, hydrant or external element) attached to a node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Emitter {
    /// Stable id.
    pub id: EmitterId,
    /// Presentation number (legacy `S1`, `X2`, …).
    pub number: String,
    /// Optional human label (e.g. `Sprinkler S1 Produktion`).
    pub label: String,
    /// What kind of emitter this is.
    pub kind: EmitterKind,
    /// Node the emitter is attached to.
    pub node: NodeId,
    /// Discharge coefficient K **including its exponent n** (Q = K·pⁿ) — see
    /// [`KFactor`]. Default: K = 80 l/min·bar⁰·⁵,
    /// n = 0.5; 0.4 for Lechler
    /// nozzles. Stored in SI (m³/s per Paⁿ), so the legacy unit system
    /// (metric l/min·barⁿ vs NFPA gpm·psiⁿ) is a conversion at the boundary,
    /// not a stored choice.
    pub k_factor: KFactor,
    /// Minimum operating pressure (Mindestdruck) in Pa.
    ///
    /// **Policy, not data:** `None` means "use the design standard's default",
    /// which `spri-design` resolves when it knows the standard (VdS 0.5 bar is
    /// only a historical-file value, not a model default). Importers that read an
    /// explicit value from an input file (`mindestdruck`) store it here; files
    /// without it stay `None`.
    pub min_pressure: Option<Pressure>,
    /// Minimum flow in m³/s (design requirement, if any).
    pub min_flow: Flow,
    /// Coverage/protection area (Schutzfläche) per emitter in m².
    pub coverage_area_m2: Option<f64>,
    /// Discharge density (Wasserbeaufschlagung) of this emitter in mm/min.
    ///
    /// `None` = inherit: use the emitter's design-area density, else the
    /// project header density. The per-emitter value is used directly for the
    /// required flow `max(coverage · density, √p_min · K)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density_mm_min: Option<f64>,
    /// Membership in a design area (Wirkfläche), if assigned.
    pub design_area: Option<DesignAreaId>,
    /// Catalog reference (sprinkler type name/model), resolved by `spri-catalog`.
    pub catalog_ref: Option<String>,
    /// Sprinkler type name as stored in `.SPR` (`Sprinkler` stream) or the
    /// description/remark field, if present.
    pub type_name: Option<String>,
    /// Optional undrawn arm-over connection (Anschlussrohr) between the node
    /// and the sprinkler head; `None` = the emitter sits on the node.
    #[serde(default)]
    pub connection: Option<EmitterConnection>,
    /// A hydrant/external element whose source has **no prescribed flow** and
    /// which is therefore solved by its K-law (`q = K·pⁿ`): the `ExtElem`
    /// group stores K and `Mindestdruck` but no `Durchflussmenge`.
    ///
    /// `false` (the default and every drawing/stamp) keeps the kind's
    /// fixed-demand behaviour — in particular an **inactive** hydrant, which
    /// the plugin represents by `min_flow == 0`, must not start flowing.
    #[serde(default, skip_serializing_if = "is_false")]
    pub k_law_without_prescribed_flow: bool,
}

impl Emitter {
    /// Whether this emitter withdraws a **prescribed fixed flow** instead of
    /// discharging through its K-law.
    ///
    /// A hydrant or external element with a `Durchflussmenge`
    /// ([`Emitter::min_flow`]) > 0 is a fixed node demand. A
    /// hydrant **without** a prescribed flow from an `.SPR` `ExtElem` group is
    /// a K-law outlet ([`Emitter::k_law_without_prescribed_flow`]); an
    /// inactive hydrant of the drawing (`min_flow == 0`, flag `false`) stays a
    /// zero fixed demand.
    pub fn is_fixed_demand(&self) -> bool {
        matches!(self.kind, EmitterKind::Hydrant | EmitterKind::External)
            && !self.is_pressure_dependent()
    }

    /// Whether this emitter discharges by its pressure law `q = K·pⁿ`
    /// (sprinkler, nozzle, or an `.SPR` hydrant without a prescribed flow).
    pub fn is_pressure_dependent(&self) -> bool {
        match self.kind {
            EmitterKind::Sprinkler | EmitterKind::Nozzle => true,
            EmitterKind::Hydrant | EmitterKind::External => {
                self.k_law_without_prescribed_flow && self.min_flow.m3_s() <= 0.0
            }
        }
    }

    /// New emitter with standard defaults: K = 80 l/min·bar⁰·⁵ (n = 0.5) and
    /// no fixed minimum pressure (`None` = the design standard's default,
    /// resolved later by `spri-design`).
    pub fn new(id: EmitterId, number: impl Into<String>, kind: EmitterKind, node: NodeId) -> Self {
        Self {
            id,
            number: number.into(),
            label: String::new(),
            kind,
            node,
            k_factor: KFactor::default(),
            min_pressure: None,
            min_flow: Flow::zero(),
            coverage_area_m2: None,
            density_mm_min: None,
            design_area: None,
            catalog_ref: None,
            type_name: None,
            connection: None,
            k_law_without_prescribed_flow: false,
        }
    }
}

/// A single pump-curve point: flow Q and head H.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CurvePoint {
    /// Volume flow Q in m³/s.
    pub flow: Flow,
    /// Head H in meters.
    pub head_m: Length,
}

/// Pump (Pumpe) with a (Q, H) curve and speed.
///
/// Pumps are not stored in `.SPR`; they come from
/// the catalog / `PumpeAkt.DAT` / `PUMPKENN.DAT`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pump {
    /// Stable id.
    pub id: PumpId,
    /// Presentation number.
    pub number: String,
    /// Optional human label / curve name (`Kennungen` captions).
    pub label: String,
    /// Node the pump is installed at, when placed in the network.
    pub node: Option<NodeId>,
    /// Characteristic curve points (Q, H), ascending in Q.
    pub curve: Vec<CurvePoint>,
    /// Relative speed (1.0 = nominal / 100 %).
    pub speed: f64,
    /// Catalog reference (pump type from `PUMPKENN`), when known.
    pub catalog_ref: Option<String>,
}

impl Pump {
    /// New pump at nominal speed with an empty curve.
    pub fn new(id: PumpId, number: impl Into<String>) -> Self {
        Self {
            id,
            number: number.into(),
            label: String::new(),
            node: None,
            curve: Vec::new(),
            speed: 1.0,
            catalog_ref: None,
        }
    }
}

/// One point of a supply curve: flow Q → available pressure p.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SupplyPoint {
    /// Volume flow Q in m³/s.
    pub flow: Flow,
    /// Available pressure p in Pa at that flow.
    pub pressure: Pressure,
}

/// How a water supply (Einspeisung) is characterized.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SupplyKind {
    /// Fixed pressure at the connection point (druckAnPumpe / fixed inlet), Pa.
    FixedPressure(Pressure),
    /// Supply curve (public-main / tank test points), Q → p.
    Curve(Vec<SupplyPoint>),
    /// Tank: static water level above the node in meters.
    Tank {
        /// Water level above the supply node in meters.
        level_m: Length,
    },
}

/// Water supply (Einspeisepunkt), the `E0` external source of `.SPR`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Supply {
    /// Stable id.
    pub id: SupplyId,
    /// Presentation number (legacy `E0`, `Z1`, …).
    pub number: String,
    /// Optional human label.
    pub label: String,
    /// Node where the supply enters the network.
    pub node: NodeId,
    /// Supply characterization.
    pub kind: SupplyKind,
    /// Whether the user entered a supply boundary (pressure, pump/tank).
    ///
    /// A drawing may store no supply value; the import keeps the
    /// feed-in node but marks it `false` with a 0 bar placeholder instead of
    /// inventing a pressure. The calculation refuses to
    /// solve such a project until the supply is entered. Old project records
    /// without the key are defined (the default).
    #[serde(default = "default_supply_defined", skip_serializing_if = "is_true")]
    pub defined: bool,
}

impl Supply {
    /// New supply with a fixed 0 bar pressure (usually overridden).
    pub fn new(id: SupplyId, number: impl Into<String>, node: NodeId) -> Self {
        Self {
            id,
            number: number.into(),
            label: String::new(),
            node,
            kind: SupplyKind::FixedPressure(Pressure::zero()),
            defined: true,
        }
    }
}

/// Old records have an entered supply; only an import writes `defined=false`.
fn default_supply_defined() -> bool {
    true
}

/// Valve kind (Ventilart) — alarm-valve types per system type plus check valve
/// (AEQUIVAL columns `N_`/`R_`/`P_` = wet/dry/deluge,
/// `K_` = check valve).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ValveKind {
    /// Wet-pipe alarm valve (Naß-Absperrventil, NAV), AEQUIVAL column `N_`,
    /// chosen for system types 0/4 (wet, tandem).
    WetAlarm,
    /// Dry-pipe alarm valve (Trocken-Absperrventil, TAV), column `R_`,
    /// for system types 1/2/3 (dry, dry+schnellöffner, preaction).
    DryAlarm,
    /// Deluge valve (Sprüh-Ventil), column `P_`, for system type 5.
    Deluge,
    /// Check / non-return valve (Klappe / Rückschlagklappe), column `K_`.
    Check,
    /// Gate valve (Schieber), report code `S`, column `S_`.
    Gate,
    /// Globe valve (Ventil), report code `V`. Like every alarm valve it is
    /// priced with the **project's system column** (`Anlagenart`: wet/tandem
    /// `N_`, dry/pilot/pre-action `R_`, deluge/foam `P_`), never with `S_`.
    /// The catalog's `alarm_valve(Globe)` therefore has no
    /// column; callers pass the system kind instead.
    Globe,
    /// Butterfly valve (Absperrklappe), report code `K`; priced with the
    /// check-valve column `K_` (the only `Klappe` column).
    Butterfly,
    /// No valve column at all: a hydrant system (`Anlagenart` 6) prices its
    /// `Ventil` counter at 0 m. This is a **system
    /// column** value, not a kind a user can place, so it is not part of
    /// [`ValveKind::ALL`] and never appears on a [`Valve`] object.
    NoColumn,
}

impl ValveKind {
    /// Every kind in the valve dialog, in dialog order.
    pub const ALL: [ValveKind; 7] = [
        ValveKind::Gate,
        ValveKind::Globe,
        ValveKind::Butterfly,
        ValveKind::Check,
        ValveKind::WetAlarm,
        ValveKind::DryAlarm,
        ValveKind::Deluge,
    ];

    /// Report code in the `Einbauten` column:
    /// `S` Schieber, `V` Ventil, `K` Klappe, `TAV` dry / `NAV` wet alarm
    /// valve. The deluge valve has no report code; `P` follows its AEQUIVAL
    /// column.
    pub fn report_code(self) -> &'static str {
        match self {
            ValveKind::Gate => "S",
            ValveKind::Globe => "V",
            ValveKind::Butterfly | ValveKind::Check => "K",
            ValveKind::WetAlarm => "NAV",
            ValveKind::DryAlarm => "TAV",
            ValveKind::Deluge => "P",
            // A hydrant system has no `Ventil` column; a placed valve is never
            // priced with this system-only value.
            ValveKind::NoColumn => "",
        }
    }
}

/// Valve (Ventil) in the network.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Valve {
    /// Stable id.
    pub id: ValveId,
    /// Presentation number.
    pub number: String,
    /// Optional human label.
    pub label: String,
    /// Valve kind (wet/dry/deluge alarm valve or check valve).
    pub kind: ValveKind,
    /// Node the valve connects from (when placed inline).
    pub from: Option<NodeId>,
    /// Node the valve connects to (when placed inline).
    pub to: Option<NodeId>,
    /// Catalog reference (equivalent length / K-value source).
    pub catalog_ref: Option<String>,
    /// Manual equivalent length (Äquivalentlänge) in metres; `None` or
    /// [`Self::use_table`] = take it from the catalog table (`AequiAuto`).
    #[serde(default)]
    pub equivalent_length_m: Option<Length>,
    /// Take the equivalent length from the table instead of
    /// [`Self::equivalent_length_m`] (original `AequiAuto`, default on).
    #[serde(default = "default_true")]
    pub use_table: bool,
}

/// Pipe a **single-node** inline valve (`from` = `to` = node, or only one end
/// set) is priced on: of the exactly two incident pipes, the smaller nominal
/// DN (ties by pipe id), per VdS G.1.4.3 / NFPA 13 28.2.4.8.1(6).
///
/// `None` for an own-link valve (`from != to`), neither end set, or a node
/// without exactly two incident pipes. One source for the solver's placement,
/// the report's `Installations` column and the DAT exporter.
pub fn inline_valve_loss_pipe(network: &Network, valve: &Valve) -> Option<PipeId> {
    let node = match (valve.from, valve.to) {
        (Some(from), Some(to)) => {
            if from != to {
                return None;
            }
            from
        }
        (Some(node), None) | (None, Some(node)) => node,
        (None, None) => return None,
    };
    let incident: BTreeMap<PipeId, &Pipe> = network
        .pipes
        .values()
        .filter(|pipe| pipe.from == node || pipe.to == node)
        .map(|pipe| (pipe.id, pipe))
        .collect();
    if incident.len() != 2 {
        return None;
    }
    incident
        .values()
        .min_by_key(|pipe| (pipe.nominal_dn, pipe.id))
        .map(|pipe| pipe.id)
}

impl Valve {
    /// New valve with both nodes unset.
    pub fn new(id: ValveId, number: impl Into<String>, kind: ValveKind) -> Self {
        Self {
            id,
            number: number.into(),
            label: String::new(),
            kind,
            from: None,
            to: None,
            catalog_ref: None,
            equivalent_length_m: None,
            use_table: true,
        }
    }
}

/// Serde default for [`Valve::use_table`]: old records price from the table.
fn default_true() -> bool {
    true
}

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

/// The network: all elements in id-keyed index maps with deterministic
/// (UUID-sorted) iteration order.
///
/// Validation of the graph is [`Network::validate`] (see the `validate` module).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Network {
    /// Nodes (Knoten) keyed by id.
    pub nodes: BTreeMap<NodeId, Node>,
    /// Pipes (Rohre) keyed by id.
    pub pipes: BTreeMap<PipeId, Pipe>,
    /// Emitters (Sprinkler/Düsen/Hydranten/externe Elemente) keyed by id.
    pub emitters: BTreeMap<EmitterId, Emitter>,
    /// Pumps keyed by id.
    pub pumps: BTreeMap<PumpId, Pump>,
    /// Water supplies (Einspeisungen) keyed by id.
    pub supplies: BTreeMap<SupplyId, Supply>,
    /// Valves keyed by id.
    pub valves: BTreeMap<ValveId, Valve>,
}

impl Network {
    /// Empty network.
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert a node; returns the previous node with the same id, if any.
    pub fn insert_node(&mut self, node: Node) -> Option<Node> {
        self.nodes.insert(node.id, node)
    }

    /// Insert a pipe; returns the previous pipe with the same id, if any.
    pub fn insert_pipe(&mut self, pipe: Pipe) -> Option<Pipe> {
        self.pipes.insert(pipe.id, pipe)
    }

    /// Insert an emitter; returns the previous emitter with the same id, if any.
    pub fn insert_emitter(&mut self, emitter: Emitter) -> Option<Emitter> {
        self.emitters.insert(emitter.id, emitter)
    }

    /// Insert a pump; returns the previous pump with the same id, if any.
    pub fn insert_pump(&mut self, pump: Pump) -> Option<Pump> {
        self.pumps.insert(pump.id, pump)
    }

    /// Insert a supply; returns the previous supply with the same id, if any.
    pub fn insert_supply(&mut self, supply: Supply) -> Option<Supply> {
        self.supplies.insert(supply.id, supply)
    }

    /// Insert a valve; returns the previous valve with the same id, if any.
    pub fn insert_valve(&mut self, valve: Valve) -> Option<Valve> {
        self.valves.insert(valve.id, valve)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn role_letter_mapping_per_re_t1() {
        // Letters → roles → letters round-trip.
        for letter in ['R', 'F', 'V', 'H', 'Z'] {
            let role = PipeRole::from_legacy_letter(letter);
            assert_eq!(role.legacy_letter(), letter);
        }
        assert_eq!(PipeRole::from_legacy_letter('R'), PipeRole::Strangrohr);
        assert_eq!(PipeRole::from_legacy_letter('f'), PipeRole::FallSteigrohr);
        assert_eq!(
            PipeRole::from_legacy_letter('v'),
            PipeRole::Verteilerleitung
        );
        assert_eq!(
            PipeRole::from_legacy_letter('H'),
            PipeRole::Hauptverteilerleitung
        );
        assert_eq!(PipeRole::from_legacy_letter('Z'), PipeRole::Zuleitung);

        // Numeric role codes: R→2, F→3, V→4, H→5, Z→6, S→0.
        assert_eq!(PipeRole::Strangrohr.legacy_code(), 2);
        assert_eq!(PipeRole::FallSteigrohr.legacy_code(), 3);
        assert_eq!(PipeRole::Verteilerleitung.legacy_code(), 4);
        assert_eq!(PipeRole::Hauptverteilerleitung.legacy_code(), 5);
        assert_eq!(PipeRole::Zuleitung.legacy_code(), 6);
        assert_eq!(PipeRole::from_legacy_letter('S').legacy_code(), 0);

        // Code → role → code round-trip for the five real roles.
        for code in 2..=6 {
            assert_eq!(PipeRole::from_legacy_code(code).legacy_code(), code);
        }
        // Unknown code → placeholder that reports code 0 (the default).
        assert_eq!(PipeRole::from_legacy_code(0).legacy_code(), 0);
        assert_eq!(PipeRole::from_legacy_code(99).legacy_code(), 0);

        // Other letters are preserved verbatim (lossless).
        let s = PipeRole::from_legacy_letter('S');
        assert_eq!(s, PipeRole::Other('S'));
        assert_eq!(s.legacy_letter(), 'S');
        let u = PipeRole::from_legacy_letter('U');
        assert_eq!(u.legacy_letter(), 'U');
    }

    #[test]
    fn fitting_letter_mapping() {
        for letter in ['B', 'T', 'W', 'S', 'K', 'V', 'O'] {
            assert_eq!(
                FittingKind::from_legacy_letter(letter).legacy_letter(),
                letter
            );
        }
        assert_eq!(FittingKind::from_legacy_letter('b'), FittingKind::Bogen);
        assert_eq!(
            FittingKind::from_legacy_letter('X'),
            FittingKind::Other('X')
        );
        assert_eq!(FittingKind::Other('X').legacy_letter(), 'X');
    }

    #[test]
    fn network_insert_replaces_same_id() {
        let mut net = Network::new();
        let id = NodeId::from_uuid(Uuid::nil());
        let a = Node::new(id, "N1");
        let b = Node::new(id, "N1-renamed");
        assert!(net.insert_node(a).is_none());
        let prev = net.insert_node(b);
        assert!(prev.is_some());
        assert_eq!(net.nodes.len(), 1);
        assert_eq!(net.nodes[&id].number, "N1-renamed");
    }

    #[test]
    fn emitter_defaults_are_k80_and_policy_min_pressure() {
        let node = NodeId::new();
        let emitter = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, node);
        // K and n live together in KFactor: the default is 80 l/min·bar^0.5.
        assert_eq!(emitter.k_factor, KFactor::default());
        assert_eq!(emitter.k_factor.l_min_bar(), 80.0);
        assert_eq!(emitter.k_factor.exponent(), 0.5);
        // min_pressure is policy: None until spri-design resolves the standard.
        assert!(emitter.min_pressure.is_none());
    }

    #[test]
    fn nil_id_placeholder() {
        let a = NodeId::nil();
        let b = NodeId::nil();
        assert_eq!(a, b);
        assert_eq!(a.as_uuid(), Uuid::nil());
        assert_ne!(a, NodeId::new());
    }

    #[test]
    fn pipe_sub_number_and_remark_are_additive_optional_fields() {
        let node = NodeId::new();
        let mut pipe = Pipe::new(PipeId::new(), "R1.2", node, node, PipeRole::Strangrohr);
        assert!(pipe.sub_number.is_empty());
        assert!(pipe.remark.is_empty());
        pipe.sub_number = "S1".to_string();
        pipe.remark = "Druckleitung".to_string();

        let json = serde_json::to_string(&pipe).expect("serialize");
        let back: Pipe = serde_json::from_str(&json).expect("parse");
        assert_eq!(back.sub_number, "S1");
        assert_eq!(back.remark, "Druckleitung");

        // Old records without the keys get empty strings, not a parse error.
        let mut value: serde_json::Value = serde_json::from_str(&json).expect("json");
        value
            .as_object_mut()
            .expect("pipe object")
            .remove("sub_number");
        value.as_object_mut().expect("pipe object").remove("remark");
        let old: Pipe = serde_json::from_str(&serde_json::to_string(&value).expect("json"))
            .expect("old pipe loads");
        assert!(old.sub_number.is_empty());
        assert!(old.remark.is_empty());
    }

    #[test]
    fn valve_report_codes_follow_the_einbauten_legend() {
        // The report code for a wet alarm valve.
        assert_eq!(ValveKind::Gate.report_code(), "S");
        assert_eq!(ValveKind::Globe.report_code(), "V");
        assert_eq!(ValveKind::Butterfly.report_code(), "K");
        assert_eq!(ValveKind::Check.report_code(), "K");
        assert_eq!(ValveKind::WetAlarm.report_code(), "NAV");
        assert_eq!(ValveKind::DryAlarm.report_code(), "TAV");
    }

    #[test]
    fn numeric_sub_numbers_migrate_and_text_is_kept() {
        let node = NodeId::new();
        let mut pipe = Pipe::new(PipeId::new(), "R12", node, node, PipeRole::Strangrohr);
        pipe.sub_number = " 02 ".to_string();
        let json = serde_json::to_string(&pipe).expect("serialize");
        let back: Pipe = serde_json::from_str(&json).expect("parse");
        assert_eq!(back.sub_number, "2", "numeric legacy text migrates");
        assert_eq!(back.sub_number_index(), Some(2));

        // Non-numeric text is preserved verbatim for the check to report.
        pipe.sub_number = "S1".to_string();
        let json = serde_json::to_string(&pipe).expect("serialize");
        let back: Pipe = serde_json::from_str(&json).expect("parse");
        assert_eq!(back.sub_number, "S1");
        assert_eq!(back.sub_number_index(), None);
        assert_eq!(normalise_sub_number("S1"), "S1");

        pipe.set_sub_number_index(3);
        assert_eq!(pipe.sub_number, "3");
    }

    #[test]
    fn duplicate_and_non_integer_pipe_sub_numbers_are_detected() {
        let mut network = Network::new();
        let node = NodeId::new();
        let mut add = |number: &str, sub: &str| {
            let mut pipe = Pipe::new(PipeId::new(), number, node, node, PipeRole::Strangrohr);
            pipe.sub_number = sub.to_string();
            network.insert_pipe(pipe);
        };
        add("R12", "1");
        add("R12", "1");
        add("R12", "2");
        add("R13", "S1");
        add("", "1"); // auto-numbered, ignored

        let duplicates = network.duplicate_pipe_sub_numbers();
        assert_eq!(duplicates.len(), 1);
        assert_eq!(duplicates[0].number, "R12");
        assert_eq!(duplicates[0].sub_number, "1");
        assert_eq!(duplicates[0].pipes.len(), 2);

        let non_integer = network.non_integer_pipe_sub_numbers();
        assert_eq!(non_integer.len(), 1);
        assert_eq!(non_integer[0].1, "R13");
        assert_eq!(non_integer[0].2, "S1");
    }

    #[test]
    fn emitter_density_is_optional_and_round_trips() {
        let emitter = Emitter::new(
            EmitterId::new(),
            "S1",
            EmitterKind::Sprinkler,
            NodeId::new(),
        );
        assert_eq!(emitter.density_mm_min, None);
        let json = serde_json::to_string(&emitter).expect("serialize");
        assert!(!json.contains("density_mm_min"), "{json}");

        let mut with_density = emitter.clone();
        with_density.density_mm_min = Some(7.5);
        let json = serde_json::to_string(&with_density).expect("serialize");
        let back: Emitter = serde_json::from_str(&json).expect("parse");
        assert_eq!(back.density_mm_min, Some(7.5));
    }
}
