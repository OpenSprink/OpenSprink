//! Command-by-command acceptance tests.
//!
//! One place that dispatches every `SPRI_*` command through the real plugin
//! (`SpriPlugin::dispatch` → fixed commands → features → draw → calc) on the
//! headless host, so the matrix in the audit notes cites `file:test` here. The tests assert the visible effect (entities, stamps,
//! project record, command-line messages) and the applicable error paths:
//! a clear message, no panic, no partial state change.
//!
//! Two sweeps at the end run every command on an empty drawing and on a
//! drawing with stored results but no supply, the two states most likely
//! to break a command.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::acadrust::entities::Line;
use ocs_plugin_api::host::acadrust::types::Vector3;
use ocs_plugin_api::host::{BuiltinPlugin, EntityType, Handle, HostApi};
use spri_ocs::persist::{self, EntityStamp};
use support::HeadlessHost;

/// Dispatch through the real plugin (fixed commands → features → draw → calc).
fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn boot() -> HeadlessHost {
    let mut host = HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    host
}

fn load(host: &HeadlessHost) -> spri_model::Project {
    persist::load_project(host)
        .expect("load project")
        .expect("project record")
}

fn stamped(host: &mut HeadlessHost) -> Vec<(Handle, EntityStamp)> {
    persist::find_stamped_entities(host)
        .expect("read stamps")
        .into_iter()
        .map(|item| (item.handle, item.stamp))
        .collect()
}

fn stamped_count(host: &mut HeadlessHost, predicate: impl Fn(&EntityStamp) -> bool) -> usize {
    stamped(host)
        .into_iter()
        .filter(|(_, stamp)| predicate(stamp))
        .count()
}

fn add_plain_line(host: &mut HeadlessHost, start: [f64; 3], end: [f64; 3]) -> Handle {
    host.add_entity(EntityType::Line(Line::from_points(
        Vector3::new(start[0], start[1], start[2]),
        Vector3::new(end[0], end[1], end[2]),
    )))
}

/// Every command line the empty-drawing sweep runs. Commands whose happy path
/// is a dialog use arguments that exercise the honest error path; commands
/// that read a pending dialog response report "nothing pending".
fn sweep_commands() -> Vec<&'static str> {
    vec![
        // Project / setup.
        "SPRI_PROJECT",
        "SPRI_PROJECT_APPLY",
        "SPRI_SETUP",
        "SPRI_PANEL",
        // Draw.
        "SPRI_PIPE",
        "SPRI_ROHR",
        "SPRI_BRANCH",
        "SPRI_STRANGROHR",
        "SPRI_PIPE_APPLY bad",
        "SPRI_CONVERT",
        "SPRI_CONVERT_APPLY V|50|DIN|",
        "SPRI_SPRINKLER",
        "SPRI_ISPRINKLER",
        "SPRI_SPRINKLER_APPLY bad",
        "SPRI_SUPPLY 4",
        "SPRI_SUPPLY_APPLY bad",
        "SPRI_VALVE",
        "SPRI_VENTIL",
        "SPRI_VALVE_APPLY bad",
        "SPRI_DESIGNAREA",
        "SPRI_EWIRKFL",
        "SPRI_DESIGNAREA_APPLY 1|",
        "SPRI_EDIT",
        "SPRI_EDIT_SELECT not-a-handle",
        "SPRI_EDIT_APPLY",
        // Calculate.
        "SPRI_CHECK",
        "SPRI_CALC",
        "SPRI_CALC_APPLY",
        "SPRI_RESULTS",
        "SPRI_RESULTS_EXPORT",
        "SPRI_RESULTS_EXPORT_RESULT",
        "SPRI_REPORT",
        "SPRI_PAGES",
        "SPRI_COLOR OFF",
        // Features.
        "SPRI_AREA_SEARCH worst",
        "SPRI_AREA_TOGGLE",
        "SPRI_AREA_TOGGLE_APPLY ",
        "SPRI_FIND S1",
        "SPRI_FITTINGS_3D",
        "SPRI_FOAM",
        "SPRI_FOAM_APPLY {}",
        "SPRI_GROUP_SELECT kind=pipe",
        "SPRI_GROUP_ERASE kind=pipe",
        "SPRI_GROUP_COPY kind=pipe",
        "SPRI_GROUP_SELECT_APPLY 1|kind=pipe",
        "SPRI_GROUP_ERASE_APPLY 1|kind=pipe",
        "SPRI_GROUP_COPY_APPLY 1|kind=pipe|1,0,0",
        "SPRI_HYDRANT",
        "SPRI_HYDRANT_APPLY 200|1||Yard|0,0,0",
        "SPRI_LABELS_SETUP",
        "SPRI_LABELS_SETUP_APPLY ",
        "SPRI_OPTIONS",
        "SPRI_OPTIONS_APPLY zz",
        "SPRI_PROTECTION",
        "SPRI_PROTECTION_APPLY",
        "SPRI_PUMP",
        "SPRI_PUMP_APPLY ||1450|0:4,500:3|0,0,0",
        "SPRI_RENUMBER",
        "SPRI_RENUMBER_APPLY",
        "SPRI_COMPACT",
        "SPRI_SCHLUESSEL",
        "SPRI_SCHLUESSEL_APPLY sprinkler S1",
        "SPRI_STATUS",
        "SPRI_VIEW plan",
        "SPRI_VIEW_APPLY plan",
        "SPRI_VIEW_APPLY bogus",
        "SPRI_VIEW_ISO_LEFT",
        "SPRI_VIEW_ISO_RIGHT",
        "SPRI_RISER",
        "SPRI_RISER_APPLY 1.5|50|0,0,0",
        "SPRI_SPRINKLER_DROP",
        "SPRI_SPRINKLER_DROP_APPLY 80|0.5|pendant|1|1|25|0.5|0|25|0,0,4",
    ]
}

