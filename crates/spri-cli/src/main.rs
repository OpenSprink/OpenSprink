//! `spri` — the headless CLI of the sprinkler calculation:
//! batch, regression and comparison tests.
//!
//! Subcommands `import-spr` are stubs filled in by the layers that own the
//! readers; `validate`/`info` are the model checks,
//! `solve` and `import-dat` are wired by the calculation layer.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use spri_calc::compare::compare_results;
use spri_calc::{
    solve_project, solve_scenario, valve_kind_from_anlagenart, CalcMode, CalcOptions, CalcScenario,
    MinPressureAtEmitters,
};
use spri_catalog::pumps::{pump_file, MergeAction, MergePolicy, PumpCatalog};
use spri_catalog::{AequivalFile, EquivalentLengthTable};
use spri_hydraulics::CompatProfile;
use spri_io::dat::WasserDat;
use spri_io::dat::{FormStDat, PumpeAktDat, RohreDat, SprinkDat};
use spri_io::export::dat::{export_project, ExportOptions, ExportSupplyMode};
use spri_io::import::dat::{sprink_dat_to_project, wasser_to_results, SprinkDatSet};
use spri_model::Project;

#[derive(Parser, Debug)]
#[command(name = "spri", version, about = "Headless sprinkler hydraulics CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Validate a project JSON file (model + design-area consistency).
    Validate {
        /// Path to the project JSON file.
        project: PathBuf,
    },
    /// Print a summary of a project JSON file.
    Info {
        /// Path to the project JSON file.
        project: PathBuf,
    },
    /// Solve the hydraulics of a project and print a summary.
    Solve {
        /// Path to the project JSON file.
        project: PathBuf,
        /// AEQUIVAL.dat to read the catalog tables from
        /// (default: the built-in seamless default table).
        #[arg(long)]
        aequiv: Option<PathBuf>,
        /// Write the solved project (with results attached) to this JSON file.
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Compatibility profile. The production profile is the default;
        /// pass the historical profile name to reproduce
        /// an older comparison run.
        #[arg(long, value_enum, default_value = "production")]
        profile: ProfileArg,
    },
    /// Import a `.SPR` file into a project.
    ImportSpr {
        /// Path to the `.SPR` file.
        input: PathBuf,
        /// Where to write the project JSON.
        output: PathBuf,
    },
    /// Import exchange files (`Sprink.dat` + siblings) into a project.
    ImportDat {
        /// Path to the `Sprink.dat` file, or the directory containing it.
        input: PathBuf,
        /// Where to write the project JSON.
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Manage pump catalogs (`PUMPKENN.dat`): list, show, export, import.
    Pumps {
        #[command(subcommand)]
        command: PumpsCommand,
    },
    /// Export a project as input files (`Sprink.dat`).
    Export {
        #[command(subcommand)]
        command: ExportCommand,
    },
    /// Compare a solved project with a `WASSER.DAT`.
    CompareExchange {
        /// Project JSON (the same project that was exported).
        project: PathBuf,
        /// Folder containing `WASSER.DAT` (and the exported `Sprink.dat`).
        dir: PathBuf,
        /// Solve at the project's fixed supply pressure instead of searching
        /// for the required pressure (line 28 mode 2).
        #[arg(long)]
        given: bool,
        /// Sprinkler target pressure for the required-pressure search, bar.
        /// Default: the lowest `min_pressure` of the active emitters — a
        /// single-target diagnostic, not the plugin's per-emitter effective
        /// requirement (use `spri solve`/the plugin for that verdict).
        #[arg(long)]
        target: Option<f64>,
        /// Compatibility profile; see `spri solve --profile`. The old CLI
        /// default was the historical profile.
        #[arg(long, value_enum, default_value = "production")]
        profile: ProfileArg,
    },
}

/// Subcommands of `spri export`.
#[derive(Subcommand, Debug)]
enum ExportCommand {
    /// Write the exchange files plus a README into a folder.
    Exchange {
        /// Project JSON.
        project: PathBuf,
        /// Target folder (created if missing).
        dir: PathBuf,
        /// Write line 28 as fixed supply pressure instead of the
        /// required-pressure search.
        #[arg(long)]
        given: bool,
    },
}

