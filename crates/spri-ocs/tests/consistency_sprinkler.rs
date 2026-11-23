//! Sprinkler values that live in more than one place.
//!
//! A sprinkler's per-head coverage is stored three times: `cov` in the entity
//! stamp, `Emitter::coverage_area_m2` in the stored model and the
//! "Coverage area (m2)" row of the Properties record. The placement and edit
//! dialogs write the stamp, the Properties row is derived from the model only,
//! `apply_sprinkler_record` has no branch for it, and `apply_records_to_network`
//! lets the record override the stamp. The copies therefore disagree and the
//! older one wins.
//!
//! A test whose assertion fails on today's code is kept and marked
//!
//! Run: `cargo test -p spri-ocs --test consistency_sprinkler`

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::HashMap;

use ocs_plugin_api::dialog::{DialogResponse, DialogValue};
use ocs_plugin_api::host::{BuiltinPlugin, CommandStep, Handle};
use spri_model::EmitterId;
use spri_ocs::persist::{self, EmitterStamp, EntityStamp};

// Record row names (class parameters spelled out; `persist::record` is
// crate-private and not every constant is re-exported).
const SPRINKLER_COVERAGE: &str = "Coverage area (m2)";
const SPRINKLER_DENSITY: &str = "Density (mm/min)";
const SPRINKLER_ARM_LENGTH: &str = "Arm-over equivalent length (m)";

fn run(host: &mut support::HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn calc(host: &mut support::HeadlessHost) {
    assert!(run(host, "SPRI_CALC"), "SPRI_CALC handled");
    assert!(host.take_errors().is_empty(), "SPRI_CALC must not error");
}

/// One sprinkler of design area 1: its id, its handle and its stamp.
fn area_sprinkler(host: &mut support::HeadlessHost) -> (EmitterId, Handle, EmitterStamp) {
    let project = persist::load_project(host)
        .expect("read project")
        .expect("project record");
    let id = *project
        .design_areas
        .first()
        .and_then(|area| area.members.first())
        .expect("design area 1 has a member");
    let (handle, stamp) = persist::find_stamped_entities(host)
        .expect("find stamps")
        .into_iter()
        .find_map(|item| match item.stamp {
            EntityStamp::Emitter(stamp) if stamp.id == id => Some((item.handle, stamp)),
            _ => None,
        })
        .expect("the member's sprinkler stamp");
    (id, handle, stamp)
}

fn stamp_of(host: &mut support::HeadlessHost, id: EmitterId) -> EmitterStamp {
    persist::find_stamped_entities(host)
        .expect("find stamps")
        .into_iter()
        .find_map(|item| match item.stamp {
            EntityStamp::Emitter(stamp) if stamp.id == id => Some(stamp),
            _ => None,
        })
        .expect("sprinkler stamp")
}

fn model_coverage(host: &support::HeadlessHost, id: EmitterId) -> Option<f64> {
    persist::load_project(host)
        .expect("read project")
        .expect("project record")
        .network
        .emitters
        .get(&id)
        .and_then(|emitter| emitter.coverage_area_m2)
}

// ---------------------------------------------------------------------------
// A dialog coverage edit is silently overridden by the record
// ---------------------------------------------------------------------------

/// The sprinkler dialog writes `cov` into the stamp (`draw/edit.rs`,
/// `set_area`). The Properties record still holds the old coverage and
/// `apply_records_to_network` lets the record win
/// (`if let Ok(Some(coverage)) = record.real(SPRINKLER_COVERAGE)`), so the
/// next calculation uses the **old** value while the dialog shows the new one.
/// The Properties row is never updated either, because
/// `apply_sprinkler_record` has no coverage branch and nothing writes `cov`
/// back into the record.
#[test]
fn dialog_coverage_edit_reaches_the_calculation() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (id, handle, mut stamp) = area_sprinkler(&mut host);

    // Existing per-head coverage: stamp and record both 12 m².
    stamp
        .extra
        .insert(persist::EXTRA_COVERAGE.to_string(), "12".to_string());
    persist::write_stamp(&mut host, handle, &EntityStamp::Emitter(stamp)).expect("write coverage");
    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("sprinkler record");
    record.set_real(SPRINKLER_COVERAGE, 12.0);
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);
    assert_eq!(model_coverage(&host, id), Some(12.0), "control: 12 m²");

    // The user changes the coverage to 9 m² in the sprinkler dialog.
    assert!(run(&mut host, &format!("SPRI_EDIT {}", handle.value())));
    let mut command = host.interactive.take().expect("edit dialog");
    assert!(command.modal_dialog().is_some(), "edit dialog exists");
    let mut values = HashMap::new();
    values.insert("area".to_string(), DialogValue::Number(9.0));
    let apply = match command.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::Dispatch(payload) => payload,
        other => panic!("the edit dialog must dispatch an apply command, got {other:?}"),
    };
    assert!(run(&mut host, &apply), "apply the dialog");
    assert!(host.take_errors().is_empty());
    assert_eq!(
        stamp_of(&mut host, id)
            .extra
            .get(persist::EXTRA_COVERAGE)
            .map(String::as_str),
        Some("9"),
        "control: the dialog wrote 9 m² into the stamp"
    );

    calc(&mut host);
    assert_eq!(
        model_coverage(&host, id),
        Some(9.0),
        "the calculation uses the 9 m² the dialog entered, not the record's 12 m²"
    );
}

