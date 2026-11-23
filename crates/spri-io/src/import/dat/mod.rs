//! Exchange files → [`spri_model::Project`] and [`WasserDat`] →
//! [`spri_model::Results`] (German: *Übergabedateien* → Modell).
//!
//! This module consumes what [`crate::dat`] parses and maps it onto the typed
//! model, following how the calculation program interprets the files.
//!
//! # What `sprink_dat_to_project` produces
//!
//! * **Nodes** from the record node numbers; elevation z in m from the records'
//!   `z_end` fields (the only elevation the files carry). The reader keeps one
//!   z entry per pipe **line** — format-D lines included (D records are
//!   parsed like any pipe record) — so **every** record (A/C and D) supplies
//!   the elevation of its end node, first occurrence in file order wins
//!   (records are stored in file order; the format-D section follows A/C →
//!   A/C values take precedence and D lines only fill nodes that are never an
//!   A/C end node).
//!   Nodes that are never a pipe end node of any record keep 0 m and are
//!   reported.
//! * **Pipes** with role (R/F/V/H/Z → `PipeRole`), DN [mm], inner diameter
//!   from the **seamless** DN→ID table, the hydraulically used length split as
//!   the model demands: `length` = 3-D length (col 69–76) and
//!   `extra_equivalent_length` = the folded-in extra length of col 84; the
//!   packed fitting counts become [`Pipe::fittings`], and the per-record C
//!   column (cols 36–42) becomes [`Pipe::c_factor`] for line 27 Method 0
//!   (Hazen–Williams) or [`Pipe::roughness`] ε [mm] for Method 1/2
//!   (Darcy–Weisbach / power law). Downstream the engine reassembles
//!   `L = L_geom + (Σ counts·eq)·k_C + Sonderlänge` from the AEQUIVAL catalog.
//! * **The reader's transform is replicated** (the calculation program
//!   transforms the network *while reading*): one zero-length Zuleitung stub
//!   (format B) per sprinkler to a fresh node appended after the drawing's
//!   nodes, with the emitter moved onto that node. This is what makes every
//!   `WASSER.DAT` row map 1:1 onto a project pipe. Format-D records are
//!   skipped: they are zero-filled reversed duplicates of written pipes that
//!   are kept only for connectivity. Inputs that already contain format-B
//!   records are imported without the transform.
//! * **Sprinklers → emitters**: K [l/(min·barⁿ)] and exponent n (0.5, or 0.4
//!   for Lechler nozzles), Mindestdruck [bar] where the record gives one, and
//!   the design flow (stored negative) as the minimum-flow requirement.
//! * **Supply** at the key node (Einspeisepunkt, line 28 field 1) with the
//!   pump pressure `druckAnPumpe` [bar]; the `PumpeAkt.DAT` pump-curve id is
//!   recorded in [`Project::legacy`] — the curve points live in `PUMPKENN.DAT`
//!   and are not part of the exchange set.
//! * **Header strings** mapped where the semantics are established; everything
//!   else kept losslessly in [`Project::legacy`] under `dat.*` keys.
//!
//! All notes produced on the way go into the [`ImportReport`] (severity
//! [`Severity`]).
//!
//! German: *Knoten* (node), *Rohr* (pipe), *Strangrohr* (branch line),
//! *Zuleitung* (supply pipe), *Einspeisepunkt* (feeding point),
//! *Mindestdruck* (minimum pressure), *Regelschutz* (rule-based protection),
//! *Wirkfläche* (design area).

use std::collections::{BTreeMap, BTreeSet};

use spri_model::ids::{EmitterId, NodeId, PipeId};
use spri_model::network::{
    Emitter, EmitterConnection, EmitterKind, FittingCount, FittingKind, Node, Pipe, PipeRole,
    Supply, SupplyKind,
};
use spri_model::results::{EmitterResult, NodeResult, PipeResult, Results};
use spri_model::units::{Density, Flow, KFactor, Length, Pressure, Viscosity};
use spri_model::Project;

use crate::dat::{
    FormStDat, PipeKind, PipeRecord, PumpeAktDat, RegelschutzRows, RohreDat, SprinkDat,
    SprinklerRecord, WasserDat, WasserRecord,
};

#[cfg(test)]
mod tests;
use crate::import::ids::ImportIds;
use crate::import::report::{ImportError, ImportReport, ImportResult, Severity};

/// The parsed input set of one calculation run: `Sprink.dat` (required) plus
/// the companion files written next to it (all optional — the reader
/// tolerates them being absent).
#[derive(Debug, Clone, PartialEq)]
pub struct SprinkDatSet {
    /// The main network input, `Sprink.dat`.
    pub sprink: SprinkDat,
    /// Pipe-list report, `Rohre.dat` (used for cross-check notes).
    pub rohre: Option<RohreDat>,
    /// Pump operating-point file, `PumpeAkt.DAT` (pump-curve id).
    pub pumpe_akt: Option<PumpeAktDat>,
    /// Fitting-list report, `FormSt.dat` (used for cross-check notes).
    pub formst: Option<FormStDat>,
}

impl SprinkDatSet {
    /// A set containing only the required `Sprink.dat`.
    pub fn new(sprink: SprinkDat) -> Self {
        Self {
            sprink,
            rohre: None,
            pumpe_akt: None,
            formst: None,
        }
    }

    /// Adds the pipe-list report.
    pub fn with_rohre(mut self, rohre: RohreDat) -> Self {
        self.rohre = Some(rohre);
        self
    }

    /// Adds the pump operating-point file.
    pub fn with_pumpe_akt(mut self, pumpe_akt: PumpeAktDat) -> Self {
        self.pumpe_akt = Some(pumpe_akt);
        self
    }

    /// Adds the fitting-list report.
    pub fn with_formst(mut self, formst: FormStDat) -> Self {
        self.formst = Some(formst);
        self
    }
}

/// Inner diameter [mm] for a nominal diameter from the **one** seamless DN→ID
/// table (`spri_catalog::default_equivalent_table`, the seamless "VdS" table).
///
/// `DN 10 → 12.5` is not from AEQUIVAL: it is hard-coded for sprinkler-side
/// diameters, so a DN 10 record still resolves instead of failing.
fn seamless_id_mm(dn: i32) -> Option<f64> {
    spri_catalog::seamless_inner_diameter_mm(dn).or_else(|| (dn == 10).then_some(12.50))
}

/// The catalog reference the inner diameters (and later the fitting
/// Trims a header string the way the reader does (every project string is
/// right-trimmed).
fn trim(value: &str) -> String {
    value.trim_end().to_string()
}

/// Creates the node with the given legacy number if it does not exist yet.
fn ensure_node(
    project: &mut Project,
    node_ids: &mut BTreeMap<i32, NodeId>,
    ids: &ImportIds,
    number: i32,
) -> NodeId {
    if let Some(id) = node_ids.get(&number) {
        return *id;
    }
    let id = ids.node(number);
    project
        .network
        .insert_node(Node::new(id, number.to_string()));
    node_ids.insert(number, id);
    id
}

/// Picks the presentation number of a base pipe: the `Rohre.dat`-style
/// designation (`Kennung`, e.g. `Z 3-1`) when it is still free, otherwise the
/// same designation extended with the node pair (format-B records inherit the
/// branch pipe's Nummer/UnterNummer, so they collide by construction). A
/// record that collides even then is a genuine duplicate — the reader drops
/// `*` duplicates in its pre-pass, and we do not replicate that pass.
fn unique_pipe_number(
    pipe: &PipeRecord,
    used: &mut BTreeSet<String>,
) -> Result<String, ImportError> {
    let kennung = pipe.kennung();
    let number = if used.contains(&kennung) {
        format!("{} {}-{}", kennung, pipe.start_node, pipe.end_node)
    } else {
        kennung.clone()
    };
    if used.contains(&number) {
        return Err(ImportError::Inconsistent {
            element: number,
            message: "duplicate pipe record (same designation and node pair); \
                      the duplicate-removal pre-pass is not replicated"
                .to_string(),
        });
    }
    used.insert(number.clone());
    Ok(number)
}

