//! `SPRI_PIPE_VOLUME` on the demo tree: Enter alone measures every pipe.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, CommandStep};

#[test]
fn enter_alone_measures_the_whole_network_per_size() {
    let mut host = support::build_tree().expect("tree demo");
    let plugin = spri_ocs::SpriPlugin::new();
    assert!(plugin.dispatch(&mut host, "SPRI_PIPE_VOLUME"));
    let mut command = host.interactive.take().expect("pick loop");
    let CommandStep::Dispatch(line) = command.on_enter() else {
        panic!("Enter dispatches the measurement");
    };
    assert_eq!(
        spri_ocs::command_line::decode(&line),
        "SPRI_PIPE_VOLUME_APPLY ALL"
    );
    assert!(plugin.dispatch(&mut host, &line));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let total = host
        .info
        .iter()
        .find(|line| line.starts_with("Pipe volume:"))
        .expect("total line");
    assert!(
        total.contains(" l") && !total.contains("0 pipes"),
        "{total}"
    );
}
