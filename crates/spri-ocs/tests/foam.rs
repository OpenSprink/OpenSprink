//! Foam-system acceptance tests.
//!
//! * `SPRI_FOAM_APPLY` stores the foam block in the project record, switches
//!   the project to foam + power law and keeps the concentrate figures.
//! * A foam project calculates end to end with the premix power-law fluid.
//! * The report contains the method, premix and concentrate block.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::sync::{Mutex, MutexGuard};

use ocs_plugin_api::host::BuiltinPlugin;
use spri_model::{ConcentrateLine, ConcentrateLineMaterial, FoamData, FrictionMethod};
use support::HeadlessHost;

fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

/// `SPRI_CALC` syncs the process-wide session settings from the drawing, so
/// tests that calculate different system types must not overlap.
fn session_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn sample_foam() -> FoamData {
    FoamData {
        premix: Some(
            spri_catalog::premix::premix_reference(1101, spri_model::NonNewtonianCorrection::None)
                .expect("id exists")
                .expect("fit"),
        ),
        concentrate_product: "SKUM NFF-331".to_string(),
        mixing_ratio_percent: 3.0,
        tank_usable_volume_l: 500.0,
        lowest_temperature_c: 5.0,
        operating_time_min: 30.0,
        reserve_percent: 10.0,
        concentrate_viscosity_mm2_s: 18.0,
        concentrate_line: Some(ConcentrateLine::new(
            20.0,
            25.0,
            ConcentrateLineMaterial::Steel,
        )),
        ..FoamData::default()
    }
}

#[test]
fn foam_apply_stores_the_project_and_calculates() {
    let _session = session_lock();
    let mut host = support::build_tree().expect("tree demo");
    // Store the wet system this project must keep. `SPRI_FOAM_APPLY` reads the
    // drawing's record, so the calculation cannot see another test's session.
    let mut project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    project.legacy.insert(
        spri_ocs::setup::SETTINGS_KEY.to_string(),
        serde_json::json!({ "system": "wet" }),
    );
    spri_ocs::persist::save_project(&mut host, &project).expect("save settings");
    let command = format!(
        "SPRI_FOAM_APPLY {}",
        serde_json::to_string(&sample_foam()).expect("serialize")
    );
    // Foam is orthogonal to the system type: whatever the session holds (an
    // earlier test may have calculated a deluge system), it must not change.
    assert!(dispatch(&mut host, &command), "SPRI_FOAM_APPLY handled");
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let foam = project.header.foam.as_ref().expect("foam stored");
    assert_eq!(foam.mixing_ratio_percent, 3.0);
    assert_eq!(foam.premix.as_ref().map(|premix| premix.id), Some(1101));
    assert_eq!(project.header.friction_method, FrictionMethod::PowerLaw);
    assert!(
        project.header.foam_enabled,
        "SPRI_FOAM enables the orthogonal foam flag"
    );
    assert_eq!(
        spri_ocs::setup::current_state().1.system,
        spri_ocs::setup::SystemType::Wet,
        "foam must keep the drawing's wet system, not the session's type"
    );

    accept_untested_methods(&mut host);
    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_CALC"), "SPRI_CALC handled");
    assert!(
        host.errors.is_empty(),
        "SPRI_CALC errors: {:?}",
        host.errors
    );
    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    assert!(project.results.is_some(), "results stored");
    assert!(
        project
            .results
            .as_ref()
            .is_some_and(|results| results.summary.total_demand.l_min() > 0.0),
        "a foam system must discharge"
    );
    //  §2: foam is orthogonal to the system type, so this wet
    // project still prices the wet `N_` column and the run records it.
    assert_eq!(
        project
            .results
            .as_ref()
            .and_then(|results| results.run.as_ref())
            .and_then(|run| run.valve_kind),
        Some(spri_model::ValveKind::WetAlarm),
        "wet + foam must keep the wet valve column in the run snapshot"
    );
}

/// Regression for the remaining cross-drawing session leak: the foam apply
/// wrote the *session's* header/settings, so a drawing could inherit another
/// drawing's system type (the `Wet` vs `Deluge` flake,  report).
/// It must read this drawing's project record instead.
#[test]
fn foam_apply_uses_the_drawings_settings_not_the_session() {
    let _session = session_lock();
    let mut host = support::build_tree().expect("tree demo");
    let mut project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    project.legacy.insert(
        spri_ocs::setup::SETTINGS_KEY.to_string(),
        serde_json::json!({ "system": "wet" }),
    );
    spri_ocs::persist::save_project(&mut host, &project).expect("save wet settings");

    // The process-wide session belongs to another drawing (a deluge project).
    let (header, mut foreign) = spri_ocs::setup::current_state();
    foreign.system = spri_ocs::setup::SystemType::Deluge;
    spri_ocs::setup::set_current_state(header, foreign);

    spri_ocs::features::foam::apply_foam(&mut host, &sample_foam()).expect("foam apply");

    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    assert_eq!(
        project
            .legacy
            .get(spri_ocs::setup::SETTINGS_KEY)
            .and_then(|settings| settings.get("system"))
            .and_then(|system| system.as_str()),
        Some("wet"),
        "foam apply must write the drawing's system, not the session's"
    );
    assert_eq!(
        spri_ocs::setup::current_state().1.system,
        spri_ocs::setup::SystemType::Wet,
        "the session must follow the drawing after the apply"
    );
}