/// Unpacks the packed fitting counts of a record into [`FittingCount`]s.
///
/// Count packing: `packed1 = cnt(6/7/10)·10000 + cnt3·100 + cnt2`,
/// `packed2 = cnt1·10000 + cnt5·100 + cnt4`. Type→kind mapping: 1↔Winkel,
/// 2↔Bogen, 3↔T-Stück, 4↔Klappe, 5↔Schieber, 6/7/10↔Ventil (the pack merges
/// 6/7/10 into one count — the report letters W/B/T/K/S/V match on both
/// sides).
fn fitting_counts(pipe: &PipeRecord) -> Vec<FittingCount> {
    let (t1, t2, t3, t4, t5, t6710) = pipe.fitting_counts();
    [
        (FittingKind::Winkel, t1),
        (FittingKind::Bogen, t2),
        (FittingKind::TStueck, t3),
        (FittingKind::Klappe, t4),
        (FittingKind::Schieber, t5),
        (FittingKind::Ventil, t6710),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .map(|(kind, count)| FittingCount::new(kind, count as u32))
    .collect()
}

/// Equivalent length (m) of a format-B stub's packed fitting counts, priced
/// with the default table and `k_C`-corrected like a pipe
/// (`L = len3d + col84 + Σ eq(counts)`). A count the table cannot price adds
/// 0 (the stub itself is not a
/// model pipe, so there is no report row to attach a missing-price error to).
fn stub_fitting_length_m(pipe: &PipeRecord, dn: i32) -> f64 {
    let table = spri_catalog::default_equivalent_table();
    let k_c = if pipe.c_value.is_finite() && pipe.c_value > 0.0 {
        spri_hydraulics::laws::equivalent_length_c_factor(pipe.c_value)
    } else {
        1.0
    };
    fitting_counts(pipe)
        .iter()
        .map(|count| {
            table
                .equivalent_length(dn, count.kind)
                .map_or(0.0, |length| length.m() * f64::from(count.count))
        })
        .sum::<f64>()
        * k_c
}

/// Maps a parsed `Sprink.dat` set onto a [`Project`].
///
/// The conventions that are not obvious from the field names (length split,
/// the replicated read transform, elevation defaulting, the supply choice) are
/// documented on the module and each one is echoed into the returned
/// [`ImportReport`].
///
/// # Errors
///
/// [`ImportError::Inconsistent`] when the data cannot be turned into a valid
/// project: a pipe or stub with a DN outside the seamless diameter table, a
/// duplicate pipe record, or a key-node line whose feeding point is not a node
/// of the network.
pub fn sprink_dat_to_project(input: &SprinkDatSet) -> Result<ImportResult, ImportError> {
    let sprink = &input.sprink;
    let mut report = ImportReport::default();
    let mut project = Project::new();
    // Corrupt numeric fields stay `atof`-compatible (0) but are surfaced to
    // the caller instead of disappearing.
    for diagnostic in &sprink.field_diagnostics {
        report.push(
            Severity::Guessed,
            None,
            "corrupt-numeric-field",
            diagnostic.clone(),
        );
    }
    // Every id is derived from the decoded input, so the same file always
    // yields the same project (see `crate::import::ids`).
    let ids = ImportIds::from_debug(input);

    // Sprink.dat line 27 field 6 is `Method` 0/1/2. It also decides what the
    // pipe C column (cols 36–42) means: Hazen–Williams C for 0, absolute
    // roughness ε [mm] for 1/2 (the XML reader switches between `C-Value` and
    // `Roughness`). Read it once here so every pipe record lands in the right
    // field.
    let dat_method = sprink.line27.method();
    let hazen_williams = dat_method == 0;

    // --- record split: pipes vs. format-D stubs -------------------------------
    let mut base_pipes: Vec<&PipeRecord> = Vec::new();
    let mut skipped_d = 0usize;
    for pipe in sprink.pipes() {
        if matches!(pipe.kind, PipeKind::Stub) {
            skipped_d += 1;
        } else {
            base_pipes.push(pipe);
        }
    }
    if skipped_d > 0 {
        report.push(
            Severity::Info,
            None,
            "format-d-records-skipped",
            format!(
                "{skipped_d} format-D record(s) skipped as pipes: zero-filled reversed \
                 duplicates of already-written pipes; the format keeps them only for connectivity \
                 and never writes results for them — their `z_end` still feeds node elevations \
                 (note `elevation-from-format-d`)"
            ),
        );
    }

    let sprinklers: Vec<&SprinklerRecord> = sprink.sprinklers().collect();
    let has_format_b = base_pipes
        .iter()
        .any(|pipe| matches!(pipe.kind, PipeKind::SupplyStub));
    // Replicate the read transform only for plain inputs: files that already
    // carry format-B Zuleitung stubs are taken as they are — their sprinkler
    // nodes are already stub-fed.
    let synthesize_stubs = !sprinklers.is_empty() && !has_format_b;
    if has_format_b {
        report.push(
            Severity::Info,
            None,
            "format-b-no-transform",
            "input already contains format-B Zuleitung stubs; the sprinkler read transform \
             (GOLDEN F7) was not applied"
                .to_string(),
        );
    }

    // A format-B stub that feeds a sprinkler is the written form of an
    // undrawn arm-over connection (`Emitter::connection`). Fold it back into
    // the model instead of inserting a zero-length pipe: the solver treats a
    // zero-length pipe as an ideal connector and would lose the auto-filled
    // drop.
    let mut connection_stubs: BTreeMap<i32, &PipeRecord> = BTreeMap::new();
    if has_format_b {
        for pipe in &base_pipes {
            if matches!(pipe.kind, PipeKind::SupplyStub)
                && sprinklers
                    .iter()
                    .any(|sprinkler| sprinkler.node == pipe.end_node)
            {
                connection_stubs.insert(pipe.end_node, *pipe);
            }
        }
    }

    // --- node numbers + elevations ---------------------------------------------
    let mut base_max = 0i32;
    for pipe in sprink.pipes() {
        base_max = base_max.max(pipe.start_node).max(pipe.end_node);
    }
    for sprinkler in &sprinklers {
        base_max = base_max.max(sprinkler.node);
    }

    let mut node_ids: BTreeMap<i32, NodeId> = BTreeMap::new();
    for pipe in &base_pipes {
        ensure_node(&mut project, &mut node_ids, &ids, pipe.start_node);
        ensure_node(&mut project, &mut node_ids, &ids, pipe.end_node);
    }
    for sprinkler in &sprinklers {
        ensure_node(&mut project, &mut node_ids, &ids, sprinkler.node);
    }

    // Elevation (z) comes only from the records' `z_end` column — the single
    // elevation the exchange files carry. The reader keeps one z entry per
    // pipe **line**, and format-D lines are parsed like any pipe record and
    // kept. So **every** record feeds its end node's elevation, not just the
    // A/C ones. Precedence when lines disagree: first occurrence in file order
    // wins (lines are stored in file order); the format-D section follows A/C,
    // so A/C values take precedence and D lines only fill nodes that never
    // appear as an A/C end node.
    let mut z_seen: BTreeSet<i32> = BTreeSet::new();
    let mut z_conflicts = 0usize;
    let mut z_from_format_d = 0usize;
    for pipe in sprink.pipes() {
        let Some(id) = node_ids.get(&pipe.end_node) else {
            // Format-D lines only ever end at nodes of already-written pipes
            // (reversed duplicates) — no node is created from them.
            continue;
        };
        if z_seen.insert(pipe.end_node) {
            if let Some(node) = project.network.nodes.get_mut(id) {
                node.elevation = Length::from_m(pipe.z_end_m);
            }
            if matches!(pipe.kind, PipeKind::Stub) {
                z_from_format_d += 1;
            }
        } else if let Some(node) = project.network.nodes.get(id) {
            if (node.elevation.m() - pipe.z_end_m).abs() > 1e-9 {
                z_conflicts += 1;
            }
        }
    }

    if z_from_format_d > 0 {
        report.push(
            Severity::Info,
            None,
            "elevation-from-format-d",
            format!(
                "{z_from_format_d} node(s) received their elevation only from a format-D \
                 record (they are never the end node of an A/C record): the format keeps one z \
                 entry per pipe line including format-D lines"
            ),
        );
    }
    if z_conflicts > 0 {
        report.push(
            Severity::Guessed,
            None,
            "node-elevation-conflict",
            format!(
                "{z_conflicts} pipe record(s) disagree about the z of their end node; \
                 the first occurrence in file order was kept"
            ),
        );
    }

    // --- base pipes -------------------------------------------------------------
    let mut used_numbers: BTreeSet<String> = BTreeSet::new();
    let mut c_missing = 0usize;
    let mut connection_pipes = 0usize;
    for pipe in &base_pipes {
        // The feeding stub became `Emitter::connection` below.
        if connection_stubs
            .get(&pipe.end_node)
            .is_some_and(|stub| std::ptr::eq(*stub, *pipe))
        {
            connection_pipes += 1;
            continue;
        }
        let number = unique_pipe_number(pipe, &mut used_numbers)?;
        let role = match pipe.kind {
            // Format A/B carry the literal letter 'R' → role id 2
            // (Strangrohr); regular records carry F/V/H/Z.
            PipeKind::Regular(role) => PipeRole::from_legacy_letter(role.letter()),
            _ => PipeRole::Strangrohr,
        };
        let id_mm = seamless_id_mm(pipe.dn).ok_or_else(|| ImportError::Inconsistent {
            element: number.clone(),
            message: format!(
                "DN {} has no entry in the seamless DN→inner-diameter table \
                 (the default table)",
                pipe.dn
            ),
        })?;
        let friction_value = if pipe.c_value > 0.0 {
            Some(pipe.c_value)
        } else {
            c_missing += 1;
            None
        };

        // Invariant: both endpoints were created in the node pass above.
        let from = node_ids[&pipe.start_node];
        let to = node_ids[&pipe.end_node];
        let mut model = Pipe::new(ids.pipe(&number), number, from, to, role);
        model.nominal_dn = pipe.dn;
        model.inner_diameter = Length::from_mm(id_mm);
        // Hydraulically used length split: geometric 3-D length vs. the
        // folded-in extra length of col 84 (`L = len3d + col84 +
        // Σ eq(counts)`); the Σ eq part comes from `fittings` via the
        // catalog.
        model.length = Length::from_m(pipe.len3d_m);
        model.extra_equivalent_length = Length::from_m(pipe.total_len_m);
        model.fittings = fitting_counts(pipe);
        if hazen_williams {
            model.c_factor = friction_value;
        } else {
            // Method 1/2: the same column is the absolute roughness ε [mm]
            // (the XML reader reads `Roughness` instead of `C-Value`).
            model.roughness = friction_value.map(Length::from_mm);
        }
        // The DAT file names an AEQUIVAL conversion table (line 27), not a
        // catalog pipe series: leave `material` empty so the project table
        // prices the pipe. The table name is not a variant id and would otherwise
        // cause a permanent "not in the current catalog" warning.
        project.network.insert_pipe(model);
    }
    if c_missing > 0 {
        let (code, value, field) = if hazen_williams {
            (
                "c-factor-defaulted",
                "C = 120",
                "carry no C value (cols 36–42 empty); the project default C = 120 applies",
            )
        } else {
            (
                "roughness-defaulted",
                "the standard roughness",
                "carry no roughness value (cols 36–42 empty); the standard's default \
                 roughness applies",
            )
        };
        report.push(
            Severity::Info,
            None,
            code,
            format!("{c_missing} pipe record(s) {field} ({dat_method}). Default: {value}"),
        );
    }

    if connection_pipes > 0 {
        report.push(
            Severity::Info,
            None,
            "format-b-connection",
            format!(
                "{connection_pipes} format-B Zuleitung stub(s) folded into the sprinkler's \
                 undrawn arm-over connection (`Emitter::connection`), not a zero-length pipe \
                 "
            ),
        );
    }

    // --- read transform: Zuleitung stubs + moved emitters ------------------------
    let mut stub_targets: BTreeMap<usize, NodeId> = BTreeMap::new();
    if synthesize_stubs {
        let mut order: Vec<usize> = (0..sprinklers.len()).collect();
        // Appended node numbers run in ascending source-node order (the rule
        // behind most real stubs). The remaining numbers come from the
        // calculator's internal node walk, which the format does not pin down
        // — rows whose numbers differ are rescued by the source-node fallback
        // in `wasser_to_results`.
        order.sort_by_key(|&index| (sprinklers[index].node, index));
        let mut designation_ambiguous = 0usize;
        let mut designation_missing = 0usize;

        for (rank, &index) in order.iter().enumerate() {
            let sprinkler = sprinklers[index];
            let source = sprinkler.node;
            // Invariant: every sprinkler node was created in the node pass.
            let source_id = node_ids[&source];
            let target_number = base_max + 1 + rank as i32;
            let target_id = ensure_node(&mut project, &mut node_ids, &ids, target_number);

            // The new node sits at the source's point (the SPRINK.NEU stub
            // records print the source's z as `z_end`).
            if z_seen.contains(&source) {
                let z = project
                    .network
                    .nodes
                    .get(&source_id)
                    .map(|node| node.elevation);
                if let (Some(z), Some(_)) = (z, node_ids.get(&target_number)) {
                    if let Some(node) = project.network.nodes.get_mut(&target_id) {
                        node.elevation = z;
                    }
                    z_seen.insert(target_number);
                }
            }

            // Designation: the stub carries the Nummer/UnterNummer of the
            // branch record being processed — i.e. the marked (`*`) pipe at
            // the sprinkler's node. When several marked pipes touch that node
            // the choice is not reconstructible from the file; the first
            // (file order) is used and reported.
            let marked: Vec<&PipeRecord> = base_pipes
                .iter()
                .copied()
                .filter(|pipe| {
                    pipe.sprinkler_marker && (pipe.start_node == source || pipe.end_node == source)
                })
                .collect();
            if marked.len() > 1 {
                designation_ambiguous += 1;
            }
            let primary = marked.first().copied().or_else(|| {
                base_pipes
                    .iter()
                    .copied()
                    .find(|pipe| pipe.start_node == source || pipe.end_node == source)
            });
            if marked.is_empty() {
                designation_missing += 1;
            }
            let designation = match primary {
                Some(pipe) => pipe.kennung(),
                None => format!("Knoten {source}"),
            };

            let stub_number = format!("{} {}", designation, target_number);
            let mut stub = Pipe::new(
                ids.pipe(&stub_number),
                stub_number,
                source_id,
                target_id,
                // Format B is written with the literal 'R' and read as role 2.
                PipeRole::Strangrohr,
            );
            stub.nominal_dn = sprinkler.dn_zuleitung;
            let id_mm = seamless_id_mm(sprinkler.dn_zuleitung).ok_or_else(|| {
                ImportError::Inconsistent {
                    element: format!("sprinkler {}", sprinkler.internal_id),
                    message: format!(
                        "dNWertZuleitung = {} has no entry in the seamless DN→inner-diameter \
                         table (the default table)",
                        sprinkler.dn_zuleitung
                    ),
                }
            })?;
            stub.inner_diameter = Length::from_mm(id_mm);
            // Zero-length feed stub: SPRINK.NEU prints len3d 0.000 for it;
            // `spri-model` flags zero length as a legal `Nullelement` warning,
            // not an error.
            stub.length = Length::zero();
            let friction_value = primary.map(|pipe| pipe.c_value).filter(|c| *c > 0.0);
            if hazen_williams {
                stub.c_factor = friction_value;
            } else {
                stub.roughness = friction_value.map(Length::from_mm);
            }
            // No catalog series for a DAT stub.
            project.network.insert_pipe(stub);
            stub_targets.insert(index, target_id);
        }

        report.push(
            Severity::Info,
            None,
            "sprinkler-stub-transform",
            format!(
                "{} sprinkler(s) moved to appended nodes (base_max = {base_max}, new nodes \
                 from {}) with one zero-length Zuleitung stub each — the format's read transform \
                 so that every WASSER.DAT row maps to exactly \
                 one pipe",
                sprinklers.len(),
                base_max + 1
            ),
        );
        if designation_ambiguous > 0 {
            report.push(
                Severity::Guessed,
                None,
                "stub-designation-ambiguous",
                format!(
                    "{designation_ambiguous} sprinkler node(s) touch more than one `*`-marked \
                     branch pipe; the stub designation took the first (file order)"
                ),
            );
        }
        if designation_missing > 0 {
            report.push(
                Severity::Guessed,
                None,
                "stub-designation-missing",
                format!(
                    "{designation_missing} sprinkler node(s) have no `*`-marked branch pipe; \
                     the stub designation fell back to the first pipe touching the node"
                ),
            );
        }
    }

    // Nodes that no record (A/C or format-D) ever ends at — and that no stub
    // propagation reached — keep the default elevation (start-node z is not in
    // the files).
    let elevation_missing = node_ids.keys().filter(|n| !z_seen.contains(n)).count();
    if elevation_missing > 0 {
        report.push(
            Severity::Guessed,
            None,
            "node-elevation-missing",
            format!(
                "{elevation_missing} node(s) are never the end node of any pipe record \
                 (format-D included) and keep the default elevation 0 m \
                 (start-node z is not in the files)"
            ),
        );
    }

    // --- emitters ----------------------------------------------------------------
    let mut k_defaulted = 0usize;
    let mut min_pressure_absent = 0usize;
    // Folded format-B connection stubs by their WASSER node number. The stub
    // target node is removed from the model, so without this map a WASSER row
    // `tee → stub target` has no pipe to map to.
    let mut folded_connections: BTreeMap<i32, EmitterId> = BTreeMap::new();
    let mut connection_heights = 0usize;
    let mut connection_geometric_lengths = 0usize;
    let mut connection_stubs_without_dn = 0usize;
    for (index, sprinkler) in sprinklers.iter().enumerate() {
        // A format-B feeding stub becomes the emitter's undrawn connection;
        // the emitter then sits on the stub's start (tee) node, as the model's
        // `Emitter::connection` expects.
        let mut folded_target: Option<i32> = None;
        let (node_id, connection) = match stub_targets.get(&index) {
            Some(id) => (*id, None),
            None => match connection_stubs.get(&sprinkler.node) {
                Some(stub) => {
                    let tee = node_ids.get(&stub.start_node).copied().ok_or_else(|| {
                        ImportError::Inconsistent {
                            element: format!("sprinkler {}", sprinkler.internal_id),
                            message: format!(
                                "the feeding Zuleitung stub starts at node {}, which is not in \
                                 the network",
                                stub.start_node
                            ),
                        }
                    })?;
                    let dn = if stub.dn > 0 {
                        stub.dn
                    } else {
                        sprinkler.dn_zuleitung
                    };
                    if dn <= 0 {
                        connection_stubs_without_dn += 1;
                    }
                    if stub.len3d_m.is_finite() && stub.len3d_m > 0.0 {
                        connection_geometric_lengths += 1;
                    }
                    folded_target = Some(sprinkler.node);
                    // The stub's `z_end_m` is the sprinkler node's elevation
                    // (set in the elevation pass above), so the folded
                    // connection carries the riser/drop as its static head:
                    // positive = head above the tee (`EmitterConnection` docs).
                    // No height is lost.
                    let height_m = match (
                        project.network.nodes.get(&tee),
                        node_ids
                            .get(&sprinkler.node)
                            .and_then(|id| project.network.nodes.get(id)),
                    ) {
                        (Some(start), Some(end)) => end.elevation.m() - start.elevation.m(),
                        _ => 0.0,
                    };
                    if height_m.abs() >= 1e-3 {
                        connection_heights += 1;
                    }
                    (
                        tee,
                        Some(EmitterConnection {
                            // The DAT contract is `L = len3d + col84 +
                            // Σ eq(counts)`. A format-B stub may carry its real
                            // geometric length in `len3d_m`; both it and the
                            // packed fitting counts are kept.
                            equivalent_length_m: stub.total_len_m.max(0.0)
                                + stub.len3d_m.max(0.0)
                                + stub_fitting_length_m(stub, dn),
                            nominal_dn: u32::try_from(dn).unwrap_or(0),
                            c_factor: (hazen_williams && stub.c_value > 0.0)
                                .then_some(stub.c_value),
                            height_m,
                            elbow_count: 0,
                            series: None,
                        }),
                    )
                }
                None => (
                    node_ids.get(&sprinkler.node).copied().ok_or_else(|| {
                        ImportError::Inconsistent {
                            element: format!("sprinkler {}", sprinkler.internal_id),
                            message: format!(
                                "node {} is not a node of the network",
                                sprinkler.node
                            ),
                        }
                    })?,
                    None,
                ),
            },
        };
        // The writer's `5001 + n` id travels twice in the record; the reader
        // ignores it and recomputes ids — we keep the file's id as the
        // presentation number because it is what the cross-checks and the
        // WASSER marker refer to.
        let number = if sprinkler.internal_id > 0 {
            format!("S{}", sprinkler.internal_id)
        } else {
            format!("S{}", 5001 + index)
        };
        // Lechler nozzles use the exponent law Q = K·p^0.4, standard
        // sprinklers Q = K·p^0.5.
        let kind = if sprinkler.lechler {
            EmitterKind::Nozzle
        } else {
            EmitterKind::Sprinkler
        };
        let k = if sprinkler.k_factor != 0.0 {
            sprinkler.k_factor
        } else {
            k_defaulted += 1;
            // `(K == 0) → 80.0` (the format's default K).
            80.0
        };
        let exponent = if sprinkler.lechler { 0.4 } else { 0.5 };

        let mut emitter = Emitter::new(ids.emitter(&number), number, kind, node_id);
        emitter.connection = connection;
        emitter.k_factor = KFactor::from_l_min_bar(k, exponent);
        if sprinkler.mindestdruck_bar > 0.0 {
            emitter.min_pressure = Some(Pressure::from_bar(sprinkler.mindestdruck_bar));
        } else {
            // The reader would default to 0.5 bar; the model keeps "no value"
            // as policy (`spri_model::Emitter::min_pressure`).
            min_pressure_absent += 1;
        }
        // Design flow: written negative; its magnitude is the required
        // discharge of this sprinkler.
        emitter.min_flow = Flow::from_l_min(sprinkler.flow_l_min.abs());
        let curve = sprinkler.curve_name.trim();
        if !curve.is_empty() {
            emitter.type_name = Some(curve.to_string());
        }
        if let Some(target) = folded_target {
            folded_connections.insert(target, emitter.id);
        }
        project.network.insert_emitter(emitter);
    }
    if k_defaulted > 0 {
        report.push(
            Severity::Info,
            None,
            "k-factor-defaulted",
            format!(
                "{k_defaulted} sprinkler record(s) carry K = 0; defaulted to K = 80 \
                 l/(min·bar^0.5)"
            ),
        );
    }
    if min_pressure_absent > 0 {
        report.push(
            Severity::Info,
            None,
            "min-pressure-absent",
            format!(
                "{min_pressure_absent} sprinkler record(s) give no Mindestdruck; stored as \
                 `None` (the format-0.5 bar default would otherwise apply)"
            ),
        );
    }
    if connection_heights > 0 {
        report.push(
            Severity::Info,
            None,
            "format-b-connection-height",
            format!(
                "{connection_heights} format-B Zuleitung stub(s) were folded into the \
                 sprinkler's undrawn connection **with** their stored height (z_end − tee z; \
                 positive = head above the tee), so no riser/drop is lost \
                 "
            ),
        );
    }
    if connection_geometric_lengths > 0 {
        report.push(
            Severity::Info,
            None,
            "format-b-connection-len3d",
            format!(
                "{connection_geometric_lengths} format-B Zuleitung stub(s) carried a geometric \
                 length (len3d); it is folded into the undrawn connection together with col 84 \
                 and the priced fitting counts"
            ),
        );
    }
    if connection_stubs_without_dn > 0 {
        report.push(
            Severity::Guessed,
            None,
            "format-b-connection-no-dn",
            format!(
                "{connection_stubs_without_dn} format-B Zuleitung stub(s) name neither a DN nor \
                 a `dNWertZuleitung`; the folded connection has DN 0 and is not calculated \
                 (its length/height are kept in the model but the solver needs a diameter)"
            ),
        );
    }

    // The format-B stub target only existed to carry the undrawn connection.
    // Its connection now lives on the emitter, so an isolated target node
    // would otherwise be reported as a disconnected network part.
    for stub in connection_stubs.values() {
        let Some(id) = node_ids.get(&stub.end_node).copied() else {
            continue;
        };
        let connected = project
            .network
            .pipes
            .values()
            .any(|pipe| pipe.from == id || pipe.to == id)
            || project
                .network
                .emitters
                .values()
                .any(|emitter| emitter.node == id);
        if !connected {
            project.network.nodes.remove(&id);
        }
    }

    // --- water supply at the key node (Einspeisepunkt) ---------------------------
    let feeding = sprink.key_node.feeding_point;
    let feeding_id = node_ids
        .get(&feeding)
        .copied()
        .ok_or_else(|| ImportError::Inconsistent {
            element: "Sprink.dat key-node line (line 28)".to_string(),
            message: format!(
                "feeding point (Einspeisepunkt) {feeding} is not a node of the network"
            ),
        })?;
    let grid_id = input.pumpe_akt.as_ref().map(|pump| pump.grid_id());
    let mut supply = Supply::new(ids.supply("E0"), "E0", feeding_id);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(sprink.key_node.pump_pressure_bar));
    project.network.insert_supply(supply);
    if sprink.key_node.pump_pressure_bar <= 0.0 {
        let curve = match grid_id {
            Some(id) => format!(
                "; the run uses pump curve (Kennlinie) id {id} \
                 (PumpeAkt.DAT), whose points live in PUMPKENN.DAT and are not part of the \
                 exchange set"
            ),
            None => String::new(),
        };
        report.push(
            Severity::Guessed,
            Some("Sprink.dat key-node line (line 28)".to_string()),
            "supply-pressure-zero",
            format!(
                "key-node pump pressure (druckAnPumpe) is {} bar; the supply is stored as a \
                 fixed pressure of 0 bar{curve}",
                sprink.key_node.pump_pressure_bar
            ),
        );
    }
    if let Some(id) = grid_id {
        if sprink.line17.pumpen_kennlinie != 0 && sprink.line17.pumpen_kennlinie != id {
            report.push(
                Severity::Guessed,
                Some("PumpeAkt.DAT".to_string()),
                "pump-curve-id-mismatch",
                format!(
                    "PumpeAkt.DAT pump-curve id {id} differs from Sprink.dat line 17 \
                     pumpen_kennlinie {}",
                    sprink.line17.pumpen_kennlinie
                ),
            );
        } else {
            report.push(
                Severity::Info,
                Some("PumpeAkt.DAT".to_string()),
                "pump-curve-id",
                format!("pump curve (Kennlinie) id {id} (PumpeAkt.DAT)"),
            );
        }
    }

    // --- header --------------------------------------------------------------------
    let header = &mut project.header;
    let strings = &sprink.project;
    if !strings.projektnummer.trim().is_empty() {
        header.project_number = trim(&strings.projektnummer);
    }
    if !strings.objekt.trim().is_empty() {
        header.object_name = trim(&strings.objekt);
    }
    if !strings.gebaeude.trim().is_empty() {
        header.building_name = trim(&strings.gebaeude);
    }
    if !strings.datum.trim().is_empty() {
        header.date = trim(&strings.datum);
    }
    if !strings.sachbearbeiter.trim().is_empty() {
        header.clerk = trim(&strings.sachbearbeiter);
    }
    if !strings.brandgefahr.trim().is_empty() {
        header.hazard_class = trim(&strings.brandgefahr);
    }
    // Established equivalences (`spri_model::ProjectHeader` field docs).
    if !strings.sprueh_wasser_bezeichnung.trim().is_empty() {
        header.fluid_name = trim(&strings.sprueh_wasser_bezeichnung);
    }
    if !strings.rohre_nach_din.trim().is_empty() {
        header.pipe_standard = trim(&strings.rohre_nach_din);
    }
    if !strings.lagergut.trim().is_empty() {
        header.storage_type = trim(&strings.lagergut);
        report.push(
            Severity::Info,
            Some("Sprink.dat line 13 (lagergut)".to_string()),
            "storage-type-mapped",
            "project string `lagergut` (stored goods) mapped to `ProjectHeader::storage_type`"
                .to_string(),
        );
    }
    // Fluid properties only when the file actually writes them (they are 0
    // unless a foam system).
    if sprink.line27.fluid_dichte > 0.0 {
        header.fluid_density = Density::from_kg_m3(sprink.line27.fluid_dichte);
    }
    if sprink.line27.viskositaet > 0.0 {
        header.fluid_viscosity = Viscosity::from_mm2_s(sprink.line27.viskositaet);
    }
    // The final-line field 6 is the project's friction method: `Method` 0/1/2
    // in the later revision, the `schaumLoeschAnlage` 0/1 flag (same meaning
    // for 0/1) in the older one. One source: the typed header field, never a
    // second stored copy (`dat_method` is read before the pipe loop because it
    // decides the meaning of the C column).
    header.set_dat_method(dat_method);
    // The first pipe roughness is the project default for pipes without a
    // value.
    if !hazen_williams && header.default_roughness.is_none() {
        header.default_roughness = project
            .network
            .pipes
            .values()
            .find_map(|pipe| pipe.roughness);
    }
    report.push(
        Severity::Info,
        Some("Sprink.dat line 27 (Method)".to_string()),
        "friction-method",
        match header.friction_method {
            spri_model::FrictionMethod::HazenWilliams => {
                "final-line field 6 = 0 → Hazen–Williams (water)".to_string()
            }
            spri_model::FrictionMethod::DarcyWeisbach => {
                "final-line field 6 = 1 → Darcy–Weisbach (v5.23: foam flag)".to_string()
            }
            spri_model::FrictionMethod::PowerLaw => {
                "final-line field 6 = 2 → power-law premix".to_string()
            }
        },
    );
    // Method 2 reads the premix table by id (field 9, column 50). Resolve it
    // to the stored project reference so the power-law method keeps its fluid
    // data and survives a dialog round trip.
    if header.friction_method == spri_model::FrictionMethod::PowerLaw {
        if let Some(id) = sprink.line27.premix_id.filter(|id| *id > 0) {
            if let Some(Ok(premix)) = spri_catalog::premix::premix_reference(
                id as u32,
                spri_model::NonNewtonianCorrection::None,
            ) {
                header.fluid_name = premix.name.clone();
                header.fluid_density = Density::from_kg_m3(premix.density_kg_m3);
                header.foam_enabled = true;
                header
                    .foam
                    .get_or_insert_with(spri_model::FoamData::default)
                    .premix = Some(premix);
            } else {
                report.push(
                    Severity::Unmapped,
                    Some("Sprink.dat line 27 (premix id)".to_string()),
                    "unknown-premix-id",
                    format!("Method = 2 but premix id {id} is not in the shipped PREMIX table"),
                );
            }
        }
    }
    // `rohrrauigkeit` is a free report string (1200 in the known files while
    // every pipe carries C = 120 — relation open): left untouched, kept in
    // legacy.

    // --- inner-diameter table note -------------------------------------------------
    let conversion_table_id = sprink.line27.conversion_table_id;
    let severity = if matches!(conversion_table_id, 2 | 3) {
        Severity::Info
    } else {
        Severity::Guessed
    };
    report.push(
        severity,
        Some("Sprink.dat line 27".to_string()),
        "inner-diameter-table",
        format!(
            "inner diameters taken from the seamless table \
             (the default table, identical `U_` column in all shipped tables); \
             the pipe series stays empty and the \
             project table (line 27 conversionTableID) prices the pipes; \
             conversionTableID in the file = {conversion_table_id}"
        ),
    );

    // --- companion-file cross-checks (counts) --------------------------------------
    if let Some(rohre) = &input.rohre {
        if rohre.rows.len() != base_pipes.len() {
            report.push(
                Severity::Guessed,
                Some("Rohre.dat".to_string()),
                "rohre-count-mismatch",
                format!(
                    "Rohre.dat lists {} pipe row(s) but {} pipe record(s) were imported \
                     (rows should be exactly the A+C records)",
                    rohre.rows.len(),
                    base_pipes.len()
                ),
            );
        }
    }
    if let Some(formst) = &input.formst {
        let packed: i64 = base_pipes.iter().map(|pipe| pipe.fitting_total()).sum();
        if formst.total_uses() != packed {
            report.push(
                Severity::Guessed,
                Some("FormSt.dat".to_string()),
                "formst-count-mismatch",
                format!(
                    "FormSt.dat ΣAnzahl = {} but the packed fitting counts sum to {} \
                     (they are normally equal)",
                    formst.total_uses(),
                    packed
                ),
            );
        }
    }

    // --- lossless legacy ------------------------------------------------------------
    let legacy = &mut project.legacy;
    if !folded_connections.is_empty() {
        // Target WASSER node number → emitter id. The target node itself is
        // removed (the connection lives on the emitter), but a replay of
        // WASSER.DAT still has one row per stub. Keeping the map lets
        // `wasser_to_results` report it as the connection instead of failing or
        // matching an unrelated branch pipe.
        let map: BTreeMap<String, String> = folded_connections
            .iter()
            .map(|(target, emitter)| (target.to_string(), emitter.as_uuid().to_string()))
            .collect();
        legacy.insert("dat.connectionStubs".to_string(), serde_json::json!(map));
    }
    legacy.insert(
        "dat.projectStrings".to_string(),
        serde_json::json!({
            "projektnummer": strings.projektnummer,
            "bauvorhaben1": strings.bauvorhaben1,
            "bauvorhaben2": strings.bauvorhaben2,
            "bauvorhaben3": strings.bauvorhaben3,
            "objekt": strings.objekt,
            "gebaeude": strings.gebaeude,
            "datum": strings.datum,
            "sachbearbeiter": strings.sachbearbeiter,
            "spruehWasserBezeichnung": strings.sprueh_wasser_bezeichnung,
            "spruehWasserGroesse": strings.sprueh_wasser_groesse,
            "brandgefahr": strings.brandgefahr,
            "lagergut": strings.lagergut,
            "rohrrauigkeit": strings.rohrrauigkeit,
            "rohreNachDIN": strings.rohre_nach_din,
            "wassermengeFuerHydrant": strings.wassermenge_fuer_hydrant,
        }),
    );
    let line17 = &sprink.line17;
    legacy.insert(
        "dat.line17".to_string(),
        serde_json::json!({
            "rohrNrHydrant": line17.rohr_nr_hydrant,
            "sprinklerNrHydrant": line17.sprinkler_nr_hydrant,
            "nrStartSeiteTabelle": line17.nr_start_seite_tabelle,
            "nrStartSeiteRohrListe": line17.nr_start_seite_rohr_liste,
            "pumpenKennlinie": line17.pumpen_kennlinie,
            "grenzwertPumpenKennlinie": line17.grenzwert_pumpen_kennlinie,
        }),
    );
    legacy.insert(
        "dat.regelschutz".to_string(),
        regelschutz_json(&sprink.regelschutz),
    );
    let line27 = &sprink.line27;
    legacy.insert(
        "dat.line27".to_string(),
        serde_json::json!({
            "anlagenart": line27.anlagenart,
            "conversionTableID": line27.conversion_table_id,
            "legacyField3": line27.legacy_field3,
            "wirkflaeche": line27.wirkflaeche,
            "nrWirkflaeche": line27.nr_wirkflaeche,
            "schaumLoeschAnlage": line27.schaum_loesch_anlage,
            "method": line27.method(),
            "premixId": line27.premix_id,
            "fluidDichte": line27.fluid_dichte,
            "viskositaet": line27.viskositaet,
        }),
    );
    // The calculator `Anlagenart` is 0-based; the `DAT` field is 1-based.
    // Subtract once, here, and map through the table shared with
    // `spri_calc::valve_kind_from_anlagenart`.
    let anlagenart = spri_model::anlagenart_from_dat_field(sprink.line27.anlagenart);
    let mut plugin_settings = serde_json::json!({
        "system": spri_model::system_type_slug_from_anlagenart(anlagenart),
    });
    if spri_model::anlagenart_has_quick_opener(anlagenart) {
        // `TrockenanlageMitSchnelloeffner` is the dry system type plus the
        // accelerator flag in the plugin model.
        plugin_settings["dry_accelerator"] = serde_json::json!(true);
    }
    // Key read by `spri-ocs/src/setup/command.rs::settings_of`; a partial
    // object is valid because `PluginSettings` is `#[serde(default)]`.
    legacy.insert("ocs.plugin_settings".to_string(), plugin_settings);

    let key_node = &sprink.key_node;
    legacy.insert(
        "dat.keyNode".to_string(),
        serde_json::json!({
            "feedingPoint": key_node.feeding_point,
            "berechnungsartPlus1": key_node.berechnungsart_plus1,
            "keyNodeIndex": key_node.key_node_index,
            "pumpPressureBar": key_node.pump_pressure_bar,
            "sprinklerFliesszeitId": key_node.sprinkler_fliesszeit_id,
            "valveOrNearestPipe": key_node.valve_or_nearest_pipe,
            "modeFlag": key_node.mode_flag,
        }),
    );
    legacy.insert(
        "dat.gitterLine".to_string(),
        serde_json::json!(sprink.gitter_line),
    );
    if let Some(pump) = &input.pumpe_akt {
        let value = match pump {
            PumpeAktDat::Single { grid_id } => {
                serde_json::json!({ "shape": "2009-single", "gridId": grid_id })
            }
            PumpeAktDat::V523 {
                grid_id,
                curve,
                tail_id,
            } => {
                let groups: Option<Vec<serde_json::Value>> = curve.as_ref().map(|grid| {
                    grid.groups
                        .iter()
                        .map(|group| {
                            serde_json::json!([
                                group.values[0],
                                group.values[1],
                                group.values[2],
                                group.indices[0],
                                group.indices[1]
                            ])
                        })
                        .collect()
                });
                serde_json::json!({
                    "shape": "v5.23",
                    "gridId": grid_id,
                    "tailId": tail_id,
                    "curve": groups,
                })
            }
        };
        legacy.insert("dat.pumpeAkt".to_string(), value);
    }
    report.push(
        Severity::Unmapped,
        None,
        "kept-in-legacy",
        "not yet typed, kept losslessly in Project::legacy: dat.line17 (hydrant ids, report \
         pages, pump-curve limit), dat.regelschutz (the nine Regelschutz rows, lines 18–26), \
         dat.line27, dat.keyNode, dat.gitterLine, dat.projectStrings (incl. bauvorhaben1–3, \
         spruehWasserGroesse, rohrrauigkeit, wassermengeFuerHydrant), dat.pumpeAkt"
            .to_string(),
    );

    Ok(ImportResult { project, report })
}

