//! Stored-results invariance and cross-format agreement harness.
//!
//! Two generic guards against the bug classes the last five audits found by
//! reading code:
//!
//! 1. **Stored-results invariance** — once `SPRI_CALC` has stored a run, every
//!    user-visible output must describe *that run*. Editing the live project
//!    header or plugin settings afterwards must not change a single figure.
//!    The test walks every `ProjectHeader` and `PluginSettings` field through
//!    serde (so a new serialized field is picked up automatically), changes
//!    one field at a time in the project record, regenerates every output from
//!    the stored project **without recalculating**, and compares.
//! 2. **Cross-format agreement** — the same figure printed by report HTML,
//!    PDF/XLSX/CSV tables, results window, dock panel, drawing labels and the
//!    command line must agree after the format's own rounding.
//!
//! Also covered: save/reload persistence invariance, DXF round trip and
//! `SPRI_CALC` idempotence (two runs, same inputs, must produce identical
//! outputs and an unchanged project).
//!
//! Failing cases are one `#[ignore = "known deviation"]` test per finding, so
//! the gates stay green; the audit notes list them.
//!
//! Run: `cargo test -p spri-ocs --test invariance`

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::BTreeMap;

use ocs_plugin_api::dialog::DialogControl;
use ocs_plugin_api::host::EntityType;
use spri_model::{Project, ProjectHeader};
use spri_ocs::calc::{export_formats, results_window, ReportMeta};
use spri_ocs::panel::{self, SupplyFigures};
use spri_ocs::setup::dialog::{PluginSettings, Standard, SystemType};
use support::HeadlessHost;

// ---------------------------------------------------------------------------
// Fixtures and scenarios
// ---------------------------------------------------------------------------

/// One of the three demo networks of the headless host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fixture {
    Tree,
    Grid,
    Loop,
}

impl Fixture {
    fn build(self) -> HeadlessHost {
        let built = match self {
            Fixture::Tree => support::build_tree(),
            Fixture::Grid => support::build_grid(),
            Fixture::Loop => support::build_loop(),
        };
        built.unwrap_or_else(|error| panic!("{self:?} demo: {error}"))
    }

    fn slug(self) -> &'static str {
        match self {
            Fixture::Tree => "tree",
            Fixture::Grid => "grid",
            Fixture::Loop => "loop",
        }
    }
}

/// Applied standard × system type of one invariance scenario.
#[derive(Debug, Clone, Copy)]
struct Scenario {
    standard: Standard,
    system: SystemType,
}

fn settings_for(scenario: Scenario) -> PluginSettings {
    PluginSettings {
        standard: scenario.standard,
        system: scenario.system,
        ..PluginSettings::default()
    }
}

/// Build a fixture, store a resolvable design basis and settings, solve once.
fn solved(fixture: Fixture, scenario: Scenario) -> (HeadlessHost, Project) {
    solved_with(fixture, scenario, true)
}

/// [`solved`], optionally with design areas that carry no density/area of
/// their own, so the run reads the header fallback.
fn solved_with(
    fixture: Fixture,
    scenario: Scenario,
    areas_own_criteria: bool,
) -> (HeadlessHost, Project) {
    let mut host = fixture.build();
    let mut project = load(&host);
    project.header.standard = scenario.standard.label().to_string();
    // OH1 resolves for both VdS CEA 4001 and NFPA 13 (alias table).
    project.header.hazard_class = "OH1".to_string();
    project.header.design_density_mm_min = 5.0;
    project.header.design_area_m2 = 72.0;
    project.header.design_duration_min = 60.0;
    // The area owns the criteria of the run; the header values are the
    // fallback for a record without area data.
    for area in &mut project.design_areas {
        let (density, area_m2) = if areas_own_criteria {
            (5.0, 72.0)
        } else {
            (0.0, 0.0)
        };
        area.target_density_mm_min = density;
        area.area_m2 = area_m2;
    }
    project.legacy.insert(
        spri_ocs::setup::SETTINGS_KEY.to_string(),
        serde_json::to_value(settings_for(scenario)).expect("settings JSON"),
    );
    save(&mut host, &project);
    assert!(
        spri_ocs::calc::dispatch(&mut host, "SPRI_CALC"),
        "SPRI_CALC handled"
    );
    assert!(
        host.errors.is_empty(),
        "SPRI_CALC errors: {:?}",
        host.errors
    );
    let project = load(&host);
    assert!(project.results.is_some(), "SPRI_CALC stores results");
    (host, project)
}

fn load(host: &HeadlessHost) -> Project {
    spri_ocs::persist::load_project(host)
        .expect("load project")
        .expect("project record")
}

fn save(host: &mut HeadlessHost, project: &Project) {
    spri_ocs::persist::save_project(host, project).expect("save project");
}

// ---------------------------------------------------------------------------
// Output snapshot
// ---------------------------------------------------------------------------

/// Every user-visible output of the stored results, as text.
///
/// Keys are stable names; values are the complete rendered text/model so a
/// difference is localised to one output. The PDF/XLSX writers are binary and
/// there is no parser for either in the dependency set, so they are included
/// as a deterministic fingerprint of the exact bytes plus the row model they
/// are built from (`summary_rows`, `report_tables`).
fn all_outputs(host: &mut HeadlessHost, project: &Project) -> BTreeMap<String, String> {
    let mut outputs = BTreeMap::new();
    // Freeze the host-side facts so two snapshots of the same run differ only
    // by stored data, never by the wall clock or the drawing path.
    let mut meta = results_window::report_meta(host, project);
    meta.generated_at = "2026-01-01 00:00".to_string();
    meta.drawing_file = "fixture.dwg".to_string();

    let html = String::from_utf8(export_formats::html_bytes(project, &meta)).expect("HTML UTF-8");
    outputs.insert("report_html".into(), html);
    outputs.insert("report_csv".into(), export_formats::csv_text(project));
    let summary = export_formats::summary_rows(project, &meta);
    outputs.insert("summary_rows".into(), dump_rows(&summary));
    let tables = export_formats::report_tables(project);
    for table in tables.all() {
        outputs.insert(
            format!("table_{}", table_slug(&table.title)),
            dump_table(table),
        );
    }
    for (name, table) in [
        (
            "equivalent_lengths",
            export_formats::equivalent_length_table(project),
        ),
        ("fittings", export_formats::fitting_table(project)),
        ("pipe_lengths", export_formats::pipe_lengths_table(project)),
        ("pipe_list", export_formats::pipe_list_table(project)),
    ] {
        outputs.insert(format!("table_{name}"), dump_table(&table));
    }
    // The PDF and XLSX writers are pure functions of `summary_rows`,
    // `report_tables` and the page plan rendered into the HTML above. Their
    // binary containers are not byte-stable (PDF object ids, ZIP timestamps)
    // and there is no parser in the dependency set, so the shared model is the
    // snapshot; the cross-format test renders both writers once per scenario.
    outputs.insert(
        "pdf_model".into(),
        format!("{}\n{}", dump_rows(&summary), dump_table(&tables.pipes)),
    );

    // Results window and dock panel are plain control trees built from the
    // stored project and the same `ReportMeta`/`SupplyFigures`.
    let window = results_window::build_panel(project, &meta);
    outputs.insert("results_window".into(), dump_controls(&window.controls));
    let figures = SupplyFigures {
        available_bar: meta.available_bar,
        required_bar: meta.required_bar,
        flow_l_min: meta.supply_flow_l_min,
        pumps: meta.pumps.clone(),
        diagram: meta.diagram.clone(),
    };
    let dock = panel::build_controls(Some(project), None, figures);
    outputs.insert("dock_panel".into(), dump_controls(&dock));

    // Diagram data (the one supply model behind chart, reserves and verdict).
    outputs.insert("supply_diagram".into(), format!("{:#?}", meta.diagram));
    // Standard check as stored after the run.
    outputs.insert(
        "design_check".into(),
        match project.legacy.get("design.report") {
            Some(value) => serde_json::to_string_pretty(value).expect("design JSON"),
            None => "<none>".into(),
        },
    );
    // Cover data is embedded in the HTML/PDF; the report meta block carries
    // the drawing/time facts frozen above.
    outputs.insert(
        "report_meta".into(),
        format!(
            "drawing={}\ncreated={}\navailable={:?}\nrequired={:?}\nflow={:?}\npumps={:#?}\nvalve={:?}",
            meta.drawing_file,
            meta.generated_at,
            meta.available_bar,
            meta.required_bar,
            meta.supply_flow_l_min,
            meta.pumps,
            meta.valve_kind
        ),
    );

    // Drawing labels: `SPRI_COLOR` re-runs the label layer from the stored
    // project (unlike `SPRI_LABELS`, it does not flip the process-wide toggle).
    assert!(
        spri_ocs::calc::dispatch(host, "SPRI_COLOR VELOCITY"),
        "SPRI_COLOR handled"
    );
    outputs.insert("drawing_labels".into(), dump_labels(host));

    // Command-line report for the stored results.
    host.info.clear();
    assert!(
        spri_ocs::calc::dispatch(host, "SPRI_RESULTS"),
        "SPRI_RESULTS handled"
    );
    outputs.insert(
        "command_line".into(),
        host.info
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n"),
    );
    outputs
}

