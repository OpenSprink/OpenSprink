//!  — pipe values that live in more than one place.
//!
//! Every test changes a value through a path a user has (a Properties-record
//! edit followed by the next plugin command) and then asserts that every copy
//! agrees: the stamp (`SPRINKLER_OCS` XDATA), the element record (Properties
//! rows) and the gathered/stored model that the calculation reads.
//!
//! A test whose assertion fails on today's code is kept and marked
//! `#[ignore = "known deviation"]`.
//!
//! Run: `cargo test -p spri-ocs --test consistency_pipe`

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, EntityType, HostApi};
use spri_ocs::persist::{self, EntityStamp, PipeStamp};

// Record row names (the same strings the plugin declares as class
// parameters). `persist::record` is crate-private, so the integration test
// spells the labels out; `PIPE_DN`/`PIPE_LENGTH` are not re-exported.
const PIPE_DN: &str = "DN (mm)";
const PIPE_LENGTH: &str = "Length (m)";
const PIPE_INNER_DIAMETER: &str = "Inner diameter (mm)";

fn run(host: &mut support::HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn calc(host: &mut support::HeadlessHost) {
    assert!(run(host, "SPRI_CALC"), "SPRI_CALC handled");
    assert!(host.take_errors().is_empty(), "SPRI_CALC must not error");
}

fn stamped_pipes(
    host: &mut support::HeadlessHost,
) -> Vec<(ocs_plugin_api::host::Handle, PipeStamp)> {
    persist::find_stamped_entities(host)
        .expect("find stamps")
        .into_iter()
        .filter_map(|item| match item.stamp {
            EntityStamp::Pipe(stamp) => Some((item.handle, stamp)),
            _ => None,
        })
        .collect()
}

/// Length (m) of the drawn LINE behind `handle`.
fn drawn_length_m(host: &support::HeadlessHost, handle: ocs_plugin_api::host::Handle) -> f64 {
    let Some(EntityType::Line(line)) = host.document().get_entity(handle) else {
        panic!("pipe handle is not a LINE");
    };
    let dx = line.end.x - line.start.x;
    let dy = line.end.y - line.start.y;
    let dz = line.end.z - line.start.z;
    (dx * dx + dy * dy + dz * dz).sqrt() * spri_ocs::drawing_units::metres_per_unit(host)
}

/// A pipe stamp that the gather turns into a model pipe of the same id.
fn unsplit_pipe(host: &mut support::HeadlessHost) -> (ocs_plugin_api::host::Handle, PipeStamp) {
    let project = persist::load_project(host)
        .expect("read project")
        .expect("project record");
    stamped_pipes(host)
        .into_iter()
        .find(|(_, stamp)| project.network.pipes.contains_key(&stamp.id))
        .expect("a pipe whose stamp id is a model pipe")
}

// ---------------------------------------------------------------------------
// The Properties "Length (m)" row and the calculation disagree
// ---------------------------------------------------------------------------

/// An imported pipe carries its own hydraulic length (`slen`) plus the
/// drawn length it was imported at (`slen_drawn`, `calc/mod.rs:1593-1600`).
/// The gather uses the stored length while the line is unchanged
/// (`apply_stored_lengths`, `calc/mod.rs:1603-1645`), but the Properties view
/// overwrites the read-only `PIPE_LENGTH` row from the drawn LINE
/// (`persist/record.rs` `fill_pipe_view`) while `write_result_rows` writes the
/// model length after `SPRI_CALC` (`persist/record.rs:1420-1430`). The row
/// therefore flips between the two values and shows a length the calculation
/// does not use.
#[test]
fn properties_length_row_matches_the_length_the_calculation_uses() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);

    let (handle, mut stamp) = unsplit_pipe(&mut host);
    let drawn = drawn_length_m(&host, handle);
    assert!(drawn > 0.0);
    let stored = drawn * 1.5;
    stamp
        .extra
        .insert("slen".to_string(), format!("{stored:.6}"));
    stamp
        .extra
        .insert("slen_drawn".to_string(), format!("{drawn:.6}"));
    persist::write_stamp(&mut host, handle, &EntityStamp::Pipe(stamp.clone()))
        .expect("write stored length");
    let id = stamp.id;

    calc(&mut host);
    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let model_m = project.network.pipes[&id].length.m();
    assert!(
        (model_m - stored).abs() < 1e-6,
        "the calculation uses the stored length {stored} m (model {model_m} m)"
    );
    let after_calc = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("pipe record");
    assert!(
        (after_calc.real(PIPE_LENGTH).expect("length").expect("row") - stored).abs() < 1e-6,
        "after SPRI_CALC the row shows the calculated length"
    );

    // Any other plugin command refreshes the view rows.
    assert!(run(&mut host, "SPRI_CHECK"));
    let after_check = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("pipe record");
    let row = after_check
        .real(PIPE_LENGTH)
        .expect("length row")
        .expect("length value");
    assert!(
        (row - stored).abs() < 1e-6,
        "the Properties length row shows {row} m but the calculation uses {stored} m \
         (drawn {drawn} m)"
    );
}