/// The nine Regelschutz rows as one JSON value (legacy storage).
fn regelschutz_json(rows: &RegelschutzRows) -> serde_json::Value {
    serde_json::json!({
        "lagerhoehen_m": rows.lagerhoehen_m.as_array(),
        "wasserBeaufschlagung_l_min_m2": rows.wasser_beaufschlagung_l_min_m2.as_array(),
        "wirkflaeche_m2": rows.wirkflaeche_m2.as_array(),
        "maxSchutzflaeche_m2": rows.max_schutzflaeche_m2.as_array(),
        "anzSprinklerInWirkflaeche": rows.anz_sprinkler_in_wirkflaeche.as_array(),
        "anzZusaetzlicherSprinkler": rows.anz_zusaetzlicher_sprinkler.as_array(),
        "anzSprinklerHydrantBerechnung": rows.anz_sprinkler_hydrant_berechnung.as_array(),
        "anzGeschlossenerEbenen": rows.anz_geschlossener_ebenen.as_array(),
        "maxSprinklerAbstand_m": rows.max_sprinkler_abstand_m.as_array(),
    })
}

/// Node-number and pipe indexes used to resolve [`WasserDat`] rows.
#[derive(Default)]
struct RowIndex {
    /// Legacy node number → node id (duplicates: first wins).
    node_by_number: BTreeMap<i32, NodeId>,
    /// `(from, to)` node-number pair → pipes with that orientation.
    by_pair: BTreeMap<(i32, i32), Vec<PipeId>>,
    /// Pipes leaving a node (used by the sprinkler-stub fallback).
    pipes_from: BTreeMap<NodeId, Vec<PipeId>>,
    /// Emitters attached to a node.
    emitters_by_node: BTreeMap<NodeId, Vec<EmitterId>>,
    /// Folded format-B connection stubs: WASSER target node number → emitter
    /// (the target node is removed from the model; `dat.connectionStubs`).
    folded_connections: BTreeMap<i32, EmitterId>,
}

