//! Design-area values that live in more than one place.
//!
//! A design area's membership exists three times: `DesignArea::members` in the
//! project record (the calculation's source), the design-area number on each
//! sprinkler stamp (`area=` / `design_area_number`, which the gather also
//! honours) and the derived `DesignArea::sprinkler_count` field that the
//! report and the exported tables print.
//!
//! Run: `cargo test -p spri-ocs --test consistency_area`

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, HostApi};
use spri_model::Project;
use spri_ocs::persist::{self, EntityStamp};

fn run(host: &mut support::HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn calc(host: &mut support::HeadlessHost) {
    assert!(run(host, "SPRI_CALC"), "SPRI_CALC handled");
    let errors = host.take_errors();
    assert!(errors.is_empty(), "SPRI_CALC must not error: {errors:?}");
}

fn project(host: &support::HeadlessHost) -> Project {
    persist::load_project(host)
        .expect("read project")
        .expect("project record")
}

// ---------------------------------------------------------------------------
// Erasing a member leaves the area's sprinkler count stale
// ---------------------------------------------------------------------------

/// `apply_design_areas` drops member ids that no longer exist
/// (`area.members.retain(...)`, `calc/mod.rs`) but never updates
/// `DesignArea::sprinkler_count`. The report and the exported design-area
/// tables print the stored field, not the members
/// (`calc/export.rs:2300-2307`, `calc/export_formats.rs:1074`), so after a
/// sprinkler is erased the report claims a head count the calculation never
/// used.
#[test]
fn erasing_a_member_keeps_the_reported_sprinkler_count_in_step() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let area = project(&host).design_areas[0].clone();
    assert_eq!(area.members.len(), 4);
    assert_eq!(area.sprinkler_count, 4, "control: the builder's count");

    let handle = support::sprinkler_handle_at(&host, [20.0, 3.0, 4.0]).expect("remote sprinkler");
    assert!(host.remove_entity(handle), "erase the sprinkler");
    calc(&mut host);

    let area = project(&host).design_areas[0].clone();
    assert_eq!(area.members.len(), 3, "the area lost the erased head");
    assert_eq!(
        area.sprinkler_count as usize,
        area.members.len(),
        "the report prints the stored count {}, the calculation used {} heads",
        area.sprinkler_count,
        area.members.len()
    );
}

// ---------------------------------------------------------------------------
// Renaming an area updates the member stamps
// ---------------------------------------------------------------------------

/// The design-area number is stored on every member's sprinkler stamp
/// (`area=`) and the gather treats a stamp number as membership
/// (`apply_design_areas`). The area dialog's rename updates the member stamps
/// (`features/design_area.rs` `apply_edit`); this test pins that.
///
/// The area's own boundary stamp (`AreaStamp::number`, written at creation in
/// `draw/area.rs`) is **not** updated on rename.
#[test]
fn renaming_a_design_area_updates_the_member_stamps() {
    let mut host = support::build_tree().expect("tree demo");
    let area = project(&host).design_areas[0].clone();
    let payload = format!(
        "SPRI_DESIGNAREA_EDIT_APPLY 1|2|{}|{}|{}",
        area.label, area.target_density_mm_min, area.area_m2
    );
    assert!(run(&mut host, &payload), "apply the rename");
    assert!(host.take_errors().is_empty());

    let project = project(&host);
    assert_eq!(project.design_areas[0].number, "2");
    let members: Vec<_> = project.design_areas[0].members.clone();
    let stamps: Vec<_> = persist::find_stamped_entities(&mut host)
        .expect("find stamps")
        .into_iter()
        .filter_map(|item| match item.stamp {
            EntityStamp::Emitter(stamp) => Some(stamp),
            _ => None,
        })
        .collect();
    for id in members {
        let stamp = stamps
            .iter()
            .find(|stamp| stamp.id == id)
            .expect("member stamp");
        assert_eq!(
            stamp.design_area_number.as_deref(),
            Some("2"),
            "member {id:?} still names the old area number"
        );
    }
}

// ---------------------------------------------------------------------------
// Picking a head out clears its stamp number
// ---------------------------------------------------------------------------

