//!  Part 1: erased elements must not keep their result graphics, and
//! stored results become stale after a drawing change.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, HostApi};
use spri_ocs::persist::{self, EntityStamp};

fn dispatch(host: &mut support::HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn result_entities(host: &mut support::HeadlessHost) -> usize {
    persist::find_stamped_entities(host)
        .expect("discovery")
        .iter()
        .filter(|item| {
            // Result labels and colours; the 3-D fitting bodies follow the
            // geometry and are rebuilt separately.
            matches!(&item.stamp, EntityStamp::Result(r)
                if r.extra.get("display_kind").map(String::as_str) != Some("fitting3d"))
        })
        .count()
}

#[test]
fn erasing_a_pipe_clears_its_result_graphics_and_marks_results_stale() {
    let mut host = support::build_tree().expect("tree demo");
    // These checks count display entities; the drafting pipe labels are not part of them.
    spri_ocs::features::dispatch(&mut host, "SPRI_PIPE_LABELS off");
    assert!(dispatch(&mut host, "SPRI_CALC"), "calculate");
    assert!(result_entities(&mut host) > 0, "result display exists");

    // Erase one pipe exactly as the host erase command would.
    let items = persist::find_stamped_entities(&mut host).expect("discovery");
    let pipe = items
        .iter()
        .find(|item| matches!(item.stamp, EntityStamp::Pipe(_)))
        .expect("pipe stamp");
    let id = pipe.stamp.id().expect("pipe id");
    let handles: Vec<_> = items
        .iter()
        .filter(|item| matches!(item.stamp, EntityStamp::Pipe(_)) && item.stamp.id() == Some(id))
        .map(|item| item.handle)
        .collect();
    assert!(!handles.is_empty());
    for handle in handles {
        assert!(host.remove_entity(handle), "erase pipe segment");
    }

    // The next plugin command detects the change, removes the erased pipe's
    // display and flags the results as out of date; the other labels stay for
    // reference while editing .
    let before = result_entities(&mut host);
    let owned_by_erased = persist::find_stamped_entities(&mut host)
        .expect("discovery")
        .iter()
        .filter(|item| matches!(&item.stamp, EntityStamp::Result(r) if r.id == Some(id)))
        .count();
    assert!(owned_by_erased > 0, "the erased pipe had labels");
    assert!(dispatch(&mut host, "SPRI_PANEL"), "panel");
    assert_eq!(
        result_entities(&mut host),
        before - owned_by_erased,
        "only the erased pipe's display removed"
    );
    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    assert_eq!(
        project
            .legacy
            .get("calc.results_stale")
            .and_then(|value| value.as_bool()),
        Some(true),
        "results marked stale"
    );
    assert!(project.results.is_some(), "results kept, but flagged stale");
}

fn stale_flag(host: &support::HeadlessHost) -> Option<bool> {
    persist::load_project(host)
        .expect("load project")
        .expect("project record")
        .legacy
        .get("calc.results_stale")
        .and_then(|value| value.as_bool())
}

#[test]
fn commands_after_a_calculation_keep_its_results() {
    // The plugin's own label/stamp writes must not count as a network change.
    let mut host = support::build_tree().expect("tree demo");
    // These checks count display entities; the drafting pipe labels are not part of them.
    spri_ocs::features::dispatch(&mut host, "SPRI_PIPE_LABELS off");
    assert!(dispatch(&mut host, "SPRI_CALC"), "calculate");
    let shown = result_entities(&mut host);
    assert!(shown > 0, "result display exists");
    assert!(dispatch(&mut host, "SPRI_PANEL"), "panel");
    assert!(dispatch(&mut host, "SPRI_PANEL"), "panel again");
    assert_eq!(result_entities(&mut host), shown, "display kept");
    assert_ne!(stale_flag(&host), Some(true), "results current");
}

#[test]
fn moving_a_pipe_marks_results_stale() {
    let mut host = support::build_tree().expect("tree demo");
    // These checks count display entities; the drafting pipe labels are not part of them.
    spri_ocs::features::dispatch(&mut host, "SPRI_PIPE_LABELS off");
    assert!(dispatch(&mut host, "SPRI_CALC"), "calculate");
    let pipe = persist::find_stamped_entities(&mut host)
        .expect("discovery")
        .into_iter()
        .find(|item| matches!(item.stamp, EntityStamp::Pipe(_)))
        .expect("pipe stamp");
    let Some(ocs_plugin_api::host::EntityType::Line(mut line)) =
        host.document().get_entity(pipe.handle).cloned()
    else {
        panic!("pipe is a line");
    };
    line.end.x += 0.5;
    assert!(
        host.update_entity(ocs_plugin_api::host::EntityType::Line(line)),
        "move pipe end"
    );
    let shown = result_entities(&mut host);
    assert!(dispatch(&mut host, "SPRI_PANEL"), "panel");
    assert_eq!(
        result_entities(&mut host),
        shown,
        "labels kept while editing"
    );
    assert_eq!(stale_flag(&host), Some(true), "results marked stale");
    // SPRI_CLEAR_RESULTS removes them on request.
    assert!(dispatch(&mut host, "SPRI_CLEAR_RESULTS"), "clear results");
    assert_eq!(result_entities(&mut host), 0, "display cleared");
    let project = persist::load_project(&host).unwrap().unwrap();
    assert!(project.results.is_none(), "results removed");
}
