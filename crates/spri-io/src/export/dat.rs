//! `Project` → `Sprink.dat` (+ `PumpeAkt.DAT`) for the calculation program.
//!
//! This is the reverse of [`crate::import::dat::sprink_dat_to_project`]. It
//! writes the exchange set the calculation program reads: line 27 with the
//! typed friction `Method`, fluid density/viscosity (Darcy / power law) and
//! premix id, the pipe records with the packed fitting counts and the
//! sprinkler records with their design requirements.
//!
//! # What the exporter can and cannot reproduce
//!
//! The import is deliberately not byte-lossless: it folds the reader's
//! transform (one zero-length `Zuleitung` stub per sprinkler) back onto the
//! model, drops format-D reverse duplicates, and ignores the `Rohre.dat` /
//! `FormSt.dat` report files (they are regenerated, they are not hydraulic
//! input). The exporter therefore writes a **canonical** set:
//!
//! * base pipes as format A/C (the imported `Zuleitung` stubs are folded back
//!   onto the sprinkler node and written as the newer format-B stubs again);
//! * one sprinkler record per emitter;
//! * no format-D duplicates (they carry no hydraulics) — except one reverse
//!   line for nodes whose elevation only a start-node z can carry (the reader
//!   reads z from the end node of every line);
//! * the format-C water hint (column 12) is written blank —
//!   the importer has no model field for it and the program derives it itself;
//! * inline valves become packed fitting counts on the smaller incident pipe
//!   (alarm/globe → `Ventil`/system column, gate → `Schieber`,
//!   check/butterfly → `Klappe`); a manual valve length is added to that
//!   pipe's extra equivalent length, corrected by the same `k_C` the solver
//!   uses;
//! * a pipe with an element-stored fitting length
//!   (`Pipe::fittings_length_override`) writes **zero** packed counts and the
//!   stored length in col 84 — never both, so a re-import prices the fittings
//!   once; custom fittings are folded into col 84 too;
//! * a sprinkler arm-over connection (`Emitter::connection`) becomes a format-B
//!   `Zuleitung` stub with its DN, equivalent length and the friction column
//!   of the selected method (C or roughness ε);
//! * pumps are **not** written: the curve lives in the installation's
//!   `PUMPKENN.DAT` and is referenced by line 17 / `PumpeAkt.DAT` (a report
//!   note is produced).
//!
//! # Equivalent-length table
//!
//! The calculation program looks the fitting lengths up in **its own**
//! `AEQUIVAL.dat`, using line 27 field 2 (`conversionTableID`). The exporter
//! writes the id from the project's table snapshot
//! ([`spri_model::ProjectTables::equivalent_length`], its
//! [`spri_model::TableSource`]) and refuses when the snapshot has no
//! exchange-file id. A comparison is only valid when that table exists in the
//! target installation with the same values.
//!
//! # Supply / calculation mode
//!
//! [`ExportSupplyMode`] chooses line 28 field 2, i.e. what the calculation
//! program computes:
//! * [`ExportSupplyMode::RequiredPressure`] → field 2 = 1 (`berechnungsart 0`):
//!   the program computes the **required pressure at the feeding point** from
//!   each sprinkler's own effective requirement
//!   `max(K·p_minⁿ, |q_input|, area·density)` — our
//!   `CalcMode::RequiredSupplyForRequiredFlows`
//!   (`spri_calc::required_supply_pressure_bar`), not the older single-target
//!   `CalcMode::RequiredSupplyPressure`;
//! * [`ExportSupplyMode::GivenPressure`] → field 2 = 2 (`berechnungsart 1`):
//!   the program uses the fixed supply pressure written to line 28 field 4 and
//!   computes the flows (our `CalcMode::GivenSupplyPressure`).
//!
//! Imported projects keep their `dat.keyNode` record when it exists, so a
//! known set re-exports with the same mode.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use spri_hydraulics::laws::equivalent_length_c_factor;
use spri_model::network::{Pipe, PipeRole, SupplyKind, ValveKind};
use spri_model::tables::TableSource;
use spri_model::PipeId;
use spri_model::{FittingCount, FittingKind, FrictionMethod, Project};

use crate::dat::{
    DatError, KeyNode, Line17, Line27, PipeKind, PipeRecord, ProjectStrings, RegelschutzRow,
    RegelschutzRows, RegularRole, SprinkDat, SprinkVariant, SprinklerRecord,
};

/// How the calculation program determines the supply boundary of the exported
/// run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportSupplyMode {
    /// The program computes the required feed pressure (line 28 field 2 = 1).
    #[default]
    RequiredPressure,
    /// The program uses the project's fixed supply pressure (field 2 = 2).
    GivenPressure,
}

/// Options for one export.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExportOptions {
    /// Supply boundary written to the key-node line.
    pub supply_mode: ExportSupplyMode,
}

/// The exchange files produced for one project.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportedSet {
    /// `Sprink.dat`, the network input the program reads.
    pub sprink: SprinkDat,
    /// `PumpeAkt.DAT`, only when the project keeps a pump-curve record.
    pub pumpe_akt: Option<crate::dat::PumpeAktDat>,
}

/// What [`export_project`] wrote, plus every documented difference that made a
/// byte-exact reproduction impossible.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportReport {
    /// Files written, in write order.
    pub files: Vec<PathBuf>,
    /// Human-readable notes (canonicalisations, folded stubs, blank fields).
    pub notes: Vec<String>,
}