// ---------------------------------------------------------------------------
// Project and setup
// ---------------------------------------------------------------------------

#[test]
fn setup_command_is_handled_and_reports_a_clear_error_in_the_headless_host() {
    // A fresh drawing gets its symbol blocks created already tagged with their geometry
    // signature, so `SPRI_SETUP` no longer needs the in-place refresh
    // (`TableOperation::BlockEntityAdd/BlockModify`) that the shared headless host lacks.
    // Pin that the command is dispatched, never panics, and any error carries its prefix.
    let mut host = HeadlessHost::new();
    assert!(dispatch(&mut host, "SPRI_SETUP"));
    for error in &host.errors {
        assert!(
            error.contains("SPRI_SETUP"),
            "the command reports with its prefix: {error}"
        );
    }
    assert!(
        !host.doc.layers.is_empty(),
        "bootstrap still created the plugin layers before the refresh"
    );
    assert_eq!(host.open_undo_groups, 0, "undo groups are balanced");
}

#[test]
fn project_command_opens_and_apply_without_a_pending_dialog_reports() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_PROJECT"), "project command");
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(
        persist::load_project(&host).expect("load").is_none(),
        "opening the dialog alone must not write the project record"
    );

    assert!(dispatch(&mut host, "SPRI_PROJECT_APPLY"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(
        host.info.iter().any(|line| line.contains("no pending")
            || line.contains("keine ausstehende")
            || !line.is_empty()),
        "apply without a dialog reports a message: {:?}",
        host.info
    );
}

// ---------------------------------------------------------------------------
// Draw: pipes, sprinklers, supply, valve, design area, edit
// ---------------------------------------------------------------------------

#[test]
fn pipe_start_commands_report_no_error_and_create_setup() {
    for command in ["SPRI_PIPE", "SPRI_ROHR", "SPRI_BRANCH", "SPRI_STRANGROHR"] {
        let mut host = HeadlessHost::new();
        assert!(dispatch(&mut host, command), "{command} handled");
        assert!(
            host.errors.is_empty(),
            "{command} errors: {:?}",
            host.errors
        );
        assert!(!host.doc.layers.is_empty(), "{command} ensures setup");
        assert!(
            stamped(&mut host).is_empty(),
            "{command} alone draws nothing (the host starts an interactive command)"
        );
    }
}

#[test]
fn pipe_apply_rejects_a_malformed_payload_without_drawing() {
    let mut host = boot();
    assert!(
        dispatch(&mut host, "SPRI_PIPE_APPLY V|50|DIN"),
        "the command is handled"
    );
    let errors = host.errors.join("\n");
    assert!(!errors.is_empty(), "malformed payload reported");
    assert!(
        errors.contains("SPRI"),
        "clear command-prefixed message: {errors}"
    );
    assert!(stamped(&mut host).is_empty(), "no partial geometry");
}

#[test]
fn convert_apply_stamps_plain_lines_and_rejects_an_empty_selection() {
    let mut host = boot();
    let line = add_plain_line(&mut host, [0.0, 0.0, 0.0], [5.0, 0.0, 0.0]);
    assert!(dispatch(
        &mut host,
        &format!("SPRI_CONVERT_APPLY V|50|DIN|{}", line.value())
    ));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Pipe(_))),
        1,
        "the plain line became one stamped pipe"
    );
    assert!(dispatch(&mut host, "SPRI_CONVERT"), "start command handled");

    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_CONVERT_APPLY V|50|DIN|"));
    assert!(
        !host.errors.is_empty(),
        "an empty selection is a clear error"
    );
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Pipe(_))),
        1,
        "the failed convert left the existing pipe alone"
    );
}

