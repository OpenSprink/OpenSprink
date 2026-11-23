//! `SPRI_CALC_ALL` lists every design area and calculates the chosen one.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::dialog::{DialogActionResponse, DialogEvent, DialogResponse, DialogValue};
use ocs_plugin_api::host::{BuiltinPlugin, CommandStep, Handle};
use spri_ocs::persist::{self, EntityStamp};

fn dispatch(host: &mut support::HeadlessHost, line: &str) {
    assert!(spri_ocs::SpriPlugin::new().dispatch(host, line), "{line}");
    assert!(host.errors.is_empty(), "{line}: {:?}", host.errors);
}

#[test]
fn every_area_is_solved_and_the_chosen_one_is_calculated() {
    let mut host = support::build_tree().expect("tree demo");
    // A second area with two other sprinklers.
    let project = persist::load_project(&host).unwrap().unwrap();
    let first: Vec<_> = project.design_areas[0].members.clone();
    let others: Vec<Handle> = persist::find_stamped_entities(&mut host)
        .unwrap()
        .into_iter()
        .filter_map(|item| match item.stamp {
            EntityStamp::Emitter(stamp) if !first.contains(&stamp.id) => Some(item.handle),
            _ => None,
        })
        .take(2)
        .collect();
    dispatch(&mut host, "SPRI_DESIGNAREA_NEW");
    let list = others
        .iter()
        .map(|h| h.value().to_string())
        .collect::<Vec<_>>()
        .join(",");
    host.interactive = None;
    dispatch(&mut host, &format!("SPRI_DESIGNAREA_PICK 2|{list}"));
    host.interactive = None;

    dispatch(&mut host, "SPRI_CALC_ALL");
    let mut window = host.interactive.take().expect("window");
    let text = format!("{:?}", window.modal_dialog().expect("dialog"));
    assert!(text.contains("Decisive"), "{text}");
    assert_eq!(
        host.info
            .iter()
            .filter(|line| line.starts_with("Design area") && line.contains("required"))
            .count(),
        2
    );
    let mut values = std::collections::HashMap::new();
    values.insert(
        "area".to_string(),
        DialogValue::Choice {
            index: 1,
            text: "2".to_string(),
        },
    );
    let response = window.on_dialog_action(DialogEvent {
        control_id: "use".to_string(),
        action: "click".to_string(),
        value: None,
        current_values: values,
    });
    assert_eq!(response, DialogActionResponse::Submit);
    let CommandStep::Dispatch(line) =
        window.on_dialog_response(DialogResponse::Submitted(Default::default()))
    else {
        panic!("dispatch");
    };
    assert_eq!(spri_ocs::command_line::decode(&line), "SPRI_CALC_ALL_USE 2");
    dispatch(&mut host, &line);
    let solved = persist::load_project(&host).unwrap().unwrap();
    assert_eq!(solved.header.active_area_number, "2");
    let results = solved.results.expect("results");
    let flowing = results
        .emitter
        .values()
        .filter(|r| r.flow.l_min() > 1.0)
        .count();
    assert_eq!(flowing, 2, "only area 2 flows");
}