fn table_slug(title: &str) -> String {
    title
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn dump_rows(rows: &[(String, String)]) -> String {
    rows.iter()
        .map(|(label, value)| format!("{label}: {value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn dump_table(table: &export_formats::ReportTable) -> String {
    let mut out = String::new();
    out.push_str(&table.title);
    out.push('\n');
    out.push_str(&table.headers.join(" | "));
    out.push('\n');
    for row in &table.rows {
        out.push_str(&row.join(" | "));
        out.push('\n');
    }
    out
}

fn dump_controls(controls: &[DialogControl]) -> String {
    let mut out = String::new();
    dump_control_list(controls, &mut out);
    out
}

fn dump_control_list(controls: &[DialogControl], out: &mut String) {
    for control in controls {
        match control {
            DialogControl::InfoText { text, .. } | DialogControl::StyledText { text, .. } => {
                out.push_str(text);
                out.push('\n');
            }
            // The chart is an output too: a live field leaking into it must
            // show up as a difference.
            DialogControl::Svg { id, svg, .. } => {
                out.push_str(&format!("[{id}] {svg}\n"));
            }
            DialogControl::Fields { id, controls, .. } => {
                out.push_str(&format!("[{id}]\n"));
                dump_control_list(controls, out);
            }
            DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } => {
                dump_control_list(controls, out);
            }
            DialogControl::Table { id, rows, .. } => {
                out.push_str(&format!("[{id}]\n"));
                for row in rows {
                    out.push_str(&row.join(" | "));
                    out.push('\n');
                }
            }
            other => {
                out.push_str(&format!("{other:?}\n"));
            }
        }
    }
}

/// Result-layer text entities, sorted by content and position so regenerated
/// handles do not enter the comparison.
fn dump_labels(host: &HeadlessHost) -> String {
    let mut labels: Vec<String> = host
        .doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Text(text) if text.common.layer == "SPRI-RESULT" => Some(format!(
                "{}|{:.4},{:.4}|{:.3}",
                text.value, text.insertion_point.x, text.insertion_point.y, text.height
            )),
            _ => None,
        })
        .collect();
    labels.sort();
    labels.join("\n")
}

// ---------------------------------------------------------------------------
// Field enumeration through serde
// ---------------------------------------------------------------------------

/// Field names of `ProjectHeader` that serde serializes for a populated
/// project. Fields hidden by `skip_serializing_if` when empty/zero are added
/// from [`HEADER_SKIPPED_FIELDS`].
fn header_fields(project: &Project) -> Vec<String> {
    let mut fields: Vec<String> = serde_json::to_value(&project.header)
        .expect("header JSON")
        .as_object()
        .expect("header object")
        .keys()
        .cloned()
        .collect();
    for field in HEADER_SKIPPED_FIELDS {
        if !fields.iter().any(|known| known == field) {
            fields.push((*field).to_string());
        }
    }
    fields.sort();
    fields
}

/// `ProjectHeader` fields with `skip_serializing_if`: they are absent from a
/// default record, so serde cannot list them. They are all live cover fields
/// (documented in the allow-list below). Keep in sync when a new such field
/// appears; test `field_lists_cover_every_serialized_field` cross-checks the count.
const HEADER_SKIPPED_FIELDS: [&str; 14] = [
    "active_area_favourability",
    "active_area_number",
    "deluge_description",
    "deluge_size",
    "hydrant_pipe_number",
    "hydrant_sprinkler_number",
    "hydrant_water_l_min",
    "installer_city",
    "installer_name",
    "installer_street",
    "pipe_list_start_page",
    "report_area_number",
    "report_floor",
    "results_start_page",
];

/// Valid starting values for the skipped fields (they serialize only when
/// non-default, so a fresh record does not carry them).
fn skipped_field_seed(field: &str) -> Option<serde_json::Value> {
    Some(match field {
        "active_area_favourability" => serde_json::json!("MostFavourable"),
        "active_area_number" => serde_json::json!("1"),
        "deluge_description" => serde_json::json!("Deluge"),
        "deluge_size" => serde_json::json!("SWLA 1"),
        "hydrant_pipe_number" => serde_json::json!("P7"),
        "hydrant_sprinkler_number" => serde_json::json!("S7"),
        "hydrant_water_l_min" => serde_json::json!(10.0),
        "installer_city" => serde_json::json!("Installer City"),
        "installer_name" => serde_json::json!("Installing contractor"),
        "installer_street" => serde_json::json!("Installer Street 1"),
        "pipe_list_start_page" => serde_json::json!(2),
        "report_area_number" => serde_json::json!("1"),
        "report_floor" => serde_json::json!("1"),
        "results_start_page" => serde_json::json!(2),
        _ => return None,
    })
}

fn settings_fields(settings: &PluginSettings) -> Vec<String> {
    let mut fields: Vec<String> = serde_json::to_value(settings)
        .expect("settings JSON")
        .as_object()
        .expect("settings object")
        .keys()
        .cloned()
        .collect();
    fields.sort();
    fields
}

fn header_keys(project: &Project) -> Vec<String> {
    header_fields(project)
}

fn settings_keys(project: &Project) -> Vec<String> {
    settings_fields(&settings_of(project))
}

