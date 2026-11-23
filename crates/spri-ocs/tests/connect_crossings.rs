//! `SPRI_CONNECT_CROSSINGS`: a same-height crossing can be teed without redrawing.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use support::HeadlessHost;

fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn pipe_stamps(host: &mut HeadlessHost) -> usize {
    spri_ocs::persist::find_stamped_entities(host)
        .expect("find stamped entities")
        .into_iter()
        .filter(|item| matches!(item.stamp, spri_ocs::persist::EntityStamp::Pipe(_)))
        .count()
}

#[test]
fn command_tees_a_same_height_crossing_in_one_undo_step() {
    let mut host = HeadlessHost::new();
    assert!(dispatch(
        &mut host,
        "SPRI_PIPE_APPLY V|100|DIN|0,0,0|10,0,0"
    ));
    assert!(dispatch(&mut host, "SPRI_PIPE_APPLY R|50|DIN|5,-5,0|5,5,0"));
    assert_eq!(pipe_stamps(&mut host), 2, "two drawn pipe lines");

    host.finish_undo_step();
    let depth = host.undo_depth();
    host.info.clear();
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_CONNECT_CROSSINGS"));
    host.finish_undo_step();
    assert_eq!(
        host.undo_depth(),
        depth + 1,
        "the whole command is one undo step: {:?}",
        host.undo_labels()
    );
    let done = host.info.join("\n");
    assert!(done.contains("1 crossing"), "{done}");
    assert_eq!(
        pipe_stamps(&mut host),
        4,
        "both crossing lines are split at the crossing"
    );

    host.undo();
    assert_eq!(
        pipe_stamps(&mut host),
        2,
        "undo restores the two unsplit lines"
    );
    host.redo_all();
    assert_eq!(pipe_stamps(&mut host), 4, "redo tees the crossing again");

    host.info.clear();
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_CHECK"));
    let after = format!("{}\n{}", host.info.join("\n"), host.errors.join("\n"));
    assert!(
        !after.contains("SPRI-E-TOP-006"),
        "the crossing is now a tee: {after}"
    );
}

#[test]
fn command_reports_when_no_crossing_exists() {
    let mut host = HeadlessHost::new();
    assert!(dispatch(
        &mut host,
        "SPRI_PIPE_APPLY V|100|DIN|0,0,0|10,0,0"
    ));
    host.info.clear();
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_CONNECT_CROSSINGS"));
    let text = host.info.join("\n");
    assert!(text.contains("no same-height pipe crossings"), "{text}");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
}

#[test]
fn different_heights_are_not_connected() {
    let mut host = HeadlessHost::new();
    assert!(dispatch(
        &mut host,
        "SPRI_PIPE_APPLY V|100|DIN|0,0,0|10,0,0"
    ));
    assert!(dispatch(
        &mut host,
        "SPRI_PIPE_APPLY R|50|DIN|5,-5,1000|5,5,1000"
    ));
    host.info.clear();
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_CONNECT_CROSSINGS"));
    let text = host.info.join("\n");
    assert!(text.contains("no same-height pipe crossings"), "{text}");
    assert_eq!(
        pipe_stamps(&mut host),
        2,
        "pipes at different heights pass each other and stay separate"
    );
}

#[test]
fn check_connects_a_crossing_automatically_and_calc_then_runs() {
    let mut host = HeadlessHost::new();
    // Supply → main (west-east); a branch crosses it and carries a sprinkler.
    assert!(dispatch(
        &mut host,
        "SPRI_PIPE_APPLY V|100|DIN|0,0,0|10,0,0"
    ));
    assert!(dispatch(&mut host, "SPRI_PIPE_APPLY R|50|DIN|5,-5,0|5,5,0"));
    assert!(dispatch(&mut host, "SPRI_SUPPLY_APPLY 4|0,0,0"));
    assert!(dispatch(
        &mut host,
        "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant|5,-5,0"
    ));

    host.finish_undo_step();
    let depth = host.undo_depth();
    host.info.clear();
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_CHECK"));
    let text = format!("{}\n{}", host.info.join("\n"), host.errors.join("\n"));
    assert!(
        text.contains("connected pipes") && text.contains("with a tee"),
        "automatic connection line missing: {text}"
    );
    assert!(!text.contains("SPRI-E-TOP-006"), "{text}");
    assert_eq!(
        pipe_stamps(&mut host),
        4,
        "both crossing lines are split by SPRI_CHECK"
    );

    host.finish_undo_step();
    assert_eq!(
        host.undo_depth(),
        depth + 1,
        "the automatic edit is part of the check's undo step"
    );
    host.undo();
    assert_eq!(
        pipe_stamps(&mut host),
        2,
        "undo restores the two unsplit crossing lines"
    );
    host.redo_all();
    assert_eq!(pipe_stamps(&mut host), 4, "redo restores the tee");

    host.info.clear();
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(
        host.errors.is_empty(),
        "SPRI_CALC must calculate after the automatic tee: {:?}",
        host.errors
    );
    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    assert!(project.results.is_some(), "results written");
}
