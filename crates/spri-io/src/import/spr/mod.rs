//! `.SPR` → `spri_model::Project`.
//!
//! Maps a decoded [`SprFile`] onto `spri_model` entity by entity.
//! Everything that is guessed, defaulted or cannot be mapped lands in the
//! [`ImportReport`] and/or in [`Project::legacy`], so the import stays
//! lossless and reviewable.
//!
//! ## Topology (`.SPR` stores no coordinates)
//!
//! The file holds an **element graph**: every `CRohrObj` and `CSubRohr`
//! carries two refs `{name, i1, i2}` (`i2` = role code of the referenced
//! element: 1 sprinkler, 2 R, 3 F, 4 V, 5 H, 6 Z, 7 external source `E0`,
//! 8 external element `X1`…). Nodes are reconstructed as
//! **segment-boundary junctions** — *a node is a set of element ends that
//! share the same connection*:
//!
//! * an element with `n` segments has the `n + 1` boundaries `b0 … bn`
//!   (`b_i` is where segment `i − 1` ends and segment `i` starts; the chain
//!   is implicit in the record order);
//! * a boundary that names a pipe element `T` is joined with the boundary of
//!   `T` that names this element back — the mutual-ref junction
//!   (`H1.to = V3` ⇔ `V3.from = H1`);
//! * a boundary named `E0` (`i2 = 7`) is the **source node**;
//! * a boundary named like a sprinkler (`i2 = 1`) is a sprinkler location:
//!   **one [`Emitter`] per location** — the file references an interior
//!   sprinkler from both adjacent segments, so counting refs would double it
//!   (one project has 497 kind-1 refs but 263 locations, and the stored
//!   spacing 3.36 m matches `max_sprinkler_spacing_m` = 3.36);
//! * `i2 = 8` names a boundary of an **external element** (`X1`…): the
//!   `ExtElem` record (`CExtElObj`) becomes one pressure-dependent hydrant
//!   emitter (`q = K·pⁿ`) at that junction (stage 9b).
//!
//! Node `z` accumulates the stored per-segment height differences from `E0`
//! (`z = 0` there). **No XY
//! geometry**: `position` stays `None` and every element is tagged
//! [`GeometrySource::Synthesized`](spri_model::GeometrySource) — layout is a
//! separate task.

//! ## Per-run state is not in `.SPR` (import limitation)
//!
//! The file holds the **master network**; the inputs of one *calculation run*
//! (one printed report) are not stored:
//!
//! * which **design area (Wirkfläche) was active** in the run — the `Schutz`
//!   block stores the coverage columns, not membership (note
//!   `design-area-membership-not-stored` below);
//! * the run's **sprinkler type assignment** (K-factor per location) — the
//!   masters reference only 3 types per zone while most stored runs used
//!   S2/S3/S5/S7/S8/S9 on the same junctions;
//! * the run's **Sonderlänge** — `CSubRohr` holds one stale value (one
//!   project: `H 2- 1`/`H 3- 1` = 300 m) while every run printed its own
//!   `(SL: 0…3500)`.
//!
//! A caller reproduces a run by applying that state as a
//! `spri_calc::CalcScenario` (`spri-calc`'s `scenario` module) on top of the
//! imported project; the import itself returns the master network (note
//! `per-run-state-not-stored` below).

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use spri_model::{
    DesignArea, Emitter, EmitterConnection, EmitterKind, FittingCount, FittingKind, KFactor,
    Length, Node, NodeId, Pipe, PipeRole, Pressure, Project, ProjectHeader, Supply, SupplyKind,
};

use crate::import::ids::ImportIds;
use crate::import::report::{ImportError, ImportReport, ImportResult, Severity};
use crate::spr::{
    CAnlageDat, CGittMax, COutFlagsArray, CProjDat, CRohrObj, CSchutzObj, CSpriObj, CSprinkCalc,
    CSubRohr, DruckseitenStream, ExtElemStream, IntOrDouble, PipeListStream, ProjektdatenStream,
    SprFile, SprProject, SprRef, SprinklerStream, StreamKind, VersionStream,
};

/// Element key `(role code, 0-based number)` — what a `.SPR` ref addresses
/// (`i2`, `i1`).
type ElemKey = (i32, i32);

/// The two sides of one junction: `(element, partner)`.
type JunctionPair = (ElemKey, ElemKey);

// ---------------------------------------------------------------------------
// Legacy inner diameters (fallback only — see `inner_diameter_mm`)
// ---------------------------------------------------------------------------

/// Legacy `U_` (internal diameter, mm) lookup for a nominal diameter.
///
/// The **one** seamless DN→ID table is
/// [`spri_catalog::seamless_inner_diameter_mm`].
fn aequi_u_mm(dn: i32) -> Option<f64> {
    spri_catalog::seamless_inner_diameter_mm(dn)
}

/// Nominal DN of an inner diameter (mm) from the seamless DN→ID table.
///
/// Used for the sprinkler connection (Anschlussrohr), whose `.SPR` record
/// stores the connection's inner diameter (`CSpriObj` extra double) while the
/// model stores a nominal DN (`EmitterConnection::nominal_dn`).
fn nominal_dn_for_inner_diameter(mm: f64) -> Option<u32> {
    const DNS: [i32; 19] = [
        15, 20, 25, 32, 40, 50, 65, 80, 100, 125, 150, 200, 250, 300, 350, 400, 450, 500, 600,
    ];
    DNS.iter()
        .find(|dn| aequi_u_mm(**dn).is_some_and(|u| (u - mm).abs() < 0.15))
        .map(|dn| *dn as u32)
}

// ---------------------------------------------------------------------------
// Union-find over segment boundaries
// ---------------------------------------------------------------------------

/// Union-find (disjoint set) over the boundary ids of all elements plus the
/// one synthetic source boundary (`E0`).
struct Dsu {
    parent: Vec<usize>,
}

impl Dsu {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent[ra] = rb;
        }
    }
}

// ---------------------------------------------------------------------------
// Element view
// ---------------------------------------------------------------------------

/// One `CRohrObj` (pipe element) with the bookkeeping the importer needs.
struct Elem<'a> {
    /// The decoded record.
    pipe: &'a CRohrObj,
    /// Presentation number (`Nummer`, 1-based).
    number: i32,
    /// Role derived from `i68` (fallback: the role letter).
    role: PipeRole,
    /// `(role code, 0-based number)` — the key the refs address.
    key: (i32, i32),
    /// First boundary id of this element inside [`Graph::base`].
    base: usize,
    /// Stream the record came from (e.g. `Strangrohre`), for notes.
    stream: &'a str,
}

impl Elem<'_> {
    /// Boundary id `i` (`0 ..= segment count`).
    fn boundary(&self, i: usize) -> usize {
        self.base + i
    }

    /// Legacy element name (`R3`), for report notes.
    fn label(&self) -> String {
        if self.pipe.element_name.trim().is_empty() {
            format!("{}{}", self.role.legacy_letter(), self.number)
        } else {
            self.pipe.element_name.clone()
        }
    }
}

// ---------------------------------------------------------------------------
// Boundary graph
// ---------------------------------------------------------------------------

/// Whether a ref was read from a `refFrom` (the element's start side) or a
/// `refTo` (the element's end side) — needed to pair one-sided references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dir {
    From,
    To,
}

/// The boundary graph of one project: which boundary names which element,
/// which boundary is a sprinkler location, plus the union-find itself.
struct Graph {
    /// Number of real boundaries (the synthetic `E0` boundary id is `total`).
    total: usize,
    /// The synthetic `E0` boundary id.
    source: usize,
    dsu: Dsu,
    /// `(first, last)` boundary id per element key — the element's two ends.
    bounds: HashMap<ElemKey, (usize, usize)>,
    /// Pipe elements named at a boundary (`i2 ∈ 2..=6`), sorted.
    partners: Vec<BTreeSet<(i32, i32)>>,
    /// Partners named from a `refFrom` (start side) / `refTo` (end side).
    from_partners: Vec<BTreeSet<(i32, i32)>>,
    to_partners: Vec<BTreeSet<(i32, i32)>>,
    /// Every legacy name seen at a boundary (element, sprinkler, `E0`, `X…`).
    labels: Vec<BTreeSet<String>>,
    /// Sprinkler type referenced at a boundary (`i2 == 1`), if any.
    sprinkler: Vec<Option<(String, i32)>>,
    /// External elements (`i2 == 8`) named at a boundary.
    external: Vec<BTreeSet<String>>,
    /// `(owner element key, partner element key)` → boundaries of the owner
    /// that name the partner (one side of a junction).
    side: HashMap<JunctionPair, Vec<usize>>,
}

impl Graph {
    fn new(total: usize) -> Self {
        Self {
            total,
            source: total,
            dsu: Dsu::new(total + 1),
            bounds: HashMap::new(),
            partners: vec![BTreeSet::new(); total],
            from_partners: vec![BTreeSet::new(); total],
            to_partners: vec![BTreeSet::new(); total],
            labels: vec![BTreeSet::new(); total],
            sprinkler: vec![None; total],
            external: vec![BTreeSet::new(); total],
            side: HashMap::new(),
        }
    }

    /// Records the two ends of an element (`(first, last)` boundary id).
    fn set_bounds(&mut self, key: (i32, i32), first: usize, last: usize) {
        self.bounds.insert(key, (first, last));
    }

    /// Records one decoded ref at boundary `b` of element `owner`.
    ///
    /// Returns `Some((old_type, new_type))` when the boundary already carried
    /// a *different* sprinkler type (a few known files disagree between the
    /// two adjacent segments) — the first one wins, the caller reports it.
    fn record(
        &mut self,
        b: usize,
        owner: (i32, i32),
        r: &SprRef,
        dir: Dir,
    ) -> Option<(String, String)> {
        self.labels[b].insert(r.element_name.clone());
        let mut conflict = None;
        match r.role_code {
            // pipe element (R/F/V/H/Z)
            2..=6 => {
                let t = (r.role_code, r.element_index);
                self.partners[b].insert(t);
                match dir {
                    Dir::From => {
                        self.from_partners[b].insert(t);
                    }
                    Dir::To => {
                        self.to_partners[b].insert(t);
                    }
                }
                self.side.entry((owner, t)).or_default().push(b);
            }
            // external source `E0`
            7 => {
                let s = self.source;
                self.dsu.union(b, s);
            }
            // sprinkler instance
            1 => match &self.sprinkler[b] {
                None => self.sprinkler[b] = Some((r.element_name.clone(), r.element_index)),
                Some((old, _)) if *old != r.element_name => {
                    conflict = Some((old.clone(), r.element_name.clone()));
                }
                Some(_) => {}
            },
            // external element `X1`…`X3`
            8 => {
                self.external[b].insert(r.element_name.clone());
            }
            _ => {}
        }
        conflict
    }

