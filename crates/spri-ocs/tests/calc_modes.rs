//! End-to-end tests for the worst-sprinkler modes and the standard-check
//! block: `SPRI_SCHLUESSEL` on a synthetic tree, and the stored design
//! report after `SPRI_CALC`.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_ocs::persist;
use support::HeadlessHost;

/// Dispatch through the real plugin (features → draw → calc).
fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn load(host: &mut HeadlessHost) -> spri_model::Project {
    persist::load_project(host)
        .expect("load project")
        .expect("project record")
}

/// Give the demo a standard and hazard class so `spri-design` can resolve it.
fn set_design_basis(host: &mut HeadlessHost) {
    let mut project = load(host);
    project.header.standard = "VdS CEA 4001".to_string();
    project.header.hazard_class = "OH2".to_string();
    persist::save_project(host, &project).expect("save header");
}

#[test]
fn worst_sprinkler_modes_and_design_block() {
    let mut host = support::build_tree().expect("tree demo");
    set_design_basis(&mut host);
    // First calculation establishes the numbering and the design report.
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    let project = load(&mut host);
    let area = project
        .design_areas
        .iter()
        .find(|area| !area.members.is_empty())
        .expect("design area with members");
    let emitter = project
        .network
        .emitters
        .get(&area.members[0])
        .expect("member emitter");
    let number = emitter.number.clone();
    assert!(!number.is_empty(), "numbering ran");

    // The standard check is stored with the key figures.
    let report = project
        .legacy
        .get("design.report")
        .cloned()
        .expect("design report stored");
    let text = report.to_string();
    assert!(text.contains("density-flow"), "checks: {text}");
    assert!(text.contains("water_volume_m3"), "figures: {text}");

    // Mode 2: prescribe the governing sprinkler (in the active area).
    assert!(dispatch(
        &mut host,
        &format!("SPRI_SCHLUESSEL sprinkler {number}")
    ));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let info = host.info.join("\n");
    assert!(
        info.contains("prescribed sprinkler") && info.contains(&number),
        "prescribed message missing: {info}"
    );
    let project = load(&mut host);
    assert!(project.results.is_some());
    assert!(project.legacy.contains_key("design.report"));
}

#[test]
fn two_pass_worst_sprinkler_reports_pass_one_pressure() {
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_SCHLUESSEL worst 8.0"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let info = host.info.join("\n");
    assert!(
        info.contains("pass 1 at 8.00 bar") && info.contains("most demanding sprinkler"),
        "two-pass message missing: {info}"
    );
    assert!(info.contains("pass 2 required supply"), "{info}");
    let project = load(&mut host);
    assert!(project.results.is_some());
}

#[test]
fn prescribed_sprinkler_outside_the_active_area_is_rejected() {
    let mut host = support::build_tree().expect("tree demo");
    // The tree's area holds only the four sprinklers of the far branch; pick a
    // sprinkler from another branch by running one calculation first so the
    // numbering is available.
    assert!(dispatch(&mut host, "SPRI_CALC"));
    let project = load(&mut host);
    let area = project
        .design_areas
        .iter()
        .find(|area| !area.members.is_empty())
        .expect("area");
    let outside = project
        .network
        .emitters
        .values()
        .find(|emitter| !area.members.contains(&emitter.id))
        .expect("emitter outside the area")
        .number
        .clone();
    assert!(dispatch(
        &mut host,
        &format!("SPRI_SCHLUESSEL sprinkler {outside}")
    ));
    let errors = host.errors.join("\n");
    assert!(
        errors.contains("not in the active design area"),
        "membership validation missing: {errors}"
    );
}

#[test]
fn favourability_never_adds_design_areas_on_calc() {
    // Design areas are never compared;
    // günstigste/ungünstigste is a report-cover field only. With no area
    // number and several areas, SPRI_CALC must leave the areas alone (the
    // choice dialog owns the pick) instead of generating a new area.
    let mut host = support::build_tree().expect("tree demo");
    let near: Vec<_> = [3.0, 6.0, 9.0, 12.0]
        .map(|y| [5.0_f64, y, 4.0])
        .iter()
        .filter_map(|point| support::sprinkler_handle_at(&host, *point))
        .collect();
    assert_eq!(near.len(), 4, "near branch sprinklers");
    let list = near
        .iter()
        .map(|handle| handle.value().to_string())
        .collect::<Vec<_>>()
        .join(",");
    assert!(dispatch(
        &mut host,
        &format!("SPRI_DESIGNAREA_APPLY 2|{list}")
    ));
    let mut project = load(&mut host);
    project.header.active_area_number = String::new();
    project.header.active_area_favourability = spri_model::AreaFavourability::MostFavourable;
    project.header.design_area_m2 = 72.0;
    persist::save_project(&mut host, &project).expect("save header");
    assert_eq!(load(&mut host).design_areas.len(), 2);

    for _ in 0..2 {
        dispatch(&mut host, "SPRI_CALC");
    }
    assert_eq!(
        load(&mut host).design_areas.len(),
        2,
        "SPRI_CALC must not append search areas"
    );
}
