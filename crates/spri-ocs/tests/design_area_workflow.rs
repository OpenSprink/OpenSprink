//! The design-area workflow through the plugin, driven like a user (`features::design_area`):
//! one current area, sprinklers toggled by picking, the current area's sprinklers drawn in their
//! own colour, Calculate using the current area, and areas created, switched, edited and deleted.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::BTreeMap;

use ocs_plugin_api::dialog::{DialogResponse, DialogValue};
use ocs_plugin_api::host::acadrust::types::Color;
use ocs_plugin_api::host::{BuiltinPlugin, CommandStep, EntityType, Handle, HostApi};
use spri_model::{EmitterId, Project};
use spri_ocs::features::design_area::CURRENT_AREA_COLOR;
use spri_ocs::persist::{self, EntityStamp};
use support::HeadlessHost;

fn dispatch(host: &mut HeadlessHost, command: &str) {
    assert!(
        spri_ocs::SpriPlugin::new().dispatch(host, command),
        "{command} not handled"
    );
    assert!(host.errors.is_empty(), "{command}: {:?}", host.errors);
}

fn project(host: &HeadlessHost) -> Project {
    persist::load_project(host)
        .expect("load")
        .expect("project record")
}

fn sprinklers(host: &mut HeadlessHost) -> BTreeMap<EmitterId, Handle> {
    persist::find_stamped_entities(host)
        .expect("stamps")
        .into_iter()
        .filter_map(|item| match item.stamp {
            EntityStamp::Emitter(stamp) => Some((stamp.id, item.handle)),
            _ => None,
        })
        .collect()
}

fn colour(host: &HeadlessHost, handle: Handle) -> Color {
    match host.document().get_entity(handle) {
        Some(EntityType::Insert(insert)) => insert.common.color,
        other => panic!("not an insert: {other:?}"),
    }
}

/// Feed `handles` to the running pick loop as one pick and run the command it dispatches.
fn pick(host: &mut HeadlessHost, handles: &[Handle]) {
    let mut command = host.interactive.take().expect("pick loop running");
    match command.on_selection_complete(handles.to_vec()) {
        CommandStep::Dispatch(script) => dispatch(host, &script),
        other => panic!("a pick must dispatch the toggle, got {other:?}"),
    }
}

/// Answer the dialog of the running command and run what it dispatches.
fn answer(host: &mut HeadlessHost, response: DialogResponse) {
    let mut command = host.interactive.take().expect("dialog command running");
    assert!(
        command.modal_dialog().is_some(),
        "the command shows a dialog"
    );
    match command.on_dialog_response(response) {
        CommandStep::Dispatch(script) => dispatch(host, &script),
        other => panic!("expected a dispatch, got {other:?}"),
    }
}

