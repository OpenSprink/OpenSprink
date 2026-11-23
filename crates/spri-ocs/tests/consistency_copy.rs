//! Copied/arrayed elements keep their data but must
//! own their ids, records and results.
//!
//! OCS Copy/Array duplicates an entity with its XDATA, so a copy carries the
//! original's stamp id and class key. `persist::repair_duplicate_ids` runs at
//! the start of every plugin command and gives each later element a fresh id;
//! `persist::write_stamp` then rewrites the class key and creates a record for
//! the new id. This file pins that the copy's Properties record is its own (an
//! edit on the copy never reaches the original) and that both elements get
//! their own model entry and results.
//!
//! Run: `cargo test -p spri-ocs --test consistency_copy`

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, EntityType, Handle, HostApi, XDataValue};
use spri_ocs::persist::{self, EntityStamp};

const SPRINKLER_CLASS: &str = "SPRI_SPRINKLER";
const PIPE_CLASS: &str = "SPRI_PIPE";
const SPRINKLER_COVERAGE: &str = "Coverage area (m2)";

fn run(host: &mut support::HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn calc(host: &mut support::HeadlessHost) {
    assert!(run(host, "SPRI_CALC"), "SPRI_CALC handled");
    let errors = host.take_errors();
    assert!(errors.is_empty(), "SPRI_CALC must not error: {errors:?}");
}

fn project(host: &support::HeadlessHost) -> spri_model::Project {
    persist::load_project(host)
        .expect("read project")
        .expect("project record")
}

/// The record name a class XDATA key links (its second value).
fn class_record_name(host: &support::HeadlessHost, handle: Handle, class_key: &str) -> String {
    let record = host
        .read_record(handle, class_key)
        .unwrap_or_else(|| panic!("{handle} carries no {class_key} class key"));
    match record.values.get(1) {
        Some(XDataValue::String(name)) => name.clone(),
        other => panic!("{class_key} linkage is not a string: {other:?}"),
    }
}

/// Copy a stamped entity the way OCS Copy does: the whole entity incl. XDATA,
/// a new handle, moved by `delta`.
fn copy_entity(host: &mut support::HeadlessHost, handle: Handle, delta: [f64; 3]) -> Handle {
    let mut entity = host
        .document()
        .get_entity(handle)
        .cloned()
        .expect("source entity");
    match &mut entity {
        EntityType::Insert(insert) => {
            insert.common.handle = Handle::NULL;
            insert.insert_point.x += delta[0];
            insert.insert_point.y += delta[1];
            insert.insert_point.z += delta[2];
        }
        EntityType::Line(line) => {
            line.common.handle = Handle::NULL;
            line.start.x += delta[0];
            line.start.y += delta[1];
            line.start.z += delta[2];
            line.end.x += delta[0];
            line.end.y += delta[1];
            line.end.z += delta[2];
        }
        other => panic!("unsupported copy source {other:?}"),
    }
    let copy = host.add_entity(entity);
    assert!(!copy.is_null(), "the copy was added");
    copy
}

// ---------------------------------------------------------------------------
// A copied sprinkler gets its own id, record and result
// ---------------------------------------------------------------------------

#[test]
fn a_copied_sprinkler_does_not_alias_the_original() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);

    // A member with a per-head coverage both carriers know.
    let (original_id, original, original_stamp) = {
        let project = project(&host);
        let id = *project.design_areas[0].members.first().expect("member");
        let (handle, stamp) = persist::find_stamped_entities(&mut host)
            .expect("find stamps")
            .into_iter()
            .find_map(|item| match item.stamp {
                EntityStamp::Emitter(stamp) if stamp.id == id => Some((item.handle, stamp)),
                _ => None,
            })
            .expect("member stamp");
        (id, handle, stamp)
    };
    let mut stamp = original_stamp;
    stamp
        .extra
        .insert(persist::EXTRA_COVERAGE.to_string(), "12".to_string());
    persist::write_stamp(&mut host, original, &EntityStamp::Emitter(stamp))
        .expect("write coverage");
    calc(&mut host);
    assert_eq!(
        project(&host).network.emitters[&original_id].coverage_area_m2,
        Some(12.0),
        "control: the original prices 12 m²"
    );
    let original_result =
        project(&host).results.as_ref().expect("results").emitter[&original_id].clone();

    // OCS Copy: the copy starts with the original's id and class key.
    let copy = copy_entity(&mut host, original, [0.0, 1.5, 0.0]);
    let copy_stamp_before = match persist::read_stamp(&host, copy).expect("read stamp") {
        Some(EntityStamp::Emitter(stamp)) => stamp,
        other => panic!("the copy carries a sprinkler stamp: {other:?}"),
    };
    assert_eq!(
        copy_stamp_before.id, original_id,
        "control: an un-repaired copy shares the id"
    );

    // The next command renumbers it.
    assert!(run(&mut host, "SPRI_CHECK"));
    assert!(
        host.info.iter().any(|line| line.contains("copied element")),
        "the repair reports the renumbered copy: {:?}",
        host.info
    );
    let copy_stamp = match persist::read_stamp(&host, copy).expect("read stamp") {
        Some(EntityStamp::Emitter(stamp)) => stamp,
        other => panic!("the copy carries a sprinkler stamp: {other:?}"),
    };
    let copy_id = copy_stamp.id;
    assert_ne!(copy_id, original_id, "the copy has its own emitter id");
    assert_eq!(
        copy_stamp.design_area_number, None,
        "a copy is not a member of the original's area"
    );
    let after_original = match persist::read_stamp(&host, original).expect("read stamp") {
        Some(EntityStamp::Emitter(stamp)) => stamp,
        other => panic!("the original carries a sprinkler stamp: {other:?}"),
    };
    assert_eq!(after_original.id, original_id, "the original keeps its id");
    assert_eq!(
        after_original.design_area_number.as_deref(),
        Some("1"),
        "the original stays a design-area member"
    );

    // The copy's class key and Properties record belong to the new id.
    assert_eq!(
        class_record_name(&host, copy, SPRINKLER_CLASS),
        copy_id.as_uuid().to_string(),
        "the copy's class key links its own record"
    );
    let copy_record = persist::read_element_record(&host, copy_id.as_uuid())
        .expect("read record")
        .expect("the copy has its own record");
    assert_eq!(
        copy_record.real(SPRINKLER_COVERAGE).expect("row"),
        Some(12.0),
        "the copy keeps the original's data (by design)"
    );

    // Editing the copy's Properties record never touches the original.
    let mut record = copy_record;
    record.set_real(SPRINKLER_COVERAGE, 9.0);
    persist::write_element_record(&mut host, &record).expect("write the copy's record");
    calc(&mut host);
    let project = project(&host);
    assert_eq!(
        project.network.emitters[&copy_id].coverage_area_m2,
        Some(9.0),
        "the copy prices its own coverage"
    );
    assert_eq!(
        project.network.emitters[&original_id].coverage_area_m2,
        Some(12.0),
        "the original is untouched"
    );
    assert_eq!(
        persist::read_element_record(&host, original_id.as_uuid())
            .expect("read record")
            .expect("original record")
            .real(SPRINKLER_COVERAGE)
            .expect("row"),
        Some(12.0),
        "the original's record is untouched"
    );
    // The copy is not a member of the design area (repair cleared its number),
    // so the area run has no result for it; the original's result is unchanged
    // by anything that happened on the copy.
    let results = project.results.as_ref().expect("results");
    let after = &results.emitter[&original_id];
    assert!(
        (after.flow.m3_s() - original_result.flow.m3_s()).abs() < 1e-12
            && (after.pressure.pa() - original_result.pressure.pa()).abs() < 1.0,
        "the copy's edit does not touch the original's result ({after:?} vs {original_result:?})"
    );
    assert!(
        !results.emitter.contains_key(&copy_id),
        "a copy outside the design area is not solved (and has no aliased result)"
    );
}