/// Reasons an export cannot be produced.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExportError {
    /// A supply node is missing, so line 28 cannot name a feeding point.
    #[error(
        "the project has no supply (Einspeisepunkt); the exchange format needs one on line 28"
    )]
    MissingSupply,
    /// The exchange format supports exactly one feeding point (Einspeisepunkt).
    #[error(
        "the project has {count} supplies; the target program accepts only one feeding point \
         (\"Es gibt mehr als einen Einspeisepunkt.\")"
    )]
    MultipleSupplies {
        /// How many were found.
        count: usize,
    },
    /// A supply is not a constant pressure in given-pressure mode.
    #[error(
        "supply {number:?} is not a fixed pressure; export it in required-pressure mode instead"
    )]
    NonFixedSupply {
        /// Supply presentation number.
        number: String,
    },
    /// The project table snapshot has no legacy `AEQUIVAL.dat` id.
    #[error(
        "the project's equivalent-length table has no exchange-format id (source {table:?}); \
         the target program resolves fittings only through its own AEQUIVAL.dat — choose a table \
         with a legacy id before exporting"
    )]
    MissingTableId {
        /// The snapshot source that could not be mapped.
        table: String,
    },
    /// A pipe role has no DAT type letter.
    #[error("pipe {pipe:?}: role {role:?} has no pipe-type letter in the exchange format")]
    UnsupportedRole {
        /// Pipe presentation number.
        pipe: String,
        /// The unsupported role.
        role: PipeRole,
    },
    /// A fitting kind has no slot in the two packed count fields.
    #[error(
        "pipe {pipe:?}: fitting {kind:?} × {count} cannot be written in the packed \
         fitting columns (only Winkel/Bogen/T-Stück/Klappe/Schieber/Ventil are packed)"
    )]
    UnsupportedFitting {
        /// Pipe presentation number.
        pipe: String,
        /// The unsupported fitting.
        kind: FittingKind,
        /// How many were found.
        count: u32,
    },
    /// The file writer rejected a text character.
    #[error(transparent)]
    Dat(#[from] DatError),
    /// A file could not be written.
    #[error("cannot write {path}: {error}")]
    Io {
        /// Target path.
        path: PathBuf,
        /// OS error text.
        error: String,
    },
}

/// Builds the calculation input set from a project.
pub fn project_to_set(
    project: &Project,
    options: ExportOptions,
) -> Result<(ExportedSet, Vec<String>), ExportError> {
    let (sprink, mut notes) = project_to_sprink_dat_with_notes(project, options)?;
    let pumpe_akt = project_to_pumpe_akt(project);
    if pumpe_akt.is_some() {
        notes.push(
            "PumpeAkt.DAT written from the imported pump-curve record (dat.pumpeAkt)".to_string(),
        );
    }
    Ok((ExportedSet { sprink, pumpe_akt }, notes))
}

/// Builds `Sprink.dat` from a project (no file I/O).
pub fn project_to_sprink_dat(
    project: &Project,
    options: ExportOptions,
) -> Result<SprinkDat, ExportError> {
    project_to_sprink_dat_with_notes(project, options).map(|(sprink, _)| sprink)
}

/// `PumpeAkt.DAT` from the lossless legacy record, if the project has one.
pub fn project_to_pumpe_akt(project: &Project) -> Option<crate::dat::PumpeAktDat> {
    use crate::dat::{PumpCurveGrid, PumpCurveGroup, PumpeAktDat};

    let value = project.legacy.get("dat.pumpeAkt")?;
    match value.get("shape")?.as_str()? {
        "2009-single" => Some(PumpeAktDat::Single {
            grid_id: value.get("gridId")?.as_i64()? as i32,
        }),
        "v5.23" => {
            let curve = value.get("curve").and_then(|groups| {
                let groups = groups.as_array()?;
                let mut out = Vec::with_capacity(groups.len());
                for group in groups {
                    let group = group.as_array()?;
                    out.push(PumpCurveGroup {
                        values: [
                            group.first()?.as_f64()?,
                            group.get(1)?.as_f64()?,
                            group.get(2)?.as_f64()?,
                        ],
                        indices: [
                            group.get(3)?.as_i64()? as i32,
                            group.get(4)?.as_i64()? as i32,
                        ],
                    });
                }
                Some(PumpCurveGrid { groups: out })
            });
            Some(PumpeAktDat::V523 {
                grid_id: value.get("gridId")?.as_i64()? as i32,
                curve,
                tail_id: value.get("tailId")?.as_i64()? as i32,
            })
        }
        _ => None,
    }
}

/// Writes the input set and a `README.txt` with the run steps into `dir`.
///
/// The directory is created if necessary. `Sprink.dat` is always written;
/// `PumpeAkt.DAT` only when the project carries a pump curve.
pub fn export_project(
    project: &Project,
    dir: &Path,
    options: ExportOptions,
) -> Result<ExportReport, ExportError> {
    let (set, notes) = project_to_set(project, options)?;
    std::fs::create_dir_all(dir).map_err(|error| ExportError::Io {
        path: dir.to_path_buf(),
        error: error.to_string(),
    })?;

    let mut report = ExportReport {
        files: Vec::new(),
        notes,
    };
    write_file(dir, "Sprink.dat", &set.sprink.to_bytes()?, &mut report)?;
    if let Some(pumpe_akt) = &set.pumpe_akt {
        write_file(dir, "PumpeAkt.DAT", &pumpe_akt.to_bytes()?, &mut report)?;
    }
    write_file(dir, "README.txt", README.as_bytes(), &mut report)?;
    Ok(report)
}

fn write_file(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    report: &mut ExportReport,
) -> Result<(), ExportError> {
    let path = dir.join(name);
    std::fs::write(&path, bytes).map_err(|error| ExportError::Io {
        path: path.clone(),
        error: error.to_string(),
    })?;
    report.files.push(path);
    Ok(())
}

/// Run steps copied verbatim into every exported folder.
pub const README: &str = "\
SpriCalc input (exchange format)
================================

This folder contains Sprink.dat, the network input of the Sprinkler
calculation program that reads this exchange format.

