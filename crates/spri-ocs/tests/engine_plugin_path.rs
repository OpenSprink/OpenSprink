//! The plugin's calculation path and the engine give the same numbers (`docs/` §9.4).
//!
//! One project with the elements the engine treats specially — branches, a
//! nozzle with exponent 0.4, a sprinkler with an undrawn connection, a fixed-flow hydrant — is
//! applied through the plugin's own commands and calculated with `SPRI_CALC`. The gathered
//! project the plugin stores is then solved directly with `spri_calc::solve_project`, and every
//! stored result must equal the direct one. (A zero-length pipe is a topology error in a drawing;
//! zero-length connectors come from file imports and are covered by `spri-calc`'s
//! `engine_continuity` tests.)

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_calc::CalcOptions;
use spri_hydraulics::CompatProfile;
use spri_model::ids::{EmitterId, NodeId, PipeId, SupplyId};
use spri_model::network::{
    Emitter, EmitterConnection, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind,
};
use spri_model::units::{Flow, Length, Pressure};
use spri_model::{KFactor, Project};

fn add_node(project: &mut Project, number: &str, x: f64, y: f64, z: f64) -> NodeId {
    let id = NodeId::new();
    let mut node = Node::new(id, number);
    node.position = Some([x, y, z]);
    node.elevation = Length::from_m(z);
    project.network.insert_node(node);
    id
}

fn add_pipe(project: &mut Project, number: &str, from: NodeId, to: NodeId, dn: i32, length_m: f64) {
    let mut pipe = Pipe::new(PipeId::new(), number, from, to, PipeRole::Strangrohr);
    pipe.nominal_dn = dn;
    pipe.length = Length::from_m(length_m);
    pipe.automatic_fittings = false;
    pipe.fittings = Vec::new();
    project.network.insert_pipe(pipe);
}

fn add_emitter(
    project: &mut Project,
    number: &str,
    kind: EmitterKind,
    node: NodeId,
    k: f64,
    exponent: f64,
) -> EmitterId {
    let mut emitter = Emitter::new(EmitterId::new(), number, kind, node);
    emitter.k_factor = KFactor::from_l_min_bar(k, exponent);
    emitter.min_pressure = Some(Pressure::from_bar(0.5));
    let id = emitter.id;
    project.network.insert_emitter(emitter);
    id
}

/// Feed E0 → main (DN80) → tee T; branch A (DN50) to two sprinklers; branch B (DN40) to a nozzle (n = 0.4) and a sprinkler with a 1.2 m DN25
/// connection; a 150 l/min hydrant on the tee side.
fn project() -> Project {
    let mut project = Project::new();
    project.tables = spri_catalog::project_tables::native_default_tables();
    project.header.standard = "VdS CEA 4001".to_string();
    project.header.hazard_class = "OH1".to_string();
    project.header.design_density_mm_min = 5.0;
    project.header.design_area_m2 = 72.0;

    let e0 = add_node(&mut project, "E0", 0.0, 0.0, 0.0);
    let t = add_node(&mut project, "T", 30.0, 0.0, 3.0);
    let a1 = add_node(&mut project, "A1", 30.0, 6.0, 3.0);
    let a2 = add_node(&mut project, "A2", 30.0, 12.0, 3.0);
    let b1 = add_node(&mut project, "B1", 36.0, 0.0, 3.5);
    let b2 = add_node(&mut project, "B2", 42.0, 0.0, 3.5);
    let h = add_node(&mut project, "H", 30.0, -4.0, 3.0);

    let mut supply = Supply::new(SupplyId::new(), "E0", e0);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(5.0));
    project.network.insert_supply(supply);

    add_pipe(&mut project, "Z 1-1", e0, t, 80, 30.0);
    add_pipe(&mut project, "A 1-1", t, a1, 50, 6.0);
    add_pipe(&mut project, "A 1-2", a1, a2, 50, 6.0);
    add_pipe(&mut project, "B 1-1", t, b1, 40, 6.0);
    add_pipe(&mut project, "B 1-2", b1, b2, 40, 6.0);
    add_pipe(&mut project, "H 1-1", t, h, 50, 4.0);

    add_emitter(&mut project, "S1", EmitterKind::Sprinkler, a1, 80.0, 0.5);
    add_emitter(&mut project, "S2", EmitterKind::Sprinkler, a2, 80.0, 0.5);
    add_emitter(&mut project, "D1", EmitterKind::Nozzle, b1, 30.0, 0.4);
    let s3 = add_emitter(&mut project, "S3", EmitterKind::Sprinkler, b2, 115.0, 0.5);
    project
        .network
        .emitters
        .get_mut(&s3)
        .expect("S3")
        .connection = Some(EmitterConnection {
        equivalent_length_m: 1.2,
        nominal_dn: 25,
        c_factor: None,
        height_m: 0.0,
        elbow_count: 0,
        series: None,
    });
    let hydrant = add_emitter(&mut project, "H1", EmitterKind::Hydrant, h, 150.0, 0.5);
    project
        .network
        .emitters
        .get_mut(&hydrant)
        .expect("H1")
        .min_flow = Flow::from_l_min(150.0);
    project.legacy.insert(
        "dwg.import.source".to_string(),
        serde_json::json!("the imported DWG ItDb* objects"),
    );
    project
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol * (1.0 + a.abs().max(b.abs()))
}