    /// Joins both sides of every junction.
    ///
    /// Returns `(dangling, mismatched)` notes: sides whose partner has no
    /// boundary naming back, and pairs whose two sides have different
    /// cardinality (they are zipped in ascending order — one known project
    /// has the only such case).
    fn join_junctions(&mut self) -> (Vec<String>, Vec<String>) {
        let mut keys: BTreeSet<JunctionPair> = BTreeSet::new();
        for &(owner, partner) in self.side.keys() {
            keys.insert((owner, partner));
        }
        let mut dangling = Vec::new();
        let mut mismatched = Vec::new();
        for (owner, partner) in keys {
            if owner == partner {
                // An element naming itself: no junction can be derived.
                mismatched.push(format!(
                    "{} names itself, junction not derivable",
                    elem_name(&owner)
                ));
                continue;
            }
            if owner > partner {
                continue; // handled from the other side
            }
            let mut a = self
                .side
                .get(&(owner, partner))
                .cloned()
                .unwrap_or_default();
            let mut b = self
                .side
                .get(&(partner, owner))
                .cloned()
                .unwrap_or_default();
            a.sort_unstable();
            a.dedup();
            b.sort_unstable();
            b.dedup();
            if a.is_empty() || b.is_empty() {
                // One-sided reference — paired by `join_one_sided`.
                let (winners, target, source) = if !a.is_empty() {
                    (&a, partner, owner)
                } else {
                    (&b, owner, partner)
                };
                let (d, m) = self.join_one_sided(winners, target, source);
                dangling.extend(d);
                mismatched.extend(m);
                continue;
            }
            if a.len() != b.len() {
                mismatched.push(format!(
                    "{} ↔ {}: {} vs {} boundary sides (zipped in ascending order)",
                    elem_name(&owner),
                    elem_name(&partner),
                    a.len(),
                    b.len()
                ));
            }
            for (x, y) in a.iter().zip(b.iter()) {
                self.dsu.union(*x, *y);
            }
        }
        (dangling, mismatched)
    }

    /// Joins a junction pair of which only one side names the other (called
    /// by [`Self::join_junctions`]) and returns `(dangling, guessed)`
    /// messages for it.
    ///
    /// If the target element does not exist there is nothing to join
    /// (dangling). Otherwise the boundary is joined with the target end its
    /// direction implies — a boundary that says *I end at T* joins `T`'s
    /// start, *I start at T* joins `T`'s end, which are exactly the
    /// boundaries the mutual rule picks (`T.from = E` is recorded at `T`'s
    /// first boundary, `T.to = E` at its last). One known file needs this:
    /// it has `H2.to = H5` while `H5.from` names the missing element `H2130`.
    fn join_one_sided(
        &mut self,
        winners: &[usize],
        target: ElemKey,
        source: ElemKey,
    ) -> (Vec<String>, Vec<String>) {
        let mut dangling = Vec::new();
        let mut guessed = Vec::new();
        let Some(&(first, last)) = self.bounds.get(&target) else {
            for x in winners {
                dangling.push(format!(
                    "element {} (boundary side at id {x}) names {}, which does not exist \
                     in the file — no junction was created for it",
                    elem_name(&source),
                    elem_name(&target)
                ));
            }
            return (dangling, guessed);
        };
        for x in winners {
            let tb = if self.to_partners[*x].contains(&target) {
                Some((first, "start"))
            } else if self.from_partners[*x].contains(&target) {
                Some((last, "end"))
            } else {
                None
            };
            match tb {
                Some((tb, which)) => {
                    self.dsu.union(*x, tb);
                    guessed.push(format!(
                        "{} names {}, which has no boundary naming back — joined with {}'s \
                         {which} (guessed, one-sided reference)",
                        elem_name(&source),
                        elem_name(&target),
                        elem_name(&target),
                    ));
                }
                None => dangling.push(format!(
                    "element {} (boundary id {x}) names {}, which has no boundary naming \
                     back — no junction was created for it",
                    elem_name(&source),
                    elem_name(&target)
                )),
            }
        }
        (dangling, guessed)
    }

    /// Final class id of every boundary id (`0 ..= total`, incl. `E0`), so
    /// later passes can read it through `&self`.
    fn classes(&mut self) -> Vec<usize> {
        (0..=self.total).map(|i| self.dsu.find(i)).collect()
    }
}

/// `R19`-style name of an element key `(role code, 0-based number)`.
fn elem_name(key: &(i32, i32)) -> String {
    let letter = match key.0 {
        2 => 'R',
        3 => 'F',
        4 => 'V',
        5 => 'H',
        6 => 'Z',
        _ => '?',
    };
    format!("{}{}", letter, key.1 + 1)
}

/// Last path component of an OLE stream path (`…/STRANGROHRE/Strangrohre`).
fn stream_leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Role of one of the five pipe-list streams by its name.
fn role_of_stream(name: &str) -> Option<PipeRole> {
    match name {
        "Strangrohre" => Some(PipeRole::Strangrohr),
        "Fall- und Steigrohre" => Some(PipeRole::FallSteigrohr),
        "Verteilerleitungen" => Some(PipeRole::Verteilerleitung),
        "Hauptverteilerleitungen" => Some(PipeRole::Hauptverteilerleitung),
        "Zuleitung" => Some(PipeRole::Zuleitung),
        _ => None,
    }
}

/// Role from a `CRohrObj`: `i68` first (codes 2..6), else the letter.
fn role_of_pipe(pipe: &CRohrObj) -> PipeRole {
    if (2..=6).contains(&pipe.role_code) {
        PipeRole::from_legacy_code(pipe.role_code)
    } else {
        let letter = pipe.role_letter.chars().next().unwrap_or(' ');
        PipeRole::from_legacy_letter(letter)
    }
}

/// The five mapped fitting counts of a segment (`B/T/S/K/V`). The open
/// fitting slot and the open flag go to `project.legacy`.
fn fittings_of(seg: &CSubRohr) -> Vec<FittingCount> {
    let mut out = Vec::new();
    let mut push = |kind: FittingKind, count: i32| {
        if count > 0 {
            out.push(FittingCount::new(kind, count as u32));
        }
    };
    push(FittingKind::Bogen, seg.elbow_count);
    push(FittingKind::TStueck, seg.tee_count);
    push(FittingKind::Schieber, seg.gate_valve_count);
    push(FittingKind::Klappe, seg.check_valve_count);
    push(FittingKind::Ventil, seg.valve_count);
    out
}

/// K-factor of a `CSpriObj` as `f64` (l/min·barⁿ) — legacy int/double gate.
fn k_factor_value(t: &CSpriObj) -> f64 {
    match t.k_factor {
        IntOrDouble::Int(v) => v as f64,
        IntOrDouble::Double(v) => v,
    }
}

/// Coverage column names of the `Schutz` table.
fn coverage_column(j: usize) -> String {
    match j {
        0 => "Deckenschutz".to_string(),
        1..=4 => format!("Regalschutz{j}"),
        other => format!("Schutz{}", other + 1),
    }
}

/// Trims the legacy `" "` placeholder of the `CSubRohr` remark (a
/// Bemerkung such as `Sonderlänge Firedos 2`).
fn trim_label(s: &Option<String>) -> String {
    s.as_deref().unwrap_or("").trim().to_string()
}

/// `serde_json` array of `f64`.
fn json_f64(v: &[f64]) -> serde_json::Value {
    serde_json::Value::Array(v.iter().map(|x| serde_json::json!(x)).collect())
}

/// `serde_json` array of `i32`.
fn json_i32(v: &[i32]) -> serde_json::Value {
    serde_json::Value::Array(v.iter().map(|x| serde_json::json!(x)).collect())
}

/// Serialises a lossless `Project::legacy` value, reporting a serialization
/// failure instead of silently writing JSON `null`.
fn legacy_json<T: serde::Serialize>(
    value: T,
    report: &mut ImportReport,
    key: &str,
) -> serde_json::Value {
    match serde_json::to_value(value) {
        Ok(value) => value,
        Err(err) => {
            report.push(
                Severity::Unmapped,
                None,
                "legacy-serialization-failed",
                format!("`{key}` could not be serialized and is stored as null: {err}"),
            );
            serde_json::Value::Null
        }
    }
}

/// Pushes one note per item, or a single summary when there are more than
/// `cap` items (the report must stay readable on 100k-segment files).
fn push_many(
    report: &mut ImportReport,
    items: &[String],
    severity: Severity,
    code: &'static str,
    what: &str,
) {
    if items.is_empty() {
        return;
    }
    if items.len() <= 20 {
        for item in items {
            report.push(severity, Some(item.clone()), code, what);
        }
    } else {
        let examples = items.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        report.push(
            severity,
            None,
            code,
            format!("{} × {what} (e.g. {examples})", items.len()),
        );
    }
}

// ---------------------------------------------------------------------------
// Stage 1 — stream dispatch
// ---------------------------------------------------------------------------

/// The decoded streams one project needs, dispatched once by stream kind
/// (stage 1 of the pipeline). The pipe lists keep their OLE leaf name
/// (`Strangrohre`, `Zuleitung`, …) so notes can name the stream.
struct Streams<'a> {
    /// `Projektdaten` (project master data + `CGittMax` + tail).
    projektdaten: Option<&'a ProjektdatenStream>,
    /// `Stempelfeld` (title block).
    stamp: Option<&'a CAnlageDat>,
    /// `Schutz` (coverage table → design areas).
    schutz: Option<&'a CSchutzObj>,
    /// `Sprinkler` (type catalogue).
    sprinklers: Option<&'a SprinklerStream>,
    /// `ExtElem` (external elements / hydrant groups).
    ext_elems: Option<&'a ExtElemStream>,
    /// `Kennungen` (output protocols).
    kennungen: Option<&'a COutFlagsArray>,
    /// `Berechnung` (stored results of the last legacy run).
    berechnung: Option<&'a CSprinkCalc>,
    /// `Druckseiten` (print pages, 2.13-era files only).
    druckseiten: Option<&'a DruckseitenStream>,
    /// `Version`.
    version: Option<&'a VersionStream>,
    /// The five pipe lists `(leaf name, stream)`, in file order.
    pipe_lists: Vec<(&'a str, &'a PipeListStream)>,
}

