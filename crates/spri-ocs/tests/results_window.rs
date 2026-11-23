//! End-to-end tests for the results window and the export formats.
//!
//! The tree demo is built in memory from the shared headless host; no fixture
//! files are written.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{CommandStep, InteractiveCommand};
use spri_model::Project;
use spri_ocs::calc::{export_formats, results_window, ReportMeta};

fn temp_dir(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "spri-results-{label}-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("create temp dir");
    path
}

fn solved_tree() -> (support::HeadlessHost, Project) {
    let mut host = support::build_tree().expect("build tree demo");
    assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_CALC"));
    assert!(
        host.errors.is_empty(),
        "SPRI_CALC errors: {:?}",
        host.errors
    );
    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    assert!(project.results.is_some(), "SPRI_CALC must store results");
    (host, project)
}

fn demo_meta() -> ReportMeta {
    ReportMeta {
        drawing_file: "tree.dwg".to_string(),
        generated_at: "2026-11-09 12:00:00 UTC".to_string(),
        available_bar: Some(10.0),
        required_bar: Some(1.0),
        ..ReportMeta::default()
    }
}

/// Collect all `InfoText`/`StyledText` strings, recursively.
fn texts(controls: &[DialogControl], out: &mut Vec<String>) {
    for control in controls {
        match control {
            DialogControl::InfoText { text, .. } | DialogControl::StyledText { text, .. } => {
                out.push(text.clone())
            }
            DialogControl::Row { controls, .. }
            | DialogControl::Column { controls, .. }
            | DialogControl::Fields { controls, .. } => texts(controls, out),
            _ => {}
        }
    }
}

/// Find a table control by id, recursively.
fn find_table<'a>(controls: &'a [DialogControl], id: &str) -> Option<&'a [Vec<String>]> {
    for control in controls {
        match control {
            DialogControl::Table {
                id: table_id, rows, ..
            } if table_id == id => return Some(rows),
            DialogControl::Row { controls, .. }
            | DialogControl::Column { controls, .. }
            | DialogControl::Fields { controls, .. } => {
                if let Some(rows) = find_table(controls, id) {
                    return Some(rows);
                }
            }
            _ => {}
        }
    }
    None
}

fn button_actions(controls: &[DialogControl], out: &mut Vec<(String, Option<String>)>) {
    for control in controls {
        match control {
            DialogControl::Button { label, action, .. } => {
                out.push((label.clone(), action.clone()));
            }
            DialogControl::Row { controls, .. }
            | DialogControl::Column { controls, .. }
            | DialogControl::Fields { controls, .. } => button_actions(controls, out),
            _ => {}
        }
    }
}