/// Membership is written to both copies on a pick: the area's `members` and
/// the sprinkler stamp's `area=` number.
#[test]
fn picking_a_head_out_of_the_area_clears_both_copies() {
    let mut host = support::build_tree().expect("tree demo");
    let handle = support::sprinkler_handle_at(&host, [20.0, 9.0, 4.0]).expect("remote sprinkler");
    assert!(run(
        &mut host,
        &format!("SPRI_DESIGNAREA_PICK 1|{}", handle.value())
    ));
    assert!(host.take_errors().is_empty());

    let project = project(&host);
    assert_eq!(project.design_areas[0].members.len(), 3);
    let stamp = persist::read_stamp(&host, handle)
        .expect("read stamp")
        .expect("sprinkler stamp");
    let EntityStamp::Emitter(stamp) = stamp else {
        panic!("sprinkler stamp");
    };
    assert_eq!(stamp.design_area_number, None, "the stamp left the area");
}

// ---------------------------------------------------------------------------
// The area boundary stamp keeps its old number after a rename
// ---------------------------------------------------------------------------

/// `SPRI_DESIGNAREA_APPLY` writes the presentation number into the boundary
/// polyline's `AreaStamp` (`number=`, `draw/area.rs`). `features/design_area.rs`
/// `apply_edit` updates the model's `DesignArea::number` and every member
/// emitter stamp but not that boundary stamp, so `number=` keeps the old value
/// for ever.
///
/// **No reader uses `AreaStamp::number` today** (it is only serialized and
/// parsed; `calc::gather` skips area stamps), so this is a cosmetic copy with a
/// documented risk: a future boundary label / report row that reads it would
/// print the old number.
#[test]
fn renaming_a_design_area_updates_the_boundary_stamp() {
    use ocs_plugin_api::host::acadrust::entities::LwPolyline;
    use ocs_plugin_api::host::acadrust::types::Vector2;
    use ocs_plugin_api::host::EntityType;

    let mut host = support::build_tree().expect("tree demo");
    // A drawn boundary around the remote corner, so the area gets an AreaStamp.
    let mut boundary = LwPolyline::from_points(vec![
        Vector2::new(17.0, 1.0),
        Vector2::new(22.0, 1.0),
        Vector2::new(22.0, 13.0),
        Vector2::new(17.0, 13.0),
    ]);
    boundary.is_closed = true;
    let boundary = host.add_entity(EntityType::LwPolyline(boundary));

    let members: Vec<String> = project(&host).design_areas[0]
        .members
        .iter()
        .filter_map(|id| {
            persist::find_stamped_entities(&mut host)
                .ok()?
                .into_iter()
                .find_map(|item| match item.stamp {
                    EntityStamp::Emitter(stamp) if stamp.id == *id => {
                        Some(item.handle.value().to_string())
                    }
                    _ => None,
                })
        })
        .collect();
    assert_eq!(members.len(), 4, "the four area members");
    assert!(run(
        &mut host,
        &format!(
            "SPRI_DESIGNAREA_APPLY 2|{},{}",
            members.join(","),
            boundary.value()
        )
    ));
    assert!(host.take_errors().is_empty(), "{:?}", host.errors);
    let stamp = persist::read_stamp(&host, boundary)
        .expect("read stamp")
        .expect("boundary stamp");
    let EntityStamp::Area(stamp) = stamp else {
        panic!("the boundary carries an area stamp");
    };
    assert_eq!(
        stamp.number.as_deref(),
        Some("2"),
        "control: creation number"
    );

    // The area dialog renames 2 → 7.
    assert!(run(&mut host, "SPRI_DESIGNAREA_EDIT_APPLY 2|7|Rack|0|0"));
    assert!(host.take_errors().is_empty(), "{:?}", host.errors);
    assert_eq!(project(&host).design_areas[1].number, "7");

    let stamp = persist::read_stamp(&host, boundary)
        .expect("read stamp")
        .expect("boundary stamp");
    let EntityStamp::Area(stamp) = stamp else {
        panic!("the boundary carries an area stamp");
    };
    assert_eq!(
        stamp.number.as_deref(),
        Some("7"),
        "the boundary stamp follows the rename"
    );
}