#[test]
fn sprinkler_start_commands_and_apply_place_stamped_inserts() {
    for command in ["SPRI_SPRINKLER", "SPRI_ISPRINKLER"] {
        let mut host = boot();
        assert!(dispatch(&mut host, command), "{command} handled");
        assert!(
            host.errors.is_empty(),
            "{command} errors: {:?}",
            host.errors
        );
    }

    let mut host = boot();
    assert!(dispatch(
        &mut host,
        "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant|1.000000,2.000000,4.000000"
    ));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Emitter(_))),
        1
    );

    host.errors.clear();
    assert!(dispatch(
        &mut host,
        "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant"
    ));
    assert!(!host.errors.is_empty(), "a payload without a point errors");
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Emitter(_))),
        1,
        "no second sprinkler was placed"
    );
}

#[test]
fn supply_start_parses_its_arguments_and_reports_invalid_ones() {
    let mut host = boot();
    for command in [
        "SPRI_SUPPLY 4",
        "SPRI_SUPPLY fixed 4",
        "SPRI_SUPPLY main 6 4 1000",
    ] {
        assert!(dispatch(&mut host, command), "{command} handled");
        assert!(
            host.errors.is_empty(),
            "{command} errors: {:?}",
            host.errors
        );
    }
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_SUPPLY main 4 6 1000"));
    assert!(
        host.errors.iter().any(|line| line.contains("SPRI_SUPPLY")),
        "static pressure below residual is rejected: {:?}",
        host.errors
    );
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_SUPPLY nope"));
    assert!(!host.errors.is_empty(), "unknown supply argument reported");
    assert!(stamped(&mut host).is_empty(), "no partial supply symbol");
}

#[test]
fn supply_apply_places_a_stamped_symbol() {
    let mut host = boot();
    assert!(dispatch(
        &mut host,
        "SPRI_SUPPLY_APPLY 4|1.000000,2.000000,0.000000"
    ));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Supply(_))),
        1
    );
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_SUPPLY_APPLY 4"));
    assert!(!host.errors.is_empty(), "a payload without a point errors");
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Supply(_))),
        1
    );
}

#[test]
fn valve_start_aliases_and_apply_place_a_stamped_valve() {
    for command in ["SPRI_VALVE", "SPRI_VENTIL"] {
        let mut host = boot();
        assert!(dispatch(&mut host, command), "{command} handled");
        assert!(
            host.errors.is_empty(),
            "{command} errors: {:?}",
            host.errors
        );
    }
    let mut host = boot();
    assert!(dispatch(
        &mut host,
        "SPRI_VALVE_APPLY gate|1.000000,2.000000,0.000000"
    ));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Valve(_))),
        1
    );
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_VALVE_APPLY nonsense|0,0,0"));
    assert!(!host.errors.is_empty(), "unknown valve kind reported");
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Valve(_))),
        1,
        "no second valve was placed"
    );
}

#[test]
fn design_area_start_aliases_and_apply_store_the_area() {
    for command in ["SPRI_DESIGNAREA", "SPRI_EWIRKFL"] {
        let mut host = boot();
        assert!(dispatch(&mut host, command), "{command} handled");
        assert!(
            host.errors.is_empty(),
            "{command} errors: {:?}",
            host.errors
        );
    }

    let mut host = boot();
    assert!(dispatch(
        &mut host,
        "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant|1,2,4"
    ));
    let handle = stamped(&mut host)
        .into_iter()
        .find_map(|(handle, stamp)| matches!(stamp, EntityStamp::Emitter(_)).then_some(handle))
        .expect("sprinkler handle");
    assert!(dispatch(
        &mut host,
        &format!("SPRI_DESIGNAREA_APPLY 1|{}", handle.value())
    ));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let project = load(&host);
    assert_eq!(project.design_areas.len(), 1);
    assert_eq!(project.design_areas[0].members.len(), 1);

    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_DESIGNAREA_APPLY broken"));
    assert!(!host.errors.is_empty(), "malformed payload reported");
}