1. Put the folder on the machine that runs the calculation program.
2. Start a command prompt and run the program's executable with the folder
   and the non-interactive output switch:

       <program> \"<this folder>\" /1

   Add /gga to force the EPANET (global-gradient) solver:

       <program> \"<this folder>\" /1 /gga

   Without /gga (and without /hc-bp, /hc-bf, /mqh) the program uses the solver
   selected in its settings (\"Lösungsmethode\"). Run each case twice, once
   with /gga and once without, to compare both solvers.
3. The program reads <this folder>\\Sprink.dat and writes:

       <this folder>\\WASSER.DAT   results (one row per pipe)
       <this folder>\\FERTIG.DAT   \"Error No : 0\" when the run finished
       <this folder>\\SPRINK.NEU   the accepted input echo
       <this folder>\\PumpeAkt.DAT pump operating point (if a pump is used)

   The printed report goes to the output directory selected in the program
   (dialog \"Ausgabeseiten\"). WASSER.DAT is deleted at program start, so
   copy it after every run.
4. Compare with our engine:

       spri compare-exchange <project.json> \"<this folder>\"

";
// ---------------------------------------------------------------------------
// Writer
// ---------------------------------------------------------------------------

fn project_to_sprink_dat_with_notes(
    project: &Project,
    options: ExportOptions,
) -> Result<(SprinkDat, Vec<String>), ExportError> {
    let mut notes = Vec::new();
    if project.network.supplies.len() > 1 {
        return Err(ExportError::MultipleSupplies {
            count: project.network.supplies.len(),
        });
    }
    if !project.network.pumps.is_empty() {
        notes.push(format!(
            "{} pump(s) are not written: the target program reads the curve from its own PUMPKENN.DAT              (line 17 pumpen_kennlinie / PumpeAkt.DAT); the exported run uses the fixed supply              pressure instead",
            project.network.pumps.len()
        ));
    }
    let numbers = node_numbers(project);
    let (base_pipes, emitter_node, folded_stub_dn, stub_count) = fold_supply_stubs(project);
    if stub_count > 0 {
        notes.push(format!(
            "{stub_count} zero-length Zuleitung stub(s) folded back onto their sprinkler node \
             (the exchange format's read transform)"
        ));
    }

    let method = project.header.friction_method;
    let table_id = conversion_table_id(project)?;
    let mut records = Vec::with_capacity(base_pipes.len() + project.network.emitters.len());
    let emitter_nodes: BTreeSet<spri_model::NodeId> = project
        .network
        .emitters
        .values()
        .map(|emitter| *emitter_node.get(&emitter.id).unwrap_or(&emitter.node))
        .collect();
    let (valve_fittings, valve_lengths, valve_count, own_link_valves) = valve_fittings(project);
    if valve_count > 0 {
        notes.push(format!(
            "{valve_count} inline valve(s) priced on their smallest incident pipe as packed \
             fitting counts (alarm/globe → Ventil/system column, gate → Schieber, \
             check/butterfly → Klappe), the exchange-file representation"
        ));
    }
    if own_link_valves > 0 {
        notes.push(format!(
            "{own_link_valves} own-link valve(s) (from ≠ to) are not written: the exchange \
             file has no valve object and the target program prices the valve on a pipe; the exported \
             equivalent length omits their own link"
        ));
    }
    let mut designations = BTreeMap::new();
    let mut used = BTreeSet::new();
    let context = PipeContext {
        project,
        numbers: &numbers,
        emitter_nodes: &emitter_nodes,
        valve_fittings: &valve_fittings,
        valve_lengths: &valve_lengths,
    };
    let override_pipes = base_pipes
        .iter()
        .filter(|pipe| pipe.fittings_length_override.is_some())
        .count();
    let custom_fittings: usize = base_pipes
        .iter()
        .map(|pipe| pipe.custom_fittings.len())
        .sum();
    let mut folded_counts: BTreeMap<FittingKind, u32> = BTreeMap::new();
    for pipe in &base_pipes {
        let (record, folded) = pipe_record(&context, pipe, &mut designations, &mut used)?;
        for (kind, count) in folded {
            *folded_counts.entry(kind).or_default() += count;
        }
        records.push(crate::dat::Record::Pipe(record));
    }
    if !folded_counts.is_empty() {
        let list = folded_counts
            .iter()
            .map(|(kind, count)| format!("{count}×{kind:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        notes.push(format!(
            "fitting kinds the exchange file cannot express ({list}) were folded into the \
             pipe extra equivalent length (col 84); the format has no column for them"
        ));
    }
    if override_pipes > 0 {
        notes.push(format!(
            "{override_pipes} pipe(s) carry an element-stored fitting length \
             (`fittings_length_override`): their packed fitting counts were written as 0 and \
             the stored length went into col 84 (the calculation's rule — counts and override \
             are never both priced)"
        ));
    }
    if custom_fittings > 0 {
        notes.push(format!(
            "{custom_fittings} custom fitting(s) have no exchange-file column: their length \
             was folded into the pipe extra equivalent length (col 84)"
        ));
    }

    // The reader keeps one z entry per pipe *line* and only reads the end-node
    // z. Nodes that are only ever a start node (their elevation came from a
    // format-D reverse duplicate in the drawing file) need such a line again,
    // otherwise their elevation would be lost on the next import.
    let end_nodes: BTreeSet<spri_model::NodeId> = base_pipes.iter().map(|pipe| pipe.to).collect();
    let mut d_lines = 0usize;
    for (id, node) in &project.network.nodes {
        if end_nodes.contains(id) {
            continue;
        }
        let Some(pipe) = base_pipes.iter().find(|pipe| pipe.from == *id) else {
            continue;
        };
        // Reverse duplicate of a written pipe: no hydraulics, only the start
        // node's z.
        records.push(crate::dat::Record::Pipe(PipeRecord {
            start_node: *numbers.get(&pipe.to).unwrap_or(&0),
            end_node: *numbers.get(id).unwrap_or(&0),
            water_l_min: None,
            c_value: 0.0,
            z_end_m: node.elevation.m(),
            fitting_packed1: 0,
            fitting_packed2: 0,
            dn: 0,
            sprinkler_marker: false,
            len3d_m: 0.0,
            kind: PipeKind::Stub,
            nummer: 0,
            unter_nummer: 0,
            total_len_m: 0.0,
            fitting_type_id: 0,
        }));
        d_lines += 1;
    }
    if d_lines > 0 {
        notes.push(format!(
            "{d_lines} format-D reverse line(s) written for nodes whose elevation only a \
             start-node z can carry (the format reads z from the end node of each line)"
        ));
    }

    let emitters: Vec<_> = project.network.emitters.values().collect();
    let mut next_sprinkler_node = numbers.values().copied().max().unwrap_or(0) + 1;
    let mut connection_stubs = 0usize;
    for (index, emitter) in emitters.iter().enumerate() {
        let source = *emitter_node.get(&emitter.id).unwrap_or(&emitter.node);
        let source_number =
            numbers
                .get(&source)
                .copied()
                .ok_or_else(|| ExportError::UnsupportedRole {
                    pipe: emitter.number.clone(),
                    role: PipeRole::Other(' '),
                })?;
        // A per-sprinkler arm-over connection (Anschlussrohr) is a format-B
        // Zuleitung stub with the connection's DN, friction value (C or ε) and
        // equivalent length: the shape the older writer produced and the
        // reader accepts without applying its own zero-length transform.
        // A zero-length connection is a real zero-length element (the solver
        // auto-fills its length), so it must be written as the same format-B
        // stub with length 0; otherwise export→re-import loses the arm-over
        // drop. The stub's `z_end` is the sprinkler head's elevation, i.e.
        // tee z + `EmitterConnection::height_m`, so the connection's static
        // head survives the round trip.
        let node_number = match &emitter.connection {
            Some(connection) if connection.nominal_dn > 0 => {
                let target = next_sprinkler_node;
                next_sprinkler_node += 1;
                // The same column as a normal pipe record: Hazen–Williams C,
                // or the absolute roughness ε [mm] under Darcy/power-law. The
                // connection has no roughness field, so the project default
                // applies.
                let c_value = match method {
                    FrictionMethod::HazenWilliams => connection
                        .c_factor
                        .unwrap_or(project.header.c_value_default)
                        .max(0.0),
                    FrictionMethod::DarcyWeisbach | FrictionMethod::PowerLaw => {
                        project.header.effective_default_roughness().mm().max(0.0)
                    }
                };
                records.push(crate::dat::Record::Pipe(PipeRecord {
                    start_node: source_number,
                    end_node: target,
                    water_l_min: None,
                    c_value,
                    z_end_m: {
                        let height_m = if connection.height_m.is_finite() {
                            connection.height_m
                        } else {
                            0.0
                        };
                        project
                            .network
                            .nodes
                            .get(&source)
                            .map(|node| node.elevation.m() + height_m)
                            .unwrap_or(height_m)
                    },
                    fitting_packed1: 0,
                    fitting_packed2: 0,
                    dn: connection.nominal_dn as i32,
                    sprinkler_marker: true,
                    len3d_m: 0.0,
                    kind: PipeKind::SupplyStub,
                    nummer: 0,
                    unter_nummer: 0,
                    total_len_m: connection.equivalent_length_m,
                    fitting_type_id: 0,
                }));
                connection_stubs += 1;
                target
            }
            _ => source_number,
        };
        let min_pressure_bar = emitter.min_pressure.map(|p| p.bar()).unwrap_or(0.0);
        let design_flow = if emitter.min_flow.l_min() > 0.0 {
            emitter.min_flow.l_min()
        } else if min_pressure_bar > 0.0 {
            emitter.k_factor.l_min_bar() * min_pressure_bar.powf(emitter.k_factor.exponent())
        } else {
            0.0
        };
        let internal_id = internal_sprinkler_id(&emitter.number, index);
        records.push(crate::dat::Record::Sprinkler(SprinklerRecord {
            node: node_number,
            internal_id,
            nummer: (index + 1) as i32,
            flow_l_min: -design_flow,
            k_factor: emitter.k_factor.l_min_bar(),
            mindestdruck_bar: min_pressure_bar,
            lechler: matches!(emitter.kind, spri_model::EmitterKind::Nozzle),
            dn_zuleitung: emitter
                .connection
                .as_ref()
                .map(|connection| connection.nominal_dn as i32)
                .filter(|dn| *dn > 0)
                .or_else(|| folded_stub_dn.get(&emitter.id).copied())
                .unwrap_or(20),
            curve_name: emitter.type_name.clone().unwrap_or_default(),
        }));
    }

    let line27 = line27(project, table_id, method);
    let key_node = key_node(project, &numbers, options)?;
    let variant = SprinkVariant::V523;
    let sprink = SprinkDat {
        variant,
        version: "2.01".to_string(),
        project: project_strings(project),
        line17: line17(project),
        regelschutz: regelschutz(project),
        line27,
        key_node,
        gitter_line: project
            .legacy
            .get("dat.gitterLine")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string(),
        records,
        field_diagnostics: Vec::new(),
    };
    if connection_stubs > 0 {
        notes.push(format!(
            "{connection_stubs} sprinkler arm-over connection(s) written as format-B \
             Zuleitung stubs (DN, method friction value and equivalent length of the \
             connection)"
        ));
    }
    notes.push(
        "written in the v5.23/v6 record shape (7-field key-node line, v6 line 27); \
         the 2009 reader accepts both"
            .to_string(),
    );
    if method == FrictionMethod::HazenWilliams {
        notes.push(
            "line 27 density/viscosity left 0 for Hazen–Williams (v5.23 wrote them only for \
             foam; v6 reads the method and uses the water defaults)"
                .to_string(),
        );
    }
    Ok((sprink, notes))
}

/// Node id → 1-based legacy node number.
fn node_numbers(project: &Project) -> BTreeMap<spri_model::NodeId, i32> {
    let mut numbers = BTreeMap::new();
    let mut used = BTreeSet::new();
    let mut max = 0;
    for (id, node) in &project.network.nodes {
        if let Ok(number) = node.number.trim().parse::<i32>() {
            if number > 0 {
                max = max.max(number);
                if used.insert(number) {
                    numbers.insert(*id, number);
                }
            }
        }
    }
    let mut next = max + 1;
    for id in project.network.nodes.keys() {
        if numbers.contains_key(id) {
            continue;
        }
        while used.contains(&next) {
            next += 1;
        }
        numbers.insert(*id, next);
        used.insert(next);
        next += 1;
    }
    numbers
}

/// Splits the network into pipes the exporter writes, the sprinkler-node
/// override
/// produced by folding its read-transform stubs, and the folded stubs' DN.
///
/// A read-transform stub is folded only when it carries **no loss**: zero
/// geometric length, no Sonderlänge, no fittings, no custom fitting, no
/// reducer length and no element-stored fitting length — the same no-loss rule
/// as `spri-calc::build::is_ideal_connector`. Anything else stays a real pipe
/// so its loss survives the exchange file. The folded stub's DN is kept so the
/// S record's `dNWertZuleitung` does not fall back to 20.
fn fold_supply_stubs(
    project: &Project,
) -> (
    Vec<&Pipe>,
    BTreeMap<spri_model::EmitterId, spri_model::NodeId>,
    BTreeMap<spri_model::EmitterId, i32>,
    usize,
) {
    let mut emitters_at: BTreeMap<spri_model::NodeId, Vec<spri_model::EmitterId>> = BTreeMap::new();
    for emitter in project.network.emitters.values() {
        emitters_at
            .entry(emitter.node)
            .or_default()
            .push(emitter.id);
    }
    let mut degree: BTreeMap<spri_model::NodeId, usize> = BTreeMap::new();
    for pipe in project.network.pipes.values() {
        *degree.entry(pipe.from).or_default() += 1;
        *degree.entry(pipe.to).or_default() += 1;
    }

    let mut base = Vec::new();
    let mut emitter_node = BTreeMap::new();
    let mut stub_dn = BTreeMap::new();
    let mut folded = 0usize;
    for pipe in project.network.pipes.values() {
        let no_loss = pipe.length.m().abs() < 1e-9
            && pipe.extra_equivalent_length.m().abs() < 1e-9
            && pipe.fittings.is_empty()
            && pipe.custom_fittings.is_empty()
            && pipe.reducer_equivalent_length.m().abs() < 1e-9
            && pipe
                .fittings_length_override
                .map_or(true, |stored| stored.m().abs() < 1e-9);
        let is_stub = no_loss
            && emitters_at.get(&pipe.to).is_some_and(|ids| ids.len() == 1)
            && degree.get(&pipe.to).copied() == Some(1);
        if is_stub {
            if let Some(ids) = emitters_at.get(&pipe.to) {
                emitter_node.insert(ids[0], pipe.from);
                if pipe.nominal_dn > 0 {
                    stub_dn.insert(ids[0], pipe.nominal_dn);
                }
            }
            folded += 1;
        } else {
            base.push(pipe);
        }
    }
    (base, emitter_node, stub_dn, folded)
}

/// The project-side lookups shared by every pipe record.
struct PipeContext<'a> {
    project: &'a Project,
    numbers: &'a BTreeMap<spri_model::NodeId, i32>,
    emitter_nodes: &'a BTreeSet<spri_model::NodeId>,
    valve_fittings: &'a BTreeMap<PipeId, Vec<FittingCount>>,
    valve_lengths: &'a BTreeMap<PipeId, f64>,
}

fn pipe_record(
    context: &PipeContext<'_>,
    pipe: &Pipe,
    designations: &mut BTreeMap<String, (i32, i32)>,
    used: &mut BTreeSet<(char, i32, i32)>,
) -> Result<(PipeRecord, Vec<(FittingKind, u32)>), ExportError> {
    let project = context.project;
    let numbers = context.numbers;
    let extra_fittings: &[FittingCount] = context
        .valve_fittings
        .get(&pipe.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let extra_length_m = context.valve_lengths.get(&pipe.id).copied().unwrap_or(0.0);
    let kind = pipe_kind(pipe)?;
    let from = *numbers
        .get(&pipe.from)
        .ok_or_else(|| ExportError::UnsupportedRole {
            pipe: pipe.number.clone(),
            role: pipe.role,
        })?;
    let to = *numbers
        .get(&pipe.to)
        .ok_or_else(|| ExportError::UnsupportedRole {
            pipe: pipe.number.clone(),
            role: pipe.role,
        })?;
    let (nummer, unter_nummer) = designation(pipe, kind, designations, used);

    let has_emitter = |node| context.emitter_nodes.contains(&node);
    // An element-stored fitting length is the calculation's complete fitting
    // loss (including the `Ventil` count and the reducer length). While it is
    // set, never pack the counts **and** write the override: the DAT importer
    // would price both. Zero packed counts, override in col 84.
    let stored_override = pipe
        .fittings_length_override
        .map(|stored| stored.m().max(0.0));
    let (packed1, packed2, folded) = if stored_override.is_some() {
        (0, 0, Vec::new())
    } else {
        pack_fittings(pipe, extra_fittings)
    };
    // The six DAT columns cannot express these kinds; fold their equivalent
    // length into the extra-length column so the export stays complete. The
    // solver applies `k_C` to these table prices, so the exported value must
    // be corrected too.
    let default_c = if project.header.c_value_default > 0.0 {
        project.header.c_value_default
    } else {
        120.0
    };
    let c = pipe
        .c_factor
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(default_c);
    let k_c = if project.header.friction_method == FrictionMethod::HazenWilliams {
        equivalent_length_c_factor(c)
    } else {
        1.0
    };
    let folded_m: f64 = folded
        .iter()
        .map(|(kind, count)| folded_equivalent_m(project, pipe, *kind, *count))
        .sum::<f64>()
        * k_c;
    // A manual valve length is `equivalent_m · k_C` in the solver; a stored
    // override already contains it, so it is not added twice.
    let valve_m = if stored_override.is_some() {
        0.0
    } else {
        extra_length_m * k_c
    };
    // Custom fittings have no exchange-file column; the solver adds their
    // length raw, so fold them in raw and note them.
    let custom_m: f64 = pipe
        .custom_fittings
        .iter()
        .map(spri_model::CustomFitting::total_length_m)
        .sum();

    let c_value = match project.header.friction_method {
        FrictionMethod::HazenWilliams => pipe
            .c_factor
            .unwrap_or(project.header.c_value_default)
            .max(0.0),
        FrictionMethod::DarcyWeisbach | FrictionMethod::PowerLaw => pipe
            .roughness
            .unwrap_or_else(|| project.header.effective_default_roughness())
            .mm()
            .max(0.0),
    };
    let z_end = project
        .network
        .nodes
        .get(&pipe.to)
        .map(|node| node.elevation.m())
        .unwrap_or(0.0);

    let record = PipeRecord {
        start_node: from,
        end_node: to,
        water_l_min: None,
        c_value,
        z_end_m: z_end,
        fitting_packed1: packed1,
        fitting_packed2: packed2,
        dn: pipe.nominal_dn,
        sprinkler_marker: has_emitter(pipe.from) || has_emitter(pipe.to),
        len3d_m: pipe.length.m(),
        kind,
        nummer,
        unter_nummer,
        // The DAT carries one equivalent-length column (`Zusatzlänge`). A pipe
        // whose fittings length came from the element (`CSubRohr` remainder,
        // `Pipe::fittings_length_override`) must export that value too,
        // otherwise a round trip silently drops it and re-prices the fittings
        // from AEQUIVAL.
        total_len_m: pipe.extra_equivalent_length.m()
            + custom_m
            + valve_m
            + folded_m
            + stored_override.unwrap_or(0.0),
        fitting_type_id: 0,
    };
    Ok((record, folded))
}

fn pipe_kind(pipe: &Pipe) -> Result<PipeKind, ExportError> {
    Ok(match pipe.role {
        PipeRole::Strangrohr => PipeKind::Branch,
        PipeRole::FallSteigrohr => PipeKind::Regular(RegularRole::FallSteigrohr),
        PipeRole::Verteilerleitung => PipeKind::Regular(RegularRole::Verteilerleitung),
        PipeRole::Hauptverteilerleitung => PipeKind::Regular(RegularRole::Hauptleitung),
        PipeRole::Zuleitung => PipeKind::Regular(RegularRole::Zuleitung),
        PipeRole::Other('R') | PipeRole::Other('r') => PipeKind::Branch,
        PipeRole::Other('F') | PipeRole::Other('f') => {
            PipeKind::Regular(RegularRole::FallSteigrohr)
        }
        PipeRole::Other('V') | PipeRole::Other('v') => {
            PipeKind::Regular(RegularRole::Verteilerleitung)
        }
        PipeRole::Other('H') | PipeRole::Other('h') => PipeKind::Regular(RegularRole::Hauptleitung),
        PipeRole::Other('Z') | PipeRole::Other('z') => PipeKind::Regular(RegularRole::Zuleitung),
        role => {
            return Err(ExportError::UnsupportedRole {
                pipe: pipe.number.clone(),
                role,
            })
        }
    })
}

/// Legacy `Nummer`/`UnterNummer` of a pipe: parsed from `R 1-2`, else assigned
/// per role in drawing order.
fn designation(
    pipe: &Pipe,
    kind: PipeKind,
    assigned: &mut BTreeMap<String, (i32, i32)>,
    used: &mut BTreeSet<(char, i32, i32)>,
) -> (i32, i32) {
    if let Some((number, sub)) = parse_designation(&pipe.number) {
        if used.insert((kind.letter(), number, sub)) {
            return (number, sub);
        }
    }
    let key = pipe.number.trim().to_string();
    let entry = assigned
        .entry(format!("{}:{key}", kind.letter()))
        .or_insert_with(|| {
            let number = used
                .iter()
                .filter(|(letter, _, _)| *letter == kind.letter())
                .map(|(_, number, _)| *number)
                .max()
                .unwrap_or(0)
                + 1;
            (number, 1)
        });
    let mut candidate = *entry;
    while !used.insert((kind.letter(), candidate.0, candidate.1)) {
        candidate.1 += 1;
    }
    *entry = (candidate.0, candidate.1 + 1);
    candidate
}

/// `R 1-2` / `F 1-2 3-4` → `(1, 2)`; the trailing node pair is ignored.
fn parse_designation(text: &str) -> Option<(i32, i32)> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let token = match tokens.as_slice() {
        [letter, number] if letter.chars().count() == 1 => *number,
        [letter, number, nodes]
            if letter.chars().count() == 1
                && nodes
                    .split_once('-')
                    .is_some_and(|(a, b)| a.parse::<i32>().is_ok() && b.parse::<i32>().is_ok()) =>
        {
            *number
        }
        _ => return None,
    };
    let (number, sub) = token.split_once('-')?;
    Some((number.parse().ok()?, sub.parse().ok()?))
}

/// Packed fitting columns plus the counts the six columns cannot express
/// (`Bogen45`, `Reducer`, `Sonstiges`/`Other`).
fn pack_fittings(pipe: &Pipe, extra: &[FittingCount]) -> (i64, i64, Vec<(FittingKind, u32)>) {
    let mut counts: BTreeMap<FittingKind, u32> = BTreeMap::new();
    for fitting in pipe.fittings.iter().chain(extra) {
        if fitting.count > 0 {
            *counts.entry(fitting.kind).or_default() += fitting.count;
        }
    }
    let mut t = [0_i64; 6];
    let mut folded = Vec::new();
    for (kind, count) in counts {
        let slot = match kind {
            FittingKind::Winkel => 0,
            FittingKind::Bogen => 1,
            FittingKind::TStueck => 2,
            FittingKind::Klappe => 3,
            FittingKind::Schieber => 4,
            FittingKind::Ventil => 5,
            // No DAT column: fold the equivalent length into `total_len_m`
            // instead of aborting the whole export.
            FittingKind::Bogen45 | FittingKind::Reducer | FittingKind::Sonstiges => {
                folded.push((kind, count));
                continue;
            }
            FittingKind::Other(_) => {
                folded.push((kind, count));
                continue;
            }
        };
        t[slot] += i64::from(count);
    }
    // packed1 = cnt(6/7/10)·10000 + cnt3·100 + cnt2
    // packed2 = cnt1·10000 + cnt5·100 + cnt4
    (
        t[5] * 10_000 + t[2] * 100 + t[1],
        t[0] * 10_000 + t[4] * 100 + t[3],
        folded,
    )
}

/// Equivalent length (m) of one fitting kind the DAT columns cannot express,
/// priced from the project's own table with the solver's rule:
/// * `Reducer` = the pipe/project reducer length,
/// * `Bogen45` = the variant/project 45° value (falling back to the full bend
///   where the source has no 45° column),
/// * `Sonstiges`/`Other` = 0 (no table column anywhere).
fn folded_equivalent_m(project: &Project, pipe: &Pipe, kind: FittingKind, count: u32) -> f64 {
    let dn = pipe.nominal_dn;
    let per_m = match kind {
        FittingKind::Reducer => if pipe.reducer_equivalent_length.m() > 0.0 {
            pipe.reducer_equivalent_length.m()
        } else {
            project.header.reducer_equivalent_length_m
        }
        .max(0.0),
        FittingKind::Bogen45 => project
            .tables
            .pipe_equivalent_length(pipe.material.as_deref(), dn, FittingKind::Bogen45)
            .or_else(|| {
                project.tables.pipe_equivalent_length(
                    pipe.material.as_deref(),
                    dn,
                    FittingKind::Bogen,
                )
            })
            .map(|length| length.m().max(0.0))
            .unwrap_or(0.0),
        FittingKind::Sonstiges | FittingKind::Other(_) => 0.0,
        _ => 0.0,
    };
    per_m * f64::from(count)
}

/// Inline valves as packed fitting counts, keyed by the pipe that prices them.
///
/// The exchange files have no valve objects: a valve is a fitting count on the
/// adjacent pipe, and the calculation prices it from the AEQUIVAL columns
/// (`N_`/`R_`/`P_` for alarm valves by system type, `S_` gate, `K_` check).
/// A valve whose equivalent length is manual (`use_table = false`) cannot be
/// expressed as a count; its length is returned in the second map and added to
/// the price pipe's extra equivalent length.
fn valve_fittings(
    project: &Project,
) -> (
    BTreeMap<PipeId, Vec<FittingCount>>,
    BTreeMap<PipeId, f64>,
    usize,
    usize,
) {
    let mut fittings: BTreeMap<PipeId, Vec<FittingCount>> = BTreeMap::new();
    let mut lengths: BTreeMap<PipeId, f64> = BTreeMap::new();
    let mut count = 0usize;
    let mut own_link = 0usize;
    for valve in project.network.valves.values() {
        // The solver's rule lives in `spri_model`: a single-node valve is
        // priced on its smaller incident pipe. An
        // own-link valve (`from != to`) is a solver link of its own and has
        // no DAT representation, so it is reported instead of being charged
        // to an unrelated pipe.
        let Some(pipe_id) = spri_model::network::inline_valve_loss_pipe(&project.network, valve)
        else {
            if matches!((valve.from, valve.to), (Some(from), Some(to)) if from != to) {
                own_link += 1;
            }
            continue;
        };
        count += 1;
        if valve.use_table {
            let kind = match valve.kind {
                ValveKind::Gate => Some(FittingKind::Schieber),
                ValveKind::Check | ValveKind::Butterfly => Some(FittingKind::Klappe),
                ValveKind::WetAlarm
                | ValveKind::DryAlarm
                | ValveKind::Deluge
                | ValveKind::Globe => Some(FittingKind::Ventil),
                ValveKind::NoColumn => None,
            };
            if let Some(kind) = kind {
                fittings
                    .entry(pipe_id)
                    .or_default()
                    .push(FittingCount::new(kind, 1));
            }
        } else if let Some(length) = valve.equivalent_length_m {
            *lengths.entry(pipe_id).or_default() += length.m();
        }
    }
    (fittings, lengths, count, own_link)
}

fn internal_sprinkler_id(number: &str, index: usize) -> i32 {
    number
        .trim_start_matches('S')
        .parse::<i32>()
        .ok()
        .filter(|id| *id >= 5001)
        .unwrap_or(5001 + index as i32)
}

// ---------------------------------------------------------------------------
// Header
// ---------------------------------------------------------------------------

fn conversion_table_id(project: &Project) -> Result<i32, ExportError> {
    if let Some(table) = &project.tables.equivalent_length {
        match &table.provenance.source {
            TableSource::Aequival { table_id, .. } | TableSource::BuiltIn { table_id } => {
                return Ok(*table_id)
            }
            TableSource::OpenTable { id, .. } => return Ok(*id),
            source => {
                return Err(ExportError::MissingTableId {
                    table: format!("{source:?}"),
                })
            }
        }
    }
    project
        .legacy
        .get("dat.line27")
        .and_then(|line| line.get("conversionTableID"))
        .and_then(serde_json::Value::as_i64)
        .map(|id| id as i32)
        .ok_or_else(|| ExportError::MissingTableId {
            table: "no project table snapshot and no dat.line27 record".to_string(),
        })
}

fn project_strings(project: &Project) -> ProjectStrings {
    let legacy = project
        .legacy
        .get("dat.projectStrings")
        .and_then(serde_json::Value::as_object);
    let text = |field: &str| {
        legacy
            .and_then(|object| object.get(field))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    ProjectStrings {
        projektnummer: text("projektnummer")
            .unwrap_or_else(|| project.header.project_number.clone()),
        bauvorhaben1: text("bauvorhaben1").unwrap_or_else(|| project.header.operator.clone()),
        bauvorhaben2: text("bauvorhaben2").unwrap_or_else(|| project.header.street.clone()),
        bauvorhaben3: text("bauvorhaben3").unwrap_or_else(|| project.header.city.clone()),
        objekt: text("objekt").unwrap_or_else(|| project.header.object_name.clone()),
        gebaeude: text("gebaeude").unwrap_or_else(|| project.header.building_name.clone()),
        datum: text("datum").unwrap_or_else(|| project.header.date.clone()),
        sachbearbeiter: text("sachbearbeiter").unwrap_or_else(|| project.header.clerk.clone()),
        sprueh_wasser_bezeichnung: text("spruehWasserBezeichnung")
            .unwrap_or_else(|| project.header.fluid_name.clone()),
        sprueh_wasser_groesse: text("spruehWasserGroesse").unwrap_or_default(),
        brandgefahr: text("brandgefahr").unwrap_or_else(|| project.header.hazard_class.clone()),
        lagergut: text("lagergut").unwrap_or_else(|| project.header.storage_type.clone()),
        rohrrauigkeit: text("rohrrauigkeit")
            .unwrap_or_else(|| project.header.c_value_default.to_string()),
        rohre_nach_din: text("rohreNachDIN")
            .unwrap_or_else(|| project.header.pipe_standard.clone()),
        wassermenge_fuer_hydrant: text("wassermengeFuerHydrant").unwrap_or_else(|| {
            if project.header.hydrant_water_l_min > 0.0 {
                project.header.hydrant_water_l_min.to_string()
            } else {
                String::new()
            }
        }),
    }
}

fn line17(project: &Project) -> Line17 {
    let value = project.legacy.get("dat.line17");
    let int = |field: &str, default: i32| {
        value
            .and_then(|value| value.get(field))
            .and_then(serde_json::Value::as_i64)
            .map(|value| value as i32)
            .unwrap_or(default)
    };
    let double = |field: &str| {
        value
            .and_then(|value| value.get(field))
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0)
    };
    Line17 {
        rohr_nr_hydrant: int("rohrNrHydrant", 0),
        sprinkler_nr_hydrant: int("sprinklerNrHydrant", 0),
        nr_start_seite_tabelle: int("nrStartSeiteTabelle", project.header.results_start_page),
        nr_start_seite_rohr_liste: int(
            "nrStartSeiteRohrListe",
            project.header.pipe_list_start_page,
        ),
        pumpen_kennlinie: int("pumpenKennlinie", 0),
        grenzwert_pumpen_kennlinie: double("grenzwertPumpenKennlinie"),
    }
}

fn regelschutz(project: &Project) -> RegelschutzRows {
    let Some(value) = project.legacy.get("dat.regelschutz") else {
        let mut rows = RegelschutzRows::default();
        rows.wasser_beaufschlagung_l_min_m2.deckenschutz = project.header.design_density_mm_min;
        rows.wirkflaeche_m2.deckenschutz = project.header.design_area_m2;
        rows.lagerhoehen_m.deckenschutz = project.header.storage_height_m;
        return rows;
    };
    let doubles = |key: &str| -> RegelschutzRow<f64> {
        let values = value.get(key).and_then(serde_json::Value::as_array);
        RegelschutzRow::new(std::array::from_fn(|index| {
            values
                .and_then(|values| values.get(index))
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.0)
        }))
    };
    let ints = |key: &str| -> RegelschutzRow<i32> {
        let values = value.get(key).and_then(serde_json::Value::as_array);
        RegelschutzRow::new(std::array::from_fn(|index| {
            values
                .and_then(|values| values.get(index))
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0) as i32
        }))
    };
    RegelschutzRows {
        lagerhoehen_m: doubles("lagerhoehen_m"),
        wasser_beaufschlagung_l_min_m2: doubles("wasserBeaufschlagung_l_min_m2"),
        wirkflaeche_m2: doubles("wirkflaeche_m2"),
        max_schutzflaeche_m2: doubles("maxSchutzflaeche_m2"),
        anz_sprinkler_in_wirkflaeche: ints("anzSprinklerInWirkflaeche"),
        anz_zusaetzlicher_sprinkler: ints("anzZusaetzlicherSprinkler"),
        anz_sprinkler_hydrant_berechnung: ints("anzSprinklerHydrantBerechnung"),
        anz_geschlossener_ebenen: ints("anzGeschlossenerEbenen"),
        max_sprinkler_abstand_m: doubles("maxSprinklerAbstand_m"),
    }
}