impl<'a> Streams<'a> {
    /// Stage 1: dispatch every stream of `spr` by its [`StreamKind`].
    ///
    /// Streams without data for the model (`Contents`, 0-byte streams) are
    /// skipped; unknown kinds cannot occur ([`StreamKind`] is exhaustive).
    fn collect(spr: &'a SprProject) -> Self {
        let mut out = Self {
            projektdaten: None,
            stamp: None,
            schutz: None,
            sprinklers: None,
            ext_elems: None,
            kennungen: None,
            berechnung: None,
            druckseiten: None,
            version: None,
            pipe_lists: Vec::new(),
        };
        for ps in &spr.streams {
            let leaf = stream_leaf(&ps.path);
            match &ps.kind {
                StreamKind::Projektdaten(s) => out.projektdaten = Some(s),
                StreamKind::Stempelfeld(s) => out.stamp = Some(s),
                StreamKind::Schutz(s) => out.schutz = Some(s),
                StreamKind::Sprinkler(s) => out.sprinklers = Some(s),
                StreamKind::ExtElem(s) => out.ext_elems = Some(s),
                StreamKind::Kennungen(s) => out.kennungen = Some(s),
                StreamKind::Berechnung(s) => out.berechnung = Some(s),
                StreamKind::Druckseiten(s) => out.druckseiten = Some(s),
                StreamKind::Version(s) => out.version = Some(s),
                StreamKind::PipeList(s) => out.pipe_lists.push((leaf, s)),
                StreamKind::Contents(_) | StreamKind::Empty => {}
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// The importer pipeline
// ---------------------------------------------------------------------------

/// What [`PipeArtifacts::record_segment`] collects alongside the pipes: the
/// lossless segment overflow for `Project::legacy` and everything the final
/// report needs (defaulted inner diameters, unconnected segments, open
/// fields).
#[derive(Debug, Default)]
struct PipeArtifacts {
    /// `U_` in mm first seen in this file, per DN — the inheritance source
    /// for segments that store no inner diameter.
    dn_from_file: BTreeMap<i32, f64>,
    /// `DN → (count, first segment)` of segments whose inner diameter was
    /// defaulted (report input).
    defaulted_ids: BTreeMap<i32, (usize, String)>,
    /// Segments outside the stored calculation (`i20 == -1`).
    unconnected: Vec<String>,
    /// Zero-length segments that store a height difference, imported as
    /// risers of `|Δz|` (`zero-length-riser-from-height`).
    zero_length_risers: Vec<String>,
    /// Segments that store C-Wert 0 (report input).
    c_factor_missing: Vec<String>,
    /// Non-default open-field counters, e.g. `"fitting"`.
    open_field_counts: BTreeMap<&'static str, usize>,
    /// First example segment per open field (report input).
    open_field_example: BTreeMap<&'static str, String>,
    /// `laenge_gesamt` per segment, element/segment file order.
    len_total: Vec<f64>,
    /// `CSubRohr` field per segment (open field).
    seg_obj_0x18: Vec<i32>,
    /// `CSubRohr` field per segment (open field).
    seg_obj_0x50: Vec<i32>,
    /// Section/node-group id per segment (`-1` = unconnected).
    seg_section: Vec<i32>,
    /// Open fitting slot per segment (only stored when non-zero).
    seg_fit_0x5c: Vec<i32>,
    /// Open flag per segment (only stored when non-zero).
    seg_flag_0x8c: Vec<i32>,
    /// One row per `CRohrObj` for `legacy["spr.pipeElements"]`.
    element_rows: Vec<serde_json::Value>,
}

impl PipeArtifacts {
    /// Stores one segment's unmapped fields (legacy overflow) and records the
    /// open/unconnected cases the report lists.
    fn record_segment(&mut self, seg: &CSubRohr, number: &str) {
        self.len_total.push(seg.total_length_m);
        self.seg_obj_0x18.push(seg.unknown_obj_0x18);
        self.seg_obj_0x50.push(seg.unknown_obj_0x50);
        self.seg_section.push(seg.section_group_id);
        self.seg_fit_0x5c.push(seg.unknown_fitting_0x5c);
        self.seg_flag_0x8c.push(seg.unknown_flag_0x8c);

        if seg.unknown_fitting_0x5c != 0 {
            *self.open_field_counts.entry("fitting +0x5c").or_insert(0) += 1;
            self.open_field_example
                .entry("fitting +0x5c")
                .or_insert_with(|| number.to_string());
        }
        if seg.unknown_flag_0x8c != 0 {
            *self.open_field_counts.entry("flag +0x8c").or_insert(0) += 1;
            self.open_field_example
                .entry("flag +0x8c")
                .or_insert_with(|| number.to_string());
        }
        if seg.section_group_id == -1 {
            self.unconnected.push(number.to_string());
        }
    }

    /// The segment's inner diameter in **mm**:
    /// 1. the stored `CSubRohr` value (it is the legacy `AEQUI` `U_` value);
    /// 2. else the value another segment of this file stores for the same DN;
    /// 3. else the catalog's built-in default table;
    /// 4. else 0 (kept so validation can report it).
    ///
    /// Cases 2–4 are counted per DN for the `inner-diameter-defaulted` note —
    /// `Network::validate()` rejects a non-positive internal diameter.
    fn inner_diameter_mm(&mut self, seg: &CSubRohr, number: &str) -> f64 {
        if seg.unknown_design_value_0x28 > 0.0 {
            return seg.unknown_design_value_0x28;
        }
        let inherited = self.dn_from_file.get(&seg.dn).copied();
        match inherited.or_else(|| aequi_u_mm(seg.dn)) {
            Some(v) => {
                let entry = self
                    .defaulted_ids
                    .entry(seg.dn)
                    .or_insert((0, number.to_string()));
                entry.0 += 1;
                v
            }
            None => 0.0,
        }
    }

    /// The element-stored hydraulic diameter override for a segment: case 1
    /// of [`Self::inner_diameter_mm`] only (`CSubRohr` value > 0).
    ///
    /// The fill-ins (another segment's value, the built-in table) are **not**
    /// element data and must not override the project table; they stay in the
    /// derived [`Pipe::inner_diameter`] cache.
    fn inner_diameter_override(seg: &CSubRohr) -> Option<Length> {
        (seg.unknown_design_value_0x28 > 0.0)
            .then(|| Length::from_mm(seg.unknown_design_value_0x28))
    }
}

/// The `.SPR` → `Project` pipeline: **one method per stage**, called in
/// order by [`spr_to_project`] —
/// `collect_elements` (registry) → `build_boundary_graph` (union-find) →
/// `build_node_classes` → `sprinkler_locations` → `accumulate_elevations` →
/// `create_nodes` → `create_pipes` → `create_emitters` → `create_hydrants` →
/// `create_supply` → `map_project_header` → `map_design_areas` → `store_legacy` →
/// `final_report_notes`.
///
/// The struct carries the shared state (`self.project` and `self.report` are
/// the result; the stages fill them); stage outputs that later stages need
/// are passed as arguments where that keeps borrows simple.
struct Importer<'a> {
    /// The dispatched streams (stage 1).
    streams: Streams<'a>,
    /// The pipe-element registry (stage 2).
    elems: Vec<Elem<'a>>,
    /// The boundary graph / union-find (stage 3).
    graph: Graph,
    /// Junction class of every boundary id (stage 4).
    class_root: Vec<usize>,
    /// Class ids in first-appearance order (stage 4).
    roots_in_order: Vec<usize>,
    /// Legacy names per class (stage 4).
    class_labels: BTreeMap<usize, BTreeSet<String>>,
    /// Node id per class (stage 7).
    root_id: Vec<Option<NodeId>>,
    /// The `E0` node (stage 7), consumed by `create_supply`.
    source_node: Option<NodeId>,
    /// Deterministic id source for this file.
    ids: ImportIds,
    /// Segment overflow + report input (stage 8).
    pipe_artifacts: PipeArtifacts,
    /// The result being built.
    project: Project,
    /// Everything guessed, defaulted or unmappable.
    report: ImportReport,
}

impl<'a> Importer<'a> {
    /// Stage 0: dispatch the streams and open an empty project.
    fn new(spr: &'a SprProject) -> Self {
        Self {
            streams: Streams::collect(spr),
            elems: Vec::new(),
            graph: Graph::new(0),
            class_root: Vec::new(),
            roots_in_order: Vec::new(),
            class_labels: BTreeMap::new(),
            root_id: Vec::new(),
            source_node: None,
            ids: ImportIds::from_debug(spr),
            pipe_artifacts: PipeArtifacts::default(),
            project: Project::new(),
            report: ImportReport::default(),
        }
    }

    /// Stage 2 — the element registry: every `CRohrObj` of the five pipe
    /// lists as an [`Elem`] with its boundary ids (`n + 1` per element),
    /// keyed by `(role code, 0-based number)` because that is what the refs
    /// address (`i1` = index inside the role).
    ///
    /// # Errors
    /// [`ImportError::Inconsistent`] when two records claim the same key.
    fn collect_elements(&mut self) -> Result<(), ImportError> {
        let mut index_of: HashMap<ElemKey, usize> = HashMap::new();
        let mut role_mismatches: Vec<String> = Vec::new();
        for (stream, list) in &self.streams.pipe_lists {
            let stream_role = role_of_stream(stream);
            for p in &list.pipes {
                let role = role_of_pipe(p);
                if let Some(sr) = stream_role {
                    if sr != role {
                        role_mismatches.push(format!(
                            "{} (stream {}): role code/letter {} differs from the stream role {}",
                            p.element_name,
                            stream,
                            role.legacy_letter(),
                            sr.legacy_letter()
                        ));
                    }
                }
                let number = p.number_zero_based + 1;
                let key = (p.role_code, p.number_zero_based);
                let base = self
                    .elems
                    .iter()
                    .map(|e| e.pipe.sub_pipes.len() + 1)
                    .sum::<usize>();
                if index_of.insert(key, self.elems.len()).is_some() {
                    return Err(ImportError::Inconsistent {
                        element: p.element_name.clone(),
                        message: format!(
                            "duplicate element key {} in the pipe lists",
                            elem_name(&key)
                        ),
                    });
                }
                self.elems.push(Elem {
                    pipe: p,
                    number,
                    role,
                    key,
                    base,
                    stream,
                });
            }
        }
        push_many(
            &mut self.report,
            &role_mismatches,
            Severity::Guessed,
            "role-code-stream-mismatch",
            "element role code disagrees with its stream (the element's own code was used)",
        );
        Ok(())
    }

    /// Stage 3 — the boundary graph: record every decoded ref at its
    /// boundary (element ends + segment ends), then join both sides of every
    /// junction with the union-find. Dangling refs, one-sided refs,
    /// sprinkler-type conflicts and element-vs-segment ref disagreements
    /// become report notes instead of errors.
    fn build_boundary_graph(&mut self) {
        let total: usize = self.elems.iter().map(|e| e.pipe.sub_pipes.len() + 1).sum();
        let mut graph = Graph::new(total);
        let (type_conflicts, ref_mismatches) = self.record_element_refs(&mut graph);

        let (dangling, mismatched) = graph.join_junctions();
        let dangling: Vec<String> = dangling
            .into_iter()
            .map(|d| format!("{d} — no junction was created for it"))
            .collect();
        let external_notes: Vec<String> = self.collect_external_refs(&graph);
        self.graph = graph;

        push_many(
            &mut self.report,
            &dangling,
            Severity::Unmapped,
            "dangling-ref",
            "dangling element reference",
        );
        push_many(
            &mut self.report,
            &mismatched,
            Severity::Guessed,
            "junction-mismatch",
            "junction could not be paired one-to-one",
        );
        push_many(
            &mut self.report,
            &type_conflicts,
            Severity::Guessed,
            "sprinkler-type-conflict",
            "both sprinkler types kept in the legacy ref, the first one was used",
        );
        push_many(
            &mut self.report,
            &ref_mismatches,
            Severity::Guessed,
            "ref-mismatch-element-vs-segment",
            "element-level and segment-level ref disagree (both were recorded)",
        );
        push_many(
            &mut self.report,
            &external_notes,
            Severity::Unmapped,
            "external-element-ref",
            "external element reference kept as a node name only",
        );
    }

    /// Records every decoded ref of every element at its boundary into
    /// `graph` (element ends + segment ends) and returns the two per-element
    /// disagreement lists: sprinkler type conflicts at one boundary, and
    /// element-level vs first/last segment ref (both claims are recorded —
    /// they differ in a small number of known elements).
    fn record_element_refs(&self, graph: &mut Graph) -> (Vec<String>, Vec<String>) {
        let mut type_conflicts: Vec<String> = Vec::new();
        let mut ref_mismatches: Vec<String> = Vec::new();
        for e in &self.elems {
            let owner = e.key;
            let last_boundary = e.boundary(e.pipe.sub_pipes.len());
            graph.set_bounds(owner, e.boundary(0), last_boundary);
            // element-level refs = the two ends of the element
            if let Some((a, b)) = graph.record(e.boundary(0), owner, &e.pipe.ref_from, Dir::From) {
                type_conflicts.push(format!(
                    "{} element start: sprinkler type {a} vs {b}",
                    e.label()
                ));
            }
            if let Some((a, b)) = graph.record(last_boundary, owner, &e.pipe.ref_to, Dir::To) {
                type_conflicts.push(format!(
                    "{} element end: sprinkler type {a} vs {b}",
                    e.label()
                ));
            }
            // segment-level refs = the segment's two ends
            for (s, seg) in e.pipe.sub_pipes.iter().enumerate() {
                if let Some((a, b)) = graph.record(e.boundary(s), owner, &seg.ref_from, Dir::From) {
                    type_conflicts.push(format!(
                        "{} segment {}: sprinkler type {a} (from the previous segment) vs {b}",
                        e.label(),
                        s + 1
                    ));
                }
                if let Some((a, b)) = graph.record(e.boundary(s + 1), owner, &seg.ref_to, Dir::To) {
                    type_conflicts.push(format!(
                        "{} segment {}: sprinkler type {a} (from this segment) vs {b}",
                        e.label(),
                        s + 1
                    ));
                }
            }
            if let Some(first) = e.pipe.sub_pipes.first() {
                if ref_key(&e.pipe.ref_from) != ref_key(&first.ref_from) {
                    ref_mismatches.push(format!(
                        "{}: element refFrom {} differs from segment 1 refFrom {}",
                        e.label(),
                        e.pipe.ref_from.element_name,
                        first.ref_from.element_name
                    ));
                }
            }
            if let Some(last) = e.pipe.sub_pipes.last() {
                if ref_key(&e.pipe.ref_to) != ref_key(&last.ref_to) {
                    ref_mismatches.push(format!(
                        "{}: element refTo {} differs from the last segment refTo {}",
                        e.label(),
                        e.pipe.ref_to.element_name,
                        last.ref_to.element_name
                    ));
                }
            }
        }
        (type_conflicts, ref_mismatches)
    }

    /// One note per `ExtElem` reference (`i2 == 8`): the `.SPR` names the
    /// external element only at this boundary; stage 9b turns the record into
    /// a hydrant emitter.
    fn collect_external_refs(&self, graph: &Graph) -> Vec<String> {
        let mut notes = Vec::new();
        for e in &self.elems {
            for b in 0..=e.pipe.sub_pipes.len() {
                for x in &graph.external[e.boundary(b)] {
                    notes.push(format!("{} names the external element {x}", e.label()));
                }
            }
        }
        notes
    }

    /// Stage 4 — the junction classes: which boundary ids form one node,
    /// in first-appearance order, plus the legacy names of each class.
    fn build_node_classes(&mut self) {
        let class_root = self.graph.classes();
        let mut roots_in_order: Vec<usize> = Vec::new();
        let mut seen_root: BTreeSet<usize> = BTreeSet::new();
        for &r in class_root.iter().take(self.graph.total) {
            if seen_root.insert(r) {
                roots_in_order.push(r);
            }
        }
        let mut class_labels: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
        for (b, &r) in class_root.iter().enumerate().take(self.graph.total) {
            class_labels
                .entry(r)
                .or_default()
                .extend(self.graph.labels[b].iter().cloned());
        }
        self.class_root = class_root;
        self.roots_in_order = roots_in_order;
        self.class_labels = class_labels;
    }

    /// Stage 5 — sprinkler **locations**: one entry per boundary whose ref
    /// has `i2 == 1`, in element/boundary traversal order. Both adjacent
    /// segments reference an interior sprinkler, so this is the de-duplicated
    /// location count (497 refs → 263 locations in one project); the emitter
    /// numbers
    /// `S1..Sn` follow this order (format-E convention).
    fn sprinkler_locations(&self) -> Vec<(usize, String, i32)> {
        let mut locations = Vec::new();
        for e in &self.elems {
            for b in 0..=e.pipe.sub_pipes.len() {
                let id = e.boundary(b);
                if let Some((name, idx)) = self.graph.sprinkler[id].clone() {
                    locations.push((id, name, idx));
                }
            }
        }
        locations
    }

    /// Stage 6 — node elevations: accumulate the stored per-segment height
    /// differences from the `E0` class (`z = 0` there). First write wins
    /// where a loop stores
    /// conflicting heights (deterministic: element file order, segment
    /// order). Requires stage 4 ([`Self::build_node_classes`]).
    fn accumulate_elevations(&self) -> BTreeMap<usize, f64> {
        let mut edges: BTreeMap<usize, Vec<(usize, f64)>> = BTreeMap::new();
        for e in &self.elems {
            for (s, seg) in e.pipe.sub_pipes.iter().enumerate() {
                let a = self.class_root[e.boundary(s)];
                let b = self.class_root[e.boundary(s + 1)];
                let h = seg.height_m;
                edges.entry(a).or_default().push((b, h));
                edges.entry(b).or_default().push((a, -h));
            }
        }
        let mut z: BTreeMap<usize, f64> = BTreeMap::new();
        let source_root = self.class_root[self.graph.source];
        z.insert(source_root, 0.0);
        let mut queue: Vec<usize> = vec![source_root];
        while let Some(cur) = queue.pop() {
            let Some(&z_cur) = z.get(&cur) else { continue };
            if let Some(next) = edges.get(&cur) {
                for &(other, dz) in next {
                    if let std::collections::btree_map::Entry::Vacant(slot) = z.entry(other) {
                        slot.insert(z_cur + dz);
                        queue.push(other);
                    }
                }
            }
        }
        z
    }

    /// Stage 7 — the nodes: one [`Node`] per junction class, no coordinates
    /// (`.SPR` stores none — `position = None`, `GeometrySource::
    /// Synthesized`). Numbering: sprinkler node → its emitter number (`S…`),
    /// source → its legacy ref (`E0`, or `E` in a few known files),
    /// otherwise the first legacy name, disambiguated when one name marks
    /// several junctions (`V3#2`). Remembers the `E0` node for
    /// [`Self::create_supply`]. Requires stages 4–6.
    fn create_nodes(
        &mut self,
        locations: &[(usize, String, i32)],
        elevations: &BTreeMap<usize, f64>,
    ) {
        let mut root_id: Vec<Option<NodeId>> = vec![None; self.graph.total + 1];
        let mut used_numbers: BTreeSet<String> = BTreeSet::new();
        let mut source_node: Option<NodeId> = None;
        let source_root = self.class_root[self.graph.source];
        for (n, root) in self.roots_in_order.iter().enumerate() {
            let labels = self.class_labels.get(root).cloned().unwrap_or_default();
            let emitter_at = locations
                .iter()
                .position(|(b, _, _)| self.class_root[*b] == *root);
            let is_source = *root == source_root;
            let mut number = if let Some(i) = emitter_at {
                format!("S{}", i + 1)
            } else if is_source {
                labels
                    .iter()
                    .find(|l| l.starts_with('E'))
                    .or_else(|| labels.iter().next())
                    .cloned()
                    .unwrap_or_else(|| "E0".to_string())
            } else {
                labels
                    .iter()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| format!("K{}", n + 1))
            };
            if used_numbers.contains(&number) {
                let base_number = number.clone();
                let mut k = 2;
                loop {
                    let candidate = format!("{base_number}#{k}");
                    if !used_numbers.contains(&candidate) {
                        number = candidate;
                        break;
                    }
                    k += 1;
                }
            }
            used_numbers.insert(number.clone());

            let id = self.ids.node(&number);
            let mut node = Node::new(id, number);
            node.label = labels.iter().cloned().collect::<Vec<_>>().join("/");
            node.position = None; // `.SPR` stores no coordinates (§6)
            match elevations.get(root).copied() {
                Some(elevation) => node.elevation = Length::from_m(elevation),
                None => {
                    // A missing stored height is not the same as a real datum
                    // elevation of 0 — say so in the report.
                    self.report.push(
                        Severity::Guessed,
                        Some(node.number.clone()),
                        "missing-elevation",
                        "no stored segment height reaches this node; its elevation defaults to 0 m",
                    );
                    node.elevation = Length::from_m(0.0);
                }
            }
            if is_source {
                source_node = Some(id);
            }
            root_id[*root] = Some(id);
            self.project.network.insert_node(node);
        }
        self.root_id = root_id;
        self.source_node = source_node;
    }

    /// Stage 8 — the pipes: **one [`Pipe`] per `CSubRohr` segment**, numbered
    /// `R 3-2` (element `R3`, segment 2). Per segment: role, DN, inner
    /// diameter (see [`PipeArtifacts::inner_diameter_mm`]), geometric length
    /// (`rohr_laenge`), the five fitting counts, the Sonderlänge as
    /// `extra_equivalent_length`, C-factor and the remark as label. The
    /// unmapped fields go to
    /// [`PipeArtifacts`] for `store_legacy`/`final_report_notes`.
    /// Requires stage 7 ([`Self::create_nodes`]).
    fn create_pipes(&mut self) {
        // Inner-diameter inheritance: `U_` values this file already stores.
        for e in &self.elems {
            for seg in &e.pipe.sub_pipes {
                if seg.unknown_design_value_0x28 > 0.0 {
                    self.pipe_artifacts
                        .dn_from_file
                        .entry(seg.dn)
                        .or_insert(seg.unknown_design_value_0x28);
                }
            }
        }

        for e in &self.elems {
            self.pipe_artifacts.element_rows.push(serde_json::json!({
                "stream": e.stream,
                "number": e.number,
                "name": e.pipe.element_name,
                "hdr": e.pipe.header.hdr,
                "words": e.pipe.header.words,
                "unknown_obj_0x78": e.pipe.unknown_obj_0x78,
                "unknown_obj_0x58": e.pipe.unknown_obj_0x58,
            }));
            for (s, seg) in e.pipe.sub_pipes.iter().enumerate() {
                // `R 3-2` = element `R3`, segment 2
                let number = format!("{} {}-{}", e.role.legacy_letter(), e.number, s + 1);
                let from = node_of(&self.root_id, self.class_root[e.boundary(s)]);
                let to = node_of(&self.root_id, self.class_root[e.boundary(s + 1)]);

                let mut pipe = Pipe::new(self.ids.pipe(&number), number.clone(), from, to, e.role);
                pipe.nominal_dn = seg.dn;
                // A segment with no stored length but a stored height
                // difference is a vertical piece whose length was lost (one
                // project: `V 4-2`, length 0 m, Δz = -1 m) — import it as a
                // riser of `|Δz|` instead of a zero-length connector between
                // two elevations.
                let mut length_m = seg.length_m.max(0.0);
                if length_m == 0.0 && seg.height_m != 0.0 {
                    length_m = seg.height_m.abs();
                    self.pipe_artifacts.zero_length_risers.push(number.clone());
                }
                pipe.length = Length::from_m(length_m);
                pipe.fittings = fittings_of(seg);
                // Sonderlänge (`CSubRohr` value, matched against the report's
                // `(SL: …)` values) → extra equivalent length.
                let extra_m = seg.unknown_double_0x48.max(0.0);
                pipe.extra_equivalent_length = Length::from_m(extra_m);
                // Element-stored fitting length: `laenge_gesamt` is the run's
                // hydraulic total length and equals the stored `Berechnung`
                // `d4` on every segment that stores a non-zero total. Its
                // fitting share is the remainder after the geometric length
                // and the Sonderlänge. A stored element value wins over the
                // table-priced `fittings` counts.
                if seg.total_length_m > 0.0 {
                    let fittings_m = seg.total_length_m - length_m - extra_m;
                    if fittings_m > 0.0 {
                        pipe.fittings_length_override = Some(Length::from_m(fittings_m));
                    } else {
                        // A stored total smaller than length + Sonderlänge is
                        // stale/corrupt. `Some(0)` would silently charge zero
                        // fitting loss; keep `None` so the table prices the
                        // counts, and say so.
                        self.report.push(
                            Severity::Guessed,
                            Some(number.clone()),
                            "total-length-inconsistent",
                            format!(
                                "stored `laenge_gesamt` {:.3} m is smaller than the geometric \
                                 length {:.3} m + Sonderlänge {:.3} m; the fitting length is \
                                 left to the table-priced counts instead of being clamped to 0",
                                seg.total_length_m, length_m, extra_m
                            ),
                        );
                    }
                }
                if seg.c_wert > 0.0 {
                    pipe.c_factor = Some(seg.c_wert);
                } else {
                    self.pipe_artifacts.c_factor_missing.push(number.clone());
                }
                let label = trim_label(&seg.unknown_label_0x90);
                if !label.is_empty() {
                    pipe.label = label;
                }
                pipe.inner_diameter =
                    Length::from_mm(self.pipe_artifacts.inner_diameter_mm(seg, &number));
                pipe.inner_diameter_override = PipeArtifacts::inner_diameter_override(seg);
                self.project.network.insert_pipe(pipe);

                self.pipe_artifacts.record_segment(seg, &number);
            }
        }
    }

    /// Stage 9 — the emitters: one [`Emitter`] per sprinkler location with
    /// the type's K-factor (l/min·bar⁰·⁵), minimum pressure, coverage area,
    /// type name and label. Unknown types keep the K = 80 default and are
    /// reported. Requires stage 7.
    fn create_emitters(&mut self, locations: &[(usize, String, i32)]) {
        let type_list: Vec<&CSpriObj> = self
            .streams
            .sprinklers
            .map(|s| s.records.iter().collect())
            .unwrap_or_default();
        let mut type_by_name: HashMap<String, usize> = HashMap::new();
        for (i, t) in type_list.iter().enumerate() {
            type_by_name.insert(t.name.trim().to_uppercase(), i);
        }
        // The stored run's sprinkler rows (`Berechnung`, `d9/d10` set) also
        // carry the **arm-over** (Anschlussrohr) of that sprinkler instance:
        // `d3` geometric length, `d4` length incl. fittings, `d1` inner
        // diameter (sprinkler rows carry the type's design values; the length
        // is the run's input like the Sonderlänge). They are per instance; the
        // known files store one value per sprinkler
        // type, so the type is the key. A length of 0 is a run without an
        // arm-over and keeps the type-level default below.
        let arm_over_by_type = self.arm_overs_by_type();

        for (i, (b, type_name, type_idx)) in locations.iter().enumerate() {
            let node = node_of(&self.root_id, self.class_root[*b]);
            let number = format!("S{}", i + 1);
            let mut emitter = Emitter::new(
                self.ids.emitter(&number),
                number.as_str(),
                EmitterKind::Sprinkler,
                node,
            );
            let by_name = type_by_name.get(&type_name.trim().to_uppercase()).copied();
            let by_index = usize::try_from(*type_idx)
                .ok()
                .filter(|idx| *idx < type_list.len());
            match by_name.or(by_index) {
                Some(ti) => {
                    let t = type_list[ti];
                    emitter.k_factor = KFactor::from_l_min_bar(k_factor_value(t), 0.5);
                    if let Some(bar) = t.min_pressure_bar {
                        emitter.min_pressure = Some(Pressure::from_bar(bar));
                    }
                    if t.design_area_m2 > 0.0 {
                        emitter.coverage_area_m2 = Some(t.design_area_m2);
                    }
                    // `CSpriObj` Wasserbeaufschlagung (mm/min): the emitter's
                    // own design density. The required flow is
                    // `max(area·density, K·p_min^n)` per sprinkler type, so
                    // the density must travel with the emitter and not only in
                    // the type catalogue.
                    if t.water_density_mm_per_min.is_finite() && t.water_density_mm_per_min > 0.0 {
                        emitter.density_mm_min = Some(t.water_density_mm_per_min);
                    }
                    emitter.type_name = Some(t.name.clone());
                    emitter.label = t.label.clone().unwrap_or_default();
                    // The undrawn sprinkler connection (Anschlussrohr):
                    // inner diameter `U_` in mm (16.0/21.7/27.2/41.8 =
                    // DN15/20/25/40) and the C value (120). The stored run's
                    // row supplies the length when it has one; otherwise the
                    // type-level zero length lets the solver's zero-length
                    // rule decide per profile (`EmitterConnection` docs).
                    // Element values win over any default.
                    if let Some(arm) = arm_over_by_type.get(&t.name.trim().to_uppercase()) {
                        emitter.connection = Some(arm.clone());
                    } else if let Some(arm_mm) = t.unknown_extra_d1.filter(|value| *value > 0.0) {
                        if let Some(dn) = nominal_dn_for_inner_diameter(arm_mm) {
                            emitter.connection = Some(EmitterConnection {
                                equivalent_length_m: 0.0,
                                nominal_dn: dn,
                                c_factor: t.unknown_extra_d2.filter(|c| *c > 0.0),
                                height_m: 0.0,
                                elbow_count: 0,
                                series: None,
                            });
                        }
                    }
                }
                None => {
                    self.report.push(
                        Severity::Guessed,
                        Some(type_name.clone()),
                        "sprinkler-type-missing",
                        format!(
                            "emitter {number} references type {type_name}, which is not in the \
                             `Sprinkler` catalogue; keeping the K = 80 l/min·bar^0.5 default"
                        ),
                    );
                    emitter.type_name = Some(type_name.clone());
                }
            }
            self.project.network.insert_emitter(emitter);
        }
    }

    /// Stage 9b — the external elements (externe Elemente): one
    /// [`EmitterKind::Hydrant`] emitter per connection of an `ExtElem` record
    /// with a positive K factor.
    ///
    /// `CExtElObj` stores `d1` = Mindestdruck [bar], the K-Faktor
    /// [l/min·bar⁰·⁵], the nominal DN and the label (`Innenhydranten` /
    /// `Außenhydranten`). The record is referenced at a boundary with role
    /// code 8 (`X1`…), so the emitter sits on that junction. It carries **no
    /// prescribed flow**: the run solves it as a K-law outlet `q = K·pⁿ`, and
    /// [`Emitter::is_fixed_demand`] keeps fixed-demand behaviour for a hydrant
    /// that does have a `Durchflussmenge`. A record with K = 0 is the unused
    /// placeholder group (one project's `X1`) and gets no emitter.
    fn create_hydrants(&mut self) {
        let Some(ext) = self.streams.ext_elems else {
            return;
        };
        // (boundary, external id) for every role-8 reference; the boundary set
        // is read first so the mutation below is not behind a graph borrow.
        let mut refs: Vec<(usize, String)> = Vec::new();
        for (b, names) in self
            .graph
            .external
            .iter()
            .enumerate()
            .take(self.graph.total)
        {
            for name in names {
                refs.push((b, name.trim().to_string()));
            }
        }
        let mut seen: BTreeSet<(String, usize)> = BTreeSet::new();
        let mut used_numbers: BTreeSet<String> = self
            .project
            .network
            .emitters
            .values()
            .map(|emitter| emitter.number.clone())
            .collect();
        let mut unused_placeholders: BTreeSet<String> = BTreeSet::new();
        for (b, id) in refs {
            let Some(record) = ext.elements.iter().find(|e| e.id.trim() == id) else {
                self.report.push(
                    Severity::Unmapped,
                    Some(id.clone()),
                    "external-element-record-missing",
                    format!(
                        "the network references external element {id}, but the `ExtElem` \
                         stream has no record for it; no hydrant emitter was created"
                    ),
                );
                continue;
            };
            let k = match record.unknown_0x60 {
                IntOrDouble::Int(value) => f64::from(value),
                IntOrDouble::Double(value) => value,
            };
            if !(k.is_finite() && k > 0.0) {
                unused_placeholders.insert(id);
                continue;
            }
            let root = self.class_root[b];
            if !seen.insert((id.clone(), root)) {
                continue;
            }
            let node = node_of(&self.root_id, root);
            if node == NodeId::nil() {
                // The reference names a boundary the import could not turn
                // into a node: report it instead of dropping the hydrant
                // silently.
                self.report.push(
                    Severity::Unmapped,
                    Some(id.clone()),
                    "external-element-unmapped",
                    format!(
                        "external element {id} is referenced at a boundary that has no model \
                         node; no hydrant emitter was created"
                    ),
                );
                continue;
            }
            let mut number = id.clone();
            if used_numbers.contains(&number) {
                let base = number.clone();
                let mut k = 2;
                while used_numbers.contains(&format!("{base}#{k}")) {
                    k += 1;
                }
                number = format!("{base}#{k}");
            }
            used_numbers.insert(number.clone());
            let mut emitter = Emitter::new(
                self.ids.emitter(&number),
                number,
                EmitterKind::Hydrant,
                node,
            );
            emitter.k_factor = KFactor::from_l_min_bar(k, 0.5);
            if record.unknown_d1.is_finite() && record.unknown_d1 > 0.0 {
                emitter.min_pressure = Some(Pressure::from_bar(record.unknown_d1));
            }
            // The `ExtElem` group carries no Durchflussmenge: solve its
            // K-law. The explicit flag keeps an *inactive* drawing
            // hydrant (also `min_flow == 0`) a zero fixed demand.
            emitter.k_law_without_prescribed_flow = true;
            emitter.type_name = Some(id.clone());
            emitter.label = record.label.as_deref().unwrap_or("").trim().to_string();
            self.project.network.insert_emitter(emitter);
        }
        if !unused_placeholders.is_empty() {
            let names = unused_placeholders
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            self.report.push(
                Severity::Guessed,
                None,
                "external-element-unused",
                format!(
                    "external element(s) {names} carry K = 0 (unused hydrant placeholder); \
                     no emitter was created"
                ),
            );
        }
    }

    /// Arm-over (Anschlussrohr) per sprinkler **type**, from the stored run's
    /// sprinkler rows in `Berechnung`.
    ///
    /// A sprinkler row (`d9` K-factor and `d10` discharge set) carries the
    /// undrawn connection pipe of that instance: `d3`/`d4` its length (geometric
    /// / incl. fittings), `d1` its inner diameter, `d11` its C value and `d5`
    /// the connection's static head. The label's last token is the type name
    /// (`" R 61- S6"`). The rows are per instance but the known files store
    /// one arm-over per type; the most frequent value wins and any
    /// disagreement is reported.
    ///
    /// `d5` is stored in bar and taken as the **input** it is: the stored head
    /// of this connection, not a value derived from the stored flows. Positive
    /// `d5` means the head sits above the tee (`p_head = p_tee − d5 − d7`), so
    /// `height_m = d5 / k_s` with the legacy static constant `0.0981 bar/m`
    /// ([`spri_model::HEAD_BAR_PER_M`]). Using the header density here made
    /// the round trip inexact at ρ ≠ 1000.
    ///
    /// A row with `d4 == 0` has no arm-over in that run and is ignored, so the
    /// type-level default stays in charge.
    fn arm_overs_by_type(&mut self) -> HashMap<String, EmitterConnection> {
        let Some(calc) = self.streams.berechnung else {
            return HashMap::new();
        };
        // The value the file was produced with (the older profiles hard-code
        // 0.0981; `Exact` scales with ρ but is not a legacy `.SPR` producer).
        let static_bar_per_m = spri_model::HEAD_BAR_PER_M;
        // type → the (length in µm, DN, d5 in bar·10⁶) triple of each sprinkler
        // row, and every C value seen for the type.
        let mut rows_by_type: BTreeMap<String, Vec<(i64, u32, i64)>> = BTreeMap::new();
        let mut c_by_type: HashMap<String, Vec<i64>> = HashMap::new();
        for row in &calc.rows {
            if !(row.unknown_result_d9 > 0.0 && row.unknown_result_d10 > 0.0) {
                continue; // pipe row, not a sprinkler row
            }
            if !(row.total_length_m.is_finite() && row.total_length_m > 0.0) {
                continue; // the run had no arm-over for this sprinkler
            }
            let Some(type_name) = row.s1.split_whitespace().last() else {
                continue;
            };
            let Some(dn) = nominal_dn_for_inner_diameter(row.design_value) else {
                continue;
            };
            let d5_bar = if row.unknown_result_d5.is_finite() {
                row.unknown_result_d5
            } else {
                0.0
            };
            let type_name = type_name.to_uppercase();
            rows_by_type.entry(type_name.clone()).or_default().push((
                (row.total_length_m * 1e6).round() as i64,
                dn,
                (d5_bar * 1e6).round() as i64,
            ));
            // The C override is a property of the type; take the majority over
            // its rows and ignore rows that carry none.
            if let Some(c) = row.c_wert.filter(|c| c.is_finite() && *c > 0.0) {
                c_by_type
                    .entry(type_name)
                    .or_default()
                    .push((c * 1e6).round() as i64);
            }
        }
        let mut out: HashMap<String, EmitterConnection> = HashMap::new();
        for (type_name, mut values) in rows_by_type {
            // Most frequent (length, DN, d5) triple; ties keep the sorted-first.
            values.sort_unstable();
            let mut best = values[0];
            let mut best_count = 0usize;
            let mut run = 0usize;
            for (index, value) in values.iter().enumerate() {
                if index == 0 || *value != values[index - 1] {
                    run = 0;
                }
                run += 1;
                if run > best_count {
                    best_count = run;
                    best = *value;
                }
            }
            // C override: most frequent value over the type's rows (rows
            // without a C are already skipped). Ties keep the sorted-first
            // value; a disagreement is reported.
            let c_factor = c_by_type.get_mut(&type_name).map(|cs| {
                cs.sort_unstable();
                let mut best = cs[0];
                let mut best_count = 0usize;
                let mut run = 0usize;
                for (index, value) in cs.iter().enumerate() {
                    if index == 0 || *value != cs[index - 1] {
                        run = 0;
                    }
                    run += 1;
                    if run > best_count {
                        best_count = run;
                        best = *value;
                    }
                }
                if best_count < cs.len() {
                    self.report.push(
                        Severity::Guessed,
                        Some(type_name.clone()),
                        "arm-over-c-per-type",
                        format!(
                            "the stored run's sprinkler rows of type {type_name} disagree on \
                             the connection C value; using {} ({} of {} rows)",
                            best as f64 / 1e6,
                            best_count,
                            cs.len()
                        ),
                    );
                }
                best as f64 / 1e6
            });
            let height_m = best.2 as f64 / 1e6 / static_bar_per_m;
            if best_count < values.len() {
                self.report.push(
                    Severity::Guessed,
                    Some(type_name.clone()),
                    "arm-over-length-per-type",
                    format!(
                        "the stored run's sprinkler rows of type {type_name} disagree on the \
                         arm-over length/height; using {:.3} m / {height_m:+.3} m ({} of {} rows)",
                        best.0 as f64 / 1e6,
                        best_count,
                        values.len()
                    ),
                );
            }
            out.insert(
                type_name.clone(),
                EmitterConnection {
                    equivalent_length_m: best.0 as f64 / 1e6,
                    nominal_dn: best.1,
                    c_factor,
                    height_m,
                    elbow_count: 0,
                    series: None,
                },
            );
        }
        out
    }

    /// Stage 10 — the water supply: the `E0` external source becomes a
    /// fixed-pressure supply at 0 bar (the file stores no pressure; noted as
    /// guessed). Requires stage 7 to have found the source node.
    ///
    /// # Errors
    /// [`ImportError::Inconsistent`] when the file has pipes but no `E0`
    /// reference — nothing could be supplied.
    fn create_supply(&mut self) -> Result<(), ImportError> {
        if self.elems.is_empty() {
            return Ok(());
        }
        match self.source_node {
            Some(node) => {
                let mut supply = Supply::new(self.ids.supply("E0"), "E0", node);
                supply.kind = SupplyKind::FixedPressure(Pressure::zero());
                supply.label = "external source (E0)".to_string();
                self.project.network.insert_supply(supply);
                self.report.push(
                    Severity::Guessed,
                    Some("E0".to_string()),
                    "supply-pressure-defaulted",
                    ".SPR stores no supply pressure; imported as 0 bar — set the real \
                     connection pressure (or a supply curve) before solving",
                );
                Ok(())
            }
            None => Err(ImportError::Inconsistent {
                element: "E0".to_string(),
                message: "the file has pipes but no external source reference (E0)".to_string(),
            }),
        }
    }

    /// Stage 11 — the project header (`Projektdaten` → [`ProjectHeader`],
    /// via the free [`map_header`]) plus the header overflow that has no
    /// typed slot: `spr.gridLimits`, `spr.projektdatenTail`,
    /// `spr.headerUnmapped`.
    fn map_project_header(&mut self) {
        let Some(pd) = self.streams.projektdaten else {
            return;
        };
        map_header(
            &mut self.project.header,
            &pd.proj,
            pd.gittmax.as_ref(),
            &mut self.report,
        );
        self.project.legacy.insert(
            "spr.gridLimits".to_string(),
            legacy_json(pd.gittmax.as_ref(), &mut self.report, "spr.gridLimits"),
        );
        self.project.legacy.insert(
            "spr.projektdatenTail".to_string(),
            legacy_json(pd.tail.as_ref(), &mut self.report, "spr.projektdatenTail"),
        );
        let mut unmapped = serde_json::Map::new();
        unmapped.insert(
            "hydrant_water_s13".into(),
            pd.proj.hydrant_water.clone().into(),
        );
        unmapped.insert("unknown_s14".into(), pd.proj.unknown_s14.clone().into());
        unmapped.insert("unknown_s15".into(), pd.proj.unknown_s15.clone().into());
        unmapped.insert("unknown_obj_0x98".into(), pd.proj.unknown_obj_0x98.into());
        unmapped.insert("unknown_obj_0x9c".into(), pd.proj.unknown_obj_0x9c.into());
        unmapped.insert("unknown_obj_0xb0".into(), pd.proj.unknown_obj_0xb0.into());
        unmapped.insert(
            "operator_name_dup".into(),
            pd.proj.operator_name_dup.clone().unwrap_or_default().into(),
        );
        unmapped.insert(
            "operator_street_dup".into(),
            pd.proj
                .operator_street_dup
                .clone()
                .unwrap_or_default()
                .into(),
        );
        unmapped.insert(
            "operator_city_dup".into(),
            pd.proj.operator_city_dup.clone().unwrap_or_default().into(),
        );
        unmapped.insert(
            "unknown_obj_0x54".into(),
            pd.proj.unknown_obj_0x54.unwrap_or(0).into(),
        );
        unmapped.insert(
            "unknown_obj_0xac".into(),
            pd.proj.unknown_obj_0xac.unwrap_or(0).into(),
        );
        unmapped.insert(
            "unknown_obj_0xa8".into(),
            pd.proj.unknown_obj_0xa8.unwrap_or(0).into(),
        );
        unmapped.insert(
            "unknown_obj_0xa0".into(),
            pd.proj.unknown_obj_0xa0.unwrap_or(0).into(),
        );
        unmapped.insert(
            "unknown_obj_0xa4".into(),
            pd.proj.unknown_obj_0xa4.unwrap_or(0).into(),
        );
        unmapped.insert(
            "unknown_double_0xb8".into(),
            pd.proj.unknown_double_0xb8.unwrap_or(0.0).into(),
        );
        unmapped.insert(
            "unknown_obj_0xb4".into(),
            pd.proj.unknown_obj_0xb4.unwrap_or(0).into(),
        );
        self.project.legacy.insert(
            "spr.headerUnmapped".to_string(),
            serde_json::Value::Object(unmapped),
        );
        self.report.push(
            Severity::Unmapped,
            Some("Projektdaten".to_string()),
            "header-fields-unmapped",
            "the open `CProjDat` fields (ints, address duplicates) have no typed header \
             slot; kept in legacy `spr.headerUnmapped`",
        );
    }

    /// Stage 12 — the design areas: one [`DesignArea`] per configured
    /// `Schutz` coverage column; zero-filled
    /// rows are skipped (and noted). The file does not store which sprinkler
    /// belongs to which area (that is chosen per calculation run), so no
    /// emitter is assigned — noted as guessed.
    fn map_design_areas(&mut self) {
        let Some(sz) = self.streams.schutz else {
            self.report.push(
                Severity::Unmapped,
                Some("Schutz".to_string()),
                "coverage-missing",
                "the file has no `Schutz` stream; no design area imported",
            );
            return;
        };
        let mut skipped_rows = 0usize;
        for (j, row) in sz.rows.iter().enumerate() {
            if row.design_area_m2 > 0.0
                || row.sprinklers_in_design_area > 0
                || row.min_water_density_mm_per_min > 0.0
            {
                let mut area = DesignArea::new(
                    self.ids.design_area(coverage_column(j)),
                    coverage_column(j),
                    row.min_water_density_mm_per_min,
                    row.design_area_m2,
                );
                area.storage_height_m = row.storage_height_m;
                area.max_protection_area_m2 = row.max_protection_area_m2;
                area.sprinkler_count = row.sprinklers_in_design_area;
                area.additional_sprinkler_count = row.additional_sprinklers;
                area.hydrant_count = row.hydrants_count;
                area.floor_count = row.floors;
                area.max_spacing_m = row.max_sprinkler_spacing_m;
                self.project.design_areas.push(area);
            } else {
                skipped_rows += 1;
            }
        }
        if let Some(first) = self.project.design_areas.first() {
            self.project.header.design_area_m2 = first.area_m2;
            if self.project.header.design_density_mm_min == 0.0 && first.target_density_mm_min > 0.0
            {
                self.project.header.design_density_mm_min = first.target_density_mm_min;
            }
        }
        if skipped_rows > 0 {
            self.report.push(
                Severity::Info,
                Some("Schutz".to_string()),
                "coverage-row-unused",
                format!(
                    "{skipped_rows} zero-filled `Schutz` row(s) are not configured as a \
                     design area"
                ),
            );
        }
        self.report.push(
            Severity::Guessed,
            Some("Schutz".to_string()),
            "design-area-membership-not-stored",
            "`Schutz` stores the coverage columns, not which sprinkler belongs to which \
             design area (that is chosen per calculation run); no emitter was assigned \
             to a design area",
        );
    }

    /// Stage 13 — the remaining streams into `Project::legacy`
    /// (`spr.stampSheet`, `spr.outputConfig`, `spr.extElements`,
    /// `spr.sprinklerTypes`, `spr.results`, `spr.version`,
    /// `spr.druckseiten`) — the losslessness half of the import; the
    /// element/segment overflow follows
    /// in [`Self::store_segment_overflow`].
    fn store_legacy(&mut self) {
        if let Some(st) = self.streams.stamp {
            self.project.legacy.insert(
                "spr.stampSheet".to_string(),
                legacy_json(st, &mut self.report, "spr.stampSheet"),
            );
        }
        if let Some(k) = self.streams.kennungen {
            self.project.legacy.insert(
                "spr.outputConfig".to_string(),
                serde_json::json!({ "strings": k.strings, "flags": k.flags }),
            );
        }
        if let Some(x) = self.streams.ext_elems {
            self.project.legacy.insert(
                "spr.extElements".to_string(),
                legacy_json(&x.elements, &mut self.report, "spr.extElements"),
            );
            let imported = self
                .project
                .network
                .emitters
                .values()
                .filter(|emitter| emitter.kind == EmitterKind::Hydrant)
                .count();
            if imported < x.elements.len() {
                self.report.push(
                    Severity::Unmapped,
                    Some("ExtElem".to_string()),
                    "external-elements-unmapped",
                    format!(
                        "{} of {} external element(s) (hydrant \
                         groups) have no network element (K = 0 \
                         placeholder or unreferenced); kept in legacy `spr.extElements`",
                        x.elements.len() - imported,
                        x.elements.len()
                    ),
                );
            }
        }
        if let Some(s) = self.streams.sprinklers {
            self.project.legacy.insert(
                "spr.sprinklerTypes".to_string(),
                legacy_json(&s.records, &mut self.report, "spr.sprinklerTypes"),
            );
        }
        if let Some(b) = self.streams.berechnung {
            self.project.legacy.insert(
                "spr.results".to_string(),
                legacy_json(b, &mut self.report, "spr.results"),
            );
            self.report.push(
                Severity::Info,
                Some("Berechnung".to_string()),
                "stored-results-cached",
                format!(
                    "{} stored result row(s) of the last legacy run kept in legacy \
                     `spr.results` (Open Sprink re-runs its own solver)",
                    b.rows.len()
                ),
            );
        }
        if let Some(v) = self.streams.version {
            self.project.legacy.insert(
                "spr.version".to_string(),
                serde_json::json!({ "data_version": v.data_version, "version_text": v.version_text }),
            );
        }
        if let Some(d) = self.streams.druckseiten {
            let titles: Vec<&str> = d.pages.iter().map(|p| p.title.as_str()).collect();
            self.project.legacy.insert(
                "spr.druckseiten".to_string(),
                serde_json::json!({ "count": d.count, "titles": titles }),
            );
        }
    }

    /// Stage 13b — the element/segment overflow collected in stage 8 into
    /// `Project::legacy`: `spr.pipeElements` (one row per `CRohrObj`) and
    /// `spr.segmentsUnmapped` (the open `CSubRohr` fields plus
    /// `laenge_gesamt`), ordered as decoded.
    fn store_segment_overflow(&mut self) {
        let element_rows = std::mem::take(&mut self.pipe_artifacts.element_rows);
        self.project.legacy.insert(
            "spr.pipeElements".to_string(),
            serde_json::Value::Array(element_rows),
        );
        let artifacts = &self.pipe_artifacts;
        let mut seg_unmapped = serde_json::Map::new();
        seg_unmapped.insert(
            "_order".into(),
            "elements in file order (stream order, then record order), segments in record \
             order"
                .into(),
        );
        seg_unmapped.insert("total_length_m".into(), json_f64(&artifacts.len_total));
        seg_unmapped.insert("obj_0x18".into(), json_i32(&artifacts.seg_obj_0x18));
        seg_unmapped.insert("obj_0x50".into(), json_i32(&artifacts.seg_obj_0x50));
        seg_unmapped.insert("section_group_id".into(), json_i32(&artifacts.seg_section));
        if artifacts.seg_fit_0x5c.iter().any(|v| *v != 0) {
            seg_unmapped.insert("fitting_0x5c".into(), json_i32(&artifacts.seg_fit_0x5c));
        }
        if artifacts.seg_flag_0x8c.iter().any(|v| *v != 0) {
            seg_unmapped.insert("flag_0x8c".into(), json_i32(&artifacts.seg_flag_0x8c));
        }
        self.project.legacy.insert(
            "spr.segmentsUnmapped".into(),
            serde_json::Value::Object(seg_unmapped),
        );
    }

    /// Stage 14 — the report notes about the data itself: open segment
    /// fields, defaulted inner diameters and unconnected segments. The
    /// standing notes of the whole pipeline are added by
    /// [`Self::standing_report_notes`].
    fn final_report_notes(&mut self) {
        self.report.push(
            Severity::Info,
            None,
            "per-run-state-not-stored",
            "per-run state is not part of .SPR: the active design area of the run, the run's sprinkler type assignment (K-factor) and its Sonderlänge live only in the printed reports — the file is the master network; apply those inputs as a spri-calc CalcScenario",
        );
        let artifacts = &self.pipe_artifacts;
        if !artifacts.open_field_counts.is_empty() {
            let detail: Vec<String> = artifacts
                .open_field_counts
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{k} ×{v} (e.g. {})",
                        artifacts
                            .open_field_example
                            .get(k)
                            .map(String::as_str)
                            .unwrap_or("?")
                    )
                })
                .collect();
            self.report.push(
                Severity::Unmapped,
                None,
                "segment-fields-unmapped",
                format!(
                    "open `CSubRohr` fields have no model slot: {} — kept in legacy \
                     `spr.segmentsUnmapped`",
                    detail.join(", ")
                ),
            );
        }
        if let Some(first) = artifacts.c_factor_missing.first() {
            self.report.push(
                Severity::Guessed,
                Some(first.clone()),
                "c-factor-missing",
                format!(
                    "{} segment(s) store C-Wert 0 (e.g. {first}); left at `None` so the \
                     project default applies",
                    artifacts.c_factor_missing.len()
                ),
            );
        }
        for (dn, (count, example)) in &artifacts.defaulted_ids {
            let source = if artifacts.dn_from_file.contains_key(dn) {
                "another segment of this file with the same DN"
            } else if aequi_u_mm(*dn).is_some() {
                "the legacy AEQUI table"
            } else {
                "no source — left at 0"
            };
            self.report.push(
                Severity::Guessed,
                Some(example.clone()),
                "inner-diameter-defaulted",
                format!(
                    "{count} segment(s) with DN {dn} store no inner diameter \
                     (CSubRohr.d+0x28 = 0; they are outside the stored calculation); the \
                     inner diameter was taken from {source}"
                ),
            );
        }
        let unconnected = artifacts.unconnected.clone();
        push_many(
            &mut self.report,
            &unconnected,
            Severity::Info,
            "unconnected-segment",
            "segment is not part of the stored calculation network (i20 = -1) and stores \
             `laenge_gesamt` = 0",
        );
        let risers = artifacts.zero_length_risers.clone();
        push_many(
            &mut self.report,
            &risers,
            Severity::Guessed,
            "zero-length-riser-from-height",
            "segment stores length 0 but a height difference; imported as a vertical riser \
             of |Δz| (task I-11)",
        );
        self.standing_report_notes();
    }

    /// Stage 14b — the notes every `.SPR` import carries: they document the
    /// conventions of the whole pipeline (geometry, generated sprinkler
    /// numbers, no pump/standard in the file) rather than a single element.
    fn standing_report_notes(&mut self) {
        if !self.elems.is_empty() {
            self.report.push(
                Severity::Info,
                None,
                "inner-diameter-from-segment-field",
                "inner diameters are read from `CSubRohr.d+0x28` (mm): the field \
                 holds the legacy `AEQUI` `U_` value",
            );
            self.report.push(
                Severity::Info,
                None,
                "total-length-in-legacy",
                "`laenge_gesamt` (length incl. folded fitting lengths) is used: its \
                 remainder after the geometric length and the Sonderlänge becomes \
                 `Pipe::fittings_length_override` and wins over the table-priced fitting \
                 counts (the counts stay on the pipe for reference/Properties). A stored \
                 total smaller than length + Sonderlänge is reported as inconsistent and \
                 the table prices the counts. The raw totals are also kept in legacy \
                 `spr.segmentsUnmapped.total_length_m`",
            );
            self.report.push(
                Severity::Info,
                None,
                "geometry-synthesized",
                ".SPR stores no coordinates: node positions are `None` and every element is \
                 tagged `GeometrySource::Synthesized` (layout is a separate task)",
            );
            self.report.push(
                Severity::Guessed,
                None,
                "sprinkler-instance-numbers-generated",
                "the file stores no sprinkler instance numbers; emitters are numbered \
                 `S1..Sn` in traversal order (SPRINK.DAT format-E convention)",
            );
            self.report.push(
                Severity::Info,
                None,
                "pumps-not-in-spr",
                ".SPR stores no pump; no pump was imported — \
                 take it from `PumpeAkt.DAT`/the exchange set",
            );
            self.report.push(
                Severity::Info,
                None,
                "standard-not-in-spr",
                "applied standard, design duration and hose allowance are not stored in \
                 .SPR; left at the model defaults",
            );
        }
    }

    /// Consumes the importer and returns the result of stage … — the
    /// finished [`ImportResult`].
    fn finish(self) -> ImportResult {
        ImportResult {
            project: self.project,
            report: self.report,
        }
    }
}

