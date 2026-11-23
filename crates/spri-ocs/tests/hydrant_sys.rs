//! A split pipe keeps one run number and numbers its
//! segments `1,2,3…`.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use spri_ocs::persist;
use support::HeadlessHost;

#[test]
fn splitting_r12_1_gives_r12_1_and_r12_2_without_a_duplicate() {
    let mut host = HeadlessHost::new();
    // `SPRI_PIPE_APPLY role|dn|series|f=…;number;sub-number;remark|points…`
    assert!(spri_ocs::draw::dispatch(
        &mut host,
        "SPRI_PIPE_APPLY R|50|DIN|f=-;-;0.000000;;1;;;0.000000;R12;1;|0,0,0|10,0,0"
    ));
    assert!(spri_ocs::draw::dispatch(
        &mut host,
        "SPRI_SUPPLY_APPLY 4|0,0,0"
    ));
    // A sprinkler mid-pipe physically splits `R12-1` into two halves.
    assert!(spri_ocs::draw::dispatch(
        &mut host,
        "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant|5,0,0"
    ));
    // Terminate the run so the topology has no dead-end pipe.
    assert!(spri_ocs::draw::dispatch(
        &mut host,
        "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant|10,0,0"
    ));
    assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_CALC"));

    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let mut labels: Vec<(String, String)> = project
        .network
        .pipes
        .values()
        .map(|pipe| (pipe.number.clone(), pipe.sub_number.clone()))
        .collect();
    labels.sort();
    assert_eq!(
        labels,
        vec![
            ("R12".to_string(), "1".to_string()),
            ("R12".to_string(), "2".to_string()),
        ],
        "splitting R12-1 must number the halves 1 and 2"
    );
    assert!(
        project.network.duplicate_pipe_sub_numbers().is_empty(),
        "the check digest must not report a duplicate"
    );
    assert!(
        !host
            .info
            .iter()
            .any(|message| message.contains("occur more than once")),
        "check digest reported a duplicate: {:?}",
        host.info
    );
}
