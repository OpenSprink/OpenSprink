//! Calculation orchestration (spri-calc): model + catalog → solver network →
//! results.
//!
//! # Entry points
//! * [`build_hyd_network`] — [`spri_model::Project`] + [`CatalogLookup`] +
//!   [`CalcOptions`] → [`HydNetwork`](spri_hydraulics::HydNetwork) +
//!   [`IdMap`] (index ↔ stable-id mapping, ideal-connector merges).
//! * [`solve_project`] — build + GGA solve + map back to
//!   [`spri_model::Results`].
//! * [`solve_scenario`] — a calculation run on top of the stored network:
//!   per-run overlays (active emitters, Sonderlänge, sprinkler types) plus the
//!   supply mode ([`CalcMode`], incl. the required-feed-pressure search)
//!   ([`scenario`]).
//!
//! The pipeline: pricing ([`pricing`]),
//! graph, reduction and results ([`engine`]), inverse modes ([`scenario`]).
//!
//! # Units
//! Everything crosses the boundary in SI (`spri_model` units: Pa, m³/s, m);
//! the solver converts to/from its native metric internally
//! (`spri_hydraulics` module docs).
#![forbid(unsafe_code)]

pub mod compare;
pub mod delivery;
pub mod engine;
pub mod error;
pub mod options;
pub mod pricing;
#[cfg(feature = "record")]
pub mod record;
pub mod scenario;
pub mod solve;

pub use engine::{build_hyd_network, IdMap};
pub use error::{CalcError, MissingSeriesRow};
pub use options::{valve_kind_from_anlagenart, CalcOptions};
pub use pricing::{
    inline_valve_loss_pipe, missing_inner_diameter_rows, missing_inner_diameter_rows_for,
    pipe_c_factor, pipe_hydraulic_length, pipe_hydraulic_lengths, pipe_inner_diameter_mm,
    PipeHydraulicLength,
};
pub use scenario::{
    emitter_required_flow_l_min, emitter_required_pressure_bar, required_supply_pressure_bar,
    required_supply_solution, search_worst_sprinkler, solve_scenario, worst_sprinkler, CalcMode,
    CalcScenario, MinPressureAtEmitters, ScenarioSolution, WorstSprinkler, WorstSprinklerSearch,
};
pub use solve::{
    apply_solved_fittings, apply_solved_fittings_for_standard, solve_project, NO_FLOW_RELATIVE,
};

/// The rebuilt engine, for the old-vs-new differential harness while
/// both engines exist. Not a stable API.
#[doc(hidden)]
pub fn solve_project_engine(
    project: &spri_model::Project,
    opts: &CalcOptions,
) -> Result<spri_model::Results, CalcError> {
    engine::solve_project(project, opts)
}

// Re-export the catalog lookup surface so CLI/tests can depend on one crate
// when they only need `&dyn CatalogLookup`.
pub use spri_catalog::CatalogLookup;

// ---------------------------------------------------------------------------
// Transitional test helpers
// ---------------------------------------------------------------------------
//
// The production API is `solve_project(&project, &opts)` and reads only
// `project.tables`. These helpers copy a catalog table into the project first,
// so the older solver tests (which each carried their own catalog) can keep
// testing the same values without a second production data path.

/// Copy one catalog table into a fresh [`ProjectTables`] (test helper).
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn project_tables_from_table(
    table: &spri_catalog::EquivalentLengthTable,
) -> spri_model::ProjectTables {
    let mut tables = spri_model::ProjectTables::default();
    tables.set_equivalent_table(spri_catalog::project_tables::from_equivalent_table(
        table,
        spri_model::TableSource::Manual {
            note: "test table".to_string(),
        },
        "test",
        "test",
    ));
    tables
}

