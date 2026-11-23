//! End-to-end tests for the plugin group select/erase commands (`PIP-16`).

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_ocs::persist::{self, EntityStamp};

fn dispatch(host: &mut support::HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn pipe(host: &mut support::HeadlessHost, dn: i32, x: f64) -> u64 {
    let command =
        format!("SPRI_PIPE_APPLY V|{dn}|DIN|0.000000,0.000000,0.000000|{x:.6},0.000000,0.000000");
    assert!(dispatch(host, &command), "pipe command");
    let stamped = persist::find_stamped_entities(host).expect("stamped entities");
    stamped
        .into_iter()
        .find(|item| {
            matches!(
                &item.stamp,
                EntityStamp::Pipe(pipe) if pipe.nominal_dn_mm == Some(dn)
            )
        })
        .expect("the stamped pipe")
        .handle
        .value()
}

#[test]
fn erase_filters_plugin_elements_by_dn_and_keeps_the_rest() {
    let mut host = support::HeadlessHost::new();
    // These checks count display entities; the drafting pipe labels are not part of them.
    spri_ocs::features::dispatch(&mut host, "SPRI_PIPE_LABELS off");
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    let dn50 = pipe(&mut host, 50, 5.0);
    let dn80 = pipe(&mut host, 80, 10.0);

    assert!(dispatch(
        &mut host,
        &format!("SPRI_GROUP_ERASE_APPLY {dn50}|kind=pipe dn=50")
    ));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    let remaining: Vec<EntityStamp> = persist::find_stamped_entities(&mut host)
        .expect("stamped entities")
        .into_iter()
        .map(|item| item.stamp)
        .collect();
    assert_eq!(remaining.len(), 1, "only the DN 80 pipe stays");
    let EntityStamp::Pipe(stamp) = &remaining[0] else {
        panic!("remaining element must be a pipe");
    };
    assert_eq!(stamp.nominal_dn_mm, Some(80));
    assert_ne!(dn50, dn80);
}

#[test]
fn select_reports_the_matching_plugin_elements() {
    let mut host = support::HeadlessHost::new();
    // These checks count display entities; the drafting pipe labels are not part of them.
    spri_ocs::features::dispatch(&mut host, "SPRI_PIPE_LABELS off");
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    let dn50 = pipe(&mut host, 50, 5.0);
    let _dn80 = pipe(&mut host, 80, 10.0);

    assert!(dispatch(
        &mut host,
        &format!("SPRI_GROUP_SELECT_APPLY {dn50}|role=V dn=50")
    ));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(
        host.info
            .iter()
            .any(|line| line.contains("SPRI_GROUP_SELECT: 1 plugin element(s) selected")),
        "info: {:?}",
        host.info
    );
}

#[test]
fn unknown_filter_is_reported_without_starting_a_command() {
    let mut host = support::HeadlessHost::new();
    // These checks count display entities; the drafting pipe labels are not part of them.
    spri_ocs::features::dispatch(&mut host, "SPRI_PIPE_LABELS off");
    assert!(dispatch(&mut host, "SPRI_GROUP_SELECT kind=bogus"));
    assert!(host
        .errors
        .iter()
        .any(|line| line.contains("unknown element kind")));
}