#[test]
fn foam_keeps_the_system_valve_column_the_run_used() {
    // The same foam project as a deluge system prices `P_`; the stored run
    // snapshot must record the column of the system type.
    let _session = session_lock();
    let mut host = support::build_tree().expect("tree demo");
    let command = format!(
        "SPRI_FOAM_APPLY {}",
        serde_json::to_string(&sample_foam()).expect("serialize")
    );
    assert!(dispatch(&mut host, &command), "SPRI_FOAM_APPLY handled");

    let mut project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let mut settings = project
        .legacy
        .get("ocs.plugin_settings")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    settings["system"] = serde_json::json!("deluge");
    project
        .legacy
        .insert("ocs.plugin_settings".to_string(), settings);
    spri_ocs::persist::save_project(&mut host, &project).expect("save settings");

    accept_untested_methods(&mut host);
    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_CALC"), "SPRI_CALC handled");
    assert!(
        host.errors.is_empty(),
        "SPRI_CALC errors: {:?}",
        host.errors
    );
    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    assert_eq!(
        project
            .results
            .as_ref()
            .and_then(|results| results.run.as_ref())
            .and_then(|run| run.valve_kind),
        Some(spri_model::ValveKind::Deluge),
        "deluge + foam must keep the deluge valve column"
    );
}

#[test]
fn switching_to_foam_with_existing_pipes_warns() {
    // The session settings are process-global; hold the lock like the
    // other tests here (an unlocked test flipped the system mid-test).
    let _session = session_lock();
    let mut host = support::build_tree().expect("tree demo");
    let (mut header, mut settings) = spri_ocs::setup::current_state();
    header.foam = Some(sample_foam());
    header.friction_method = FrictionMethod::PowerLaw;
    settings.system = spri_ocs::setup::SystemType::Foam;
    host.info.clear();
    spri_ocs::features::foam::warn_on_project_change(&mut host, &header, &settings);
    assert!(
        host.info
            .iter()
            .any(|line| line.contains("pipes already exist")),
        "no foam-change warning: {:?}",
        host.info
    );
}

#[test]
fn foam_report_contains_the_fluid_and_concentrate_block() {
    // The session settings are process-global; hold the lock like the
    // other tests here (an unlocked test flipped the system mid-test).
    let _session = session_lock();
    let mut host = support::build_tree().expect("tree demo");
    let command = format!(
        "SPRI_FOAM_APPLY {}",
        serde_json::to_string(&sample_foam()).expect("serialize")
    );
    assert!(dispatch(&mut host, &command), "SPRI_FOAM_APPLY handled");
    accept_untested_methods(&mut host);
    assert!(dispatch(&mut host, "SPRI_CALC"), "SPRI_CALC handled");
    assert!(
        host.errors.is_empty(),
        "SPRI_CALC errors: {:?}",
        host.errors
    );

    // The HTML the export dialog writes (one export path).
    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let meta = spri_ocs::calc::results_window::report_meta(&host, &project);
    let html = String::from_utf8(spri_ocs::calc::export_formats::html_bytes(&project, &meta))
        .expect("UTF-8 report");
    for needle in [
        "Power law model",
        "Foam system",
        "SKUM NFF-331",
        "Proportioning rate",
        "Concentrate volume",
        "Concentrate line loss",
    ] {
        assert!(html.contains(needle), "report lacks {needle:?}");
    }
}

/// Tick "Allow untested methods": foam projects calculate only after that.
fn accept_untested_methods(host: &mut support::HeadlessHost) {
    let mut project = spri_ocs::persist::load_project(host)
        .expect("load project")
        .expect("project record");
    project.header.untested_methods_accepted = true;
    spri_ocs::persist::save_project(host, &project).expect("save acceptance");
}

#[test]
fn foam_calculation_is_refused_until_untested_methods_are_accepted() {
    let _session = session_lock();
    let mut host = support::build_tree().expect("tree demo");
    let command = format!(
        "SPRI_FOAM_APPLY {}",
        serde_json::to_string(&sample_foam()).expect("serialize")
    );
    assert!(dispatch(&mut host, &command), "SPRI_FOAM_APPLY handled");
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_CALC"), "SPRI_CALC handled");
    assert!(
        host.errors
            .iter()
            .any(|error| error.contains("NOT been verified") || error.contains("NICHT")),
        "an untested method must be refused: {:?}",
        host.errors
    );
    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    assert!(project.results.is_none(), "no results without acceptance");

    accept_untested_methods(&mut host);
    host.errors.clear();
    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_CALC"), "SPRI_CALC handled");
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(
        host.info.iter().any(|line| line.contains("WARN")),
        "the accepted run still warns: {:?}",
        host.info
    );
}