// ---------------------------------------------------------------------------
// A Properties fittings edit leaves the dialog's copy stale
// ---------------------------------------------------------------------------

/// Fittings are stored twice on a pipe stamp: the aggregate `fittings` key the
/// Properties row writes (`persist/record.rs` `apply_pipe_record`) and the
/// per-end keys `fstart`/`fstart_n`/`fend`/`fend_n` the pipe dialog reads and
/// writes (`draw/pipes.rs` `pipe_fittings_from_stamp` / `write_fittings_to_extra`).
/// A Properties edit updates only the aggregate. The dialog keeps showing the
/// old counts, and pressing OK in it deletes the aggregate key and writes the
/// old per-end counts back, silently reverting the user's edit.
#[test]
fn properties_fittings_edit_updates_the_dialog_copy_too() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (handle, mut stamp) = unsplit_pipe(&mut host);

    // The dialog path: 2 bends at the start of the pipe.
    stamp.extra.remove("fittings");
    stamp.extra.insert("fstart".to_string(), "B".to_string());
    stamp.extra.insert("fstart_n".to_string(), "2".to_string());
    persist::write_stamp(&mut host, handle, &EntityStamp::Pipe(stamp.clone()))
        .expect("write fittings");
    let id = stamp.id;
    calc(&mut host);
    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    assert!(
        project.network.pipes[&id]
            .manual_fittings()
            .iter()
            .any(|fitting| fitting.kind == spri_model::FittingKind::Bogen && fitting.count == 2),
        "control: the dialog's two bends reach the calculation"
    );

    // The user edits the aggregate row in Properties: 3 tees instead.
    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("pipe record");
    assert_eq!(
        record.text(persist::PIPE_FITTINGS).expect("row"),
        Some("B2"),
        "the row shows the dialog's counts"
    );
    record.set_text(persist::PIPE_FITTINGS, "T3");
    persist::write_element_record(&mut host, &record).expect("write record");

    calc(&mut host);
    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    assert_eq!(
        project.network.pipes[&id]
            .manual_fittings()
            .iter()
            .map(|fitting| (fitting.kind, fitting.count))
            .collect::<Vec<_>>(),
        vec![(spri_model::FittingKind::TStueck, 3)],
        "the calculation uses the Properties value"
    );

    let after = stamped_pipes(&mut host)
        .into_iter()
        .find(|(_, stamp)| stamp.id == id)
        .expect("pipe stamp")
        .1;
    assert_eq!(
        after.extra.get("fstart").map(String::as_str),
        Some("T"),
        "the pipe dialog reads fstart/fstart_n and still shows the old bends (aggregate row: {:?})",
        after.extra.get("fittings")
    );
}

// ---------------------------------------------------------------------------
// A DN change still clears a stored bore
// ---------------------------------------------------------------------------

/// Regression guard for spri `c1a8bf3`: a Properties DN change must clear a
/// stored bore (`dovr`) so the new size's table bore applies.
#[test]
fn properties_dn_change_clears_the_stored_bore() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (handle, mut stamp) = unsplit_pipe(&mut host);
    let id = stamp.id;

    // A user/import bore for the old size.
    stamp
        .extra
        .insert("dovr".to_string(), "107.900000".to_string());
    persist::write_stamp(&mut host, handle, &EntityStamp::Pipe(stamp)).expect("write bore");

    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("pipe record");
    let old_dn = record.integer(PIPE_DN).expect("dn").expect("dn");
    record.set_integer(PIPE_DN, i64::from(old_dn as i32 + 25));
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);

    let after = stamped_pipes(&mut host)
        .into_iter()
        .find(|(_, stamp)| stamp.id == id)
        .expect("pipe stamp")
        .1;
    assert_eq!(
        after.extra.get("dovr").map(String::as_str),
        Some("0"),
        "a DN change clears the old size's bore"
    );
    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    assert!(
        project.network.pipes[&id].inner_diameter_override.is_none(),
        "no leftover element bore in the model"
    );
}