fn settings_of(project: &Project) -> PluginSettings {
    project
        .legacy
        .get(spri_ocs::setup::SETTINGS_KEY)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// One-field mutation
// ---------------------------------------------------------------------------

/// A different valid value for one serialized JSON field.
///
/// Enumerated fields are chosen by their current slug; free text gets a
/// suffix, numbers shift, booleans flip. `None` means the harness cannot
/// invent a valid value for a nested structure (recorded in the report).
fn different_value(field: &str, current: &serde_json::Value) -> Option<serde_json::Value> {
    use serde_json::Value;
    match current {
        Value::Bool(flag) => Some(Value::Bool(!flag)),
        Value::Number(number) => {
            if number.is_i64() {
                Some(Value::from(number.as_i64()? + 1))
            } else {
                let value = number.as_f64()?;
                // Stay positive and finite: every numeric header/settings
                // field is a positive quantity or a tolerance.
                Some(Value::from(if value.abs() > 1.0 {
                    value + 7.0
                } else {
                    value + 0.37
                }))
            }
        }
        Value::String(text) => Some(Value::String(alternative_slug(field, text))),
        _ => None,
    }
}

/// Next value of a serialized enum, or a changed free-text value.
fn alternative_slug(field: &str, current: &str) -> String {
    // `ProjectHeader::standard` is free text carrying the standard's display
    // label; use the next real label so a writer that compares labels is
    // exercised, not only one that parses a slug.
    if field == "standard" {
        let labels = ["VdS CEA 4001", "NFPA 13", "FM DS 3-0"];
        if let Some(index) = labels.iter().position(|label| *label == current) {
            return labels[(index + 1) % labels.len()].to_string();
        }
    }
    let alternatives: &[&str] = match field {
        "standard" => &["vds", "nfpa", "fm"],
        "system" => &["wet", "dry", "deluge", "pre-action", "tail-end", "hydrant"],
        "units" => &["metric", "us"],
        "calculation_mode" => &["prescribed", "worst-sprinkler"],
        "friction_method" => &["HazenWilliams", "DarcyWeisbach", "PowerLaw"],
        "active_area_favourability" => &["MostFavourable", "LeastFavourable"],
        "price_sprinkler_fitting" => &["never", "always", "also-zero-length"],
        "dry_valve" => &["generic", "tyco-dpv1", "viking-g", "reliable-ddx-lp"],
        "dry_accelerator_method" => &["pressure-drop", "fixed-time"],
        _ => &[],
    };
    if let Some(index) = alternatives.iter().position(|slug| *slug == current) {
        return alternatives[(index + 1) % alternatives.len()].to_string();
    }
    if !alternatives.is_empty() {
        // A value outside the known slugs (e.g. a free-text header mirror):
        // keep the text valid and clearly different.
        return format!("{current} (changed)");
    }
    // Free text: suffix rather than a random value so the diff is readable.
    format!("{current} (changed)")
}

/// Apply one field change to the project record without recalculating.
fn set_header_field(project: &mut Project, field: &str, value: serde_json::Value) {
    let mut json = serde_json::to_value(&project.header).expect("header JSON");
    let object = json.as_object_mut().expect("header object");
    object.insert(field.to_string(), value);
    project.header = serde_json::from_value::<ProjectHeader>(json).expect("mutated header");
}

fn set_settings_field(project: &mut Project, field: &str, value: serde_json::Value) {
    let mut json = serde_json::to_value(settings_of(project)).expect("settings JSON");
    let object = json.as_object_mut().expect("settings object");
    object.insert(field.to_string(), value);
    let settings = serde_json::from_value::<PluginSettings>(json).expect("mutated settings");
    project.legacy.insert(
        spri_ocs::setup::SETTINGS_KEY.to_string(),
        serde_json::to_value(settings).expect("settings JSON"),
    );
}

// ---------------------------------------------------------------------------
// Allow-list
// ---------------------------------------------------------------------------

/// Header fields that are legitimately live on a stored report.
///
/// Each entry is `(field, reason)`. Everything not listed must be invariant;
/// a difference there is a finding.
const ALLOWED_HEADER_FIELDS: &[(&str, &str)] = &[
    // --- Cover text the user edits after the run -------------------------
    (
        "project_number",
        "cover text: the printed project number is the current one",
    ),
    (
        "operator",
        "cover text: client/operator block is edited after the run",
    ),
    ("street", "cover text: client address line"),
    ("city", "cover text: client address line"),
    (
        "object_name",
        "cover text: object/site title of the printed report",
    ),
    ("building_name", "cover text: building line"),
    ("date", "cover text: project date as stored"),
    ("clerk", "cover text: preparer (Sachbearbeiter)"),
    (
        "installer_name",
        "cover text: installer (Errichter) is edited after the run",
    ),
    ("installer_street", "cover text: installer address line"),
    ("installer_city", "cover text: installer address line"),
    ("report_floor", "cover text: floor printed on cover/diagram"),
    (
        "report_area_number",
        "cover text: fallback design-area number on the cover",
    ),
    (
        "pipe_standard",
        "cover text: pipe standard is printed, not solved",
    ),
    (
        "deluge_description",
        "cover text: deluge system description",
    ),
    ("deluge_size", "cover text: deluge system size"),
    // --- Print layout -----------------------------------------------------
    (
        "results_start_page",
        "print pagination option: changes page numbers, not a figure",
    ),
    (
        "pipe_list_start_page",
        "print pagination option: changes page numbers, not a figure",
    ),
];

/// Settings that are legitimately live (presentation or the *next* run).
const ALLOWED_SETTINGS_FIELDS: &[(&str, &str)] = &[
    (
        "units",
        "display units: presentation only, stored values stay SI",
    ),
    (
        "velocity_limit_m_s",
        "warning threshold shown in the panel; never a solver input",
    ),
    (
        "velocity_limit_from_standard",
        "warning threshold source; never a solver input",
    ),
    (
        "plot_scale",
        "drawing label scale (paper 1:n), presentation",
    ),
    ("text_height_mm", "drawing label paper height, presentation"),
    ("label_node_numbers", "label visibility switch"),
    ("label_sprinkler_numbers", "label visibility switch"),
    ("label_pipe_dn", "label visibility switch"),
    ("label_pipe_flow", "label visibility switch"),
    ("label_pipe_velocity", "label visibility switch"),
    ("label_pipe_length", "label visibility switch"),
    ("label_sprinkler_pressure", "label visibility switch"),
    ("label_coverage", "label visibility switch"),
];

fn is_allowed(table: &[(&str, &str)], field: &str) -> bool {
    table.iter().any(|(name, _)| *name == field)
}

// ---------------------------------------------------------------------------
// Invariance
// ---------------------------------------------------------------------------

/// Diff of two snapshots: `output -> "before\n---\nafter"`, or empty.
fn snapshot_diff(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut diff = BTreeMap::new();
    for (name, old) in before {
        if let Some(new) = after.get(name) {
            if old != new {
                diff.insert(name.clone(), format!("{old}\n---\n{new}"));
            }
        } else {
            diff.insert(name.clone(), format!("{old}\n---\n<missing>"));
        }
    }
    for name in after.keys() {
        if !before.contains_key(name) {
            diff.insert(name.clone(), format!("<missing>\n---\n{}", after[name]));
        }
    }
    diff
}

/// Run one invariance scenario: every field, one at a time.
///
/// Returns `(field, diff)` for every non-allow-listed field whose change
/// altered an output (the findings), so the caller can assert the list.
fn invariance_findings(
    fixture: Fixture,
    scenario: Scenario,
    dump: bool,
) -> Vec<(String, BTreeMap<String, String>)> {
    let (mut host, baseline_project) = solved(fixture, scenario);
    let baseline = all_outputs(&mut host, &baseline_project);
    let mut findings = Vec::new();

    let header_json = serde_json::to_value(&baseline_project.header).expect("header JSON");
    for field in header_keys(&baseline_project) {
        let current = header_json
            .get(&field)
            .cloned()
            .or_else(|| skipped_field_seed(&field));
        let Some(current) = current else { continue };
        let Some(value) = different_value(&field, &current) else {
            continue;
        };
        let mut candidate = baseline_project.clone();
        set_header_field(&mut candidate, &field, value);
        save(&mut host, &candidate);
        let reloaded = load(&host);
        let after = all_outputs(&mut host, &reloaded);
        record_diff("header", &field, &baseline, &after, &mut findings, dump);
    }

    let settings_json =
        serde_json::to_value(settings_of(&baseline_project)).expect("settings JSON");
    for field in settings_keys(&baseline_project) {
        let Some(current) = settings_json.get(&field).cloned() else {
            continue;
        };
        let Some(value) = different_value(&field, &current) else {
            continue;
        };
        let mut candidate = baseline_project.clone();
        set_settings_field(&mut candidate, &field, value);
        save(&mut host, &candidate);
        let reloaded = load(&host);
        let after = all_outputs(&mut host, &reloaded);
        record_diff("settings", &field, &baseline, &after, &mut findings, dump);
    }

    findings
}

fn record_diff(
    kind: &str,
    field: &str,
    baseline: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    findings: &mut Vec<(String, BTreeMap<String, String>)>,
    dump: bool,
) {
    let diff = snapshot_diff(baseline, after);
    if diff.is_empty() {
        return;
    }
    if dump {
        eprintln!("=== {kind} {field} ===");
        for (output, change) in &diff {
            eprintln!("--- {output} ---\n{change}");
        }
    }
    let allowed = if kind == "header" {
        is_allowed(ALLOWED_HEADER_FIELDS, field)
    } else {
        is_allowed(ALLOWED_SETTINGS_FIELDS, field)
    };
    if !allowed {
        findings.push((format!("{kind}.{field}"), diff));
    }
}

// ---------------------------------------------------------------------------
// Cross-format parsing helpers
// ---------------------------------------------------------------------------

use spri_ocs::i18n::t;

fn frozen_meta(host: &HeadlessHost, project: &Project) -> ReportMeta {
    let mut meta = results_window::report_meta(host, project);
    meta.generated_at = "2026-01-01 00:00".to_string();
    meta.drawing_file = "fixture.dwg".to_string();
    meta
}

fn html_report(project: &Project, meta: &ReportMeta) -> String {
    String::from_utf8(export_formats::html_bytes(project, meta)).expect("HTML UTF-8")
}

/// First number in a string (a leading `–` means "not stated").
fn first_number(text: &str) -> Option<f64> {
    text.split_whitespace()
        .find_map(|token| token.trim_end_matches(',').parse::<f64>().ok())
}

/// First number after `needle`.
fn number_after(text: &str, needle: &str) -> Option<f64> {
    let start = text.find(needle)? + needle.len();
    first_number(&text[start..])
}

/// All numbers in a string, in order.
fn numbers(text: &str) -> Vec<f64> {
    text.split(|character: char| {
        !(character.is_ascii_digit() || matches!(character, '.' | '-' | '+'))
    })
    .filter_map(|token| token.parse::<f64>().ok())
    .collect()
}

/// Value of a `summary_rows`-style `label: value` pair.
fn row_value(rows: &[(String, String)], label: &str) -> Option<String> {
    rows.iter()
        .find(|(key, _)| key == label)
        .map(|(_, value)| value.clone())
}

fn row_number(rows: &[(String, String)], label: &str) -> Option<f64> {
    row_value(rows, label).and_then(|value| first_number(&value))
}

/// Figure row of the report HTML (`<th>label</th><td class="num">value unit</td>`).
fn html_figure(html: &str, label: &str) -> Option<f64> {
    let marker = format!("<th>{label}</th><td class=\"num\">");
    let start = html.find(&marker)? + marker.len();
    let cell = &html[start..html[start..].find("</td>")? + start];
    first_number(cell)
}

/// Cover/meta row of the report HTML (`<span class="label">…</span><br>value`).
fn html_meta_text(html: &str, label: &str) -> Option<String> {
    let marker = format!("<span class=\"label\">{label}</span><br>");
    let start = html.find(&marker)? + marker.len();
    let rest = &html[start..];
    let end = rest.find("</div>")?;
    Some(rest[..end].trim().to_string())
}

/// Cells of every HTML table row with `marker` (e.g. `class="pipe-row"`).
fn html_rows(html: &str, marker: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut offset = 0;
    while let Some(found) = html[offset..].find(marker) {
        let start = offset + found;
        let end = start + html[start..].find("</tr>").expect("row end");
        let row = &html[start..end];
        let cells: Vec<String> = row
            .split("<td")
            .skip(1)
            .map(|chunk| {
                chunk
                    .split_once('>')
                    .map(|(_, rest)| rest)
                    .unwrap_or("")
                    .split("</td>")
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string()
            })
            .collect();
        rows.push(cells);
        offset = end;
    }
    rows
}

/// All `InfoText` strings of a control tree, in order.
fn texts(controls: &[DialogControl]) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(controls: &[DialogControl], out: &mut Vec<String>) {
        for control in controls {
            match control {
                DialogControl::InfoText { text, .. } | DialogControl::StyledText { text, .. } => {
                    out.push(text.clone())
                }
                DialogControl::Row { controls, .. }
                | DialogControl::Column { controls, .. }
                | DialogControl::Fields { controls, .. } => walk(controls, out),
                _ => {}
            }
        }
    }
    walk(controls, &mut out);
    out
}