/// What one `WASSER.DAT` row maps to.
enum WasserTarget {
    /// A written pipe; `true` when the row runs opposite to the pipe.
    Pipe(PipeId, bool),
    /// A folded format-B connection stub: the row is the emitter's feed.
    Connection(EmitterId),
}

impl RowIndex {
    fn build(project: &Project) -> Self {
        let mut index = RowIndex::default();
        for node in project.network.nodes.values() {
            if let Ok(number) = node.number.parse::<i32>() {
                index.node_by_number.entry(number).or_insert(node.id);
            }
        }
        for pipe in project.network.pipes.values() {
            // Number each endpoint through the node map so only nodes with a
            // numeric presentation number participate in pair lookups.
            if let (Some(a), Some(b)) = (
                Self::number_of(project, pipe.from),
                Self::number_of(project, pipe.to),
            ) {
                index.by_pair.entry((a, b)).or_default().push(pipe.id);
                index.pipes_from.entry(pipe.from).or_default().push(pipe.id);
            }
        }
        for emitter in project.network.emitters.values() {
            index
                .emitters_by_node
                .entry(emitter.node)
                .or_default()
                .push(emitter.id);
        }
        if let Some(map) = project
            .legacy
            .get("dat.connectionStubs")
            .and_then(serde_json::Value::as_object)
        {
            for (target, id) in map {
                let (Ok(target), Some(id)) = (target.parse::<i32>(), id.as_str()) else {
                    continue;
                };
                let Ok(uuid) = uuid::Uuid::parse_str(id) else {
                    continue;
                };
                let emitter = EmitterId::from_uuid(uuid);
                if project.network.emitters.contains_key(&emitter) {
                    index.folded_connections.insert(target, emitter);
                }
            }
        }
        index
    }

