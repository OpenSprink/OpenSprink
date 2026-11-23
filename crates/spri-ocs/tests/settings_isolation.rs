//! A drawing without stored settings must calculate with
//! the defaults, never with the process-wide session state of the drawing whose
//! dialog ran last.
//!
//! One test function: `setup::command`'s session state is process-wide, so this
//! binary has exactly one test that touches it.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_ocs::setup::{
    current_state, dialog::CalculationMode, persist_to_drawing, set_current_state, Standard,
};

#[test]
fn drawing_without_stored_settings_uses_defaults_not_the_last_session() {
    // Drawing A: its project dialog stored NFPA and left NFPA in the session.
    let mut drawing_a = support::build_tree().expect("tree demo A");
    let (mut header, mut nfpa) = current_state();
    nfpa.standard = Standard::Nfpa;
    nfpa.calculation_mode = CalculationMode::WorstSprinkler;
    header.standard = nfpa.standard.label().to_string();
    set_current_state(header.clone(), nfpa.clone());
    persist_to_drawing(&mut drawing_a, &header, &nfpa).expect("store A's settings");
    assert_eq!(current_state().1.standard, Standard::Nfpa);

    // Drawing B: `support::build_*` saves a project record with no
    // `ocs.plugin_settings`. It must not inherit A's NFPA/worst-sprinkler.
    let mut drawing_b = support::build_tree().expect("tree demo B");
    assert!(
        spri_ocs::SpriPlugin::new().dispatch(&mut drawing_b, "SPRI_CALC"),
        "SPRI_CALC handled"
    );
    let errors = drawing_b.take_errors();
    assert!(errors.is_empty(), "drawing B failed: {errors:?}");

    let project = spri_ocs::persist::load_project(&drawing_b)
        .expect("read B project")
        .expect("B project record");
    let run = project
        .results
        .as_ref()
        .and_then(|results| results.run.as_ref())
        .expect("B results carry the run snapshot");
    assert_eq!(
        Standard::from_label(&run.standard),
        Standard::Vds,
        "drawing B used another drawing's standard"
    );

    // The session was reset from B's record, not left on A's values.
    let (_, session) = current_state();
    assert_eq!(session.standard, Standard::Vds);
    assert_eq!(session.calculation_mode, CalculationMode::Prescribed);
}