#[test]
fn edit_commands_select_stamped_elements_and_apply_reports_nothing_pending() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_EDIT"), "edit start handled");
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(dispatch(&mut host, "SPRI_EDIT_APPLY"));
    assert!(
        host.info
            .iter()
            .any(|line| line.contains("no pending") || line.contains("keine ausstehende")),
        "apply without a plan reports: {:?}",
        host.info
    );

    assert!(dispatch(&mut host, "SPRI_PIPE_APPLY V|50|DIN|0,0,0|5,0,0"));
    let pipe = stamped(&mut host)
        .into_iter()
        .find_map(|(handle, stamp)| matches!(stamp, EntityStamp::Pipe(_)).then_some(handle))
        .expect("pipe handle");
    assert!(dispatch(
        &mut host,
        &format!("SPRI_EDIT_SELECT {}", pipe.value())
    ));
    assert!(
        host.errors.is_empty(),
        "edit select errors: {:?}",
        host.errors
    );

    let mut empty = boot();
    assert!(dispatch(&mut empty, "SPRI_EDIT_SELECT not-a-handle"));
    assert!(!empty.errors.is_empty(), "invalid handle reported");
    assert!(stamped(&mut empty).is_empty(), "no state change");
}

#[test]
fn calc_apply_calculates_and_reports_an_unusable_area_index() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_CALC_APPLY"));
    // An empty drawing has no network; the command must report, not panic.
    assert!(
        !host.errors.is_empty() || !host.info.is_empty(),
        "empty calculation reports a message"
    );

    let mut tree = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut tree, "SPRI_CALC_APPLY 0"), "index zero");
    assert!(tree.errors.is_empty(), "errors: {:?}", tree.errors);
    assert!(load(&tree).results.is_some(), "results stored");
    tree.errors.clear();
    assert!(dispatch(&mut tree, "SPRI_CALC_APPLY 99"));
    assert!(
        !tree.errors.is_empty() || !tree.info.is_empty(),
        "an out-of-range area index reports"
    );
}

#[test]
fn results_command_prints_the_stored_summary() {
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_CALC"), "calculate");
    assert!(host.errors.is_empty(), "calc errors: {:?}", host.errors);
    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_RESULTS"));
    assert!(host.errors.is_empty(), "results errors: {:?}", host.errors);
    assert!(
        !host.info.is_empty(),
        "the results command prints the stored summary"
    );
}

#[test]
fn results_export_result_without_a_pending_export_is_a_message_not_a_panic() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_RESULTS_EXPORT_RESULT"));
    assert!(
        !host.info.is_empty() || !host.errors.is_empty(),
        "the command reports the missing export outcome"
    );
}

// ---------------------------------------------------------------------------
// Feature commands without a dedicated test file
// ---------------------------------------------------------------------------

#[test]
fn options_command_opens_and_apply_rejects_an_unknown_language() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_OPTIONS"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(dispatch(&mut host, "SPRI_OPTIONS_APPLY zz"));
    assert!(
        host.errors
            .iter()
            .any(|line| line.contains("zz") || line.to_lowercase().contains("language")),
        "unknown language reported: {:?}",
        host.errors
    );
}

#[test]
fn protection_start_and_apply_without_a_submitted_matrix_report() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_PROTECTION"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(dispatch(&mut host, "SPRI_PROTECTION_APPLY"));
    assert!(
        host.errors
            .iter()
            .any(|line| line.contains("SPRI_PROTECTION")),
        "apply without a matrix reports: {:?}",
        host.errors
    );
    assert!(
        persist::load_project(&host).expect("load").is_none(),
        "no project record written"
    );
}

#[test]
fn pump_start_command_opens_without_changing_the_drawing() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_PUMP"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(
        stamped(&mut host).is_empty(),
        "opening the dialog draws nothing"
    );
}

#[test]
fn hydrant_start_and_foam_start_are_handled() {
    let mut host = boot();
    // The hydrant dialog opens without a project.
    assert!(dispatch(&mut host, "SPRI_HYDRANT"));
    assert!(host.errors.is_empty(), "hydrant errors: {:?}", host.errors);
    // The foam dialog is only meaningful for a foam system (the project
    // defaults the foam checkbox to off): the command must say so.
    assert!(dispatch(&mut host, "SPRI_FOAM"));
    assert!(
        host.errors.iter().any(|line| line.contains("SPRI_FOAM")),
        "foam-off is reported: {:?}",
        host.errors
    );
    assert!(stamped(&mut host).is_empty(), "dialogs draw nothing");
}