    fn number_of(project: &Project, id: NodeId) -> Option<i32> {
        project.network.nodes.get(&id)?.number.parse::<i32>().ok()
    }

    /// Resolves one WASSER.DAT row to a pipe or a folded connection.
    ///
    /// 0. a **folded format-B connection stub** (`dat.connectionStubs`): the
    ///    row is the emitter's feed (the stub target node no longer exists),
    /// 1. exact `(node_a, node_b)` pair,
    /// 2. the reversed pair (older rows follow the stored orientation, but be
    ///    tolerant; the caller flips signs),
    /// 3. **stub fallback**: rows of Zuleitung stubs whose appended node number
    ///    we could not reproduce (the calculator numbers those from its
    ///    internal node walk, which the format does not pin down); match by the
    ///    unique stub pipe leaving `node_a` toward an emitter.
    ///
    /// No candidate at all or more than one → [`ImportError::Inconsistent`].
    fn resolve(&self, row: &WasserRecord, project: &Project) -> Result<WasserTarget, ImportError> {
        let element = format!("WASSER.DAT row {} {}", row.node_a, row.node_b);
        if let Some(emitter) = self.folded_connections.get(&row.node_b) {
            return Ok(WasserTarget::Connection(*emitter));
        }
        if let Some(ids) = self.by_pair.get(&(row.node_a, row.node_b)) {
            return unique_id(ids, &element).map(|id| WasserTarget::Pipe(id, false));
        }
        if let Some(ids) = self.by_pair.get(&(row.node_b, row.node_a)) {
            return unique_id(ids, &element).map(|id| WasserTarget::Pipe(id, true));
        }
        if let Some(from_id) = self.node_by_number.get(&row.node_a) {
            if let Some(leaving) = self.pipes_from.get(from_id) {
                let candidates: Vec<PipeId> = leaving
                    .iter()
                    .copied()
                    .filter(|id| {
                        project
                            .network
                            .pipes
                            .get(id)
                            .map(|pipe| self.emitters_by_node.contains_key(&pipe.to))
                            .unwrap_or(false)
                    })
                    .collect();
                if let Ok(id) = unique_id(&candidates, &element) {
                    return Ok(WasserTarget::Pipe(id, false));
                }
            }
        }
        Err(ImportError::Inconsistent {
            element,
            message: "no project pipe has this node pair, and no unique sprinkler-stub \
                      pipe leaves node_a toward an emitter"
                .to_string(),
        })
    }
}