/// Test helper: add a synthetic table row for every model pipe whose DN the
/// catalog table does not know. The row uses the in-memory `Pipe.inner_diameter`
/// that the random/regression fixtures set; production never does this.
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn augment_table_with_model_diameters(
    network: &spri_model::Network,
    tables: &mut spri_model::ProjectTables,
) {
    let Some(table) = tables.equivalent_length.as_mut() else {
        return;
    };
    let mut changed = false;
    for pipe in network.pipes.values() {
        let dn = pipe.nominal_dn;
        if dn <= 0 || table.row(dn).is_some() {
            continue;
        }
        let mm = pipe.inner_diameter.mm();
        if !(mm.is_finite() && mm > 0.0) {
            continue;
        }
        table.rows.push(spri_model::EquivalentRow {
            dn,
            inner_diameter_mm: mm,
            tee_m: 0.0,
            elbow_welded_m: 0.0,
            elbow_screwed_m: 0.0,
            elbow_45_m: None,
            gate_m: 0.0,
            check_m: 0.0,
            wet_alarm_m: 0.0,
            dry_alarm_m: 0.0,
            deluge_m: 0.0,
        });
        changed = true;
    }
    if changed {
        table.refresh_hash();
    }
}

/// Test helper: project tables from `table` plus every pipe variant of
/// `standard` (the production gather fills only the selected variants).
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn project_tables_for_standard(
    table: &spri_catalog::EquivalentLengthTable,
    standard: &str,
) -> spri_model::ProjectTables {
    let mut tables = project_tables_from_table(table);
    for variant in spri_catalog::pipe_variants(standard) {
        tables.set_pipe_variant(spri_catalog::project_tables::from_pipe_variant(
            &variant, standard, "test",
        ));
    }
    tables
}

/// [`build_hyd_network`] with a catalog table copied into the project first.
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn build_hyd_network_with_table(
    project: &spri_model::Project,
    table: &spri_catalog::EquivalentLengthTable,
    opts: &CalcOptions,
) -> Result<(spri_hydraulics::HydNetwork, IdMap), CalcError> {
    let mut project = project.clone();
    project.tables = project_tables_for_standard(
        table,
        opts.standard.as_deref().unwrap_or(&project.header.standard),
    );
    augment_table_with_model_diameters(&project.network.clone(), &mut project.tables);
    build_hyd_network(&project, opts)
}

/// [`solve_project`] with a catalog table copied into the project first.
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn solve_project_with_table(
    project: &spri_model::Project,
    table: &spri_catalog::EquivalentLengthTable,
    opts: &CalcOptions,
) -> Result<spri_model::Results, CalcError> {
    let mut project = project.clone();
    project.tables = project_tables_for_standard(
        table,
        opts.standard.as_deref().unwrap_or(&project.header.standard),
    );
    augment_table_with_model_diameters(&project.network.clone(), &mut project.tables);
    solve_project(&project, opts)
}

/// [`solve_scenario`] with a catalog table copied into the project first.
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn solve_scenario_with_table(
    project: &spri_model::Project,
    table: &spri_catalog::EquivalentLengthTable,
    opts: &CalcOptions,
    scenario: &CalcScenario,
) -> Result<ScenarioSolution, CalcError> {
    let mut project = project.clone();
    project.tables = project_tables_for_standard(
        table,
        opts.standard.as_deref().unwrap_or(&project.header.standard),
    );
    augment_table_with_model_diameters(&project.network.clone(), &mut project.tables);
    solve_scenario(&project, opts, scenario)
}

/// [`search_worst_sprinkler`] with a catalog table copied into the project first.
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn search_worst_sprinkler_with_table(
    project: &spri_model::Project,
    table: &spri_catalog::EquivalentLengthTable,
    opts: &CalcOptions,
    active: Option<&std::collections::BTreeSet<spri_model::EmitterId>>,
    upper_bound_bar: f64,
) -> Result<WorstSprinklerSearch, CalcError> {
    let mut project = project.clone();
    project.tables = project_tables_for_standard(
        table,
        opts.standard.as_deref().unwrap_or(&project.header.standard),
    );
    augment_table_with_model_diameters(&project.network.clone(), &mut project.tables);
    search_worst_sprinkler(&project, opts, active, upper_bound_bar)
}