// ---------------------------------------------------------------------------
// A copied pipe gets its own id and record
// ---------------------------------------------------------------------------

/// Pipes keep their `run=` display grouping (by design); the copy must still
/// have its own stamp id, class key and record, so a Properties edit of the
/// copy cannot rewrite the original's row.
#[test]
fn a_copied_pipe_does_not_alias_the_original_record() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (original, original_stamp) = persist::find_stamped_entities(&mut host)
        .expect("find stamps")
        .into_iter()
        .find_map(|item| match item.stamp {
            EntityStamp::Pipe(stamp) => Some((item.handle, stamp)),
            _ => None,
        })
        .expect("a pipe");
    let original_id = original_stamp.id;

    let copy = copy_entity(&mut host, original, [0.0, 0.5, 0.0]);
    assert!(run(&mut host, "SPRI_CHECK"));
    let copy_stamp = match persist::read_stamp(&host, copy).expect("read stamp") {
        Some(EntityStamp::Pipe(stamp)) => stamp,
        other => panic!("the copy carries a pipe stamp: {other:?}"),
    };
    assert_ne!(copy_stamp.id, original_id, "the copy has its own pipe id");
    assert_eq!(
        class_record_name(&host, copy, PIPE_CLASS),
        copy_stamp.id.as_uuid().to_string(),
        "the copy's class key links its own record"
    );
    let mut record = persist::read_element_record(&host, copy_stamp.id.as_uuid())
        .expect("read record")
        .expect("the copy has its own record");
    record.set_text("Remark (Bemerkungen)", "copy only");
    persist::write_element_record(&mut host, &record).expect("write the copy's record");
    let original_record = persist::read_element_record(&host, original_id.as_uuid())
        .expect("read record")
        .expect("original record");
    assert_ne!(
        original_record.text("Remark (Bemerkungen)").expect("row"),
        Some("copy only"),
        "the original's record is not aliased by the copy"
    );
}
