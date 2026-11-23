//! End-to-end tests for design areas:
//! automatic most-unfavourable area search, computed area m², unique area
//! numbers and the per-sprinkler active toggle.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::{BTreeMap, BTreeSet};

use ocs_plugin_api::host::{BuiltinPlugin, EntityType, Handle, HostApi};
use spri_model::{Emitter, EmitterId, EmitterKind, NodeId};
use spri_ocs::persist::{self, EntityStamp};
use support::HeadlessHost;

/// Dispatch through the real plugin (features → draw → calc).
fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

/// Map emitter ids to their CAD handle, from the drawing stamps.
fn emitter_handles(host: &mut HeadlessHost) -> BTreeMap<EmitterId, Handle> {
    persist::find_stamped_entities(host)
        .expect("read stamps")
        .into_iter()
        .filter_map(|item| match item.stamp {
            EntityStamp::Emitter(stamp) => Some((stamp.id, item.handle)),
            _ => None,
        })
        .collect()
}

/// Insert point of a stamped emitter, in metres.
fn emitter_point(host: &HeadlessHost, handle: Handle) -> [f64; 3] {
    match host.document().get_entity(handle) {
        Some(EntityType::Insert(insert)) => [
            insert.insert_point.x,
            insert.insert_point.y,
            insert.insert_point.z,
        ],
        other => panic!("emitter handle {handle} is not an INSERT: {other:?}"),
    }
}

/// Set the project design area (and optionally the standard) in the NOD record.
fn set_header(host: &mut HeadlessHost, area_m2: f64, standard: Option<&str>) {
    let mut project = persist::load_project(host)
        .expect("load project")
        .expect("project record");
    project.header.design_area_m2 = area_m2;
    if let Some(standard) = standard {
        project.header.standard = standard.to_string();
    }
    persist::save_project(host, &project).expect("save project");
}