/// The panel's label/value rows (a row of a label column and a value column).
fn facts(controls: &[DialogControl]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    fn walk(controls: &[DialogControl], out: &mut Vec<(String, String)>) {
        for control in controls {
            match control {
                DialogControl::Row { controls, .. } => {
                    if let [DialogControl::Column {
                        controls: labels, ..
                    }, DialogControl::Column {
                        controls: values, ..
                    }] = controls.as_slice()
                    {
                        for pair in texts(labels).into_iter().zip(texts(values)) {
                            out.push(pair);
                        }
                    } else {
                        walk(controls, out);
                    }
                }
                DialogControl::Column { controls, .. } | DialogControl::Fields { controls, .. } => {
                    walk(controls, out)
                }
                _ => {}
            }
        }
    }
    walk(controls, &mut out);
    out
}

/// Data rows of one `# <title>` section of `export_formats::csv_text`.
fn csv_rows(text: &str, title: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut inside = false;
    let mut first = true;
    for line in text.lines() {
        let line = line.trim_start_matches('\u{feff}');
        if let Some(section) = line.strip_prefix("# ") {
            inside = section == title;
            first = true;
            continue;
        }
        if !inside || line.is_empty() {
            continue;
        }
        if first {
            first = false; // header row
            continue;
        }
        rows.push(line.split(';').map(str::to_string).collect());
    }
    rows
}

fn design_json(project: &Project) -> Option<serde_json::Value> {
    project.legacy.get("design.report").cloned()
}

fn json_number(value: &serde_json::Value, key: &str) -> Option<f64> {
    value.get(key).and_then(serde_json::Value::as_f64)
}

fn json_text(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

#[track_caller]
fn close(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: {actual} vs {expected} (tolerance {tolerance})"
    );
}

// ---------------------------------------------------------------------------
// Cross-format agreement
// ---------------------------------------------------------------------------