/// Subcommands of `spri pumps`.
#[derive(Subcommand, Debug)]
enum PumpsCommand {
    /// List every pump of a catalog (id, group, point count, name).
    List {
        /// Catalog to read: `PUMPKENN.dat` or native pump-catalog JSON
        /// (auto-detected).
        #[arg(long)]
        from: PathBuf,
    },
    /// Show one pump by its legacy `ID` in full detail, incl. the curve.
    Show {
        /// The pump's record `ID` (Kennung).
        id: u32,
        /// Catalog to read (legacy or JSON, auto-detected).
        #[arg(long)]
        from: PathBuf,
    },
    /// Export a catalog: schema-versioned JSON with `--json`, else legacy
    /// `PUMPKENN.dat` bytes (CP1252/UTF-8+BOM as stored).
    Export {
        /// Catalog to read (legacy or JSON, auto-detected).
        #[arg(long)]
        from: PathBuf,
        /// Write the native JSON format instead of `PUMPKENN.dat`.
        #[arg(long)]
        json: bool,
        /// Output file (default: stdout).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Import a pump catalog (legacy or JSON) into another catalog, reporting
    /// id conflicts resolved by `--policy` (the Überspringen/Ersetzen/
    /// Hinzufügen choices of the compare dialog).
    Import {
        /// File to import: `PUMPKENN.dat` or native JSON (auto-detected).
        file: PathBuf,
        /// Target catalog; created from the source's file layout if missing.
        #[arg(long)]
        into: PathBuf,
        /// Conflict policy for ids present in both catalogs.
        #[arg(long, value_enum, default_value = "skip")]
        policy: MergePolicyArg,
    },
}

/// `spri pumps import --policy skip|replace|rename` (see [`MergePolicy`]).
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum MergePolicyArg {
    /// Keep the target's pump, ignore the imported one (Überspringen).
    Skip,
    /// Overwrite the target's pump with the imported one (Ersetzen).
    Replace,
    /// Keep both; the imported pump gets a fresh id (Hinzufügen).
    Rename,
}

impl From<MergePolicyArg> for MergePolicy {
    fn from(value: MergePolicyArg) -> Self {
        match value {
            MergePolicyArg::Skip => MergePolicy::Skip,
            MergePolicyArg::Replace => MergePolicy::Replace,
            MergePolicyArg::Rename => MergePolicy::Rename,
        }
    }
}

/// Selection of the compatibility profile.
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum ProfileArg {
    /// 2009 compatibility profile (the historical CLI default).
    Classic2009,
    /// Production profile (the plugin's default).
    Production,
    /// GGA/EPANET friction constant (comparison only).
    Gga,
    /// Exact physical constants.
    Exact,
}

impl From<ProfileArg> for CompatProfile {
    fn from(value: ProfileArg) -> Self {
        match value {
            ProfileArg::Classic2009 => CompatProfile::Classic2009,
            ProfileArg::Production => CompatProfile::Production,
            ProfileArg::Gga => CompatProfile::GgaComparison,
            ProfileArg::Exact => CompatProfile::Exact,
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Validate { project } => validate(&project),
        Command::Info { project } => info(&project),
        Command::Solve {
            project,
            aequiv,
            out,
            profile,
        } => solve(&project, aequiv.as_deref(), out.as_deref(), profile),
        Command::ImportSpr { input, output } => import_spr(&input, &output),
        Command::ImportDat { input, output } => import_dat(&input, &output),
        Command::Pumps { command } => pumps(command),
        Command::Export { command } => match command {
            ExportCommand::Exchange {
                project,
                dir,
                given,
            } => export_exchange(&project, &dir, given),
        },
        Command::CompareExchange {
            project,
            dir,
            given,
            target,
            profile,
        } => compare_exchange(&project, &dir, given, target, profile),
    }
}

/// Load a project JSON file, mapping failures to an error exit code.
fn load(path: &Path) -> Result<Project, ExitCode> {
    let text = std::fs::read_to_string(path).map_err(|err| {
        eprintln!("spri: cannot read {}: {err}", path.display());
        ExitCode::FAILURE
    })?;
    Project::from_json(&text).map_err(|err| {
        eprintln!("spri: {}: {err}", path.display());
        ExitCode::FAILURE
    })
}

fn validate(path: &Path) -> ExitCode {
    let project = match load(path) {
        Ok(project) => project,
        Err(code) => return code,
    };
    let issues = project.validate();
    if issues.is_empty() {
        println!("{}: OK (no issues)", path.display());
        return ExitCode::SUCCESS;
    }
    let mut errors = 0usize;
    for issue in &issues {
        println!("{issue}");
        if issue.severity == spri_model::Severity::Error {
            errors += 1;
        }
    }
    println!(
        "{}: {} issue(s), {} error(s)",
        path.display(),
        issues.len(),
        errors
    );
    if errors > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn info(path: &Path) -> ExitCode {
    let project = match load(path) {
        Ok(project) => project,
        Err(code) => return code,
    };
    let header = &project.header;
    let net = &project.network;
    println!("project {}", path.display());
    println!("  schema version:  {}", project.schema_version);
    println!("  project number:  {}", header.project_number);
    println!("  operator:        {}", header.operator);
    println!(
        "  object / building: {} / {}",
        header.object_name, header.building_name
    );
    println!("  date:            {}", header.date);
    println!("  clerk:           {}", header.clerk);
    println!("  standard:        {}", header.standard);
    println!("  hazard class:    {}", header.hazard_class);
    println!(
        "  design:          {:.1} mm/min, {:.1} m², {:.0} min, hose {:.0} l/min",
        header.design_density_mm_min,
        header.design_area_m2,
        header.design_duration_min,
        header.hose_allowance_l_min
    );
    println!(
        "  fluid:           {} ({:.0} kg/m³)",
        header.fluid_name,
        header.fluid_density.kg_m3()
    );
    println!("  network:");
    println!("    nodes:     {}", net.nodes.len());
    println!("    pipes:     {}", net.pipes.len());
    println!("    emitters:  {}", net.emitters.len());
    println!("    pumps:     {}", net.pumps.len());
    println!("    supplies:  {}", net.supplies.len());
    println!("    valves:    {}", net.valves.len());
    println!("  design areas:    {}", project.design_areas.len());
    println!(
        "  results:         {}",
        if project.results.is_some() {
            "present"
        } else {
            "none"
        }
    );
    println!("  legacy entries:  {}", project.legacy.len());
    ExitCode::SUCCESS
}

/// Reads one integer field from a namespaced `Project::legacy` JSON entry
/// (e.g. key `dat.line27`, field `conversionTableID`).
fn legacy_i64(project: &Project, key: &str, field: &str) -> Option<i64> {
    project.legacy.get(key)?.get(field)?.as_i64()
}

/// Pipe-standard label from `legacy["ocs.plugin_settings"]["standard"]`.
///
/// Matches the plugin's one settings source (the `spri-ocs` settings reader
/// and `Standard::label`); `spri-cli` cannot depend on
/// `spri-ocs`, so the kebab-case slugs are mapped here. `None` when the record
/// has no settings key or an unknown slug, leaving the header fallback for
/// imported DAT/SPR projects.
fn plugin_settings_standard(project: &Project) -> Option<&'static str> {
    match project
        .legacy
        .get("ocs.plugin_settings")?
        .get("standard")?
        .as_str()?
    {
        "vds" => Some("VdS CEA 4001"),
        "nfpa" => Some("NFPA 13"),
        "fm" => Some("FM DS 3-0"),
        _ => None,
    }
}

/// Picks the catalog table for a project: the imported `Sprink.dat` line-27
/// `conversionTableID` when present (1-based, with the older reader's `4`/field3
/// override), else the file's first table.
fn select_table<'a>(
    file: &'a AequivalFile,
    project: &Project,
) -> Result<&'a EquivalentLengthTable, ExitCode> {
    match (
        legacy_i64(project, "dat.line27", "conversionTableID"),
        legacy_i64(project, "dat.line27", "legacyField3"),
    ) {
        (Some(id), field3) => file
            .table_by_conversion_id(id as i32, field3.unwrap_or(0) as i32)
            .map_err(|err| {
                eprintln!("spri: {err}");
                ExitCode::FAILURE
            }),
        (None, _) => file.table(0).map_err(|err| {
            eprintln!("spri: {err}");
            ExitCode::FAILURE
        }),
    }
}

