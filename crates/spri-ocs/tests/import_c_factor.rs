//! The import path keeps each pipe's stored
//! C-factor, so the plugin solve equals the crate path (`import/dwg.rs` →
//! `solve_project`).

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_calc::CalcOptions;
use spri_hydraulics::CompatProfile;
use spri_model::ids::{EmitterId, NodeId, PipeId, SupplyId};
use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind};
use spri_model::units::{Length, Pressure};
use spri_model::{FittingKind, Project};

fn imported_project() -> Project {
    let mut project = Project::new();
    project.tables = spri_catalog::project_tables::native_default_tables();
    project.header.standard = "VdS CEA 4001".to_string();
    project.header.hazard_class = "OH1".to_string();
    project.header.design_density_mm_min = 5.0;
    project.header.design_area_m2 = 72.0;

    let source = NodeId::new();
    let head = NodeId::new();
    let mut node = Node::new(source, "E0");
    node.position = Some([0.0, 0.0, 0.0]);
    project.network.insert_node(node);
    let mut node = Node::new(head, "S1");
    node.position = Some([200.0, 0.0, 0.0]);
    project.network.insert_node(node);

    let mut supply = Supply::new(SupplyId::new(), "E0", source);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(5.0));
    project.network.insert_supply(supply);

    let mut pipe = Pipe::new(PipeId::new(), "R1", source, head, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.length = Length::from_m(200.0);
    pipe.c_factor = Some(100.0);
    pipe.automatic_fittings = false;
    pipe.fittings = Vec::new();
    project.network.insert_pipe(pipe);

    let mut sprinkler = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, head);
    sprinkler.k_factor = spri_model::KFactor::from_l_min_bar(80.0, 0.5);
    sprinkler.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(sprinkler);
    // The marker the import writes; the importer leaves the pipe series empty.
    project.legacy.insert(
        "dwg.import.source".to_string(),
        serde_json::json!("the imported DWG ItDb* objects"),
    );
    project
}

#[test]
fn stored_c_factor_survives_the_plugin_import_path() {
    let project = imported_project();
    let crate_results = spri_calc::solve_project(
        &project,
        &CalcOptions::with_profile(CompatProfile::Production),
    )
    .expect("crate path solves with C = 100");

    let mut host = support::HeadlessHost::new();
    spri_ocs::features::spricad_import::apply_project(&mut host, &project)
        .expect("apply the imported project through the plugin commands");
    spri_ocs::persist::save_project(&mut host, &project).expect("save project record");

    assert!(
        spri_ocs::SpriPlugin::new().dispatch(&mut host, "SPRI_CALC"),
        "SPRI_CALC handled"
    );
    assert!(
        host.errors.is_empty(),
        "SPRI_CALC errors: {:?}",
        host.errors
    );

    let solved = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let gathered_pipe = solved
        .network
        .pipes
        .values()
        .find(|pipe| pipe.nominal_dn == 50)
        .expect("pipe in the gathered network");
    assert_eq!(
        gathered_pipe.c_factor,
        Some(100.0),
        "the stored element C-factor must win over the project default"
    );
    assert!(
        gathered_pipe
            .fittings
            .iter()
            .all(|count| count.kind != FittingKind::Sonstiges),
        "no fabricated fittings"
    );

    let results = solved.results.as_ref().expect("stored results");
    let plugin_demand = results.summary.total_demand.l_min();
    let crate_demand = crate_results.summary.total_demand.l_min();
    assert!(
        (plugin_demand - crate_demand).abs() < 1e-6,
        "plugin path {plugin_demand} l/min vs crate path {crate_demand} l/min"
    );

    // A dropped C (120 instead of 100) would move the demand by ~5 %.
    let mut default_c = project.clone();
    for pipe in default_c.network.pipes.values_mut() {
        pipe.c_factor = None;
    }
    let default_results = spri_calc::solve_project(
        &default_c,
        &CalcOptions::with_profile(CompatProfile::Production),
    )
    .expect("crate path with the project default");
    assert!(
        (default_results.summary.total_demand.l_min() - crate_demand).abs() > 1.0,
        "the fixture must distinguish C = 100 from the project default"
    );
}