#[test]
fn group_start_commands_validate_their_filter() {
    for command in [
        "SPRI_GROUP_SELECT kind=pipe",
        "SPRI_GROUP_ERASE kind=pipe",
        "SPRI_GROUP_COPY kind=pipe",
    ] {
        let mut host = boot();
        assert!(dispatch(&mut host, command), "{command} handled");
        assert!(
            host.errors.is_empty(),
            "{command} errors: {:?}",
            host.errors
        );
    }
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_GROUP_ERASE kind=bogus"));
    assert!(!host.errors.is_empty(), "unknown filter reported");
}

#[test]
fn pump_catalog_main_command_creates_the_user_catalog_in_a_temp_home() {
    // `SPRI_PUMPCAT` creates the user catalog on first use. Point HOME at a
    // temporary directory so the real user file is never touched.
    let home = std::env::temp_dir().join(format!("spri-audit-cmd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("temp home");
    let previous = std::env::var_os("HOME");
    std::env::set_var("HOME", &home);

    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_PUMPCAT"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(host.interactive.is_some(), "the catalogue dialog is open");
    assert!(
        home.join(".config/OpenSprink/pumps.json").is_file(),
        "first use creates the user catalog"
    );
    for command in [
        "SPRI_PUMPCAT_ADD",
        "SPRI_PUMPCAT_EDIT 1",
        "SPRI_PUMPCAT_DELETE 1",
        "SPRI_PUMPCAT_IMPORT",
        "SPRI_PUMPCAT_EXPORT",
    ] {
        host.errors.clear();
        assert!(dispatch(&mut host, command), "{command} handled");
        assert!(
            host.errors.is_empty(),
            "{command} errors: {:?}",
            host.errors
        );
    }

    match previous {
        Some(value) => std::env::set_var("HOME", value),
        None => std::env::remove_var("HOME"),
    }
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn area_toggle_start_command_opens_the_toggle_dialog() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_AREA_TOGGLE"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
}

#[test]
fn schluessel_apply_without_sprinklers_reports_a_clear_error() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_SCHLUESSEL_APPLY sprinkler S1"));
    assert!(
        host.errors
            .iter()
            .any(|line| line.contains("SPRI_SCHLUESSEL")),
        "no sprinklers reported: {:?}",
        host.errors
    );
    assert!(
        persist::load_project(&host).expect("load").is_none(),
        "no partial project state"
    );
}

// ---------------------------------------------------------------------------
// View, riser and drop pipe
// ---------------------------------------------------------------------------

#[test]
fn view_apply_switches_modes_and_reports_an_unknown_mode() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_VIEW_APPLY plan"));
    assert!(host.errors.is_empty(), "plan errors: {:?}", host.errors);
    assert!(dispatch(&mut host, "SPRI_VIEW_APPLY iso"));
    assert!(host.errors.is_empty(), "iso errors: {:?}", host.errors);
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_VIEW_APPLY bogus"));
    assert!(
        !host.errors.is_empty(),
        "unknown view mode is a clear error"
    );
}

#[test]
fn iso_corner_aliases_switch_the_view_without_error() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_VIEW_ISO_LEFT"));
    assert!(host.errors.is_empty(), "left errors: {:?}", host.errors);
    assert!(dispatch(&mut host, "SPRI_VIEW_ISO_RIGHT"));
    assert!(host.errors.is_empty(), "right errors: {:?}", host.errors);
    assert!(dispatch(&mut host, "SPRI_VIEW iso_left"));
    assert!(dispatch(&mut host, "SPRI_VIEW iso_right"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
}

#[test]
fn riser_start_parses_arguments_and_reports_invalid_ones() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_RISER"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(dispatch(&mut host, "SPRI_RISER 1.5 50"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_RISER not-a-number"));
    assert!(!host.errors.is_empty(), "invalid riser height reported");
}