// ---------------------------------------------------------------------------
// A stored fittings length survives a pipe-series change
// ---------------------------------------------------------------------------

/// `Pipe::fittings_length_override` is an element-stored total
/// (`laenge_gesamt`, `.SPR` import) that replaces the table-priced fittings
/// (`spri-calc/src/pricing.rs:1201`). `apply_records_to_network` clears it when
/// the length, DN, fitting counts, reducer length or an inline valve changes
/// (`persist/record.rs:2270-2281`) — but **not** when the pipe series changes,
/// although every fitting's equivalent length is tabulated per series/DN. A
/// series change therefore keeps the old series' total.
#[test]
fn stored_fittings_length_is_cleared_by_a_series_change() {
    use spri_ocs::setup::PluginSettings;

    let mut host = support::build_tree().expect("tree demo");
    // NFPA tables, so Sch 40 is available for DN 50.
    let mut project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    project.header.standard = "NFPA 13".to_string();
    project.header.pipe_standard = "ASTM A53/A135/A795 (Schedule pipe)".to_string();
    project.legacy.insert(
        spri_ocs::setup::SETTINGS_KEY.to_string(),
        serde_json::to_value(PluginSettings {
            standard: spri_ocs::setup::dialog::Standard::Nfpa,
            ..Default::default()
        })
        .expect("settings"),
    );
    persist::save_project(&mut host, &project).expect("save NFPA header");
    calc(&mut host);

    let (_, stamp) = unsplit_pipe(&mut host);
    let id = stamp.id;
    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let dn = project.network.pipes[&id].nominal_dn;
    // The import's element-stored total for this pipe.
    let mut project = project;
    project
        .network
        .pipes
        .get_mut(&id)
        .expect("pipe")
        .fittings_length_override = Some(spri_model::Length::from_m(3.5));
    persist::save_project(&mut host, &project).expect("save the stored length");

    // The user selects Sch 10 for this pipe in Properties.
    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("pipe record");
    assert_eq!(record.integer(PIPE_DN).expect("dn"), Some(i64::from(dn)));
    // A real change: the NFPA default for this pipe is already Sch 40.
    record.set_text("Pipe series", "sch10");
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);

    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let pipe = &project.network.pipes[&id];
    assert_eq!(
        pipe.material.as_deref(),
        Some("sch10"),
        "control: new series"
    );
    assert_eq!(
        pipe.fittings_length_override, None,
        "the old series' stored fittings total still decides the hydraulic length"
    );
}

// ---------------------------------------------------------------------------
// SPRI_CLEAR_RESULTS overwrites a pending bore entry
// ---------------------------------------------------------------------------

/// `write_result_rows` rewrites "Inner diameter (mm)" from the **stored model**
/// (`pipe.inner_diameter_override.unwrap_or(pipe.inner_diameter)`,
/// `persist/record.rs:1420-1433`). `SPRI_CLEAR_RESULTS` calls it without a
/// gather (`calc/mod.rs` `clear_results`), so a diameter the user has just
/// typed into Properties (written to the record, not yet synced into the
/// stamp/model) is silently replaced by the table bore.
#[test]
fn clear_results_keeps_a_pending_diameter_entry() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (_, stamp) = unsplit_pipe(&mut host);
    let id = stamp.id;

    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("pipe record");
    let table_mm = record
        .real(PIPE_INNER_DIAMETER)
        .expect("row")
        .expect("table bore");
    let entered = table_mm + 10.0;
    record.set_real(PIPE_INNER_DIAMETER, entered);
    persist::write_element_record(&mut host, &record).expect("write record");

    assert!(run(&mut host, "SPRI_CLEAR_RESULTS"));
    let after = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("pipe record");
    assert_eq!(
        after.real(PIPE_INNER_DIAMETER).expect("row"),
        Some(entered),
        "the pending {entered} mm entry was replaced by the stored model's bore"
    );
}

// ---------------------------------------------------------------------------
// A derived C/ε/Sonderlänge row is promoted into the stamp
// ---------------------------------------------------------------------------