/// [`required_supply_pressure_bar`] with a catalog table copied into the project first.
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn required_supply_pressure_bar_with_table(
    project: &spri_model::Project,
    table: &spri_catalog::EquivalentLengthTable,
    opts: &CalcOptions,
    active: Option<&std::collections::BTreeSet<spri_model::EmitterId>>,
    fallback_target_bar: f64,
) -> Result<f64, CalcError> {
    let mut project = project.clone();
    project.tables = project_tables_for_standard(
        table,
        opts.standard.as_deref().unwrap_or(&project.header.standard),
    );
    augment_table_with_model_diameters(&project.network.clone(), &mut project.tables);
    required_supply_pressure_bar(&project, opts, active, fallback_target_bar)
}

/// [`required_supply_solution`] with a catalog table copied into the project first.
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn required_supply_solution_with_table(
    project: &spri_model::Project,
    table: &spri_catalog::EquivalentLengthTable,
    opts: &CalcOptions,
    active: Option<&std::collections::BTreeSet<spri_model::EmitterId>>,
) -> Result<Option<ScenarioSolution>, CalcError> {
    let mut project = project.clone();
    project.tables = project_tables_for_standard(
        table,
        opts.standard.as_deref().unwrap_or(&project.header.standard),
    );
    augment_table_with_model_diameters(&project.network.clone(), &mut project.tables);
    required_supply_solution(&project, opts, active)
}

/// [`pipe_inner_diameter_mm`] against a catalog table copied into a temporary
/// [`ProjectTables`] (test helper).
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn pipe_inner_diameter_mm_with_table(
    standard: &str,
    table: &spri_catalog::EquivalentLengthTable,
    pipe: &spri_model::Pipe,
) -> Option<f64> {
    let mut tables = project_tables_for_standard(table, standard);
    if tables.inner_diameter_mm(pipe.nominal_dn).is_none() && pipe.inner_diameter.m() > 0.0 {
        if let Some(eq) = tables.equivalent_length.as_mut() {
            eq.rows.push(spri_model::EquivalentRow {
                dn: pipe.nominal_dn,
                inner_diameter_mm: pipe.inner_diameter.mm(),
                tee_m: 0.0,
                elbow_welded_m: 0.0,
                elbow_screwed_m: 0.0,
                elbow_45_m: None,
                gate_m: 0.0,
                check_m: 0.0,
                wet_alarm_m: 0.0,
                dry_alarm_m: 0.0,
                deluge_m: 0.0,
            });
            eq.refresh_hash();
        }
    }
    pipe_inner_diameter_mm(standard, &tables, pipe)
}

/// [`missing_inner_diameter_rows_for`] against a catalog table copied into a
/// temporary [`ProjectTables`] (test helper).
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn missing_inner_diameter_rows_for_table(
    project: &spri_model::Project,
    standard: &str,
    table: &spri_catalog::EquivalentLengthTable,
) -> Vec<MissingSeriesRow> {
    let mut tables = project_tables_for_standard(table, standard);
    augment_table_with_model_diameters(&project.network.clone(), &mut tables);
    missing_inner_diameter_rows_for(project, standard, &tables)
}

/// [`pipe_hydraulic_length`] against a catalog table copied into a temporary
/// [`ProjectTables`] (test helper).
#[doc(hidden)]
#[cfg(feature = "test-support")]
pub fn pipe_hydraulic_length_with_table(
    project: &spri_model::Project,
    table: &spri_catalog::EquivalentLengthTable,
    opts: &CalcOptions,
    pipe: &spri_model::Pipe,
) -> Result<PipeHydraulicLength, CalcError> {
    let mut project = project.clone();
    project.tables = project_tables_for_standard(
        table,
        opts.standard.as_deref().unwrap_or(&project.header.standard),
    );
    augment_table_with_model_diameters(&project.network.clone(), &mut project.tables);
    pipe_hydraulic_length(&project, &project.tables, opts, pipe)
}