fn line27(project: &Project, table_id: i32, method: FrictionMethod) -> Line27 {
    let value = project.legacy.get("dat.line27");
    let int = |field: &str, default: i32| {
        value
            .and_then(|value| value.get(field))
            .and_then(serde_json::Value::as_i64)
            .map(|value| value as i32)
            .unwrap_or(default)
    };
    let anlagenart = value
        .and_then(|value| value.get("anlagenart"))
        .and_then(serde_json::Value::as_i64)
        .map(|value| value as i32)
        .unwrap_or_else(|| anlagenart_from_settings(project));
    let premix_id = if method == FrictionMethod::PowerLaw {
        project
            .header
            .foam
            .as_ref()
            .and_then(|foam| foam.premix.as_ref())
            .map(|premix| premix.id as i32)
            .or_else(|| {
                value
                    .and_then(|value| value.get("premixId"))
                    .and_then(serde_json::Value::as_i64)
                    .map(|id| id as i32)
            })
    } else {
        None
    };
    Line27 {
        anlagenart: anlagenart.max(1),
        conversion_table_id: table_id,
        legacy_field3: int("legacyField3", 0),
        wirkflaeche: int("wirkflaeche", 0),
        nr_wirkflaeche: int("nrWirkflaeche", 1),
        schaum_loesch_anlage: method.dat_method(),
        fluid_dichte: if method == FrictionMethod::HazenWilliams {
            0.0
        } else {
            project.header.fluid_density.kg_m3()
        },
        viskositaet: if method == FrictionMethod::HazenWilliams {
            0.0
        } else {
            project.header.fluid_viscosity.mm2_s()
        },
        premix_id,
    }
}