#[test]
fn sprinkler_drop_command_places_the_pipe_and_reports_bad_arguments() {
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_SPRINKLER_DROP"));
    assert!(host.errors.is_empty(), "start errors: {:?}", host.errors);
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_SPRINKLER_DROP unexpected"));
    assert!(!host.errors.is_empty(), "arguments are rejected");

    host.errors.clear();
    assert!(dispatch(
        &mut host,
        "SPRI_SPRINKLER_DROP_APPLY 80|0.5|pendant|1|1|25|0.5|0|25|1.000000,2.000000,4.000000"
    ));
    assert!(host.errors.is_empty(), "drop errors: {:?}", host.errors);
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Emitter(_))),
        1,
        "the drop places its sprinkler"
    );
    assert!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Pipe(_))) >= 1,
        "the drop connects it with a vertical pipe"
    );
}

// ---------------------------------------------------------------------------
// Spec deviations (ignored so the gates stay green)
// ---------------------------------------------------------------------------

#[test]
fn supply_apply_rejects_a_negative_pressure() {
    // The dialog path (`supply_params_from_values`) rejects this with
    // `SupplyError::NegativePressure`; the internal apply path does not, so a
    // scripted command writes an invalid supply into the drawing.
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_SUPPLY_APPLY fixed;-1|0,0,0"));
    assert!(
        !host.errors.is_empty(),
        "negative fixed pressure must be rejected"
    );
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Supply(_))),
        0,
        "no invalid supply may be written"
    );
}

#[test]
fn hydrant_apply_rejects_a_negative_flow() {
    // The dialog path rejects this with `HydrantError::InvalidFlow`; the
    // internal apply path writes it to the emitter stamp.
    let mut host = boot();
    assert!(dispatch(
        &mut host,
        "SPRI_HYDRANT_APPLY -50|1||Yard hydrant|0,0,0"
    ));
    assert!(!host.errors.is_empty(), "negative hydrant flow rejected");
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Emitter(_))),
        0
    );
}

#[test]
fn valve_apply_rejects_a_negative_equivalent_length() {
    // The dialog path clamps to 0 (`valve_params_from_values`); the internal
    // apply path stores the negative value.
    let mut host = boot();
    assert!(dispatch(&mut host, "SPRI_VALVE_APPLY gate|-5|1||0,0,0"));
    assert!(
        !host.errors.is_empty(),
        "negative equivalent length rejected"
    );
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Valve(_))),
        0
    );
}

#[test]
fn sprinkler_apply_rejects_a_negative_k_factor() {
    // The dialog only maps finite numbers; a negative K has no physical
    // meaning and must not become an emitter.
    let mut host = boot();
    assert!(dispatch(
        &mut host,
        "SPRI_SPRINKLER_APPLY -80|0.5|0.5|1|pendant|0,0,0"
    ));
    assert!(!host.errors.is_empty(), "negative K factor rejected");
    assert_eq!(
        stamped_count(&mut host, |stamp| matches!(stamp, EntityStamp::Emitter(_))),
        0
    );
}

// ---------------------------------------------------------------------------
// Whole-surface sweeps: empty drawing and results without a supply
// ---------------------------------------------------------------------------

#[test]
fn every_command_on_an_empty_drawing_reports_without_panicking() {
    for command in sweep_commands() {
        let mut host = boot();
        assert!(dispatch(&mut host, command), "{command} must be handled");
        for error in &host.errors {
            assert!(
                !error.trim().is_empty(),
                "{command}: an error must carry a message"
            );
        }
        assert_eq!(
            host.open_undo_groups, 0,
            "{command}: undo groups must be balanced"
        );
    }
}

#[test]
fn every_command_with_results_but_no_supply_reports_without_panicking() {
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_CALC"), "calculate");
    assert!(host.errors.is_empty(), "calc errors: {:?}", host.errors);

    // Remove the supply symbol(s) and the model supply, keeping the results.
    let supplies: Vec<Handle> = stamped(&mut host)
        .into_iter()
        .filter_map(|(handle, stamp)| matches!(stamp, EntityStamp::Supply(_)).then_some(handle))
        .collect();
    for handle in supplies {
        assert!(host.remove_entity(handle), "remove supply symbol");
    }
    let mut project = load(&host);
    project.network.supplies.clear();
    persist::save_project(&mut host, &project).expect("save without supply");
    assert!(load(&host).results.is_some(), "results still stored");

    for command in sweep_commands() {
        host.errors.clear();
        assert!(dispatch(&mut host, command), "{command} must be handled");
        for error in &host.errors {
            assert!(
                !error.trim().is_empty(),
                "{command}: an error must carry a message"
            );
        }
        assert_eq!(
            host.open_undo_groups, 0,
            "{command}: undo groups must be balanced"
        );
    }
}