/// Imports project `project_index` of `file` into a [`Project`].
///
/// The work happens in the [`Importer`] pipeline — one stage per mapping
/// concern (registry, boundary graph, nodes, pipes, emitters, supply,
/// header/areas, legacy overflow, report notes).
///
/// # Errors
///
/// * [`ImportError::NoSuchProject`] if `project_index` does not exist;
/// * [`ImportError::Inconsistent`] if two records claim the same element key
///   or if the file has pipes but no `E0` external source (nothing could be
///   supplied).
///
/// Everything else — dangling refs, unconnected segments, unmapped fields —
/// is reported in [`ImportResult::report`] instead of failing, because a
/// best-effort import is the design.
pub fn spr_to_project(file: &SprFile, project_index: usize) -> Result<ImportResult, ImportError> {
    let spr: &SprProject = file
        .projects
        .get(project_index)
        .ok_or(ImportError::NoSuchProject {
            index: project_index,
            count: file.projects.len(),
        })?;

    let mut imp = Importer::new(spr); // stage 1: stream dispatch
    imp.collect_elements()?; // stage 2: element registry
    imp.build_boundary_graph(); // stage 3: union-find over boundaries
    imp.build_node_classes(); // stage 4: junction classes
    let locations = imp.sprinkler_locations(); // stage 5: sprinkler locations
    let elevations = imp.accumulate_elevations(); // stage 6: heights from E0
    imp.create_nodes(&locations, &elevations); // stage 7
    imp.create_pipes(); // stage 8
    imp.create_emitters(&locations); // stage 9
    imp.create_hydrants(); // stage 9b: ExtElem → hydrant emitters
    imp.create_supply()?; // stage 10
    imp.map_project_header(); // stage 11
    imp.map_design_areas(); // stage 12
    imp.store_legacy(); // stage 13
    imp.store_segment_overflow(); // stage 13b
    imp.final_report_notes(); // stage 14 (+ 14b standing notes)
    Ok(imp.finish())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Identity of a ref (role code, index, name) for the mismatch check.
fn ref_key(r: &SprRef) -> (i32, i32, &str) {
    (r.role_code, r.element_index, r.element_name.as_str())
}

/// Node id of a junction class; `NodeId::nil()` only if the class was not
/// turned into a node (validation then reports the dangling reference
/// instead of panicking — the class pass covers every boundary, so this
/// cannot happen on a decoded file).
fn node_of(root_id: &[Option<NodeId>], root: usize) -> NodeId {
    root_id
        .get(root)
        .and_then(|o| *o)
        .unwrap_or_else(NodeId::nil)
}

/// Maps `Projektdaten` onto [`ProjectHeader`].
///
/// The 11 verified strings all matched the stored reports. `s09`/`s10`
/// (storage type / BG) keep the file's own order, which the format documents
/// disagree about — noted when they carry text. The design density comes from
/// `CGittMax`, which is what the reports print.
fn map_header(
    header: &mut ProjectHeader,
    pd: &CProjDat,
    gittmax: Option<&CGittMax>,
    report: &mut ImportReport,
) {
    header.project_number = pd.project_number.clone();
    header.operator = pd.operator.clone();
    header.street = pd.operator_street.clone();
    header.city = pd.operator_city.clone();
    header.object_name = pd.object.clone();
    header.building_name = pd.building.clone();
    header.date = pd.date.clone();
    header.clerk = pd.clerk.clone();
    header.storage_type = pd.unknown_s09.clone();
    header.storage_class = pd.unknown_s10.clone();
    header.pipe_standard = pd.pipe_din.clone();

    if let Some(g) = gittmax {
        if g.min_water_density_mm_per_min > 0.0 {
            header.design_density_mm_min = g.min_water_density_mm_per_min;
        }
    }

    // `s11` is the C-Wert as text (e.g. `120`).
    match pd.c_wert_text.trim().replace(',', ".").parse::<f64>() {
        Ok(v) if v > 0.0 => header.c_value_default = v,
        _ => {
            report.push(
                Severity::Guessed,
                Some("Projektdaten".to_string()),
                "c-value-unparsable",
                format!(
                    "C-Wert text {:?} is not a number; keeping the default {}",
                    pd.c_wert_text, header.c_value_default
                ),
            );
        }
    }

    if !pd.unknown_s09.trim().is_empty() || !pd.unknown_s10.trim().is_empty() {
        report.push(
            Severity::Guessed,
            Some("Projektdaten".to_string()),
            "storage-type-order-disputed",
            format!(
                "s09/s10 mapped as storage type {:?} / class {:?}; which one \
                 is `Lagerart` and which is `BG` is not certain",
                pd.unknown_s09, pd.unknown_s10
            ),
        );
    }
}