fn unique_id(ids: &[PipeId], element: &str) -> Result<PipeId, ImportError> {
    match ids {
        [id] => Ok(*id),
        [] => Err(ImportError::Inconsistent {
            element: element.to_string(),
            message: "no project pipe has this node pair".to_string(),
        }),
        _ => Err(ImportError::Inconsistent {
            element: element.to_string(),
            message: format!("{} project pipes share this node pair", ids.len()),
        }),
    }
}

/// Maps `WASSER.DAT` result rows onto the project's ids.
///
/// * **Pipes**: each row's `(node_a, node_b)` pair is matched to exactly one
///   project pipe (see [`RowIndex::resolve`]); a pipe that would receive a
///   second row is an error, which enforces the 1:1 requirement (`WASSER` rows
///   = A+C records + one stub per sprinkler). A row stored in the opposite
///   orientation flips the signs of Q and Δp.
/// * [`PipeResult::flow`] is the row's Q [l/min → m³/s] (signed in the stored
///   orientation), [`PipeResult::velocity_m_s`] the row's velocity magnitude,
///   and [`PipeResult::friction_loss`] the row's Δp [bar → Pa]. `WASSER.DAT`
///   carries **friction only** — the elevation head lives in the pressure
///   fields — so `static_loss` stays 0 and `total_loss` equals the friction
///   loss as printed.
/// * **Node pressures**: the row's pressure field is the pressure at its
///   `node_b`; it is written to the corresponding end of the matched pipe
///   (first row wins for a node seen from several pipes).
/// * **Emitters**: a stub row feeds the sprinkler behind it, so a row whose
///   pressure side carries exactly one emitter also fills its
///   [`EmitterResult`] (flow = discharged flow, pressure = available
///   pressure at the stub target node, `Q = K·√p`).
///
/// The marker line and the two trailer values are not part of the per-element
/// results; the marker number is kept in the settings fingerprint instead.
///
/// # Errors
///
/// [`ImportError::Inconsistent`] when a row matches no pipe, matches
/// ambiguously, or duplicates a pipe that already has a result.
pub fn wasser_to_results(w: &WasserDat, project: &Project) -> Result<Results, ImportError> {
    let index = RowIndex::build(project);
    let mut results = Results::new(format!(
        "WASSER.DAT (terminator marker node {})",
        w.marker_node
    ));

    for row in &w.records {
        let (pipe_id, reversed) = match index.resolve(row, project)? {
            WasserTarget::Pipe(id, reversed) => (id, reversed),
            WasserTarget::Connection(emitter_id) => {
                if results.emitter.contains_key(&emitter_id) {
                    return Err(ImportError::Inconsistent {
                        element: format!("WASSER.DAT row {} {}", row.node_a, row.node_b),
                        message: "maps to a format-B connection which already has a result"
                            .to_string(),
                    });
                }
                results.emitter.insert(
                    emitter_id,
                    EmitterResult {
                        flow: Flow::from_l_min(row.flow_l_min.abs()),
                        pressure: Pressure::from_bar(row.pressure_at_node_b_bar),
                        connected: true,
                    },
                );
                continue;
            }
        };
        if results.pipe.contains_key(&pipe_id) {
            let number = project
                .network
                .pipes
                .get(&pipe_id)
                .map(|pipe| pipe.number.clone())
                .unwrap_or_default();
            return Err(ImportError::Inconsistent {
                element: format!("WASSER.DAT row {} {}", row.node_a, row.node_b),
                message: format!(
                    "maps to pipe '{number}' which already has a result \
                     (duplicate node pair in the project?)"
                ),
            });
        }
        let pipe =
            project
                .network
                .pipes
                .get(&pipe_id)
                .ok_or_else(|| ImportError::Inconsistent {
                    element: format!("WASSER.DAT row {} {}", row.node_a, row.node_b),
                    message: "matched pipe vanished from the project".to_string(),
                })?;

        let (flow_l_min, dp_bar) = if reversed {
            (-row.flow_l_min, -row.pressure_loss_a_to_b_bar)
        } else {
            (row.flow_l_min, row.pressure_loss_a_to_b_bar)
        };
        results.pipe.insert(
            pipe_id,
            PipeResult {
                flow: Flow::from_l_min(flow_l_min),
                velocity_m_s: row.velocity_m_s,
                friction_loss: Pressure::from_bar(dp_bar),
                static_loss: Pressure::zero(),
                total_loss: Pressure::from_bar(dp_bar),
            },
        );

        // The row's pressure field is the pressure at its `node_b` side of the
        // matched pipe.
        let pressure_node = if reversed { pipe.from } else { pipe.to };
        let pressure = Pressure::from_bar(row.pressure_at_node_b_bar);
        results.node.entry(pressure_node).or_insert(NodeResult {
            pressure,
            velocity_pressure: None,
            head_m: None,
            connected: true,
        });

        // A stub row is the sprinkler's feed: one emitter at that node gets
        // flow and pressure.
        // An emitter with an undrawn connection is fed by the connection row
        // (`dat.connectionStubs`), not by the branch row that happens to end
        // on its tee node.
        if let Some(ids) = index.emitters_by_node.get(&pressure_node) {
            if let [emitter_id] = ids.as_slice() {
                let has_connection = project
                    .network
                    .emitters
                    .get(emitter_id)
                    .is_some_and(|emitter| emitter.connection.is_some());
                if !has_connection {
                    results.emitter.insert(
                        *emitter_id,
                        EmitterResult {
                            flow: Flow::from_l_min(flow_l_min.abs()),
                            pressure,
                            connected: true,
                        },
                    );
                }
            }
        }
    }

    // --- summary -----------------------------------------------------------------
    let mut min_pa: Option<f64> = None;
    let mut max_pa: Option<f64> = None;
    for node in results.node.values() {
        let pa = node.pressure.pa();
        min_pa = Some(match min_pa {
            Some(current) => current.min(pa),
            None => pa,
        });
        max_pa = Some(match max_pa {
            Some(current) => current.max(pa),
            None => pa,
        });
    }
    if let Some(pa) = min_pa {
        results.summary.min_node_pressure = Pressure::from_pa(pa);
    }
    if let Some(pa) = max_pa {
        results.summary.max_node_pressure = Pressure::from_pa(pa);
    }
    results.summary.total_demand = results
        .emitter
        .values()
        .fold(Flow::zero(), |sum, emitter| sum + emitter.flow);
    // Net outflow at each supply node (positive = water entering the network);
    // rows store Q signed in the pipe's own from→to orientation.
    let mut total_supply = Flow::zero();
    for supply in project.network.supplies.values() {
        let mut net = 0.0;
        for pipe in project.network.pipes.values() {
            if let Some(result) = results.pipe.get(&pipe.id) {
                if pipe.from == supply.node {
                    net += result.flow.m3_s();
                }
                if pipe.to == supply.node {
                    net -= result.flow.m3_s();
                }
            }
        }
        total_supply += Flow::from_m3_s(net);
    }
    results.summary.total_supply = total_supply;
    // `WASSER.DAT` is only written after a successful run (its terminator and
    // trailers exist only then), so the imported run counts as converged;
    // iteration counts are not in the file.
    results.summary.converged = true;
    results.summary.iterations = None;

    Ok(results)
}