#[test]
fn search_finds_the_remote_corner_on_the_grid() {
    let mut host = support::build_grid().expect("grid demo");
    set_header(&mut host, 30.0, Some("NFPA 13"));

    assert!(dispatch(&mut host, "SPRI_AREA_SEARCH worst"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let info = host.info.join("\n");
    assert!(
        info.contains("SPRI_AREA_SEARCH"),
        "search message missing: {info}"
    );
    assert!(
        info.contains("candidate(s)"),
        "runtime not reported: {info}"
    );
    assert!(info.contains("ms"), "runtime not reported: {info}");

    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let area = project.design_areas.last().expect("new design area");
    assert_ne!(area.number, "1", "search must add a new area");
    assert!(
        area.members.len() >= 4,
        "expected ≥4 sprinklers for 30 m², got {}",
        area.members.len()
    );
    assert!(
        area.area_m2 >= 30.0,
        "covered area {} m² is below the required 30 m²",
        area.area_m2
    );

    // The winner must sit in the remote half: its member centroid is well
    // away from the supply at the (0, 0) corner.
    let handles = emitter_handles(&mut host);
    let mut sum_x = 0.0;
    let mut sum_y = 0.0;
    for id in &area.members {
        let point = emitter_point(&host, handles[id]);
        sum_x += point[0];
        sum_y += point[1];
    }
    let count = area.members.len() as f64;
    let (cx, cy) = (sum_x / count, sum_y / count);
    assert!(
        cx > 6.0 || cy > 6.0,
        "search kept a near area at ({cx:.2}, {cy:.2})"
    );
}

#[test]
fn area_m2_sums_the_members_coverage() {
    let mut host = support::build_grid().expect("grid demo");
    let handles = emitter_handles(&mut host);

    // Cover the four sprinklers of the first branch line with 7.5 m² each.
    let selected: Vec<Handle> = [
        [2.4, 0.0, 0.0],
        [4.8, 0.0, 0.0],
        [7.2, 0.0, 0.0],
        [9.6, 0.0, 0.0],
    ]
    .into_iter()
    .map(|point| support::sprinkler_handle_at(&host, point).expect("sprinkler handle"))
    .collect();

    // Seed the project network with the same emitter ids and their coverage.
    let mut project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let selected_ids: Vec<EmitterId> = handles
        .iter()
        .filter(|(_, handle)| selected.contains(handle))
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(selected_ids.len(), 4);
    for id in &selected_ids {
        let mut emitter = Emitter::new(*id, "S", EmitterKind::Sprinkler, NodeId::new());
        emitter.coverage_area_m2 = Some(7.5);
        project.network.insert_emitter(emitter);
    }
    persist::save_project(&mut host, &project).expect("save project");

    let list = selected
        .iter()
        .map(|handle| handle.value().to_string())
        .collect::<Vec<_>>()
        .join(",");
    assert!(dispatch(
        &mut host,
        &format!("SPRI_DESIGNAREA_APPLY 9|{list}")
    ));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let area = project
        .design_areas
        .iter()
        .find(|area| area.number == "9")
        .expect("area 9");
    assert_eq!(area.members.len(), 4);
    assert!(
        (area.area_m2 - 30.0).abs() < 1e-9,
        "4 × 7.5 m² must be 30 m², got {}",
        area.area_m2
    );
}

#[test]
fn duplicate_area_number_is_rejected() {
    let mut host = support::build_grid().expect("grid demo");
    let handle = support::sprinkler_handle_at(&host, [2.4, 0.0, 0.0]).expect("sprinkler");
    assert!(dispatch(
        &mut host,
        &format!("SPRI_DESIGNAREA_APPLY 1|{}", handle.value())
    ));
    let errors = host.take_errors();
    assert!(
        errors.iter().any(|error| error.contains("already exists")),
        "expected a duplicate-number error, got {errors:?}"
    );
    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    assert_eq!(
        project
            .design_areas
            .iter()
            .filter(|area| area.number == "1")
            .count(),
        1,
        "duplicate must not add a second area 1"
    );
}

#[test]
fn toggle_adds_a_sprinkler_that_is_not_in_the_area() {
    let mut host = support::build_grid().expect("grid demo");
    // A head outside design area 1 (which covers the y ≥ 9 branch lines),
    // active by default but not a member.
    let handle = support::sprinkler_handle_at(&host, [2.4, 0.0, 0.0]).expect("sprinkler");
    let before = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let before_members: BTreeSet<spri_model::EmitterId> = before
        .design_areas
        .iter()
        .find(|area| area.number.trim() == "1")
        .map(|area| area.members.iter().copied().collect())
        .unwrap_or_default();

    assert!(dispatch(
        &mut host,
        &format!("SPRI_AREA_TOGGLE_APPLY {}", handle.value())
    ));
    assert!(host.errors.is_empty(), "toggle: {:?}", host.errors);
    let stamp = persist::read_stamp(&host, handle)
        .expect("read stamp")
        .expect("emitter stamp");
    let EntityStamp::Emitter(stamp) = stamp else {
        panic!("emitter stamp expected");
    };
    assert_ne!(stamp.active, Some(false), "must stay active when added");
    let emitter_id = stamp.id;

    let after = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let area = after
        .design_areas
        .iter()
        .find(|area| area.number.trim() == "1")
        .expect("design area 1");
    assert!(area.members.contains(&emitter_id), "head was not added");
    assert!(!before_members.contains(&emitter_id));

    // Toggling again removes it.
    assert!(dispatch(
        &mut host,
        &format!("SPRI_AREA_TOGGLE_APPLY {}", handle.value())
    ));
    let after = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let area = after
        .design_areas
        .iter()
        .find(|area| area.number.trim() == "1")
        .expect("design area 1");
    assert!(!area.members.contains(&emitter_id), "head was not removed");
}

#[test]
fn toggle_flips_active_and_changes_the_calculation() {
    let mut host = support::build_grid().expect("grid demo");

    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "baseline calc: {:?}", host.errors);
    let before = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let before_flow = before
        .results
        .as_ref()
        .expect("baseline results")
        .summary
        .total_supply
        .l_min();
    assert!(before_flow > 0.0);

    // Switch off one sprinkler of design area 1 (the y ≥ 9 branch lines).
    let handle = support::sprinkler_handle_at(&host, [2.4, 9.0, 0.0]).expect("sprinkler");
    assert!(dispatch(
        &mut host,
        &format!("SPRI_AREA_TOGGLE_APPLY {}", handle.value())
    ));
    assert!(host.errors.is_empty(), "toggle: {:?}", host.errors);
    assert!(
        host.info
            .iter()
            .any(|message| message.contains("SPRI_AREA_TOGGLE")),
        "toggle message missing: {:?}",
        host.info
    );

    // The head leaves the area ; it stays active.
    let stamp = persist::read_stamp(&host, handle)
        .expect("read stamp")
        .expect("emitter stamp");
    match stamp {
        EntityStamp::Emitter(stamp) => {
            assert_ne!(stamp.active, Some(false), "stays active");
            assert_eq!(stamp.design_area_number, None, "left the area");
        }
        other => panic!("unexpected stamp: {other:?}"),
    }

    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(
        host.errors.is_empty(),
        "calc after toggle: {:?}",
        host.errors
    );
    let after = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let results = after.results.as_ref().expect("results after toggle");
    let after_flow = results.summary.total_supply.l_min();
    assert!(
        after_flow < before_flow,
        "closing a sprinkler must lower the demand: before {before_flow:.3}, after {after_flow:.3}"
    );
    // Only the 7 still-active members of area 1 flow.
    assert_eq!(results.emitter.len(), 7);
}