// ---------------------------------------------------------------------------
// A Properties coverage edit never reaches the stamp
// ---------------------------------------------------------------------------

/// "Coverage area (m2)" is declared editable, and `apply_records_to_network`
/// copies the row into the model, but `apply_sprinkler_record` has no branch
/// for it: the stamp keeps its old `cov`. Whenever the record is rebuilt or
/// lost (a fresh gathering, a replacement by `write_stamp_and_record`) the
/// stamp's value decides again.
#[test]
fn properties_coverage_edit_reaches_the_stamp() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (id, handle, mut stamp) = area_sprinkler(&mut host);

    stamp
        .extra
        .insert(persist::EXTRA_COVERAGE.to_string(), "12".to_string());
    persist::write_stamp(&mut host, handle, &EntityStamp::Emitter(stamp)).expect("write coverage");
    // The row the panel shows (as rebuilt by the numbering pass).
    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("sprinkler record");
    record.set_real(SPRINKLER_COVERAGE, 12.0);
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);
    assert_eq!(model_coverage(&host, id), Some(12.0), "control: 12 m²");

    // The user edits the Properties row to 9 m².
    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("sprinkler record");
    record.set_real(SPRINKLER_COVERAGE, 9.0);
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);

    assert_eq!(
        model_coverage(&host, id),
        Some(9.0),
        "the calculation uses the Properties value"
    );
    assert_eq!(
        persist::stamp_coverage_m2(&stamp_of(&mut host, id)),
        Some(9.0),
        "the stamp still carries the old coverage"
    );
}

// ---------------------------------------------------------------------------
// The panel cannot show a stamp-only coverage
// ---------------------------------------------------------------------------

/// `sprinkler_record_from_stamp` writes "Coverage area (m2)" from the **model**
/// only. A coverage the stamp carries but the stored model does not (a head
/// drawn/edited after the last `SPRI_CALC`, whose record the numbering pass did
/// not rebuild) is invisible in the Properties panel while the requirement
/// uses it.
#[test]
fn properties_panel_shows_the_stamp_coverage() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (id, handle, mut stamp) = area_sprinkler(&mut host);

    // A coverage the model has never seen.
    stamp
        .extra
        .insert(persist::EXTRA_COVERAGE.to_string(), "12".to_string());
    persist::write_stamp(&mut host, handle, &EntityStamp::Emitter(stamp)).expect("write coverage");
    assert!(run(&mut host, "SPRI_CHECK"));
    let lines = spri_ocs::calc::requirement_lines(&mut host);
    assert!(
        lines.iter().any(|line| line.contains("cov=Some(12")),
        "the requirement uses the stamp's 12 m²: {lines:?}"
    );

    let record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("sprinkler record");
    assert_eq!(
        record.real(SPRINKLER_COVERAGE).expect("row"),
        Some(12.0),
        "the Properties row shows the coverage the requirement uses"
    );
}

