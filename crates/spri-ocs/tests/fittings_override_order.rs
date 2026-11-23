//! The stale `fittings_length_override` check must compare
//! the valves **after** `apply_valve_stamps` (the production gather order) and
//! must compare manual fitting counts, not manual + automatic.
//!
//! The plugin path is the only one that runs both order-sensitive steps, so
//! this test drives `SPRI_CALC` on the headless host.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use spri_model::network::inline_valve_loss_pipe;
use spri_model::units::Length;
use spri_model::PipeId;
use spri_ocs::persist::{self, EntityStamp};
use support::HeadlessHost;

fn run(host: &mut HeadlessHost, command: &str) {
    let handled =
        spri_ocs::draw::dispatch(host, command) || spri_ocs::calc::dispatch(host, command);
    assert!(handled, "unhandled command {command:?}");
    assert!(
        host.errors.is_empty(),
        "{command} errors: {:?}",
        host.errors
    );
}

/// L-shaped run with a supply and a sprinkler: one automatic elbow, so a
/// merged-vs-manual fitting comparison also sees a difference.
fn build_l_shape() -> HeadlessHost {
    let mut host = HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("setup");
    run(&mut host, "SPRI_PIPE_APPLY R|50|DIN|0,0,0|10,0,0");
    run(&mut host, "SPRI_PIPE_APPLY R|50|DIN|10,0,0|10,10,0");
    run(&mut host, "SPRI_SUPPLY_APPLY 4|0,0,0");
    run(
        &mut host,
        "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant|10,10,0",
    );
    host
}

fn saved_project(host: &HeadlessHost) -> spri_model::Project {
    persist::load_project(host)
        .expect("load project")
        .expect("project record")
}

/// The pipe the solver prices the valve on.
fn valve_priced_pipe(project: &spri_model::Project) -> PipeId {
    let valve = project
        .network
        .valves
        .values()
        .next()
        .expect("valve in the gathered network");
    inline_valve_loss_pipe(&project.network, valve).expect("valve is inline")
}

fn override_value(project: &spri_model::Project, pipe: PipeId) -> Option<f64> {
    project.network.pipes[&pipe]
        .fittings_length_override
        .map(|length| length.m())
}

#[test]
fn an_unchanged_valve_keeps_the_stored_override_and_an_edit_clears_it() {
    let mut host = build_l_shape();
    // Put a valve on the first pipe; it splits the pipe at the valve node.
    run(&mut host, "SPRI_VALVE_APPLY gate|1.0|0||5,0,0");
    run(&mut host, "SPRI_CALC");

    // Simulate the value a `.SPR` import stores (`CSubRohr.d+0x40`).
    let mut project = saved_project(&host);
    let priced = valve_priced_pipe(&project);
    for pipe in project.network.pipes.values_mut() {
        if pipe.length.m() > 0.0 {
            pipe.fittings_length_override = Some(Length::from_m(3.5));
        }
    }
    persist::save_project(&mut host, &project).expect("save project");

    // Production gather with the same valve stamp: the override must survive.
    // Earlier the "new" valve was `build_network`'s default
    // (`use_table = true`, no length), so this gather cleared it.
    run(&mut host, "SPRI_CALC");
    let project = saved_project(&host);
    assert_eq!(
        override_value(&project, priced),
        Some(3.5),
        "an unchanged stamped valve must not clear the stored fitting length"
    );

    // Edit the valve's stored equivalent length: now the override is stale.
    let stamped = persist::find_stamped_entities(&mut host).expect("stamped entities");
    let valve = stamped
        .iter()
        .find(|item| matches!(item.stamp, EntityStamp::Valve(_)))
        .expect("valve stamp");
    let EntityStamp::Valve(mut stamp) = valve.stamp.clone() else {
        unreachable!("matched valve stamp");
    };
    stamp.extra.insert("aequi".to_string(), "2.0".to_string());
    stamp
        .extra
        .insert("aequi_auto".to_string(), "0".to_string());
    persist::write_stamp(&mut host, valve.handle, &EntityStamp::Valve(stamp))
        .expect("write valve stamp");

    run(&mut host, "SPRI_CALC");
    let project = saved_project(&host);
    assert_eq!(
        override_value(&project, priced),
        None,
        "editing the valve must clear the stale stored fitting length"
    );
    // The edit actually reached the model, so the clear was caused by it.
    let valve = project
        .network
        .valves
        .values()
        .next()
        .expect("valve in the gathered network");
    assert_eq!(
        valve.equivalent_length_m.map(|length| length.m()),
        Some(2.0)
    );
    assert!(!valve.use_table);
}
