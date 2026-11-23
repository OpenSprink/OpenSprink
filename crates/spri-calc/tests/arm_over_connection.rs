//! The arm-over connection law: elbows are priced with the project's elbow equivalent length
//! and the chosen pipe series supplies the inner diameter (`graph.rs::connection_law`).

#![forbid(unsafe_code)]

use spri_calc::{required_supply_pressure_bar_with_table, CalcOptions};
use spri_catalog::{default_equivalent_table, pipe_variant};
use spri_model::network::{
    Emitter, EmitterConnection, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind,
};
use spri_model::units::{KFactor, Length, Pressure};
use spri_model::{EmitterId, NodeId, PipeId, Project, SupplyId};

/// A 10 m DN 50 feed pipe with one K 80 sprinkler whose arm-over is `connection`.
fn project(connection: Option<EmitterConnection>) -> Project {
    let mut project = Project::new();
    project.header.standard = "VdS CEA 4001".to_string();
    let feed = NodeId::new();
    project.network.insert_node(Node::new(feed, "E0"));
    let head = NodeId::new();
    project.network.insert_node(Node::new(head, "S1"));

    let mut supply = Supply::new(SupplyId::new(), "E0", feed);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(1.0));
    project.network.insert_supply(supply);

    let mut pipe = Pipe::new(
        PipeId::new(),
        "H1",
        feed,
        head,
        PipeRole::Hauptverteilerleitung,
    );
    pipe.nominal_dn = 50;
    pipe.inner_diameter = default_equivalent_table()
        .inner_diameter(50)
        .expect("DN 50 in the default table");
    pipe.length = Length::from_m(10.0);
    project.network.insert_pipe(pipe);

    let id = EmitterId::new();
    let mut emitter = Emitter::new(id, "S1", EmitterKind::Sprinkler, head);
    emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    emitter.min_pressure = Some(Pressure::from_bar(0.5));
    emitter.connection = connection;
    project.network.insert_emitter(emitter);
    project
}

fn connection(length_m: f64, dn: u32, elbows: u32, series: Option<&str>) -> EmitterConnection {
    EmitterConnection {
        equivalent_length_m: length_m,
        nominal_dn: dn,
        c_factor: None,
        height_m: 0.0,
        elbow_count: elbows,
        series: series.map(str::to_string),
    }
}

fn required(project: &Project) -> f64 {
    required_supply_pressure_bar_with_table(
        project,
        &default_equivalent_table(),
        &CalcOptions::default(),
        None,
        0.5,
    )
    .expect("required supply pressure")
}

#[test]
fn two_arm_over_elbows_add_the_project_elbow_equivalent_length() {
    let plain = required(&project(Some(connection(1.0, 32, 0, None))));
    let elbows = required(&project(Some(connection(1.0, 32, 2, None))));
    assert!(
        elbows > plain + 1e-6,
        "2 elbows must add loss: {plain} -> {elbows} bar"
    );
    // A second elbow doubles the added loss (one elbow versus two).
    let one = required(&project(Some(connection(1.0, 32, 1, None))));
    assert!((elbows - plain - 2.0 * (one - plain)).abs() < 1e-6);
}

#[test]
fn the_arm_over_series_chooses_the_inner_diameter() {
    let threaded = required(&project(Some(connection(10.0, 32, 0, Some("en10255")))));
    let thin = required(&project(Some(connection(10.0, 32, 0, Some("en10217")))));
    let thick = pipe_variant("VdS CEA 4001", "en10255")
        .and_then(|variant| variant.inner_diameter_mm(32))
        .expect("EN 10255 DN 32");
    let thin_id = pipe_variant("VdS CEA 4001", "en10217")
        .and_then(|variant| variant.inner_diameter_mm(32))
        .expect("EN 10217 DN 32");
    assert!(thin_id > thick);
    assert!(
        thin < threaded - 1e-6,
        "the larger EN 10217 bore must lose less: {threaded} -> {thin} bar"
    );
}