// ---------------------------------------------------------------------------
// Density and arm-over round-trip through Properties
// ---------------------------------------------------------------------------

/// The rows that *do* have a stamp branch (`dens`, `arm`) stay in step; this
/// is the yardstick the coverage bugs are measured against.
#[test]
fn properties_density_and_arm_over_reach_the_stamp() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (id, _, _) = area_sprinkler(&mut host);

    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("sprinkler record");
    record.set_real(SPRINKLER_DENSITY, 6.0);
    record.set_real(SPRINKLER_ARM_LENGTH, 1.5);
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);

    let after = stamp_of(&mut host, id);
    assert_eq!(after.extra.get("dens").map(String::as_str), Some("6"));
    assert_eq!(after.extra.get("arm").map(String::as_str), Some("1.500000"));

    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    assert_eq!(project.network.emitters[&id].density_mm_min, Some(6.0));
    let connection = project.network.emitters[&id]
        .connection
        .as_ref()
        .expect("arm-over connection in the model");
    assert!((connection.equivalent_length_m - 1.5).abs() < 1e-9);
}

// ---------------------------------------------------------------------------
// Arm-over elbows and series have no Properties row
// ---------------------------------------------------------------------------

/// The arm-over connection prices four things beyond its length: its DN, its
/// C-factor, its **elbow count** (`armelb`) and its **pipe series** (`armser`).
/// The Properties record only carries length/height/DN/C
/// (`sprinkler_record_from_stamp`), so the elbow count and the series are
/// invisible there — while `spri-calc/src/engine/graph.rs` `connection_law`
/// prices the elbows and resolves the bore from the series. The element dialog
/// (`SPRI_EDIT` on a sprinkler) does show and write them.
///
/// This test proves the invisibility and that the hidden values survive a
/// Properties edit and keep being priced: no result divergence, a visibility
/// gap.
#[test]
fn arm_over_elbows_are_priced_but_have_no_properties_row() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (id, handle, _) = area_sprinkler(&mut host);

    // The dialog sets a 1 m arm-over with 4 elbows.
    assert!(run(&mut host, &format!("SPRI_EDIT {}", handle.value())));
    let mut dialog = host.interactive.take().expect("sprinkler dialog");
    let mut values = HashMap::new();
    values.insert("arm".to_string(), DialogValue::Number(1.0));
    values.insert("arm_dn".to_string(), DialogValue::Number(25.0));
    values.insert("arm_elbows".to_string(), DialogValue::Number(4.0));
    let apply = match dialog.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::Dispatch(payload) => payload,
        other => panic!("apply payload: {other:?}"),
    };
    assert!(run(&mut host, &apply));
    assert!(host.take_errors().is_empty());
    calc(&mut host);

    let with_elbows = persist::load_project(&host)
        .expect("read project")
        .expect("project record")
        .results
        .expect("results");
    let stamp = stamp_of(&mut host, id);
    assert_eq!(stamp.extra.get("armelb").map(String::as_str), Some("4"));
    {
        let project = persist::load_project(&host)
            .expect("read project")
            .expect("project record");
        let connection = project.network.emitters[&id]
            .connection
            .as_ref()
            .expect("arm-over connection");
        assert_eq!(connection.elbow_count, 4, "the solver sees 4 elbows");
    }

    // No Properties row carries the elbow count (or the arm-over series).
    let record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("sprinkler record");
    let hidden = record
        .pairs
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            lower.contains("elbow") || lower.contains("series")
        })
        .collect::<Vec<_>>();
    assert!(
        hidden.is_empty(),
        "the arm-over elbows/series have no Properties row, found {hidden:?}"
    );

    // A Properties edit of the arm-over length keeps the hidden elbows and
    // they are still priced.
    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("sprinkler record");
    record.set_real(SPRINKLER_ARM_LENGTH, 2.0);
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);
    let stamp = stamp_of(&mut host, id);
    assert_eq!(
        stamp.extra.get("armelb").map(String::as_str),
        Some("4"),
        "the Properties edit preserved the hidden elbow count"
    );
    assert_eq!(stamp.extra.get("arm").map(String::as_str), Some("2.000000"));
    let with_elbows_longer = persist::load_project(&host)
        .expect("read project")
        .expect("project record")
        .results
        .expect("results");
    assert_ne!(
        with_elbows_longer, with_elbows,
        "control: the length is priced"
    );

    // Zero elbows at the same length give a different result: the hidden
    // value is real.
    let mut stamp = stamp_of(&mut host, id);
    stamp.extra.remove("armelb");
    persist::write_stamp(&mut host, handle, &EntityStamp::Emitter(stamp)).expect("write stamp");
    calc(&mut host);
    let without_elbows = persist::load_project(&host)
        .expect("read project")
        .expect("project record")
        .results
        .expect("results");
    assert_ne!(
        without_elbows, with_elbows_longer,
        "the hidden 4 elbows are priced by the calculation"
    );

    // The dialog shows them again (the only place a user can see them).
    assert!(run(&mut host, &format!("SPRI_EDIT {}", handle.value())));
    let dialog = host.interactive.take().expect("sprinkler dialog");
    let text = format!("{:?}", dialog.modal_dialog().expect("dialog"));
    assert!(
        text.contains("Arm-over elbows") || text.contains("Bogen"),
        "the element dialog still offers the elbow count: {text}"
    );
}

