//!  `gather` derives the automatic fittings from the same
//! standard source as the solver (`settings.standard`), never the header
//! mirror. A stale/imported record with header VdS and settings NFPA must
//! price the branch-counting convention in both places.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_geom::{FittingConvention, FittingOptions};
use spri_model::Project;
use spri_ocs::setup::dialog::{PluginSettings, Standard, SystemType};

fn load(host: &support::HeadlessHost) -> Project {
    spri_ocs::persist::load_project(host)
        .expect("load project")
        .expect("project record")
}

fn auto_counts(
    project: &Project,
    convention: FittingConvention,
) -> Vec<Vec<spri_model::FittingCount>> {
    let mut network = project.network.clone();
    spri_geom::apply_automatic_fittings_with_options(
        &mut network,
        FittingOptions {
            convention,
            price_sprinkler_fitting: PluginSettings::default().price_sprinkler_fitting,
        },
    );
    network
        .pipes
        .values()
        .map(|pipe| pipe.derived_fittings.clone())
        .collect()
}

#[test]
fn gather_and_solve_use_the_settings_fitting_convention() {
    let mut host = support::build_tree().expect("tree demo");
    let mut project = load(&host);
    // Deliberately stale: the header mirror says VdS, the run says NFPA.
    project.header.standard = Standard::Vds.label().to_string();
    // The run's standard is NFPA, so its variant tables are what the solve
    // reads. (`migrate_native_tables` still keys the *migration* on the header
    // mirror; an explicit snapshot keeps this fixture about the fitting
    // convention.)
    for variant in spri_catalog::pipe_variants(Standard::Nfpa.label()) {
        project
            .tables
            .set_pipe_variant(spri_catalog::project_tables::from_pipe_variant(
                &variant,
                Standard::Nfpa.label(),
                "test fixture",
            ));
    }
    project.legacy.insert(
        spri_ocs::setup::SETTINGS_KEY.to_string(),
        serde_json::to_value(PluginSettings {
            standard: Standard::Nfpa,
            system: SystemType::Wet,
            ..PluginSettings::default()
        })
        .expect("settings JSON"),
    );
    spri_ocs::persist::save_project(&mut host, &project).expect("save project");

    assert!(
        spri_ocs::SpriPlugin::new().dispatch(&mut host, "SPRI_CALC"),
        "SPRI_CALC handled"
    );
    assert!(
        host.errors.is_empty(),
        "SPRI_CALC errors: {:?}",
        host.errors
    );
    let solved = load(&host);
    assert!(solved.results.is_some(), "SPRI_CALC stores results");

    // The stored (post-gather, post-solve) counts must be the settings
    // standard's convention, not the header's.
    let settings_counts = auto_counts(&solved, FittingConvention::for_standard("NFPA 13"));
    let header_counts = auto_counts(&solved, FittingConvention::for_standard("VdS CEA 4001"));
    let stored: Vec<Vec<spri_model::FittingCount>> = solved
        .network
        .pipes
        .values()
        .map(|pipe| pipe.derived_fittings.clone())
        .collect();
    assert_eq!(
        stored, settings_counts,
        "gather/solve must use the settings standard (NFPA), not the header (VdS)"
    );
    assert_ne!(
        header_counts, settings_counts,
        "the fixture must distinguish the two fitting conventions"
    );

    //  SPRI_CHECK prints the counts the calculation used
    // (NFPA), not the default convention.
    let expected = spri_geom::applied_summary_with_options(
        &solved.network,
        FittingOptions {
            convention: FittingConvention::for_standard("NFPA 13"),
            price_sprinkler_fitting: PluginSettings::default().price_sprinkler_fitting,
        },
    );
    assert!(
        spri_ocs::SpriPlugin::new().dispatch(&mut host, "SPRI_CHECK"),
        "SPRI_CHECK handled"
    );
    let line = host
        .info
        .iter()
        .find(|line| line.contains("automatic fittings"))
        .unwrap_or_else(|| panic!("SPRI_CHECK fitting summary missing: {:?}", host.info));
    assert!(
        line.contains(&format!("{}×90° elbow", expected.elbows_90))
            && line.contains(&format!("{} tee", expected.tees)),
        "SPRI_CHECK must print the project's counts {expected:?}, got {line}"
    );
}

#[test]
fn migration_captures_the_settings_standard_variants() {
    //  item 9: `apply_stored_fittings` canonicalises a legacy
    // `DIN` series with the settings standard; the table migration must read
    // the same standard, or the captured variant set does not match the
    // series and `sync_derived_inner_diameters` zeroes the cache.
    let mut host = support::build_tree().expect("tree demo");
    let mut project = load(&host);
    project.header.standard = Standard::Vds.label().to_string();
    project.legacy.insert(
        spri_ocs::setup::SETTINGS_KEY.to_string(),
        serde_json::to_value(PluginSettings {
            standard: Standard::Nfpa,
            system: SystemType::Wet,
            ..PluginSettings::default()
        })
        .expect("settings JSON"),
    );
    spri_ocs::persist::save_project(&mut host, &project).expect("save project");

    assert!(
        spri_ocs::SpriPlugin::new().dispatch(&mut host, "SPRI_CALC"),
        "SPRI_CALC handled"
    );
    assert!(
        host.errors.is_empty(),
        "SPRI_CALC errors: {:?}",
        host.errors
    );
    let solved = load(&host);
    assert!(solved.results.is_some(), "SPRI_CALC stores results");
    let variant = solved
        .tables
        .pipe_variant("sch40")
        .expect("the settings standard's Sch40 variant is captured");
    assert_eq!(variant.standard, Standard::Nfpa.label());
    assert!(
        solved.tables.unresolved.is_empty(),
        "no unrelated unresolved series: {:?}",
        solved.tables.unresolved
    );
    let series_pipes: Vec<_> = solved
        .network
        .pipes
        .values()
        .filter(|pipe| {
            pipe.material
                .as_deref()
                .is_some_and(|material| !material.trim().is_empty())
        })
        .collect();
    assert!(!series_pipes.is_empty(), "the fixture has series pipes");
    for pipe in series_pipes {
        assert!(
            pipe.inner_diameter.mm() > 0.0,
            "pipe {} (series {:?}, DN {}) lost its derived diameter",
            pipe.number,
            pipe.material,
            pipe.nominal_dn
        );
    }
}
