//! The project dialog's values live in the drawing.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use spri_ocs::setup::{
    current_state, persist_to_drawing, set_current_state, sync_session_from_drawing,
};

#[test]
fn project_data_round_trips_through_the_drawing_record() {
    let mut host = support::build_tree().expect("tree demo");
    let had_results = spri_ocs::persist::load_project(&host)
        .expect("read")
        .is_some_and(|project| !project.network.pipes.is_empty());

    let (mut header, mut settings) = current_state();
    header.standard = "VdS CEA 4001".to_string();
    header.hazard_class = "OH2".to_string();
    header.c_value_default = 100.0;
    settings.velocity_limit_m_s = 7.5;
    settings.velocity_limit_from_standard = false;
    settings.calculation_mode = spri_ocs::setup::dialog::CalculationMode::WorstSprinkler;
    persist_to_drawing(&mut host, &header, &settings).expect("save");

    // Another drawing's values in the session must be replaced by this
    // drawing's record on the next command.
    let (mut other, other_settings) = current_state();
    other.standard = "NFPA 13".to_string();
    set_current_state(other, other_settings);
    sync_session_from_drawing(&mut host);

    let (synced, synced_settings) = current_state();
    assert_eq!(synced.standard, "VdS CEA 4001");
    assert_eq!(synced.hazard_class, "OH2");
    assert_eq!(synced.c_value_default, 100.0);
    assert_eq!(synced_settings.velocity_limit_m_s, 7.5);
    assert!(!synced_settings.velocity_limit_from_standard);
    assert_eq!(
        synced_settings.calculation_mode,
        spri_ocs::setup::dialog::CalculationMode::WorstSprinkler,
        "calculation mode survives save + session sync ( 3)"
    );

    // Saving the header keeps the network already stored in the record.
    let project = spri_ocs::persist::load_project(&host)
        .expect("read")
        .expect("record");
    assert_eq!(project.header.standard, "VdS CEA 4001");
    if had_results {
        assert!(!project.network.pipes.is_empty(), "network must survive");
    }
}
