//! An imported 5.23 drawing stores no supply value. `SPRI_CALC` then calculates the
//! pressure and flow the source must deliver, so the designer can choose the pump
//! .

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_model::ids::{EmitterId, NodeId, PipeId, SupplyId};
use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply};
use spri_model::units::{Length, Pressure};
use spri_model::Project;

fn imported_project() -> Project {
    let mut project = Project::new();
    project.tables = spri_catalog::project_tables::native_default_tables();
    project.header.standard = "VdS CEA 4001".to_string();
    project.header.design_density_mm_min = 5.0;
    project.header.design_area_m2 = 72.0;

    let source = NodeId::new();
    let head = NodeId::new();
    let mut node = Node::new(source, "E0");
    node.position = Some([0.0, 0.0, 0.0]);
    project.network.insert_node(node);
    let mut node = Node::new(head, "S1");
    node.position = Some([20.0, 0.0, 0.0]);
    project.network.insert_node(node);

    // The drawing names the feed-in but stores no value.
    let mut supply = Supply::new(SupplyId::new(), "E0", source);
    supply.defined = false;
    project.network.insert_supply(supply);

    let mut pipe = Pipe::new(PipeId::new(), "R1", source, head, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.length = Length::from_m(20.0);
    project.network.insert_pipe(pipe);

    let mut sprinkler = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, head);
    sprinkler.k_factor = spri_model::KFactor::from_l_min_bar(80.0, 0.5);
    sprinkler.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(sprinkler);
    project
}

#[test]
fn calc_without_a_supply_value_calculates_the_required_supply() {
    let mut host = support::HeadlessHost::new();
    let project = imported_project();
    spri_ocs::features::spricad_import::apply_project(&mut host, &project)
        .expect("apply the imported project");
    spri_ocs::persist::save_project(&mut host, &project).expect("save project record");
    let plugin = spri_ocs::SpriPlugin::new();

    assert!(plugin.dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert!(
        host.interactive.is_none(),
        "no dialog: the run determines the supply"
    );
    let required = host
        .info
        .iter()
        .find(|line| line.contains("required at the source"))
        .unwrap_or_else(|| panic!("info: {:?}", host.info));
    assert!(required.contains("bar"), "{required}");
    let solved = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let results = solved.results.expect("stored results");
    // The sprinkler gets exactly its required flow: K 80 at 0.5 bar.
    let emitter = results.emitter.values().next().expect("one sprinkler");
    let required_flow = 80.0 * 0.5_f64.sqrt();
    assert!(
        (emitter.flow.l_min() - required_flow).abs() < 0.5,
        "sprinkler flow {} vs required {required_flow}",
        emitter.flow.l_min()
    );
}
