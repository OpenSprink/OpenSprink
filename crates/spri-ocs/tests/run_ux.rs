//! Acceptance tests for the run/display UX.
//!
//! * H1: `SPRI_CALC` prints a check digest and refuses on hard errors with a
//!   clear, actionable message.
//! * H2: the calculation reports the four progress phases.
//! * H3: colour modes S/W/D/F/A echo the project min/max range; the drawings
//!   colouring comes from stored results only.
//! * H4: `SPRI_STATUS` prints `Q`/`P` of the selected element.
//! * H6: `SPRI_PAGES` exposes the output-page flags.
//! * H7: number search reports hits and misses.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::sync::{Mutex, MutexGuard};

use ocs_plugin_api::host::{BuiltinPlugin, HostApi};
use spri_ocs::persist::{self, EntityStamp};
use support::HeadlessHost;

/// Colour mode and label state are process state; keep the tests serial.
fn test_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn output(host: &HeadlessHost) -> String {
    format!("{}\n{}", host.info.join("\n"), host.errors.join("\n"))
}

#[test]
fn calc_prints_the_check_digest_and_refuses_with_a_clear_message() {
    let _guard = test_lock();
    let mut host = HeadlessHost::new();
    assert!(dispatch(&mut host, "SPRI_CALC"));
    let text = output(&host);
    assert!(text.contains("SPRI_CALC check:"), "digest missing: {text}");
    assert!(
        text.contains("No water supply in the drawing"),
        "clear error message missing: {text}"
    );
    assert!(
        host.errors.iter().any(|e| e.contains("no results written")),
        "hard error must stop the solve: {:?}",
        host.errors
    );
    assert!(
        persist::load_project(&host)
            .expect("load")
            .and_then(|project| project.results)
            .is_none(),
        "no results may be written on a hard error"
    );
}

#[test]
fn calc_reports_the_progress_phases() {
    let _guard = test_lock();
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let text = host.info.join("\n");
    for phase in [
        "Preparing the network",
        "Checking the network",
        "Solving",
        "Writing results",
    ] {
        assert!(text.contains(phase), "phase {phase:?} missing: {text}");
    }
}

#[test]
fn colour_modes_echo_the_project_min_max_range_from_stored_results() {
    let _guard = test_lock();
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let stored = persist::load_project(&host)
        .expect("load")
        .expect("project")
        .results
        .expect("results");
    let flow_sum: f64 = stored.pipe.values().map(|r| r.flow.l_min()).sum();

    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_COLOR W"));
    let text = host.info.join("\n");
    assert!(
        text.contains("Minimum/maximum water flow"),
        "flow range echo missing: {text}"
    );
    assert!(text.contains("l/min"), "range echo without unit: {text}");

    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_COLOR D"));
    assert!(
        host.info
            .join("\n")
            .contains("Minimum/maximum pressure loss"),
        "loss range echo missing: {}",
        host.info.join("\n")
    );

    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_COLOR F"));
    assert!(
        host.info.join("\n").contains("Minimum/maximum velocity"),
        "velocity range echo missing: {}",
        host.info.join("\n")
    );

    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_COLOR A"));
    assert!(
        host.info.join("\n").contains("Supplied pipes:"),
        "supply echo missing: {}",
        host.info.join("\n")
    );

    // S is the standard display: no range, but the stored results are untouched.
    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_COLOR S"));
    assert!(!host.info.join("\n").contains("Minimum/maximum"));
    let after = persist::load_project(&host)
        .expect("load")
        .expect("project")
        .results
        .expect("results");
    let flow_after: f64 = after.pipe.values().map(|r| r.flow.l_min()).sum();
    assert!(
        (flow_sum - flow_after).abs() < 1e-9,
        "SPRI_COLOR must not re-solve"
    );
}

#[test]
fn status_command_prints_q_and_p_of_the_selected_pipe() {
    let _guard = test_lock();
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    let found = persist::find_stamped_entities(&mut host).expect("discovery");
    let pipe = found
        .iter()
        .find(|item| matches!(item.stamp, EntityStamp::Pipe(_)))
        .expect("a pipe entity");
    host.set_selection(&[pipe.handle]).expect("select");

    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_STATUS"));
    let text = host.info.join("\n");
    assert!(text.contains("Q = "), "Q missing: {text}");
    assert!(text.contains("P = "), "P missing: {text}");
    assert!(text.contains("l/min"), "flow unit missing: {text}");
    assert!(text.contains("bar"), "pressure unit missing: {text}");

    host.info.clear();
    host.set_selection(&[]).expect("clear");
    assert!(dispatch(&mut host, "SPRI_STATUS"));
    assert!(host.info.join("\n").contains("select a pipe or sprinkler"));
}

#[test]
fn pages_command_exposes_the_parity_c_output_flags() {
    let _guard = test_lock();
    let mut host = HeadlessHost::new();
    assert!(dispatch(&mut host, "SPRI_PAGES"));
    let text = host.info.join("\n");
    assert!(text.contains("output definition"), "{text}");
    assert!(text.contains("Flag_1"), "{text}");
    assert!(text.contains("Summary sheet"), "{text}");
    assert!(
        text.contains("off  Flag_3"),
        "default Flag_3 is off: {text}"
    );
    assert!(text.contains("on  Flag_5"), "default Flag_5 is on: {text}");
}

#[test]
fn number_search_reports_hits_and_misses() {
    let _guard = test_lock();
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    // The ribbon button (no number) asks for one at the command line.
    host.interactive = None;
    assert!(dispatch(&mut host, "SPRI_FIND"));
    let prompt = host
        .interactive
        .take()
        .expect("SPRI_FIND asks for a number");
    assert!(
        prompt.prompt().contains("Enter a number to find"),
        "{}",
        prompt.prompt()
    );

    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_FIND ZZZ999"));
    assert!(
        host.info
            .join("\n")
            .contains("no element with the number ZZZ999"),
        "{}",
        host.info.join("\n")
    );

    // Search a number that the gathered model really has (stored node number).
    let project = persist::load_project(&host)
        .expect("load")
        .expect("project");
    let number = project
        .network
        .nodes
        .values()
        .find(|node| node.position.is_some() && !node.number.is_empty())
        .map(|node| node.number.clone())
        .expect("a numbered node");
    host.info.clear();
    assert!(dispatch(&mut host, &format!("SPRI_FIND {number}")));
    let text = host.info.join("\n");
    assert!(
        text.contains("SPRI_FIND: node"),
        "no hit for {number}: {text}"
    );
}
