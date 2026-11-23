//! A pipe series that has no catalog row for its nominal diameter
//! fails the calculation loudly, once per affected series/DN, naming the pipes.
//!
//! Context: `spri_catalog` offers Sch 30 only for DN 200/250/300 (ASME
//! B36.10M). Before this test, `SPRI_CALC` fell back to the built-in seamless
//! DN table (DN 50 → 53.0 mm) and calculated with a diameter from another
//! series; nothing reached the command line.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, Handle};
use spri_ocs::persist::{self, EntityStamp};
use support::HeadlessHost;

fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn load(host: &mut HeadlessHost) -> spri_model::Project {
    persist::load_project(host)
        .expect("load project")
        .expect("project record")
}

/// Select NFPA 13 in both the header mirror and the project settings (the
/// calculation resolves the pipe standard from the settings).
fn use_nfpa(host: &mut HeadlessHost) {
    let mut project = load(host);
    project.header.standard = "NFPA 13".to_string();
    project.header.pipe_standard = "ASTM A53/A135/A795 (Schedule pipe)".to_string();
    let settings = spri_ocs::setup::PluginSettings {
        standard: spri_ocs::setup::dialog::Standard::Nfpa,
        ..Default::default()
    };
    project.legacy.insert(
        spri_ocs::setup::SETTINGS_KEY.to_string(),
        serde_json::to_value(settings).expect("settings"),
    );
    persist::save_project(host, &project).expect("save NFPA header");
}

/// Pipe handles in drawing order with the numbers the first run assigned.
fn numbered_pipes(host: &mut HeadlessHost) -> Vec<(Handle, String)> {
    let project = load(host);
    persist::find_stamped_entities(host)
        .expect("stamps")
        .into_iter()
        .filter_map(|item| match &item.stamp {
            EntityStamp::Pipe(stamp) => project
                .network
                .pipes
                .get(&stamp.id)
                .map(|pipe| (item.handle, pipe.number.clone())),
            _ => None,
        })
        .collect()
}

/// Rewrite one pipe stamp's series and nominal diameter.
fn set_series(host: &mut HeadlessHost, handle: Handle, dn: i32, series: &str) {
    let mut found = persist::find_stamped_entities(host).expect("stamps");
    let item = found
        .iter_mut()
        .find(|item| item.handle == handle)
        .expect("pipe stamp");
    let EntityStamp::Pipe(stamp) = &mut item.stamp else {
        panic!("not a pipe stamp");
    };
    stamp.nominal_dn_mm = Some(dn);
    stamp.series = Some(series.to_string());
    persist::write_stamp(host, handle, &item.stamp).expect("write stamp");
}

#[test]
fn sch30_dn50_is_one_clear_error_naming_both_pipes() {
    let mut host = support::build_tree().expect("tree demo");
    use_nfpa(&mut host);
    // First run: numbers the pipes and proves the drawing is calculable.
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(
        host.errors.is_empty(),
        "first run errors: {:?}",
        host.errors
    );
    let pipes = numbered_pipes(&mut host);
    assert!(pipes.len() >= 2, "tree has pipes");
    let (first, first_number) = pipes[0].clone();
    let (second, second_number) = pipes[1].clone();
    assert!(!first_number.is_empty() && !second_number.is_empty());
    // Sch 30 exists only from DN 200 (ASME B36.10M). DN 50 must not fall back
    // to the built-in seamless table (53.0 mm) or to Sch 40 (52.5 mm).
    for handle in [first, second] {
        set_series(&mut host, handle, 50, "sch30");
    }
    host.take_errors();

    assert!(dispatch(&mut host, "SPRI_CALC"));
    let errors = host.take_errors();
    assert_eq!(
        errors.len(),
        1,
        "one error per affected series/DN; got {errors:?}"
    );
    let error = &errors[0];
    for needle in [
        "Sch30",
        "DN 50",
        first_number.as_str(),
        second_number.as_str(),
        "Sch40",
    ] {
        assert!(error.contains(needle), "{needle:?} missing in {error:?}");
    }
    assert!(
        !error.contains("53.0") && !error.contains("52.5"),
        "no silent fallback diameter may be reported: {error}"
    );
    // The failed run must not overwrite the previous results.
    let project = load(&mut host);
    assert!(project.results.is_some(), "previous results stay");
}

#[test]
fn one_error_per_series_dn_group() {
    let mut host = support::build_tree().expect("tree demo");
    use_nfpa(&mut host);
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(
        host.errors.is_empty(),
        "first run errors: {:?}",
        host.errors
    );
    let pipes = numbered_pipes(&mut host);
    assert!(pipes.len() >= 3, "tree has enough pipes");
    let (dn50_a, number_a) = pipes[0].clone();
    let (dn50_b, number_b) = pipes[1].clone();
    let (dn65, number_c) = pipes[2].clone();
    set_series(&mut host, dn50_a, 50, "sch30");
    set_series(&mut host, dn50_b, 50, "sch30");
    set_series(&mut host, dn65, 65, "sch30");
    host.take_errors();

    assert!(dispatch(&mut host, "SPRI_CALC"));
    let errors = host.take_errors();
    assert_eq!(
        errors.len(),
        2,
        "one error for DN 50, one for DN 65; got {errors:?}"
    );
    assert!(
        errors.iter().any(|error| error.contains("DN 50")
            && error.contains(&number_a)
            && error.contains(&number_b)),
        "DN 50 group names both pipes: {errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|error| error.contains("DN 65") && error.contains(&number_c)),
        "DN 65 group names its pipe: {errors:?}"
    );
}