/// `spri solve <project.json>` — build the solver network, run the GGA and
/// print a summary (optionally write the results back as JSON).
fn solve(path: &Path, aequiv: Option<&Path>, out: Option<&Path>, profile: ProfileArg) -> ExitCode {
    let mut project = match load(path) {
        Ok(project) => project,
        Err(code) => return code,
    };

    // Catalog: an explicit AEQUIVAL.dat, else the built-in default table.
    let catalog: EquivalentLengthTable = match aequiv {
        Some(file) => {
            let bytes = match std::fs::read(file) {
                Ok(bytes) => bytes,
                Err(err) => {
                    eprintln!("spri: cannot read {}: {err}", file.display());
                    return ExitCode::FAILURE;
                }
            };
            let parsed = match AequivalFile::parse(&bytes) {
                Ok(parsed) => parsed,
                Err(err) => {
                    eprintln!("spri: {}: {err}", file.display());
                    return ExitCode::FAILURE;
                }
            };
            match select_table(&parsed, &project) {
                Ok(table) => {
                    println!(
                        "catalog: {} (AEQUI index {}, AEQUIVAL.dat {})",
                        table.name,
                        parsed
                            .tables
                            .iter()
                            .position(|t| t.id == table.id)
                            .unwrap_or(0),
                        file.display()
                    );
                    table.clone()
                }
                Err(code) => return code,
            }
        }
        None => {
            println!("catalog: built-in default table (pass --aequiv <AEQUIVAL.dat> for a file)");
            spri_catalog::default_equivalent_table()
        }
    };

    // Calculation options: the same profile the plugin uses by default;
    // `--profile` restores older rules for comparisons. The valve column
    // follows the imported system type when the project carries one.
    let mut opts = CalcOptions::with_profile(profile.into());
    if let Some(anlagenart) = legacy_i64(&project, "dat.line27", "anlagenart") {
        // The CLI sees the stored 1-based field; the calculator indexes from 0.
        opts.valve_kind =
            valve_kind_from_anlagenart(spri_model::anlagenart_from_dat_field(anlagenart as i32));
    }
    // A plugin-exported project carries the settings standard; the header is
    // only its mirror. Non-plugin inputs (DAT/SPR comparison sets) keep the
    // header fallback.
    if let Some(standard) = plugin_settings_standard(&project) {
        opts.standard = Some(standard.to_string());
    }
    println!(
        "options: profile={:?}, valve column={:?}, k_C={}",
        opts.profile, opts.valve_kind, opts.apply_c_correction
    );

    // Copy the selected table into the project; the solver reads only the
    // project copy.
    project
        .tables
        .set_equivalent_table(spri_catalog::project_tables::from_equivalent_table(
            &catalog,
            spri_model::TableSource::Manual {
                note: "spri solve catalog".to_string(),
            },
            "cli",
            "spri solve",
        ));
    let results = match solve_project(&project, &opts) {
        Ok(results) => results,
        Err(err) => {
            eprintln!("spri: {}: solve failed: {err}", path.display());
            if project.network.supplies.values().any(|supply| {
                matches!(
                    supply.kind,
                    spri_model::SupplyKind::FixedPressure(pressure) if pressure.pa() <= 0.0
                )
            }) {
                eprintln!(
                    "hint: the supply pressure is 0 bar — pump-driven imports carry no \
                     druckAnPumpe; set the supply pressure \
                     in the project JSON first"
                );
            }
            return ExitCode::FAILURE;
        }
    };

    println!(
        "solved {}: {} node(s), {} pipe(s), {} emitter(s)",
        path.display(),
        project.network.nodes.len(),
        project.network.pipes.len(),
        project.network.emitters.len()
    );
    println!(
        "  converged: {} in {} iteration(s)",
        results.summary.converged,
        results.summary.iterations.unwrap_or(0)
    );
    println!(
        "  demand {:.1} l/min, supply {:.1} l/min",
        results.summary.total_demand.l_min(),
        results.summary.total_supply.l_min()
    );
    println!(
        "  node pressure {:.4} … {:.4} bar",
        results.summary.min_node_pressure.bar(),
        results.summary.max_node_pressure.bar()
    );
    if results.warnings.is_empty() {
        println!("  warnings: none");
    } else {
        println!("  warnings: {}", results.warnings.len());
        for warning in &results.warnings {
            println!("    [{}] {}", warning.code, warning.message);
        }
    }

    if let Some(out) = out {
        project.results = Some(results);
        let json = match project.to_json() {
            Ok(json) => json,
            Err(err) => {
                eprintln!("spri: cannot serialize project: {err}");
                return ExitCode::FAILURE;
            }
        };
        if let Err(err) = std::fs::write(out, json) {
            eprintln!("spri: cannot write {}: {err}", out.display());
            return ExitCode::FAILURE;
        }
        println!("  wrote {}", out.display());
    }
    ExitCode::SUCCESS
}

