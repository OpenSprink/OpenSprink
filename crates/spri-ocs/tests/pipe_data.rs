//! Pipe number / sub-number / remark reach the model through
//! the pipe dialog payload and the gather hook.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use spri_ocs::persist;
use support::HeadlessHost;

#[test]
fn pipe_identity_survives_the_apply_payload_and_a_calculation() {
    let mut host = HeadlessHost::new();
    // `SPRI_PIPE_APPLY role|dn|series|f=<fittings>|<points…>`; the trailing
    // fields of `f=` are the pipe identity (number, sub-number, remark).
    let payload =
        "SPRI_PIPE_APPLY R|50|DIN|f=-;-;0.000000;;1;;;0.000000;R7;S2;Druckleitung|0,0,0|10,0,0";
    assert!(spri_ocs::draw::dispatch(&mut host, payload));
    assert!(spri_ocs::draw::dispatch(
        &mut host,
        "SPRI_SUPPLY_APPLY 4|0,0,0"
    ));
    assert!(spri_ocs::draw::dispatch(
        &mut host,
        "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant|10,0,0"
    ));
    assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_CALC"));

    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let pipe = project
        .network
        .pipes
        .values()
        .find(|pipe| pipe.number == "R7")
        .expect("the user-entered pipe number reaches the model");
    assert_eq!(pipe.sub_number, "S2");
    assert_eq!(pipe.remark, "Druckleitung");
}