/// Every key figure that more than one output prints, parsed from each output
/// and compared after that output's rounding.
fn assert_cross_format(fixture: Fixture, scenario: Scenario) {
    let (mut host, project) = solved(fixture, scenario);
    let meta = frozen_meta(&host, &project);
    let html = html_report(&project, &meta);
    let rows = export_formats::summary_rows(&project, &meta);
    let tables = export_formats::report_tables(&project);
    let csv = export_formats::csv_text(&project);
    let design = design_json(&project).expect("stored design check");

    // --- supply flow / available / required pressure -------------------
    let available = meta.available_bar.expect("available pressure");
    let required = meta.required_bar.expect("required pressure");
    let design_flow = meta.supply_flow_l_min.expect("design flow");

    let html_available = html_figure(&html, t("exp.label.available_pressure_at_the_supply"))
        .expect("HTML available");
    let html_required =
        html_figure(&html, t("exp.label.required_pressure_at_the_supply")).expect("HTML required");
    let html_flow =
        html_figure(&html, t("exp.label.required_flow_at_the_supply")).expect("HTML flow");
    close(
        html_available,
        available,
        0.0051,
        "HTML vs meta available pressure",
    );
    close(
        html_required,
        required,
        0.0051,
        "HTML vs meta required pressure",
    );
    close(html_flow, design_flow, 0.05, "HTML vs meta design flow");

    let row_available =
        row_number(&rows, t("fmt.available_pressure_at_the_supply")).expect("summary available");
    let row_required =
        row_number(&rows, t("fmt.required_pressure_at_the_supply")).expect("summary required");
    let row_flow = row_number(&rows, t("fmt.supply_flow_at_the_feed")).expect("summary flow");
    close(
        row_available,
        available,
        0.0051,
        "summary vs meta available pressure",
    );
    close(
        row_required,
        required,
        0.0051,
        "summary vs meta required pressure",
    );
    close(row_flow, design_flow, 0.025, "summary vs meta design flow");

    if let Some(check_required) = json_number(&design, "required_pressure_bar") {
        close(
            check_required,
            required,
            0.0051,
            "standard check vs report required pressure",
        );
    }
    if let Some(check_available) = json_number(&design, "available_pressure_bar") {
        close(
            check_available,
            available,
            0.0051,
            "standard check vs report available pressure",
        );
    }

    // Dock panel verdict carries the same required pressure and flow.
    let figures = SupplyFigures {
        available_bar: meta.available_bar,
        required_bar: meta.required_bar,
        flow_l_min: meta.supply_flow_l_min,
        pumps: meta.pumps.clone(),
        diagram: meta.diagram.clone(),
    };
    let dock = panel::build_controls(Some(&project), None, figures);
    let dock_lines = texts(&dock);
    assert!(
        dock_lines.iter().any(|line| {
            line.contains("Water supply adequate") || line.contains("Water supply inadequate")
        }),
        "panel verdict: {dock_lines:?}"
    );
    let dock_facts = facts(&dock);
    let fact = |label: &str| {
        dock_facts
            .iter()
            .find(|(name, _)| name.contains(label))
            .and_then(|(_, value)| first_number(value))
            .unwrap_or_else(|| panic!("panel {label}: {dock_facts:?}"))
    };
    close(
        fact("Available pressure"),
        available,
        0.0051,
        "panel vs report available pressure",
    );
    close(
        fact("Required pressure"),
        required.abs(),
        0.0051,
        "panel vs report required pressure",
    );
    close(
        fact("Design flow"),
        design_flow,
        0.05,
        "panel vs report design flow",
    );

    // Command line report (`SPRI_RESULTS`) prints the same two pressures.
    host.info.clear();
    assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_RESULTS"));
    let command = host.info.join("\n");
    let cli_available = number_after(&command, "supply pressure available ")
        .expect("command-line available pressure");
    close(
        cli_available,
        available,
        0.0051,
        "command line vs report available pressure",
    );
    let cli_required = number_after(&command, ", required ")
        .or_else(|| number_after(&command, ", surplus "))
        .expect("command-line required pressure");
    close(
        cli_required,
        required.abs(),
        0.0051,
        "command line vs report required pressure",
    );

    // --- verdict classification ----------------------------------------
    let summary_verdict = row_value(&rows, t("fmt.verdict_ergebnis")).expect("summary verdict");
    let html_verdict_start = html
        .find("<p class=\"verdict ")
        .expect("HTML verdict paragraph");
    let html_verdict = &html[html_verdict_start..];
    let html_verdict = &html_verdict[..html_verdict.find("</p>").expect("verdict end")];
    let window = results_window::build_panel(&project, &meta);
    let window_text = texts(&window.controls).join("\n");
    let sufficient = !summary_verdict.contains("insufficient");
    assert_eq!(
        !dock_lines
            .iter()
            .any(|line| line.contains("Water supply inadequate")),
        sufficient,
        "panel verdict disagrees with the summary: {dock_lines:?}"
    );
    assert_eq!(
        !html_verdict.contains("insufficient"),
        sufficient,
        "HTML verdict disagrees with the summary: {html_verdict}"
    );
    assert_eq!(
        !window_text.contains("Water supply inadequate"),
        sufficient,
        "results window verdict disagrees with the summary"
    );

    // --- per-pipe flow / velocity / hydraulic length / gradient ---------
    let mut pipe_numbers: Vec<&str> = project
        .network
        .pipes
        .values()
        .map(|pipe| pipe.number.as_str())
        .collect();
    pipe_numbers.sort_unstable();
    let html_pipes = html_rows(&html, "class=\"pipe-row\"");
    let equivalent = export_formats::equivalent_length_table(&project);
    let labels = dump_labels(&host);
    for number in &pipe_numbers {
        let html_row = html_pipes
            .iter()
            .find(|row| row.first().map(String::as_str) == Some(*number))
            .unwrap_or_else(|| panic!("HTML pipe row {number} missing"));
        let pdf_row = tables
            .pipes
            .rows
            .iter()
            .find(|row| row.first().map(String::as_str) == Some(*number))
            .unwrap_or_else(|| panic!("PDF pipe row {number} missing"));
        let csv_pipes = csv_rows(&csv, &tables.pipes.title);
        let csv_row = csv_pipes
            .iter()
            .find(|row| row.first().map(String::as_str) == Some(*number))
            .unwrap_or_else(|| panic!("CSV pipe row {number} missing"));
        // HTML: 0 no, 1 from, 2 to, 3 p_beg, 4 K, 5 Q sprinkler, 6 Q strand,
        // 7 DN, 8 length, 9 fittings, 10 hydraulic, 11 gradient, 12 height,
        // 13 Δp, 14 p_end, 15 velocity, 16 flow time, 17 remark.
        for (column, name, tolerance) in [
            // One pipe-flow display: every report format prints
            // the same signed flow.
            (6, "pipe flow", 0.05),
            (10, "hydraulic length", 0.0051),
            (11, "friction gradient", 0.0001),
            (13, "friction loss", 0.0001),
            (15, "velocity", 0.0051),
        ] {
            if let (Some(from_html), Some(from_pdf)) = (
                html_row.get(column).and_then(|cell| first_number(cell)),
                pdf_row.get(column).and_then(|cell| first_number(cell)),
            ) {
                close(
                    from_html,
                    from_pdf,
                    tolerance,
                    &format!("pipe {number} {name}: HTML vs PDF"),
                );
                if let Some(from_csv) = csv_row.get(column).and_then(|cell| first_number(cell)) {
                    close(
                        from_csv,
                        from_pdf,
                        tolerance,
                        &format!("pipe {number} {name}: CSV vs PDF"),
                    );
                }
            }
        }
        // Equivalent length = hydraulic − physical, in both tables.
        let equivalent_row = equivalent
            .rows
            .iter()
            .find(|row| row.first().map(String::as_str) == Some(*number))
            .expect("equivalent-length row");
        if let (Some(hydraulic), Some(length), Some(equivalent)) = (
            pdf_row.get(10).and_then(|cell| first_number(cell)),
            pdf_row.get(8).and_then(|cell| first_number(cell)),
            equivalent_row.get(3).and_then(|cell| first_number(cell)),
        ) {
            close(
                equivalent,
                (hydraulic - length).max(0.0),
                0.0051,
                &format!("pipe {number} equivalent length vs hydraulic − physical"),
            );
        }
        // Drawing label: `number DN d L=…m Q=… v=…` (the label grammar).
        if let Some(label) = labels
            .lines()
            .find(|line| line.starts_with(&format!("{number} ")))
        {
            let value_of = |prefix: &str| {
                label
                    .split(' ')
                    .find_map(|part| part.strip_prefix(prefix))
                    .and_then(first_number)
            };
            if let (Some(label_flow), Some(label_velocity)) = (value_of("Q="), value_of("v=")) {
                let pdf_flow = pdf_row.get(6).and_then(|cell| first_number(cell));
                let pdf_velocity = pdf_row.get(15).and_then(|cell| first_number(cell));
                if let Some(pdf_flow) = pdf_flow {
                    // The drawing label prints the magnitude with a direction
                    // arrow; the report column prints the signed flow.
                    // Compare the magnitude both share.
                    close(
                        label_flow.abs(),
                        pdf_flow.abs(),
                        0.51,
                        &format!("pipe {number} flow: label vs PDF"),
                    );
                }
                if let Some(pdf_velocity) = pdf_velocity {
                    close(
                        label_velocity,
                        pdf_velocity,
                        0.051,
                        &format!("pipe {number} velocity: label vs PDF"),
                    );
                }
            }
        }
    }

    // --- per-sprinkler pressure / flow ---------------------------------
    let mut sprinkler_numbers: Vec<&str> = project
        .network
        .emitters
        .values()
        .filter(|emitter| emitter.kind == spri_model::EmitterKind::Sprinkler)
        .map(|emitter| emitter.number.as_str())
        .collect();
    sprinkler_numbers.sort_unstable();
    let html_sprinklers = html_rows(&html, "class=\"sprinkler-row\"");
    for number in &sprinkler_numbers {
        let html_row = html_sprinklers
            .iter()
            .find(|row| row.first().map(String::as_str) == Some(*number));
        let Some(html_row) = html_row else { continue };
        let pdf_row = tables
            .sprinklers
            .rows
            .iter()
            .find(|row| row.first().map(String::as_str) == Some(*number))
            .expect("PDF sprinkler row");
        let csv_sprinklers = csv_rows(&csv, &tables.sprinklers.title);
        let csv_row = csv_sprinklers
            .iter()
            .find(|row| row.first().map(String::as_str) == Some(*number))
            .unwrap_or_else(|| panic!("CSV sprinkler row {number} missing"));
        // HTML: no, node, K, p_min, p, flow, required flow, status.
        for (column, name, tolerance) in [
            (3, "minimum pressure", 0.0051),
            (4, "pressure", 0.0051),
            (5, "flow", 0.05),
            (6, "required flow", 0.05),
        ] {
            if let (Some(from_html), Some(from_pdf)) = (
                html_row.get(column).and_then(|cell| first_number(cell)),
                pdf_row.get(column).and_then(|cell| first_number(cell)),
            ) {
                close(
                    from_html,
                    from_pdf,
                    tolerance,
                    &format!("sprinkler {number} {name}: HTML vs PDF"),
                );
                if let Some(from_csv) = csv_row.get(column).and_then(|cell| first_number(cell)) {
                    close(
                        from_csv,
                        from_pdf,
                        tolerance,
                        &format!("sprinkler {number} {name}: CSV vs PDF"),
                    );
                }
            }
        }
        let html_fail = html_row.get(7).is_some_and(|cell| cell.contains("FAIL"));
        let pdf_fail = pdf_row.get(7).is_some_and(|cell| cell.contains("FAIL"));
        assert_eq!(
            html_fail, pdf_fail,
            "sprinkler {number} status: HTML vs PDF"
        );
    }

    // --- min/max pressure ----------------------------------------------
    let min_max = row_value(&rows, t("fmt.pressure_min_max")).expect("summary min/max");
    let min_max_numbers = numbers(&min_max);
    let panel_envelope = dock_facts
        .iter()
        .find(|(label, _)| label.contains("Sprinkler pressure"))
        .and_then(|(_, range)| {
            let values = numbers(range);
            (values.len() >= 2).then_some((values[0], values[1]))
        })
        .expect("panel min/max");
    close(
        panel_envelope.0,
        min_max_numbers[0],
        0.0051,
        "min pressure: panel vs summary",
    );
    close(
        panel_envelope.1,
        min_max_numbers[1],
        0.0051,
        "max pressure: panel vs summary",
    );

    // --- flow time -----------------------------------------------------
    if let (Some(row_time), Some(html_time)) = (
        row_value(&rows, t("fmt.flow_time_fliesszeit")),
        html_meta_text(&html, t("exp.label.flow_time"))
            .or_else(|| html_figure(&html, t("exp.label.flow_time")).map(|v| v.to_string())),
    ) {
        let row_time = first_number(&row_time).expect("summary flow time");
        let html_time = first_number(&html_time).expect("HTML flow time");
        close(row_time, html_time, 0.05, "flow time: summary vs HTML");
    }

    // --- design area / density -----------------------------------------
    let summary_density = row_number(&rows, t("fmt.da_density")).expect("summary density");
    let summary_area = row_number(&rows, t("fmt.da_area")).expect("summary area");
    let check_density = json_text(&design, "density_text")
        .and_then(|text| first_number(&text))
        .expect("check density");
    let check_area = json_text(&design, "area_text")
        .and_then(|text| first_number(&text))
        .expect("check area");
    close(
        summary_density,
        check_density,
        0.0051,
        "design density: summary vs check",
    );
    close(
        summary_area,
        check_area,
        0.0051,
        "design area: summary vs check",
    );
    if let Some(line) = dock_lines.iter().find(|line| line.starts_with("Density ")) {
        let values = numbers(line);
        close(
            values[0],
            summary_density,
            0.05,
            "design density: panel vs summary",
        );
        close(
            values[1],
            summary_area,
            0.5,
            "design area: panel vs summary",
        );
    }

    // --- water volume --------------------------------------------------
    let check_volume = json_number(&design, "water_volume_m3").expect("check water volume");
    if let Some(html_volume) = html_figure(&html, t("exp.label.required_water_volume")) {
        close(
            html_volume,
            check_volume,
            0.05,
            "water volume: HTML vs check",
        );
    }
    let panel_volume = dock_lines
        .iter()
        .find(|line| line.contains("· water "))
        .and_then(|line| number_after(line, "· water "))
        .expect("panel water volume");
    close(
        panel_volume,
        check_volume,
        0.05,
        "water volume: panel vs check",
    );
}