// ---------------------------------------------------------------------------
// The flexible hose is added again on every calculation
// ---------------------------------------------------------------------------

/// The arm-over family has one more derived write-back: `write_result_rows`
/// writes the **resolved total** connection length (drawn arm + flexible hose)
/// into the editable `Arm-over equivalent length (m)` row
/// (`persist/record.rs`), `apply_sprinkler_record` copies it into the stamp's
/// `arm`, and the next gather adds the hose length again
/// (`calc/mod.rs` `add_flex_hose`: `connection.equivalent_length_m +=
/// equivalent_m`). A project with a 1000 mm vk27b hose (5.5 m at VdS) grows by
/// 5.5 m per `SPRI_CALC` — 5.5 → 11.0 → 16.5 m — a silent, unbounded pressure
/// loss.
#[test]
fn a_flexible_hose_is_priced_once_across_recalculations() {
    let published =
        spri_catalog::flex_hoses::flex_equivalent_length_m("vk27b-dn15", 1000, "VdS CEA 4001")
            .expect("VdS value");
    let mut host = support::build_tree().expect("tree demo");
    let (id, handle, _) = area_sprinkler(&mut host);
    let mut stamp = stamp_of(&mut host, id);
    stamp
        .extra
        .insert("flex".to_string(), "vk27b-dn15".to_string());
    stamp
        .extra
        .insert("flexlen".to_string(), "1000".to_string());
    persist::write_stamp(&mut host, handle, &EntityStamp::Emitter(stamp)).expect("write the hose");

    for run in 1..=3 {
        calc(&mut host);
        let project = persist::load_project(&host)
            .expect("read project")
            .expect("project record");
        let length = project.network.emitters[&id]
            .connection
            .as_ref()
            .expect("connection")
            .equivalent_length_m;
        assert!(
            (length - published).abs() < 1e-9,
            "calculation {run} prices the hose at {length} m instead of {published} m \
             (the previous total was written into `arm`)"
        );
        assert_eq!(
            stamp_of(&mut host, id).extra.get("arm").map(String::as_str),
            Some("0.000000"),
            "the arm-over input stays the user's 0 m"
        );
    }
}
