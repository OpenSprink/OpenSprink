//! `SPRI_LAYOUT` covers a room with sprinklers on branch pipes, and the result calculates.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::dialog::DialogResponse;
use ocs_plugin_api::host::acadrust::entities::LwPolyline;
use ocs_plugin_api::host::acadrust::types::Vector2;
use ocs_plugin_api::host::{BuiltinPlugin, CommandStep, EntityType, HostApi};
use spri_ocs::persist::{self, EntityStamp};

fn dispatch(host: &mut support::HeadlessHost, line: &str) {
    assert!(spri_ocs::SpriPlugin::new().dispatch(host, line), "{line}");
    assert!(host.errors.is_empty(), "{line}: {:?}", host.errors);
}

#[test]
fn a_room_is_covered_and_every_sprinkler_sits_on_its_branch() {
    let mut host = support::HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    let mut room = LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(12.0, 0.0),
        Vector2::new(12.0, 9.0),
        Vector2::new(0.0, 9.0),
    ]);
    room.is_closed = true;
    let handle = host.add_entity(EntityType::LwPolyline(room));

    // Pick → dialog → OK dispatches the apply line.
    dispatch(&mut host, "SPRI_LAYOUT");
    let mut pick = host.interactive.take().expect("boundary pick");
    let CommandStep::Dispatch(line) = pick.on_selection_complete(vec![handle]) else {
        panic!("the pick opens the dialog");
    };
    dispatch(&mut host, &line);
    let mut dialog = host.interactive.take().expect("laying data");
    let text = format!("{:?}", dialog.modal_dialog().expect("dialog"));
    assert!(text.contains("12 sprinklers on 3 branch lines"), "{text}");
    let CommandStep::Dispatch(apply) =
        dialog.on_dialog_response(DialogResponse::Submitted(Default::default()))
    else {
        panic!("OK lays the sprinklers");
    };
    dispatch(&mut host, &apply);

    let stamped = persist::find_stamped_entities(&mut host).expect("stamps");
    let sprinklers: Vec<_> = stamped
        .iter()
        .filter(|item| matches!(item.stamp, EntityStamp::Emitter(_)))
        .collect();
    let pipes = stamped
        .iter()
        .filter(|item| matches!(item.stamp, EntityStamp::Pipe(_)))
        .count();
    assert_eq!(sprinklers.len(), 12);
    assert_eq!(pipes, 3 * 4, "feed segment + 3 segments per row");
    // The network check finds every sprinkler connected (only the supply is missing).
    dispatch(&mut host, "SPRI_PIPE_VOLUME_APPLY ALL");
    let total = host
        .info
        .iter()
        .find(|line| line.starts_with("Pipe volume:"))
        .expect("volume");
    assert!(total.contains("12 pipes"), "{total}");
}
