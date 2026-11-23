//! Floors (`features::floors`) driven like a user: create floors in the manager, put elements on
//! a floor by picking, hide and show a floor, and new elements land on the current floor.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::HashMap;

use ocs_plugin_api::dialog::{DialogActionResponse, DialogEvent, DialogResponse, DialogValue};
use ocs_plugin_api::host::acadrust::entities::Line;
use ocs_plugin_api::host::acadrust::types::Vector3;
use ocs_plugin_api::host::{BuiltinPlugin, CommandStep, EntityType, Handle, HostApi};
use spri_ocs::features::floors::FLOOR_KEY;
use spri_ocs::persist::{self, EntityStamp};
use support::HeadlessHost;

fn dispatch(host: &mut HeadlessHost, script: &str) {
    for line in script.lines() {
        assert!(
            spri_ocs::SpriPlugin::new().dispatch(host, line),
            "{line} not handled"
        );
        assert!(host.errors.is_empty(), "{line}: {:?}", host.errors);
    }
}

fn click(id: &str, values: HashMap<String, DialogValue>) -> DialogEvent {
    DialogEvent {
        control_id: id.to_string(),
        action: "click".to_string(),
        value: None,
        current_values: values,
    }
}

fn text(id: &str, value: &str) -> (String, DialogValue) {
    (id.to_string(), DialogValue::Text(value.to_string()))
}

fn floor_of(host: &HeadlessHost, handle: Handle) -> Option<String> {
    let stamp = persist::read_stamp(host, handle).ok()??;
    let extra = match stamp {
        EntityStamp::Pipe(stamp) => stamp.extra,
        EntityStamp::Emitter(stamp) => stamp.extra,
        _ => return None,
    };
    extra.get(FLOOR_KEY).cloned()
}

fn invisible(host: &HeadlessHost, handle: Handle) -> bool {
    host.document()
        .get_entity(handle)
        .map(|entity| entity.common().invisible)
        .unwrap_or(false)
}

fn sprinklers(host: &mut HeadlessHost) -> Vec<Handle> {
    persist::find_stamped_entities(host)
        .expect("stamps")
        .into_iter()
        .filter(|item| matches!(item.stamp, EntityStamp::Emitter(_)))
        .map(|item| item.handle)
        .collect()
}

/// Open the manager, add floors "EG" and "OG 1" (OG 1 current), and submit.
fn create_floors(host: &mut HeadlessHost) {
    dispatch(host, "SPRI_FLOORS");
    let mut window = host.interactive.take().expect("floor manager");
    assert!(window.modal_dialog().is_some());
    let replaced = window.on_dialog_action(click("new", HashMap::new()));
    assert!(matches!(replaced, DialogActionResponse::ReplaceDialog(_)));
    window.on_dialog_action(click(
        "new",
        HashMap::from([text("name", "EG"), text("description", "Ground floor")]),
    ));
    window.on_dialog_action(click("current", HashMap::from([text("name", "OG 1")])));
    let step = window.on_dialog_response(DialogResponse::Submitted(HashMap::from([
        text("name", "OG 1"),
        ("visible".to_string(), DialogValue::Bool(true)),
    ])));
    let CommandStep::Dispatch(script) = step else {
        panic!("OK must store the floors, got {step:?}");
    };
    dispatch(host, &script);
    let project = persist::load_project(host).expect("load").expect("record");
    let names: Vec<&str> = project
        .floors
        .iter()
        .map(|floor| floor.name.as_str())
        .collect();
    assert_eq!(names, ["EG", "OG 1"]);
    assert_eq!(project.floors[0].description, "Ground floor");
    assert_eq!(project.current_floor, "OG 1");
}

#[test]
fn elements_go_on_a_floor_and_a_hidden_floor_is_not_drawn() {
    let mut host = support::build_tree().expect("tree");
    create_floors(&mut host);
    let heads = sprinklers(&mut host);
    assert!(heads.len() >= 2);

    // Assign two sprinklers to EG through the manager's "Assign elements…" button.
    dispatch(&mut host, "SPRI_FLOORS");
    let mut window = host.interactive.take().expect("floor manager");
    window.on_dialog_action(DialogEvent {
        control_id: "floor".to_string(),
        action: "change".to_string(),
        value: None,
        current_values: HashMap::from([(
            "floor".to_string(),
            DialogValue::Choice {
                index: 0,
                text: "EG".to_string(),
            },
        )]),
    });
    let submit = window.on_dialog_action(click("assign", HashMap::new()));
    assert!(matches!(submit, DialogActionResponse::Submit));
    let CommandStep::Dispatch(script) =
        window.on_dialog_response(DialogResponse::Submitted(HashMap::new()))
    else {
        panic!("assign must store and start the pick loop");
    };
    dispatch(&mut host, &script);
    let mut pick = host.interactive.take().expect("pick loop");
    let CommandStep::Dispatch(line) = pick.on_selection_complete(heads[..2].to_vec()) else {
        panic!("a pick must dispatch the assignment");
    };
    dispatch(&mut host, &line);
    assert!(host.interactive.is_some(), "the pick loop continues");
    assert_eq!(floor_of(&host, heads[0]).as_deref(), Some("EG"));
    assert_eq!(floor_of(&host, heads[1]).as_deref(), Some("EG"));
    assert_eq!(floor_of(&host, heads[2]), None);

    // Hide EG: its two sprinklers are not drawn, the others are.
    dispatch(
        &mut host,
        &spri_ocs::command_line::line("SPRI_FLOORS_APPLY", "EG||0;OG 1||1#OG 1"),
    );
    assert!(invisible(&host, heads[0]) && invisible(&host, heads[1]));
    assert!(!invisible(&host, heads[2]));

    // Show it again.
    dispatch(
        &mut host,
        &spri_ocs::command_line::line("SPRI_FLOORS_APPLY", "EG||1;OG 1||1#OG 1"),
    );
    assert!(!invisible(&host, heads[0]) && !invisible(&host, heads[1]));

    // Deleting EG takes its elements off the floor; they stay drawn.
    dispatch(
        &mut host,
        &spri_ocs::command_line::line("SPRI_FLOORS_APPLY", "OG 1||0#OG 1"),
    );
    assert_eq!(floor_of(&host, heads[0]), None);
    assert!(!invisible(&host, heads[0]));
}

#[test]
fn a_new_element_goes_on_the_current_floor() {
    let mut host = support::build_tree().expect("tree");
    create_floors(&mut host);
    // A new pipe stamp on a fresh line: it gets the current floor; rewriting an existing
    // stamp keeps whatever floor it has.
    let pipe = persist::find_stamped_entities(&mut host)
        .expect("stamps")
        .into_iter()
        .find(|item| matches!(item.stamp, EntityStamp::Pipe(_)))
        .expect("a pipe");
    let fresh = host.add_entity(EntityType::Line(Line::from_points(
        Vector3::new(50.0, 0.0, 0.0),
        Vector3::new(55.0, 0.0, 0.0),
    )));
    persist::write_stamp(&mut host, fresh, &pipe.stamp).expect("stamp");
    assert_eq!(floor_of(&host, fresh).as_deref(), Some("OG 1"));
    persist::write_stamp(&mut host, pipe.handle, &pipe.stamp).expect("rewrite");
    assert_eq!(floor_of(&host, pipe.handle), None);
}