fn find_file_picker(controls: &[DialogControl]) -> Option<&DialogControl> {
    for control in controls {
        match control {
            DialogControl::FilePicker { .. } => return Some(control),
            DialogControl::Row { controls, .. }
            | DialogControl::Column { controls, .. }
            | DialogControl::Fields { controls, .. } => {
                if let Some(found) = find_file_picker(controls) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn dialog_texts(dialog: &DialogDef) -> Vec<String> {
    let mut out = Vec::new();
    for row in &dialog.rows {
        texts(&row.controls, &mut out);
    }
    out
}

fn dialog_file_picker(dialog: &DialogDef) -> Option<&DialogControl> {
    dialog
        .rows
        .iter()
        .find_map(|row| find_file_picker(&row.controls))
}

#[test]
fn results_window_shows_the_verdict_and_one_row_per_pipe() {
    let (_host, project) = solved_tree();
    let panel = results_window::build_panel(&project, &demo_meta());

    // The verdict is the title of the first card, with its state symbol.
    let verdict = panel
        .controls
        .iter()
        .find_map(|control| match control {
            DialogControl::Fields { id, title, .. } if id == "rw_verdict" => title.clone(),
            _ => None,
        })
        .expect("verdict card");
    assert!(
        verdict.starts_with('✔') && verdict.contains("Water supply adequate"),
        "verdict card title: {verdict}"
    );

    let pipes = find_table(&panel.controls, "res_pipes").expect("pipes table");
    // The V2.04 pressure-loss table also carries one row per sprinkler.
    assert_eq!(
        pipes.len(),
        project.network.pipes.len()
            + project
                .network
                .emitters
                .values()
                .filter(|emitter| matches!(
                    emitter.kind,
                    spri_model::EmitterKind::Sprinkler | spri_model::EmitterKind::Nozzle
                ))
                .count()
    );
    // The report's detail tables (`export::detail_blocks`: block 1 is the
    // sprinkler table, block 3 the node table).
    let sprinklers = find_table(&panel.controls, "rw_detail_1").expect("sprinklers table");
    assert_eq!(sprinklers.len(), project.network.emitters.len());
    let nodes = find_table(&panel.controls, "rw_detail_3").expect("nodes table");
    assert_eq!(nodes.len(), project.network.nodes.len());

    let mut buttons = Vec::new();
    button_actions(&panel.controls, &mut buttons);
    assert!(buttons
        .iter()
        .any(|(label, action)| label == "Export…"
            && action.as_deref() == Some("SPRI_RESULTS_EXPORT")));
    assert!(buttons
        .iter()
        .any(|(label, action)| label == "Close" && action.as_deref() == Some("close")));
}

#[test]
fn export_writers_produce_valid_files() {
    let (_host, project) = solved_tree();
    let meta = demo_meta();

    let pdf = export_formats::write(export_formats::ExportFormat::Pdf, &project, &meta)
        .expect("pdf bytes");
    assert!(pdf.starts_with(b"%PDF"), "PDF must start with %PDF");

    let xlsx = export_formats::write(export_formats::ExportFormat::Xlsx, &project, &meta)
        .expect("xlsx bytes");
    assert!(xlsx.starts_with(b"PK\x03\x04"), "XLSX must be a zip");
    for entry in [
        "xl/workbook.xml",
        "xl/worksheets/sheet1.xml",
        "xl/worksheets/sheet2.xml",
        "xl/worksheets/sheet3.xml",
        "xl/worksheets/sheet4.xml",
    ] {
        assert!(
            contains_bytes(&xlsx, entry.as_bytes()),
            "XLSX entry {entry} missing"
        );
    }

    let html = export_formats::write(export_formats::ExportFormat::Html, &project, &meta)
        .expect("html bytes");
    let html = String::from_utf8(html).expect("utf-8 html");
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("Hydraulic calculation report"));

    let csv = export_formats::csv_text(&project);
    assert!(
        csv_section_rows(&csv, "# Pipes") >= project.network.pipes.len(),
        "one CSV row per pipe plus the sprinkler rows"
    );
    assert_eq!(
        csv_section_rows(&csv, "# Sprinklers"),
        project.network.emitters.len(),
        "one CSV row per sprinkler"
    );
    assert_eq!(
        csv_section_rows(&csv, "# Nodes"),
        project.network.nodes.len(),
        "one CSV row per node"
    );
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Data rows of one CSV section (header excluded, blank separator stops it).
fn csv_section_rows(csv: &str, section: &str) -> usize {
    let mut lines = csv.lines();
    let mut in_section = false;
    let mut rows = 0usize;
    for line in lines.by_ref() {
        if line.trim_start_matches('\u{feff}').starts_with(section) {
            in_section = true;
            break;
        }
    }
    if !in_section {
        return 0;
    }
    // The next line is the header.
    let _ = lines.next();
    for line in lines {
        if line.trim().is_empty() {
            break;
        }
        rows += 1;
    }
    rows
}

#[test]
fn export_asks_before_overwriting_an_existing_file() {
    let (_host, project) = solved_tree();
    let meta = demo_meta();
    let directory = temp_dir("overwrite");
    let path = directory.join("tree_hydraulics.pdf");
    std::fs::write(&path, b"keep me").expect("seed existing file");

    let mut command = results_window::ExportCommand::new(project, meta, path.clone());

    // The first dialog is the export chooser with a real save-file picker.
    let chooser = command.modal_dialog().expect("export chooser");
    match dialog_file_picker(&chooser) {
        Some(DialogControl::FilePicker { save, .. }) => {
            assert!(*save, "the file picker must be a save dialog")
        }
        _ => panic!("export dialog has no file picker"),
    }

    let mut values = HashMap::new();
    values.insert(
        "format".to_string(),
        DialogValue::Choice {
            index: 0,
            text: "PDF (.pdf)".to_string(),
        },
    );
    values.insert(
        "path".to_string(),
        DialogValue::FilePath(path.display().to_string()),
    );
    let step = command.on_dialog_response(DialogResponse::Submitted(values));
    assert!(matches!(step, CommandStep::NeedPoint));

    // A confirmation is shown and the old bytes are untouched.
    let confirm = command.modal_dialog().expect("overwrite confirmation");
    assert_eq!(confirm.submit_label, "Overwrite");
    let all = dialog_texts(&confirm);
    assert!(all.iter().any(|text| text.contains("already exists")));
    assert_eq!(std::fs::read(&path).expect("read old file"), b"keep me");

    let step = command.on_dialog_response(DialogResponse::Submitted(HashMap::new()));
    assert!(matches!(step, CommandStep::Dispatch(_)));
    let written = std::fs::read(&path).expect("read exported file");
    assert!(written.starts_with(b"%PDF"), "overwrite must write the PDF");

    std::fs::remove_dir_all(directory).ok();
}

#[test]
fn export_does_not_ask_when_the_target_is_new() {
    let (_host, project) = solved_tree();
    let meta = demo_meta();
    let directory = temp_dir("new-file");
    let path = directory.join("new_export.pdf");

    let mut command = results_window::ExportCommand::new(project, meta, path.clone());
    let mut values = HashMap::new();
    values.insert(
        "format".to_string(),
        DialogValue::Choice {
            index: 3,
            text: "HTML (.html)".to_string(),
        },
    );
    values.insert(
        "path".to_string(),
        DialogValue::FilePath(directory.join("new_export").display().to_string()),
    );
    let step = command.on_dialog_response(DialogResponse::Submitted(values));
    assert!(matches!(step, CommandStep::Dispatch(_)));
    assert!(command.modal_dialog().is_none());
    let html_path = directory.join("new_export.html");
    let html = std::fs::read_to_string(&html_path).expect("read html export");
    assert!(html.starts_with("<!DOCTYPE html>"));

    std::fs::remove_dir_all(directory).ok();
}

#[test]
fn export_without_results_prints_the_hint() {
    let mut host = support::HeadlessHost::new();
    assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_RESULTS_EXPORT"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(
        host.info
            .iter()
            .any(|message| message.contains("run SPRI_CALC first")),
        "info: {:?}",
        host.info
    );
}