#[test]
fn picking_toggles_sprinklers_colours_them_and_calculate_uses_the_area() {
    let mut host = support::build_tree().expect("tree demo");
    let handles = sprinklers(&mut host);
    let initial = project(&host);
    let area = &initial.design_areas[0];
    assert_eq!(area.members.len(), 4, "the demo's remote area");

    // An older drawing: its sprinkler symbols draw in their layer colour.
    let block = match host
        .document()
        .get_entity(*handles.values().next().expect("one"))
    {
        Some(EntityType::Insert(insert)) => insert.block_name.clone(),
        other => panic!("{other:?}"),
    };
    let members = host
        .document()
        .block_records
        .get(&block)
        .expect("block")
        .entity_handles
        .clone();
    for member in members {
        let mut entity = host.document().get_entity(member).cloned().expect("member");
        entity.common_mut().color = Color::ByLayer;
        assert!(host.update_entity(entity));
    }

    // Starting the command makes area 1 current, colours its sprinklers and starts picking.
    dispatch(&mut host, "SPRI_DESIGNAREA");
    for (id, handle) in &handles {
        let expected = if area.members.contains(id) {
            CURRENT_AREA_COLOR
        } else {
            Color::ByLayer
        };
        assert_eq!(colour(&host, *handle), expected);
    }
    // The symbols the sprinklers insert take the insert colour.
    let blocks: std::collections::BTreeSet<String> = handles
        .values()
        .filter_map(|handle| match host.document().get_entity(*handle) {
            Some(EntityType::Insert(insert)) => Some(insert.block_name.clone()),
            _ => None,
        })
        .collect();
    for name in &blocks {
        let record = host.document().block_records.get(name).expect("block");
        for member in &record.entity_handles {
            let entity = host.document().get_entity(*member).expect("member");
            if !matches!(entity, EntityType::Face3D(_) | EntityType::Mesh(_)) {
                assert_eq!(entity.common().color, Color::ByBlock, "{name} member");
            }
        }
    }
    let prompt = host.interactive.as_ref().expect("pick loop").prompt();
    assert!(
        prompt.contains("Design area 1") && prompt.contains("4 sprinklers"),
        "{prompt}"
    );

    // Pick two sprinklers outside the area: they join it and turn orange.
    let outside: Vec<EmitterId> = handles
        .keys()
        .copied()
        .filter(|id| !area.members.contains(id))
        .take(2)
        .collect();
    pick(&mut host, &[handles[&outside[0]], handles[&outside[1]]]);
    let after = project(&host);
    assert_eq!(after.design_areas[0].members.len(), 6);
    assert_eq!(colour(&host, handles[&outside[0]]), CURRENT_AREA_COLOR);
    assert!(host.interactive.is_some(), "the loop keeps picking");

    // Picking a member again removes it.
    pick(&mut host, &[handles[&outside[0]]]);
    let after = project(&host);
    assert_eq!(after.design_areas[0].members.len(), 5);
    assert_eq!(colour(&host, handles[&outside[0]]), Color::ByLayer);
    // The stamp follows the membership.
    match persist::read_stamp(&host, handles[&outside[1]]).expect("stamp") {
        Some(EntityStamp::Emitter(stamp)) => {
            assert_eq!(stamp.design_area_number.as_deref(), Some("1"))
        }
        other => panic!("emitter stamp expected, got {other:?}"),
    }

    // Enter ends the loop.
    let mut command = host.interactive.take().expect("pick loop");
    assert!(matches!(command.on_enter(), CommandStep::Done));

    // Calculate runs exactly the current area's sprinklers.
    dispatch(&mut host, "SPRI_CALC");
    let solved = project(&host);
    let results = solved.results.as_ref().expect("results");
    let members = &solved.design_areas[0].members;
    for (id, result) in &results.emitter {
        if members.contains(id) {
            assert!(result.flow.l_min() > 1.0, "member {id} discharges");
        } else {
            assert_eq!(result.flow.l_min(), 0.0, "non-member {id} is closed");
        }
    }
}

#[test]
fn new_switch_edit_and_delete_areas() {
    let mut host = support::build_tree().expect("tree demo");
    let handles = sprinklers(&mut host);
    let first = project(&host).design_areas[0].clone();
    let free: Vec<EmitterId> = handles
        .keys()
        .copied()
        .filter(|id| !first.members.contains(id))
        .collect();

    // New area 2 is current and picks a free sprinkler and one of area 1 (now in both).
    dispatch(&mut host, "SPRI_DESIGNAREA_NEW");
    let created = project(&host);
    assert_eq!(created.design_areas.len(), 2);
    assert_eq!(created.header.active_area_number, "2");
    pick(&mut host, &[handles[&free[0]], handles[&first.members[0]]]);
    let after = project(&host);
    assert_eq!(after.design_areas[1].members.len(), 2);
    assert_eq!(
        after.design_areas[0].members.len(),
        4,
        "the shared sprinkler stays in area 1"
    );
    assert_eq!(colour(&host, handles[&free[0]]), CURRENT_AREA_COLOR);
    assert_eq!(colour(&host, handles[&first.members[1]]), Color::ByLayer);
    host.interactive = None;

    // Switching back to area 1 recolours and makes Calculate use it.
    dispatch(&mut host, "SPRI_DESIGNAREA_SET 1");
    assert_eq!(project(&host).header.active_area_number, "1");
    assert_eq!(
        colour(&host, handles[&first.members[1]]),
        CURRENT_AREA_COLOR
    );
    assert_eq!(colour(&host, handles[&free[0]]), Color::ByLayer);

    // Edit area 2: new number, name and density.
    dispatch(&mut host, "SPRI_DESIGNAREA_EDIT 2");
    let mut values = std::collections::HashMap::new();
    values.insert(
        "number".to_string(),
        DialogValue::Text("In-rack level 2".into()),
    );
    values.insert("label".to_string(), DialogValue::Text("High bay".into()));
    values.insert("density".to_string(), DialogValue::Number(7.5));
    values.insert("area".to_string(), DialogValue::Number(260.0));
    answer(&mut host, DialogResponse::Submitted(values));
    let edited = project(&host);
    let rack = &edited.design_areas[1];
    assert_eq!(rack.number, "In-rack level 2");
    assert_eq!(rack.label, "High bay");
    assert!((rack.target_density_mm_min - 7.5).abs() < 1e-9);
    assert!((rack.area_m2 - 260.0).abs() < 1e-9);
    match persist::read_stamp(&host, handles[&free[0]]).expect("stamp") {
        Some(EntityStamp::Emitter(stamp)) => {
            assert_eq!(stamp.design_area_number.as_deref(), Some("In-rack level 2"))
        }
        other => panic!("emitter stamp expected, got {other:?}"),
    }
    // A taken number is refused.
    assert!(spri_ocs::SpriPlugin::new()
        .dispatch(&mut host, "SPRI_DESIGNAREA_EDIT_APPLY Rack 2|1||5|100"));
    assert!(!host.take_errors().is_empty(), "duplicate number refused");

    // Delete the current area 1 after confirming: Rack 2 becomes current.
    dispatch(&mut host, "SPRI_DESIGNAREA_DELETE");
    answer(&mut host, DialogResponse::Submitted(Default::default()));
    let left = project(&host);
    assert_eq!(left.design_areas.len(), 1);
    assert_eq!(left.header.active_area_number, "In-rack level 2");
    assert_eq!(colour(&host, handles[&free[0]]), CURRENT_AREA_COLOR);
    assert_eq!(colour(&host, handles[&first.members[1]]), Color::ByLayer);
    match persist::read_stamp(&host, handles[&first.members[1]]).expect("stamp") {
        Some(EntityStamp::Emitter(stamp)) => assert_eq!(stamp.design_area_number, None),
        other => panic!("emitter stamp expected, got {other:?}"),
    }
}