#[test]
fn spri_calc_equals_the_engine_on_the_gathered_project() {
    let mut host = support::HeadlessHost::new();
    let original = project();
    spri_ocs::features::spricad_import::apply_project(&mut host, &original)
        .expect("apply the project through the plugin commands");
    spri_ocs::persist::save_project(&mut host, &original).expect("save project record");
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
    let stored = solved.results.clone().expect("stored results");
    let mut gathered = solved.clone();
    gathered.results = None;
    let direct = spri_calc::solve_project(
        &gathered,
        &CalcOptions::with_profile(CompatProfile::Production),
    )
    .expect("the engine solves the gathered project");

    // Every element of the source model reached the plugin's model.
    assert_eq!(
        gathered.network.emitters.len(),
        original.network.emitters.len()
    );
    assert!(gathered.network.pipes.len() >= original.network.pipes.len());

    assert!(!stored.emitter.is_empty());
    for (id, a) in &stored.emitter {
        let b = &direct.emitter[id];
        assert!(close(a.flow.l_min(), b.flow.l_min(), 1e-9), "emitter flow");
        assert!(
            close(a.pressure.bar(), b.pressure.bar(), 1e-9),
            "emitter pressure"
        );
        assert_eq!(a.connected, b.connected);
    }
    for (id, a) in &stored.pipe {
        let b = &direct.pipe[id];
        assert!(close(a.flow.l_min(), b.flow.l_min(), 1e-9), "pipe flow");
        assert!(
            close(a.friction_loss.bar(), b.friction_loss.bar(), 1e-9),
            "pipe friction"
        );
        assert!(close(a.velocity_m_s, b.velocity_m_s, 1e-9), "pipe velocity");
    }
    for (id, a) in &stored.node {
        let b = &direct.node[id];
        assert!(
            close(a.pressure.bar(), b.pressure.bar(), 1e-9),
            "node pressure"
        );
    }
    assert!(close(
        stored.summary.total_supply.l_min(),
        direct.summary.total_supply.l_min(),
        1e-9
    ));

    // The numbers are physical: every sprinkler and the nozzle discharge, the hydrant takes its
    // 150 l/min, and the supply delivers exactly what leaves the network.
    // The plugin renumbers drawn elements; find each emitter by where it sits.
    let at = |x: f64, y: f64| {
        let id = gathered
            .network
            .emitters
            .values()
            .find(|emitter| {
                gathered.network.nodes[&emitter.node]
                    .position
                    .is_some_and(|p| (p[0] - x).abs() < 1e-6 && (p[1] - y).abs() < 1e-6)
            })
            .unwrap_or_else(|| panic!("emitter at ({x}, {y})"))
            .id;
        &stored.emitter[&id]
    };
    let by_number = |number: &str| match number {
        "S1" => at(30.0, 6.0),
        "S2" => at(30.0, 12.0),
        "D1" => at(36.0, 0.0),
        "S3" => at(42.0, 0.0),
        "H1" => at(30.0, -4.0),
        other => panic!("unknown {other}"),
    };
    for number in ["S1", "S2", "D1", "S3"] {
        assert!(by_number(number).flow.l_min() > 10.0, "{number} discharges");
    }
    assert!((by_number("H1").flow.l_min() - 150.0).abs() < 1e-9);
    let out: f64 = stored.emitter.values().map(|e| e.flow.l_min()).sum();
    assert!((stored.summary.total_supply.l_min() - out).abs() < 1e-6);
    // The nozzle follows its own law q = K·p^0.4.
    let d1 = by_number("D1");
    assert!((d1.flow.l_min() - 30.0 * d1.pressure.bar().powf(0.4)).abs() < 1e-6);
}