#[test]
fn cross_format_figures_agree_tree_vds_wet() {
    assert_cross_format(
        Fixture::Tree,
        Scenario {
            standard: Standard::Vds,
            system: SystemType::Wet,
        },
    );
}

#[test]
fn cross_format_figures_agree_grid_vds_wet() {
    assert_cross_format(
        Fixture::Grid,
        Scenario {
            standard: Standard::Vds,
            system: SystemType::Wet,
        },
    );
}

#[test]
fn cross_format_figures_agree_loop_vds_wet() {
    assert_cross_format(
        Fixture::Loop,
        Scenario {
            standard: Standard::Vds,
            system: SystemType::Wet,
        },
    );
}

#[test]
fn cross_format_figures_agree_loop_nfpa_dry() {
    assert_cross_format(
        Fixture::Loop,
        Scenario {
            standard: Standard::Nfpa,
            system: SystemType::Dry,
        },
    );
}

/// The snapshot itself must be deterministic, otherwise every field would
/// look like a difference. (The PDF/XLSX binary containers are deliberately
/// not snapshotted; see `all_outputs`.)
#[test]
fn output_snapshot_is_deterministic() {
    let (mut host, project) = solved(Fixture::Tree, tree_wet_vds());
    let first = all_outputs(&mut host, &project);
    let second = all_outputs(&mut host, &project);
    let diff = snapshot_diff(&first, &second);
    assert!(
        diff.is_empty(),
        "two snapshots of the same run differ in {:?}",
        diff.keys().collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------------
// Invariance tests (one per fixture × wet/dry × VdS/NFPA)
// ---------------------------------------------------------------------------

/// Fields with a reproduced, still-open finding. The per-scenario
/// invariance test tolerates exactly these (each with its own ignored
/// test); any other difference fails the test. The list is empty.
const KNOWN_FINDINGS: &[(&str, &str)] = &[];

fn known_finding(field: &str) -> Option<&'static str> {
    KNOWN_FINDINGS
        .iter()
        .find(|(name, _)| *name == field)
        .map(|(_, id)| *id)
}

macro_rules! invariance_case {
    ($name:ident, $fixture:expr, $standard:expr, $system:expr) => {
        #[test]
        fn $name() {
            let scenario = Scenario {
                standard: $standard,
                system: $system,
            };
            let findings = invariance_findings($fixture, scenario, false);
            let unexpected: Vec<_> = findings
                .iter()
                .filter(|(field, _)| known_finding(field).is_none())
                .map(|(field, diff)| {
                    let first = diff
                        .iter()
                        .next()
                        .map(|(output, _)| output.as_str())
                        .unwrap_or("<none>");
                    format!("{field} (first differing output: {first})")
                })
                .collect();
            assert!(
                unexpected.is_empty(),
                "{} {} {:?}: stored results change when these live fields change: {unexpected:?}",
                $fixture.slug(),
                scenario.standard.label(),
                scenario.system
            );
        }
    };
}

invariance_case!(
    invariance_tree_vds_wet,
    Fixture::Tree,
    Standard::Vds,
    SystemType::Wet
);
invariance_case!(
    invariance_tree_vds_dry,
    Fixture::Tree,
    Standard::Vds,
    SystemType::Dry
);
invariance_case!(
    invariance_tree_nfpa_wet,
    Fixture::Tree,
    Standard::Nfpa,
    SystemType::Wet
);
invariance_case!(
    invariance_tree_nfpa_dry,
    Fixture::Tree,
    Standard::Nfpa,
    SystemType::Dry
);
invariance_case!(
    invariance_grid_vds_wet,
    Fixture::Grid,
    Standard::Vds,
    SystemType::Wet
);
invariance_case!(
    invariance_grid_vds_dry,
    Fixture::Grid,
    Standard::Vds,
    SystemType::Dry
);
invariance_case!(
    invariance_grid_nfpa_wet,
    Fixture::Grid,
    Standard::Nfpa,
    SystemType::Wet
);
invariance_case!(
    invariance_grid_nfpa_dry,
    Fixture::Grid,
    Standard::Nfpa,
    SystemType::Dry
);
invariance_case!(
    invariance_loop_vds_wet,
    Fixture::Loop,
    Standard::Vds,
    SystemType::Wet
);
invariance_case!(
    invariance_loop_vds_dry,
    Fixture::Loop,
    Standard::Vds,
    SystemType::Dry
);
invariance_case!(
    invariance_loop_nfpa_wet,
    Fixture::Loop,
    Standard::Nfpa,
    SystemType::Wet
);
invariance_case!(
    invariance_loop_nfpa_dry,
    Fixture::Loop,
    Standard::Nfpa,
    SystemType::Dry
);

/// The field lists must stay complete: every serialized header/settings key
/// plus the documented skipped fields must be exercised.
#[test]
fn field_lists_cover_every_serialized_field() {
    let (_, project) = solved(
        Fixture::Tree,
        Scenario {
            standard: Standard::Vds,
            system: SystemType::Wet,
        },
    );
    let header = header_keys(&project);
    for field in HEADER_SKIPPED_FIELDS {
        assert!(
            header.iter().any(|known| known == field),
            "skipped header field {field} missing from the header field list"
        );
    }
    assert!(
        header.len() >= 40,
        "header field list looks truncated: {header:?}"
    );
    let settings = settings_keys(&project);
    assert_eq!(
        settings.len(),
        25,
        "plugin settings field list: {settings:?}"
    );
}

// ---------------------------------------------------------------------------
// Findings (one ignored test per finding)
// ---------------------------------------------------------------------------

/// HTML before/after one header change, and the outputs that differ.
fn header_change(
    fixture: Fixture,
    scenario: Scenario,
    field: &str,
    value: serde_json::Value,
) -> (String, String, BTreeMap<String, String>) {
    let (mut host, project) = solved(fixture, scenario);
    let before = all_outputs(&mut host, &project);
    let mut candidate = project.clone();
    set_header_field(&mut candidate, field, value);
    save(&mut host, &candidate);
    let reloaded = load(&host);
    let after = all_outputs(&mut host, &reloaded);
    let diff = snapshot_diff(&before, &after);
    (
        before.get("report_html").cloned().expect("HTML before"),
        after.get("report_html").cloned().expect("HTML after"),
        diff,
    )
}

fn tree_wet_vds() -> Scenario {
    Scenario {
        standard: Standard::Vds,
        system: SystemType::Wet,
    }
}

#[test]
fn f01_html_design_area_hazard_class_stays_with_the_run() {
    // `calc/export.rs` writes the design-area table's hazard class from
    // `project.header.hazard_class` (search `text_cell(&project.header.hazard_class)`),
    // not the run snapshot (`RunSnapshot::hazard_class` / `run_hazard_class`).
    // Expected: a stored report keeps the hazard class of its run.
    let (before, after, diff) = header_change(
        Fixture::Tree,
        tree_wet_vds(),
        "hazard_class",
        serde_json::json!("OH9 (changed)"),
    );
    assert!(
        diff.is_empty(),
        "editing the live header hazard class changes the stored report: {:?}\n--- before ---\n{before}\n--- after ---\n{after}",
        diff.keys().collect::<Vec<_>>()
    );
}

#[test]
fn f02_html_design_duration_stays_with_the_run() {
    // `calc/export.rs` `meta_row(t("exp.label.design_duration"), positive_minutes(project.header.design_duration_min))`.
    // Expected: the printed design duration is the one the run used.
    let (before, after, diff) = header_change(
        Fixture::Tree,
        tree_wet_vds(),
        "design_duration_min",
        serde_json::json!(47.0),
    );
    assert!(
        diff.is_empty(),
        "editing the live header design duration changes the stored report: {:?}\n--- before ---\n{before}\n--- after ---\n{after}",
        diff.keys().collect::<Vec<_>>()
    );
}

#[test]
fn f03_html_hose_allowance_stays_with_the_run() {
    // `calc/export.rs` `meta_row(t("exp.label.hose_allowance"), positive_quantity(Quantity::Flow, project.header.hose_allowance_l_min, 0))`.
    // Expected: the printed hose allowance is the one the run used.
    let (before, after, diff) = header_change(
        Fixture::Tree,
        tree_wet_vds(),
        "hose_allowance_l_min",
        serde_json::json!(17.0),
    );
    assert!(
        diff.is_empty(),
        "editing the live header hose allowance changes the stored report: {:?}\n--- before ---\n{before}\n--- after ---\n{after}",
        diff.keys().collect::<Vec<_>>()
    );
}

#[test]
fn f04_html_fluid_block_stays_with_the_run() {
    // `calc/export.rs` builds the fluid row from `project.header.fluid_name`,
    // `fluid_density` and `fluid_viscosity`; none of the three is in
    // `RunSnapshot`. With Darcy–Weisbach the figures are solver inputs, so a
    // later edit also makes the stored report describe a different fluid.
    // Expected: the report keeps the fluid of its run.
    for (field, value) in [
        ("fluid_name", serde_json::json!("Premix X")),
        ("fluid_density", serde_json::json!(1012.0)),
        ("fluid_viscosity", serde_json::json!(0.0025)),
    ] {
        let (before, after, diff) = header_change(Fixture::Tree, tree_wet_vds(), field, value);
        assert!(
            diff.is_empty(),
            "{field}: editing the live header changes the stored report: {:?}\n--- before ---\n{before}\n--- after ---\n{after}",
            diff.keys().collect::<Vec<_>>()
        );
    }
}

#[test]
fn f05_html_pipe_flow_matches_the_tables() {
    // `calc/export.rs` writes the HTML pipe flow as
    // `flow_cell(result.map(|result| result.flow.l_min()))` (signed solver
    // flow), while `calc/export_formats.rs::pipe_table` writes
    // `result.flow.l_min().abs()`. On a loop/grid branch whose solved flow
    // runs against the drawn direction the two formats print opposite signs.
    // Expected: every format prints the same pipe flow.
    let (host, project) = solved(
        Fixture::Grid,
        Scenario {
            standard: Standard::Vds,
            system: SystemType::Wet,
        },
    );
    let meta = frozen_meta(&host, &project);
    let html = html_report(&project, &meta);
    let tables = export_formats::report_tables(&project);
    let mut mismatches = Vec::new();
    for row in html_rows(&html, "class=\"pipe-row\"") {
        let Some(number) = row.first() else { continue };
        let Some(html_flow) = row.get(6).and_then(|cell| first_number(cell)) else {
            continue;
        };
        let Some(pdf_flow) = tables
            .pipes
            .rows
            .iter()
            .find(|pdf| pdf.first() == Some(number))
            .and_then(|pdf| pdf.get(6))
            .and_then(|cell| first_number(cell))
        else {
            continue;
        };
        if (html_flow.abs() - pdf_flow.abs()).abs() < 0.05
            && html_flow.signum() != pdf_flow.signum()
        {
            mismatches.push(format!(
                "pipe {number}: HTML {html_flow} l/min, PDF/XLSX/results window {pdf_flow} l/min"
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "HTML and the tables disagree on the pipe-flow sign: {mismatches:?}"
    );
}

// ---------------------------------------------------------------------------
// Persistence invariance, DXF round trip, recalculation idempotence
// ---------------------------------------------------------------------------

#[test]
fn persistence_round_trip_keeps_every_output() {
    let (mut host, project) = solved(Fixture::Tree, tree_wet_vds());
    let before = all_outputs(&mut host, &project);

    // JSON model round trip (what the NOD record stores).
    let json = project.to_json().expect("project JSON");
    let mut reloaded = Project::from_json(&json).expect("project from JSON");
    reloaded.sync_derived_inner_diameters();
    assert_eq!(project, reloaded, "JSON round trip changes the project");
    let after_json = all_outputs(&mut host, &reloaded);
    assert_eq!(before, after_json, "JSON round trip changes an output");

    // Save/reload through the drawing's project record.
    save(&mut host, &reloaded);
    let mut loaded = load(&host);
    loaded.sync_derived_inner_diameters();
    assert_eq!(project, loaded, "save/load changes the project");
    let after_persist = all_outputs(&mut host, &loaded);
    assert_eq!(before, after_persist, "save/load changes an output");
}

#[test]
fn dxf_round_trip_keeps_the_stored_results_and_outputs() {
    let (mut host, project) = solved(
        Fixture::Grid,
        Scenario {
            standard: Standard::Nfpa,
            system: SystemType::Dry,
        },
    );
    let before = all_outputs(&mut host, &project);

    // Per-process file name: the workspace gate runs several test binaries at
    // once and other jobs share this `/tmp`. A fixed name let one process read
    // another process's project record — the same Grid fixture, but with that
    // run's random pipe ids. That was the intermittent `invariance` pipe-id
    // mismatch.
    let path = std::env::temp_dir().join(format!("audit-inv-roundtrip-{}.dxf", std::process::id()));
    support::write_dxf(&path, &host).expect("DXF write");
    let document = support::read_dxf(&path).expect("DXF read");
    let mut reloaded_host = HeadlessHost::from_document(document);
    let reloaded = spri_ocs::persist::load_project(&reloaded_host)
        .expect("load project from DXF")
        .expect("project record survives DXF");
    assert_eq!(
        project, reloaded,
        "DXF round trip changes the project record"
    );
    let after = all_outputs(&mut reloaded_host, &reloaded);
    assert_eq!(before, after, "DXF round trip changes an output");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn spri_calc_twice_is_idempotent() {
    let (mut host, first_project) = solved(Fixture::Tree, tree_wet_vds());
    let first = all_outputs(&mut host, &first_project);

    assert!(
        spri_ocs::calc::dispatch(&mut host, "SPRI_CALC"),
        "second SPRI_CALC"
    );
    assert!(
        host.errors.is_empty(),
        "second SPRI_CALC errors: {:?}",
        host.errors
    );
    let second_project = load(&host);
    let second = all_outputs(&mut host, &second_project);

    assert_eq!(
        first_project, second_project,
        "SPRI_CALC twice changes the project (growing lists/numbers?)"
    );
    assert_eq!(first, second, "SPRI_CALC twice changes an output");
}

#[test]
fn f06_html_design_criteria_fallback_stays_with_the_run() {
    //  review: design areas without their own density/area use the
    // header's values in the run; the design-area table printed
    // them from the live header. Every output of the stored run keeps them.
    for (field, value) in [
        ("design_density_mm_min", serde_json::json!(12.5)),
        ("design_area_m2", serde_json::json!(260.0)),
    ] {
        let (mut host, project) = solved_with(Fixture::Tree, tree_wet_vds(), false);
        let before = all_outputs(&mut host, &project);
        let mut candidate = project.clone();
        set_header_field(&mut candidate, field, value);
        save(&mut host, &candidate);
        let reloaded = load(&host);
        let after = all_outputs(&mut host, &reloaded);
        let diff = snapshot_diff(&before, &after);
        assert!(
            diff.is_empty(),
            "{field}: editing the live header changes the stored outputs: {:?}",
            diff.keys().collect::<Vec<_>>()
        );
    }
}