#[test]
fn cancelling_the_delete_keeps_the_area() {
    let mut host = support::build_tree().expect("tree demo");
    dispatch(&mut host, "SPRI_DESIGNAREA_DELETE 1");
    let mut command = host.interactive.take().expect("confirmation");
    assert!(matches!(
        command.on_dialog_response(DialogResponse::Cancelled),
        CommandStep::Cancel
    ));
    assert_eq!(project(&host).design_areas.len(), 1);
}

#[test]
fn the_panel_lists_the_areas_with_the_current_one_marked() {
    let mut host = support::build_tree().expect("tree demo");
    dispatch(&mut host, "SPRI_DESIGNAREA_NEW");
    host.interactive = None;
    let project = project(&host);
    let controls = spri_ocs::panel::build_controls(Some(&project), None, Default::default());
    let text = format!("{controls:?}");
    assert!(
        text.contains("SPRI_DESIGNAREA_SET:1"),
        "area 1 is a button: {text}"
    );
    assert!(text.contains("(current)"), "the current area is marked");
    assert!(
        text.contains("Calculate design area 2"),
        "Calculate names the area"
    );
    assert!(text.contains("SPRI_DESIGNAREA_DELETE") && text.contains("SPRI_DESIGNAREA_EDIT"));
}

#[test]
fn groups_head_the_panel_and_new_areas_join_the_current_group() {
    let mut host = support::build_tree().expect("tree demo");
    assert!(spri_ocs::SpriPlugin::new()
        .dispatch(&mut host, "SPRI_DESIGNAREA_EDIT_APPLY 1|1||5|72|Hall A"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(project(&host).design_areas[0].group, "Hall A");
    dispatch(&mut host, "SPRI_DESIGNAREA_NEW");
    host.interactive = None;
    let project = project(&host);
    assert_eq!(
        project.design_areas[1].group, "Hall A",
        "joins the current group"
    );
    let text = format!(
        "{:?}",
        spri_ocs::panel::build_controls(Some(&project), None, Default::default())
    );
    assert!(text.contains("Group Hall A"), "{text}");
    assert!(text.contains("SPRI_CALC_ALL:H%61%6C%6C%20A"), "{text}");
}

#[test]
fn a_group_hides_shows_and_deletes_its_areas() {
    let mut host = support::build_tree().expect("tree demo");
    dispatch(&mut host, "SPRI_DESIGNAREA_EDIT_APPLY 1|1||5|72|Hall A");
    let members: Vec<EmitterId> = project(&host).design_areas[0].members.clone();
    assert!(!members.is_empty());
    let all = sprinklers(&mut host);
    let invisible = |host: &HeadlessHost, id: &EmitterId| {
        host.document()
            .get_entity(all[id])
            .expect("sprinkler")
            .common()
            .invisible
    };

    dispatch(
        &mut host,
        &spri_ocs::command_line::line("SPRI_DESIGNAREA_GROUP_HIDE", "Hall A"),
    );
    assert!(
        members.iter().all(|id| invisible(&host, id)),
        "members hidden"
    );
    assert!(
        all.keys()
            .filter(|id| !members.contains(id))
            .all(|id| !invisible(&host, id)),
        "other sprinklers stay"
    );
    let text = format!(
        "{:?}",
        spri_ocs::panel::build_controls(Some(&project(&host)), None, Default::default())
    );
    assert!(
        text.contains("SPRI_DESIGNAREA_GROUP_SHOW:H%61%6C%6C%20A"),
        "{text}"
    );

    dispatch(
        &mut host,
        &spri_ocs::command_line::line("SPRI_DESIGNAREA_GROUP_SHOW", "Hall A"),
    );
    assert!(
        members.iter().all(|id| !invisible(&host, id)),
        "members shown"
    );

    dispatch(
        &mut host,
        &spri_ocs::command_line::line("SPRI_DESIGNAREA_GROUP_DELETE", "Hall A"),
    );
    answer(&mut host, DialogResponse::Submitted(Default::default()));
    assert!(project(&host).design_areas.is_empty());
    for item in persist::find_stamped_entities(&mut host).expect("stamps") {
        if let EntityStamp::Emitter(stamp) = item.stamp {
            assert_eq!(stamp.design_area_number, None, "released");
        }
    }
}

/// A click on a sprinkler selects the pipe through it: the loop takes the sprinkler under the
/// cursor; a window that catches pipes and sprinklers toggles only the sprinklers.
#[test]
fn a_click_that_hits_the_pipe_picks_the_sprinkler_under_the_cursor() {
    let mut host = support::build_tree().expect("tree demo");
    dispatch(&mut host, "SPRI_DESIGNAREA_NEW");
    host.interactive = None;
    dispatch(&mut host, "SPRI_DESIGNAREA");
    let number = project(&host).header.active_area_number.clone();
    let members = |host: &HeadlessHost| {
        let project = project(host);
        project
            .design_areas
            .iter()
            .find(|area| area.number == number)
            .expect("area")
            .members
            .len()
    };
    let pipe_at = |host: &mut HeadlessHost, x: f64, y: f64| -> Handle {
        persist::find_stamped_entities(host)
            .expect("stamps")
            .into_iter()
            .find_map(
                |item| match (&item.stamp, host.document().get_entity(item.handle)) {
                    (EntityStamp::Pipe(_), Some(EntityType::Line(line)))
                        if (line.start.x - x).abs() < 1e-6
                            && line.start.y.min(line.end.y) <= y
                            && line.start.y.max(line.end.y) >= y =>
                    {
                        Some(item.handle)
                    }
                    _ => None,
                },
            )
            .expect("branch pipe")
    };
    // Cursor on the sprinkler at (5, 3); the host reports the branch pipe.
    let pipe = pipe_at(&mut host, 5.0, 3.0);
    let mut command = host.interactive.take().expect("pick loop");
    assert_eq!(
        command.on_cursor_move([5.05, 3.0, 4.0]).len(),
        1,
        "the sprinkler is ringed"
    );
    match command.on_selection_complete(vec![pipe]) {
        CommandStep::Dispatch(script) => dispatch(&mut host, &script),
        other => panic!("the click picks the sprinkler, got {other:?}"),
    }
    assert_eq!(members(&host), 1);
    // A window catching pipes and two sprinklers adds the sprinklers only.
    let all = sprinklers(&mut host);
    // Two sprinklers on the far branch (x = 20), not the one picked above.
    let two: Vec<Handle> = all
        .values()
        .copied()
        .filter(|handle| match host.document().get_entity(*handle) {
            Some(EntityType::Insert(insert)) => (insert.insert_point.x - 20.0).abs() < 1e-6,
            _ => false,
        })
        .take(2)
        .collect();
    assert_eq!(two.len(), 2);
    let mut command = host.interactive.take().expect("pick loop continues");
    let mut window = two.clone();
    window.push(pipe);
    match command.on_selection_complete(window) {
        CommandStep::Dispatch(script) => dispatch(&mut host, &script),
        other => panic!("{other:?}"),
    }
    assert_eq!(members(&host), 3);
    // A click far from every sprinkler picks nothing.
    let mut command = host.interactive.take().expect("pick loop continues");
    command.on_cursor_move([2.0, 10.0, 4.0]);
    assert!(matches!(
        command.on_selection_complete(vec![pipe]),
        CommandStep::NeedPoint
    ));
}
