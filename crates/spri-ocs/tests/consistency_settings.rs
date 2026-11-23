//!  — project settings stored in more than one place.
//!
//! The design rules of a project live four times: the compiled-in standard
//! table (`spri-design`), the project's `tables.standard_basis` snapshot
//! (captured once from the tables), the `ProjectHeader` mirror
//! (`standard`, `hazard_class`, `design_density_mm_min`, `design_area_m2`, …)
//! and the plugin settings in `project.legacy["ocs.plugin_settings"]`.
//! `design_basis` prefers the snapshot whenever its standard matches, so a
//! later change of the hazard class or of the header density/area is ignored
//! by the standard check, the panel summary and the report.
//!
//! Run: `cargo test -p spri-ocs --test consistency_settings`

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_ocs::persist;
use spri_ocs::setup::Standard;
use spri_ocs::setup::{current_state, persist_to_drawing};

fn run(host: &mut support::HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn calc(host: &mut support::HeadlessHost) {
    assert!(run(host, "SPRI_CALC"), "SPRI_CALC handled");
    let errors = host.take_errors();
    assert!(errors.is_empty(), "SPRI_CALC must not error: {errors:?}");
}

fn project(host: &support::HeadlessHost) -> spri_model::Project {
    persist::load_project(host)
        .expect("read project")
        .expect("project record")
}

/// Store a VdS CE 4001 / LH project header the way the project dialog does.
fn store_lh_project(host: &mut support::HeadlessHost, density_mm_min: f64) {
    let (mut header, mut settings) = current_state();
    header.standard = Standard::Vds.label().to_string();
    header.hazard_class = "LH".to_string();
    header.design_density_mm_min = density_mm_min;
    header.design_area_m2 = 84.0;
    header.design_duration_min = 60.0;
    header.hose_allowance_l_min = 0.0;
    settings.standard = Standard::Vds;
    persist_to_drawing(host, &header, &settings).expect("store the project header");
}

// ---------------------------------------------------------------------------
// The captured standard basis outlives a density edit
// ---------------------------------------------------------------------------

/// `ensure_project_tables` captures `tables.standard_basis` once
/// (`persist/project.rs:145-153`) and never invalidates it. `design_basis`
/// returns the snapshot whenever `snapshot.standard == standard`
/// (`spri-design/src/basis.rs:168-175`), ignoring the live header overrides.
/// Changing the design density (or area, duration, hose allowance, hazard
/// class) in the project dialog therefore leaves the standard check, the panel
/// summary and the report on the old value — a wrong required flow and a wrong
/// verdict.
#[test]
fn design_basis_follows_a_design_density_edit() {
    let mut host = support::build_tree().expect("tree demo");
    store_lh_project(&mut host, 2.25);
    assert!(run(&mut host, "SPRI_CALC"), "calculate once");
    assert!(host.take_errors().is_empty());

    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let snapshot = project
        .tables
        .standard_basis
        .as_ref()
        .expect("the first calculation captured the standard basis");
    assert_eq!(snapshot.design_density_mm_min, Some(2.25));

    // The user raises the design density to 5.0 mm/min in the project dialog.
    store_lh_project(&mut host, 5.0);
    assert!(run(&mut host, "SPRI_CHECK"));

    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let basis =
        spri_design::design_basis(spri_design::Standard::VdsCea4001, &project).expect("basis");
    assert_eq!(
        basis.design_density_mm_min,
        Some(5.0),
        "the check/report still use the snapshot density {basis:?}",
        basis = basis.design_density_mm_min
    );

    // For contrast: without the snapshot the same project yields the new value.
    let mut live = project.clone();
    live.tables.standard_basis = None;
    let live_basis =
        spri_design::design_basis(spri_design::Standard::VdsCea4001, &live).expect("live basis");
    assert_eq!(live_basis.design_density_mm_min, Some(5.0));
}

// ---------------------------------------------------------------------------
// A standard change is caught by the snapshot guard
// ---------------------------------------------------------------------------

/// The snapshot is ignored when its standard differs, so switching the
/// standard in the project dialog does take effect. This pins the guard that
/// keeps stale settings a *within-one-standard* problem only.
#[test]
fn design_basis_follows_a_standard_change() {
    let mut host = support::build_tree().expect("tree demo");
    store_lh_project(&mut host, 2.25);
    assert!(run(&mut host, "SPRI_CALC"), "calculate once");
    assert!(host.take_errors().is_empty());

    let (mut header, mut settings) = current_state();
    header.standard = Standard::Nfpa.label().to_string();
    header.hazard_class = "Ordinary Group 1".to_string();
    header.design_density_mm_min = 0.0;
    header.design_area_m2 = 0.0;
    header.design_duration_min = 0.0;
    settings.standard = Standard::Nfpa;
    persist_to_drawing(&mut host, &header, &settings).expect("store NFPA");
    assert!(run(&mut host, "SPRI_CHECK"));

    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let basis = spri_design::design_basis(spri_design::Standard::Nfpa13_2025, &project)
        .expect("nfpa basis");
    assert_eq!(basis.standard, spri_design::Standard::Nfpa13_2025);
    assert_ne!(
        basis.design_density_mm_min,
        Some(2.25),
        "the NFPA basis is not the VdS snapshot"
    );
}

// ---------------------------------------------------------------------------
// `header.standard` vs the settings standard
// ---------------------------------------------------------------------------

/// The applied standard lives twice: `project.header.standard` (the dialog's
/// mirror and the project's own record) and
/// `project.legacy["ocs.plugin_settings"].standard` (`settings_of`, the one
/// source for every calculation decision). `SPRI_PROJECT_APPLY` writes both,
/// and an import can leave the header empty while the settings fall back to
/// VdS.
///
/// Readers:
/// * **settings**: the pipe/fitting/valve tables (`calc::gather`
///   `settings_of(&project).standard`, `pipe_inner_diameter_mm`,
///   `fitting_options`), the velocity limit, the run snapshot.
/// * **header**: `calc::add_flex_hose` (`calc/mod.rs`), the standard-basis
///   capture (`persist/project.rs`), the symbol library
///   (`draw/symbols.rs`), the pipe-volume display (`features/pipe_volume.rs`),
///   the project fitting convention and `spri_design::Standard::from_project`
///   (guarded in `calc/design.rs` by the run snapshot's standard).
///
/// `vk27b-dn15` at 1000 mm is published as 5.5 m under VdS and 13.7 m under
/// UL/NFPA (`data/flex_hoses/*.toml`). This test runs the same drawing twice,
/// once with both copies on VdS and once with only the header on NFPA: the
/// calculation must price the hose per the **applied** standard (the settings),
/// but it follows the header mirror instead — while the pipe bore still comes
/// from the VdS table. A record whose copies disagree therefore mixes two
/// standards.
#[test]
fn the_flex_hose_is_priced_per_the_header_not_the_applied_standard() {
    let published_vds =
        spri_catalog::flex_hoses::flex_equivalent_length_m("vk27b-dn15", 1000, "VdS CEA 4001")
            .expect("VdS value");
    let published_ul =
        spri_catalog::flex_hoses::flex_equivalent_length_m("vk27b-dn15", 1000, "NFPA 13")
            .expect("UL value");

    let flex_length = |header: &str| -> f64 {
        let mut host = support::build_tree().expect("tree demo");
        store_lh_project(&mut host, 2.25);
        let sprinkler = support::sprinkler_handle_at(&host, [20.0, 12.0, 4.0]).expect("sprinkler");
        let mut stamp = match persist::read_stamp(&host, sprinkler).expect("read stamp") {
            Some(spri_ocs::persist::EntityStamp::Emitter(stamp)) => stamp,
            other => panic!("sprinkler stamp: {other:?}"),
        };
        stamp
            .extra
            .insert("flex".to_string(), "vk27b-dn15".to_string());
        stamp
            .extra
            .insert("flexlen".to_string(), "1000".to_string());
        let id = stamp.id;
        persist::write_stamp(
            &mut host,
            sprinkler,
            &spri_ocs::persist::EntityStamp::Emitter(stamp),
        )
        .expect("write the hose");
        if header != "VdS CEA 4001" {
            let mut record = project(&host);
            record.header.standard = header.to_string();
            persist::save_project(&mut host, &record).expect("write the header");
        }
        assert!(run(&mut host, "SPRI_CALC"));
        assert!(host.take_errors().is_empty(), "{:?}", host.errors);
        let model = project(&host);
        // Control: the pipe tables keep the settings standard (VdS), so the
        // bore is the VdS one in both runs.
        let pipe = model
            .network
            .pipes
            .values()
            .find(|pipe| pipe.material.is_some())
            .expect("a pipe");
        let settings_standard = spri_ocs::setup::current_state().1.standard.label();
        assert_eq!(settings_standard, "VdS CEA 4001", "the settings stay VdS");
        let bore = spri_calc::pipe_inner_diameter_mm(settings_standard, &model.tables, pipe)
            .expect("the VdS table has this DN");
        assert!((pipe.inner_diameter.mm() - bore).abs() < 1e-6);
        model.network.emitters[&id]
            .connection
            .as_ref()
            .expect("connection")
            .equivalent_length_m
    };

    let vds = flex_length("VdS CEA 4001");
    assert!(
        (vds - published_vds).abs() < 1e-9,
        "control: VdS prices {published_vds} m, got {vds}"
    );
    let nfpa = flex_length("NFPA 13");
    assert!(
        (nfpa - published_vds).abs() < 1e-9,
        "the applied standard (VdS) prices {published_vds} m; the header mirror made it {nfpa} m \
         (UL column {published_ul} m)"
    );
}

/// The guard that keeps the normal path safe: an imported project has no
/// `header.standard` (the `.SPR` importer does not store it), the settings
/// default to VdS, and `SPRI_CHECK` still works because `calc::design` overlays
/// the run snapshot's standard before calling `spri_design::check`. A **direct**
/// `spri_design::check` on the same project has no guard: it reads the header
/// and fails (`DesignError::MissingStandard`). Nothing in the plugin calls it
/// that way today, so this is a latent reader, not a live wrong result.
#[test]
fn an_empty_header_standard_still_checks_with_the_run_standard() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let mut record = project(&host);
    record.header.standard.clear();
    persist::save_project(&mut host, &record).expect("write the header");

    assert!(run(&mut host, "SPRI_CHECK"));
    assert!(
        host.take_errors().is_empty(),
        "the check uses the run snapshot's standard, not the empty header"
    );
    // The calculation stores the applied standard in the empty header.
    calc(&mut host);
    let checked = project(&host);
    let results = checked.results.as_ref().expect("results");
    let supply = spri_design::SupplyBoundary {
        required_bar: None,
        available_bar: None,
        reserve_bar: None,
    };
    let direct = spri_design::check(&checked, results, &supply);
    // The header now names the applied standard (filled on load); a missing
    // hazard class is a real input gap, not this inconsistency.
    assert!(
        !matches!(direct, Err(spri_design::DesignError::MissingStandard)),
        "a bare header must not lose the applied standard: {direct:?}"
    );
    assert_eq!(checked.header.standard, "VdS CEA 4001");
}