fn anlagenart_from_settings(project: &Project) -> i32 {
    let slug = project
        .legacy
        .get("ocs.plugin_settings")
        .and_then(|value| value.get("system"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("wet");
    let accelerator = project
        .legacy
        .get("ocs.plugin_settings")
        .and_then(|value| value.get("dry_accelerator"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    match slug {
        "wet" => 1,
        "dry" if accelerator => 3,
        "dry" => 2,
        "pre-action" => 4,
        "tail-end" => 5,
        "deluge" => 6,
        "hydrant" => 7,
        "foam" => 8,
        _ => 1,
    }
}

fn key_node(
    project: &Project,
    numbers: &BTreeMap<spri_model::NodeId, i32>,
    options: ExportOptions,
) -> Result<KeyNode, ExportError> {
    let supply = project
        .network
        .supplies
        .values()
        .next()
        .ok_or(ExportError::MissingSupply)?;
    let feeding = *numbers
        .get(&supply.node)
        .ok_or(ExportError::MissingSupply)?;
    let legacy = project.legacy.get("dat.keyNode");
    let int = |field: &str, default: i32| {
        legacy
            .and_then(|value| value.get(field))
            .and_then(serde_json::Value::as_i64)
            .map(|value| value as i32)
            .unwrap_or(default)
    };
    let mode = match options.supply_mode {
        // An explicit given-pressure export must say so in the file.
        ExportSupplyMode::GivenPressure => 2,
        // Imported projects keep the mode the drawing wrote (usually 1).
        ExportSupplyMode::RequiredPressure => int("berechnungsartPlus1", 1),
    };
    let pressure = match options.supply_mode {
        ExportSupplyMode::RequiredPressure => 0.0,
        ExportSupplyMode::GivenPressure => match &supply.kind {
            SupplyKind::FixedPressure(pressure) => pressure.bar(),
            _ => {
                return Err(ExportError::NonFixedSupply {
                    number: supply.number.clone(),
                })
            }
        },
    };
    Ok(KeyNode {
        feeding_point: feeding,
        berechnungsart_plus1: mode,
        key_node_index: Some(int("keyNodeIndex", 0)),
        pump_pressure_bar: pressure,
        sprinkler_fliesszeit_id: int("sprinklerFliesszeitId", 0),
        valve_or_nearest_pipe: legacy
            .and_then(|value| value.get("valveOrNearestPipe"))
            .and_then(serde_json::Value::as_i64)
            .map(|value| value as i32),
        mode_flag: legacy
            .and_then(|value| value.get("modeFlag"))
            .and_then(serde_json::Value::as_i64)
            .map(|value| value as i32),
    })
}