/// `apply_pipe_record` writes the `C factor`, `Roughness ε` and `Special
/// equivalent length` rows back into the stamp on every sync, even when the row
/// only mirrored the model/import value (mechanism (a)). The mechanism is real:
/// a C or ε that belongs to the element (an import) is frozen on the stamp by
/// the first `SPRI_CHECK`. It is **not** a live bug today, because those two
/// rows are only ever filled from an element-owned value (the stamp key or the
/// imported `Pipe::c_factor`/`Pipe::roughness`); a pipe without them keeps an
/// empty row, and the Sonderlänge row is written as `0` and stays `0`.
///
/// The test pins that: an empty C/ε row survives a DN change and a project
/// default change without becoming an element entry, and an imported element
/// value keeps winning (as it must).
#[test]
fn derived_c_and_roughness_rows_do_not_become_element_entries() {
    const PIPE_C_FACTOR: &str = "C factor";
    const PIPE_ROUGHNESS: &str = "Roughness ε, Darcy (mm)";
    const PIPE_EXTRA_EQUIVALENT: &str = "Special equivalent length (m)";

    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);

    // A pipe the gather turns into a model pipe (not one piece of a split LINE).
    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let (handle, stamp) = stamped_pipes(&mut host)
        .into_iter()
        .find(|(_, stamp)| project.network.pipes.contains_key(&stamp.id))
        .expect("an unsplit pipe");
    let id = stamp.id;
    assert_eq!(stamp.extra.get("c"), None, "control: no element C");
    assert_eq!(stamp.extra.get("eps"), None, "control: no element ε");

    // The project's default C changes; the pipe's DN changes through the
    // dialog. Neither may stamp a derived C/ε value onto the element.
    let (mut header, settings) = spri_ocs::setup::current_state();
    header.c_value_default = 90.0;
    spri_ocs::setup::persist_to_drawing(&mut host, &header, &settings).expect("store header");
    assert!(run(&mut host, &format!("SPRI_EDIT {}", handle.value())));
    let mut dialog = host.interactive.take().expect("pipe dialog");
    let mut values = std::collections::HashMap::new();
    values.insert(
        "dn".to_string(),
        ocs_plugin_api::dialog::DialogValue::Number(32.0),
    );
    let apply = match dialog
        .on_dialog_response(ocs_plugin_api::dialog::DialogResponse::Submitted(values))
    {
        ocs_plugin_api::host::CommandStep::Dispatch(payload) => payload,
        other => panic!("apply payload: {other:?}"),
    };
    assert!(run(&mut host, &apply));
    calc(&mut host);

    let after = stamped_pipes(&mut host)
        .into_iter()
        .find(|(_, stamp)| stamp.id == id)
        .map(|(_, stamp)| stamp)
        .expect("the pipe stamp");
    // The dialog writes its untouched C row as the explicit clear `0`
    // (mechanism (a)), never as a frozen copy of the project default; the
    // value itself stays "use the project default".
    assert!(
        matches!(
            after.extra.get("c").map(String::as_str),
            None | Some("0.000000")
        ),
        "the untouched C row is not frozen as an element value: {:?}",
        after.extra.get("c")
    );
    assert_eq!(
        after.extra.get("eps"),
        None,
        "an empty ε row is not promoted by the next sync"
    );
    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    assert_eq!(
        project.network.pipes[&id].c_factor, None,
        "the project default C applies (the element carries none)"
    );
    assert_eq!(project.network.pipes[&id].roughness, None);
    let record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("pipe record");
    assert_eq!(record.real(PIPE_C_FACTOR).expect("row"), None);
    assert_eq!(record.real(PIPE_ROUGHNESS).expect("row"), None);
    // The Sonderlänge row is rewritten as 0 by `write_result_rows`; the value
    // stays 0 (an element value survives, a 0 is a no-op).
    assert_eq!(record.real(PIPE_EXTRA_EQUIVALENT).expect("row"), Some(0.0));
    assert_eq!(project.network.pipes[&id].extra_equivalent_length.m(), 0.0);

    // An element-owned C (import) is kept and wins over a later default.
    let mut stamp = after;
    stamp
        .extra
        .insert("c".to_string(), "130.000000".to_string());
    stamp
        .extra
        .insert("eps".to_string(), "0.500000".to_string());
    persist::write_stamp(&mut host, handle, &EntityStamp::Pipe(stamp)).expect("write C/ε");
    calc(&mut host);
    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    assert_eq!(project.network.pipes[&id].c_factor, Some(130.0));
    assert!(
        (project.network.pipes[&id]
            .roughness
            .expect("roughness")
            .mm()
            - 0.5)
            .abs()
            < 1e-9
    );
    let (mut header, settings) = spri_ocs::setup::current_state();
    header.c_value_default = 100.0;
    spri_ocs::setup::persist_to_drawing(&mut host, &header, &settings).expect("store header");
    calc(&mut host);
    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    assert_eq!(
        project.network.pipes[&id].c_factor,
        Some(130.0),
        "the element's imported C wins over the changed project default"
    );
}