/// `spri import-dat <dir|Sprink.dat> -o project.json` — parse the
/// exchange set and write the imported project.
fn import_spr(input: &Path, output: &Path) -> ExitCode {
    let file = match spri_io::spr::read(input) {
        Ok(file) => file,
        Err(err) => {
            eprintln!("spri: {}: {err}", input.display());
            return ExitCode::FAILURE;
        }
    };
    // The CLI has no project selector yet; project 0 is the file's first
    // project, and `spr_to_project` reports a clear error when it is absent.
    let imported = match spri_io::import::spr::spr_to_project(&file, 0) {
        Ok(imported) => imported,
        Err(err) => {
            eprintln!("spri: {}: import failed: {err}", input.display());
            return ExitCode::FAILURE;
        }
    };
    let json = match imported.project.to_json() {
        Ok(json) => json,
        Err(err) => {
            eprintln!("spri: cannot serialize project: {err}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = std::fs::write(output, json) {
        eprintln!("spri: cannot write {}: {err}", output.display());
        return ExitCode::FAILURE;
    }
    let net = &imported.project.network;
    println!(
        "imported {}: {} node(s), {} pipe(s), {} emitter(s) → {}",
        input.display(),
        net.nodes.len(),
        net.pipes.len(),
        net.emitters.len(),
        output.display()
    );
    print_import_notes(&imported.report);
    ExitCode::SUCCESS
}

/// Prints the non-info notes of an import report (shared by both importers).
fn print_import_notes(report: &spri_io::import::report::ImportReport) {
    println!(
        "  import notes: {} info, {} guessed, {} unmapped",
        report.count(spri_io::import::report::Severity::Info),
        report.count(spri_io::import::report::Severity::Guessed),
        report.count(spri_io::import::report::Severity::Unmapped),
    );
    for note in &report.notes {
        if note.severity == spri_io::import::report::Severity::Info {
            continue;
        }
        let element = note
            .element
            .as_ref()
            .map(|value| format!(" ({value})"))
            .unwrap_or_default();
        println!(
            "    [{:?}] {}{}: {}",
            note.severity, note.code, element, note.message
        );
    }
}

fn import_dat(input: &Path, output: &Path) -> ExitCode {
    let dir = if input.is_dir() {
        input.to_path_buf()
    } else {
        input
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    };
    let read = |name: &str| -> Option<Vec<u8>> {
        let path = dir.join(name);
        match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => {
                eprintln!("spri: cannot read {}: {err}", path.display());
                None
            }
        }
    };

    let Some(raw) = read("Sprink.dat") else {
        eprintln!("spri: no Sprink.dat in {}", dir.display());
        return ExitCode::FAILURE;
    };
    let sprink = match SprinkDat::parse(&raw) {
        Ok(sprink) => sprink,
        Err(err) => {
            eprintln!("spri: {}: Sprink.dat: {err}", dir.display());
            return ExitCode::FAILURE;
        }
    };

    // Companions are optional (the calculation tolerates them being absent);
    // a present-but-unparsable one is reported
    // and skipped rather than failing the import.
    let mut set = SprinkDatSet::new(sprink);
    let mut companions = 0usize;
    if let Some(raw) = read("Rohre.dat") {
        match RohreDat::parse(&raw) {
            Ok(rohre) => {
                set = set.with_rohre(rohre);
                companions += 1;
            }
            Err(err) => eprintln!("spri: warning: Rohre.dat skipped: {err}"),
        }
    }
    if let Some(raw) = read("PumpeAkt.DAT") {
        match PumpeAktDat::parse(&raw) {
            Ok(pump) => {
                set = set.with_pumpe_akt(pump);
                companions += 1;
            }
            Err(err) => eprintln!("spri: warning: PumpeAkt.DAT skipped: {err}"),
        }
    }
    if let Some(raw) = read("FormSt.dat") {
        match FormStDat::parse(&raw) {
            Ok(formst) => {
                set = set.with_formst(formst);
                companions += 1;
            }
            Err(err) => eprintln!("spri: warning: FormSt.dat skipped: {err}"),
        }
    }

    let imported = match sprink_dat_to_project(&set) {
        Ok(imported) => imported,
        Err(err) => {
            eprintln!("spri: {}: import failed: {err}", dir.display());
            return ExitCode::FAILURE;
        }
    };

    let json = match imported.project.to_json() {
        Ok(json) => json,
        Err(err) => {
            eprintln!("spri: cannot serialize project: {err}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = std::fs::write(output, json) {
        eprintln!("spri: cannot write {}: {err}", output.display());
        return ExitCode::FAILURE;
    }

    let net = &imported.project.network;
    println!(
        "imported {}: {} node(s), {} pipe(s), {} emitter(s), {} companion file(s) → {}",
        dir.display(),
        net.nodes.len(),
        net.pipes.len(),
        net.emitters.len(),
        companions,
        output.display()
    );
    println!(
        "  import notes: {} info, {} guessed, {} unmapped",
        imported
            .report
            .count(spri_io::import::report::Severity::Info),
        imported
            .report
            .count(spri_io::import::report::Severity::Guessed),
        imported
            .report
            .count(spri_io::import::report::Severity::Unmapped),
    );
    for note in &imported.report.notes {
        if note.severity == spri_io::import::report::Severity::Info {
            continue;
        }
        let element = note
            .element
            .as_ref()
            .map(|value| format!(" ({value})"))
            .unwrap_or_default();
        println!(
            "    [{:?}] {}{}: {}",
            note.severity, note.code, element, note.message
        );
    }
    ExitCode::SUCCESS
}

/// Dispatcher for `spri pumps list|show|export|import`.
fn pumps(command: PumpsCommand) -> ExitCode {
    match command {
        PumpsCommand::List { from } => pumps_list(&from),
        PumpsCommand::Show { id, from } => pumps_show(&from, id),
        PumpsCommand::Export { from, json, out } => pumps_export(&from, json, out.as_deref()),
        PumpsCommand::Import { file, into, policy } => pumps_import(&file, &into, policy.into()),
    }
}

/// Load a pump catalog, auto-detecting `PUMPKENN.dat` vs native JSON.
fn load_pump_catalog(path: &Path) -> Result<PumpCatalog, String> {
    let bytes =
        std::fs::read(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    pump_catalog_from_bytes(&bytes).map_err(|err| format!("{}: {err}", path.display()))
}

/// Sniff a byte stream: native JSON starts with `{` (after an optional BOM
/// and whitespace), the legacy INI dialect starts with `[`.
fn pump_catalog_from_bytes(bytes: &[u8]) -> Result<PumpCatalog, String> {
    let body = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &bytes[3..]
    } else {
        bytes
    };
    let first = body
        .iter()
        .find(|byte| !byte.is_ascii_whitespace())
        .copied();
    match first {
        Some(b'{') => {
            let text = std::str::from_utf8(body).map_err(|err| format!("not UTF-8 text: {err}"))?;
            PumpCatalog::from_json(text).map_err(|err| err.to_string())
        }
        Some(b'[') => pump_file::read(bytes).map_err(|err| err.to_string()),
        _ => {
            Err("not a pump catalog (expected legacy `[SECTION]` lines or `{…}` JSON)".to_string())
        }
    }
}

/// In which format should `path` be written: sniff an existing file's
/// content, else decide by the `.json` extension (new files).
fn pump_catalog_as_json(path: &Path) -> bool {
    if let Ok(bytes) = std::fs::read(path) {
        let body = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            &bytes[3..]
        } else {
            &bytes[..]
        };
        if let Some(first) = body.iter().find(|byte| !byte.is_ascii_whitespace()) {
            return *first == b'{';
        }
    }
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

/// Write a pump catalog in the requested format.
fn save_pump_catalog(path: &Path, catalog: &PumpCatalog, as_json: bool) -> Result<(), String> {
    let bytes = if as_json {
        catalog
            .to_json()
            .map(|json| json.into_bytes())
            .map_err(|err| err.to_string())?
    } else {
        pump_file::write(catalog)
    };
    std::fs::write(path, bytes).map_err(|err| format!("cannot write {}: {err}", path.display()))
}

/// `spri pumps list --from <catalog>`.
fn pumps_list(from: &Path) -> ExitCode {
    let catalog = match load_pump_catalog(from) {
        Ok(catalog) => catalog,
        Err(err) => {
            eprintln!("spri: {err}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "{}: {} pump(s), {} group(s), version {}",
        from.display(),
        catalog.pumps.len(),
        catalog.groups.len(),
        catalog.version
    );
    for pump in &catalog.pumps {
        let group = catalog
            .group_label(pump)
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}?", pump.group_nr));
        println!(
            "  ID {:<6} {:>3} pts  group {:<3} {}  {}",
            pump.id,
            pump.curve.len(),
            pump.group_nr,
            group,
            pump.notes
        );
    }
    ExitCode::SUCCESS
}

/// `spri pumps show <id> --from <catalog>`.
fn pumps_show(from: &Path, id: u32) -> ExitCode {
    let catalog = match load_pump_catalog(from) {
        Ok(catalog) => catalog,
        Err(err) => {
            eprintln!("spri: {err}");
            return ExitCode::FAILURE;
        }
    };
    let Some(pump) = catalog.get(id) else {
        eprintln!(
            "spri: {}: no pump with id {id} ({} pump(s) in the catalog)",
            from.display(),
            catalog.pumps.len()
        );
        return ExitCode::FAILURE;
    };
    println!("pump id {id}: {}", pump.notes);
    println!(
        "  group (Gruppe):  {} ({})",
        pump.group_nr,
        catalog.group_label(pump).unwrap_or("<no label>")
    );
    if let Some(manufacturer) = &pump.manufacturer {
        println!("  manufacturer:    {manufacturer}");
    }
    if let Some(model) = &pump.model {
        println!("  model:           {model}");
    }
    if let Some(speed) = pump.speed_rpm {
        println!("  speed:           {speed:.0} 1/min");
    }
    if let Some(npsh) = pump.npsh_m {
        println!("  NPSH required:   {:.2} m", npsh.m());
    }
    if let Some(power) = pump.power_kw {
        println!("  power:           {power:.2} kW");
    }
    if !pump.approval.is_empty() {
        println!("  approval (Name2_0): {}", pump.approval);
    }
    println!(
        "  duty point (Betriebspunkt): {:.2} l/min, {:.2} bar",
        pump.duty_point.flow.l_min(),
        pump.duty_point.pressure.bar()
    );
    println!("  curve: {} point(s), l/min | bar", pump.curve.len());
    for point in &pump.curve {
        println!(
            "    {:>9.2}  {:>7.2}",
            point.flow.l_min(),
            point.pressure.bar()
        );
    }
    for (key, value) in &pump.raw_fields {
        println!("  raw field: {key} = {value}");
    }
    if let Some(section) = pump.provenance.section_index {
        println!(
            "  provenance: [PUMP_{section:02}], style {:?}, {} blank line(s) before section, source {}",
            pump.provenance.number_style,
            pump.provenance.blank_lines_before,
            pump.provenance.source.as_deref().unwrap_or("-")
        );
    }
    ExitCode::SUCCESS
}

/// `spri pumps export --from <catalog> [--json] [--out <file>]`.
fn pumps_export(from: &Path, json: bool, out: Option<&Path>) -> ExitCode {
    let catalog = match load_pump_catalog(from) {
        Ok(catalog) => catalog,
        Err(err) => {
            eprintln!("spri: {err}");
            return ExitCode::FAILURE;
        }
    };
    if json {
        let text = match catalog.to_json() {
            Ok(text) => text,
            Err(err) => {
                eprintln!("spri: {err}");
                return ExitCode::FAILURE;
            }
        };
        match out {
            Some(path) => {
                if let Err(err) = std::fs::write(path, &text) {
                    eprintln!("spri: cannot write {}: {err}", path.display());
                    return ExitCode::FAILURE;
                }
                eprintln!("wrote {} ({} bytes)", path.display(), text.len());
            }
            None => println!("{text}"),
        }
    } else {
        let bytes = pump_file::write(&catalog);
        match out {
            Some(path) => {
                if let Err(err) = std::fs::write(path, &bytes) {
                    eprintln!("spri: cannot write {}: {err}", path.display());
                    return ExitCode::FAILURE;
                }
                eprintln!("wrote {} ({} bytes)", path.display(), bytes.len());
            }
            None => {
                use std::io::Write as _;
                let stdout = std::io::stdout();
                let mut handle = stdout.lock();
                if let Err(err) = handle.write_all(&bytes).and_then(|()| handle.flush()) {
                    eprintln!("spri: cannot write to stdout: {err}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }
    ExitCode::SUCCESS
}

/// `spri pumps import <file> --into <catalog> [--policy skip|replace|rename]`.
fn pumps_import(file: &Path, into: &Path, policy: MergePolicy) -> ExitCode {
    let source = match load_pump_catalog(file) {
        Ok(source) => source,
        Err(err) => {
            eprintln!("spri: {err}");
            return ExitCode::FAILURE;
        }
    };
    let mut target = if into.exists() {
        match load_pump_catalog(into) {
            Ok(target) => target,
            Err(err) => {
                eprintln!("spri: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        // A missing target is created with the *source's* file layout so the
        // result looks native (dialect/encoding/version of the imported file).
        PumpCatalog::empty_like(&source)
    };
    let conflicts = target.merge(&source, policy);
    let as_json = pump_catalog_as_json(into);
    if let Err(err) = save_pump_catalog(into, &target, as_json) {
        eprintln!("spri: {err}");
        return ExitCode::FAILURE;
    }
    println!(
        "imported {} pump(s) from {} into {} ({} pump(s) there now, policy {policy:?})",
        source.pumps.len(),
        file.display(),
        into.display(),
        target.pumps.len()
    );
    for conflict in &conflicts {
        let action = match conflict.action {
            MergeAction::Skip => "skipped, kept the existing pump".to_string(),
            MergeAction::Replace => "replaced the existing pump".to_string(),
            MergeAction::Rename { new_id } => format!("kept both, imported as id {new_id}"),
        };
        println!(
            "  conflict: id {} `{}` → {action}",
            conflict.id, conflict.name
        );
    }
    ExitCode::SUCCESS
}

/// Write `Sprink.dat` (+ `PumpeAkt.DAT`)
/// and the README run steps.
fn export_exchange(path: &Path, dir: &Path, given: bool) -> ExitCode {
    let project = match load(path) {
        Ok(project) => project,
        Err(code) => return code,
    };
    let options = ExportOptions {
        supply_mode: if given {
            ExportSupplyMode::GivenPressure
        } else {
            ExportSupplyMode::RequiredPressure
        },
    };
    match export_project(&project, dir, options) {
        Ok(report) => {
            for file in &report.files {
                println!("wrote {}", file.display());
            }
            for note in &report.notes {
                println!("note: {note}");
            }
            println!(
                "next: run the calculation program that consumes Sprink.dat on \"{}\" (non-interactive mode /1; add /gga for the EPANET solver)",
                dir.display()
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("spri export exchange: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Solve the project and compare
/// every pipe, node and sprinkler with the reference `WASSER.DAT`.
fn compare_exchange(
    path: &Path,
    dir: &Path,
    given: bool,
    target: Option<f64>,
    profile: ProfileArg,
) -> ExitCode {
    let project = match load(path) {
        Ok(project) => project,
        Err(code) => return code,
    };
    // The exported `Sprink.dat` defines the network compared against (its
    // generated node numbers are the ones in WASSER.DAT). The
    // project JSON supplies the table snapshot and the user's settings.
    let dat_path = dir.join("Sprink.dat");
    let mut exported_given_pressure = false;
    let project = if dat_path.is_file() {
        let bytes = match std::fs::read(&dat_path) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("spri: cannot read {}: {error}", dat_path.display());
                return ExitCode::FAILURE;
            }
        };
        let sprink = match SprinkDat::parse(&bytes) {
            Ok(sprink) => sprink,
            Err(error) => {
                eprintln!("spri: {}: {error}", dat_path.display());
                return ExitCode::FAILURE;
            }
        };
        exported_given_pressure = sprink.key_node.berechnungsart_plus1 == 2;
        match sprink_dat_to_project(&SprinkDatSet::new(sprink)) {
            Ok(imported) => {
                let mut imported = imported.project;
                imported.tables = project.tables.clone();
                if imported.header.standard.is_empty() {
                    imported.header.standard = project.header.standard.clone();
                }
                println!("network: {}", dat_path.display());
                imported
            }
            Err(error) => {
                eprintln!("spri: {}: {error}", dat_path.display());
                return ExitCode::FAILURE;
            }
        }
    } else {
        project
    };
    if project.tables.equivalent_length.is_none() {
        eprintln!(
            "spri compare-exchange: {} has no equivalent-length table snapshot; \
             the solver reads the project copy (PROJECT-TABLES), so the comparison \
             would not use the table that was exported",
            path.display()
        );
        return ExitCode::FAILURE;
    }
    let wasser_path = if dir.is_dir() {
        dir.join("WASSER.DAT")
    } else {
        dir.to_path_buf()
    };
    let bytes = match std::fs::read(&wasser_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("spri: cannot read {}: {error}", wasser_path.display());
            return ExitCode::FAILURE;
        }
    };
    let wasser = match WasserDat::parse(&bytes) {
        Ok(wasser) => wasser,
        Err(error) => {
            eprintln!("spri: {}: {error}", wasser_path.display());
            return ExitCode::FAILURE;
        }
    };
    let golden = match wasser_to_results(&wasser, &project) {
        Ok(results) => results,
        Err(error) => {
            eprintln!("spri: {}: {error}", wasser_path.display());
            return ExitCode::FAILURE;
        }
    };

    let mut opts = CalcOptions::with_profile(profile.into());
    if let Some(anlagenart) = legacy_i64(&project, "dat.line27", "anlagenart") {
        opts.valve_kind =
            valve_kind_from_anlagenart(spri_model::anlagenart_from_dat_field(anlagenart as i32));
    }
    if let Some(standard) = plugin_settings_standard(&project) {
        opts.standard = Some(standard.to_string());
    }
    let mode = if given || exported_given_pressure {
        if !given {
            println!("Sprink.dat line 28 is given-pressure mode; using the fixed supply pressure");
        }
        CalcMode::GivenSupplyPressure
    } else {
        let target = target.unwrap_or_else(|| {
            project
                .network
                .emitters
                .values()
                .filter_map(|emitter| emitter.min_pressure.map(|pressure| pressure.bar()))
                .fold(f64::INFINITY, f64::min)
        });
        if !target.is_finite() || target <= 0.0 {
            eprintln!(
                "spri compare-exchange: no emitter minimum pressure; pass --target <bar> \
                 or --given"
            );
            return ExitCode::FAILURE;
        }
        println!("required-pressure run: sprinkler target {target:.4} bar");
        CalcMode::RequiredSupplyPressure {
            target: MinPressureAtEmitters::from_bar(target),
        }
    };
    let scenario = CalcScenario {
        mode,
        ..CalcScenario::default()
    };
    let solution = match solve_scenario(&project, &opts, &scenario) {
        Ok(solution) => solution,
        Err(error) => {
            eprintln!("spri: {}: solve failed: {error}", path.display());
            return ExitCode::FAILURE;
        }
    };
    if let Some(feed) = solution.supply_pressure {
        println!("our feed pressure at the supply: {:.4} bar", feed.bar());
    }

    let report = compare_results(&project, &solution.results, &golden);
    let mut by_quantity: std::collections::BTreeMap<&str, (usize, usize, f64, f64)> =
        std::collections::BTreeMap::new();
    for deviation in &report.deviations {
        let entry = by_quantity.entry(deviation.quantity).or_default();
        entry.0 += 1;
        entry.1 += usize::from(!deviation.within());
        entry.2 = entry.2.max(deviation.delta().abs());
        entry.3 += deviation.delta().abs();
    }
    println!(
        "compared {} figure(s) with {}{}",
        report.compared(),
        wasser_path.display(),
        if report.missing.is_empty() {
            String::new()
        } else {
            format!(", {} missing", report.missing.len())
        }
    );
    for (quantity, (count, failures, max_abs, sum_abs)) in &by_quantity {
        println!(
            "  {quantity:12} n={count:4}  max|Δ|={max_abs:.6}  mean|Δ|={:.6}  \
             outside tolerance: {failures}",
            sum_abs / *count as f64
        );
    }
    for missing in &report.missing {
        eprintln!("missing: {missing}");
    }
    let failures = report.failures();
    if !failures.is_empty() {
        println!("deviations outside the engineering tolerance:");
        for deviation in failures.iter().take(30) {
            println!(
                "  {:<12} {:<10} golden={:.4} ours={:.4} Δ={:+.4} {} (tol {:.4})",
                deviation.element,
                deviation.quantity,
                deviation.golden,
                deviation.ours,
                deviation.delta(),
                deviation.unit,
                deviation.tolerance
            );
        }
        if failures.len() > 30 {
            println!("  … {} more", failures.len() - 30);
        }
    }
    if !report.missing.is_empty() || !failures.is_empty() {
        ExitCode::FAILURE
    } else {
        println!("OK: every figure is inside the engineering tolerance");
        ExitCode::SUCCESS
    }
}
