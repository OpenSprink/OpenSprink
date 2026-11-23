//! Snapshot test: a hand-made 5-pipe example project serialized to JSON.
//!
//! The example is deliberately synthetic (no external sample data) and
//! exercises every part of the persisted shape: header, full network
//! (all roles, fittings, geometry provenance), design area, results, legacy
//! overflow (model persistence contract).

use spri_model::{
    CurvePoint, DesignArea, DesignAreaId, Emitter, EmitterId, EmitterKind, FittingCount,
    FittingKind, Flow, GeometrySource, KFactor, Length, Node, NodeId, NodeResult, Pipe, PipeId,
    PipeRole, Pressure, Project, Pump, PumpId, Results, Summary, Supply, SupplyId, SupplyKind,
    SupplyPoint, Valve, ValveId, ValveKind, Warning,
};
use uuid::Uuid;

fn uuid(tag: u128) -> Uuid {
    Uuid::from_u128(tag)
}

/// Hand-made example: supply → main → two branches with a riser, 5 pipes,
/// 2 sprinklers, 1 pump-backed supply, 1 wet alarm valve, results present.
fn example_project() -> Project {
    let mut project = Project::new();
    project.header.project_number = "EX-0001".into();
    project.header.operator = "Example Betreiber GmbH".into();
    project.header.street = "Musterstraße 1".into();
    project.header.city = "12345 Musterstadt".into();
    project.header.object_name = "Logistikzentrum".into();
    project.header.building_name = "Halle A".into();
    project.header.date = "05.11.26".into();
    project.header.clerk = "Muster".into();
    project.header.storage_type = "Regal".into();
    project.header.storage_class = "BG 4.X".into();
    project.header.standard = "VdS CEA 4001".into();
    project.header.hazard_class = "mittlere Gefahr".into();
    project.header.design_density_mm_min = 10.0;
    project.header.design_area_m2 = 260.0;
    project.header.design_duration_min = 60.0;
    project.header.hose_allowance_l_min = 400.0;
    project.header.c_value_default = 120.0;
    project.header.pipe_standard = "DIN 2448/2458".into();

    let net = &mut project.network;

    // Nodes: supply, main start, main end, branch end, riser top.
    let node_specs: [(Uuid, &str, f64, f64); 5] = [
        (uuid(0x1000), "K0", 0.0, 0.0),  // supply node
        (uuid(0x1001), "K1", 4.5, 0.0),  // main start
        (uuid(0x1002), "K2", 12.5, 0.0), // main end
        (uuid(0x1003), "K3", 8.0, 6.0),  // branch end
        (uuid(0x1004), "K4", 8.0, 6.0),  // riser top (same plan position, +3 m z)
    ];
    for (id, number, x, y) in node_specs {
        let mut node = Node::new(NodeId::from_uuid(id), number);
        node.position = Some([x, y, 3.5]);
        node.elevation = Length::from_m(if number == "K4" { 6.5 } else { 3.5 });
        node.floor = Some("EG".into());
        node.geometry_source = GeometrySource::Stored;
        net.insert_node(node);
    }
    // A synthesized node: `.SPR`-style import provenance on display.
    let mut n_synth = Node::new(NodeId::from_uuid(uuid(0x1005)), "K5");
    n_synth.geometry_source = GeometrySource::RuleGenerated("branch-offset".into());
    n_synth.elevation = Length::from_m(6.5);
    net.insert_node(n_synth);

    let id = |n: u128| NodeId::from_uuid(uuid(n));

    // Pipes: R (branch), V (distribution), H (main), F (riser), Z (supply).
    let mut p1 = Pipe::new(
        PipeId::from_uuid(uuid(0x2001)),
        "Z1",
        id(0x1000),
        id(0x1001),
        PipeRole::Zuleitung,
    );
    p1.nominal_dn = 100;
    p1.inner_diameter = Length::from_mm(106.0);
    p1.length = Length::from_m(4.5);
    p1.material = Some("seamless".into());
    p1.geometry_source = GeometrySource::Stored;
    net.insert_pipe(p1);

    let mut p2 = Pipe::new(
        PipeId::from_uuid(uuid(0x2002)),
        "H1",
        id(0x1001),
        id(0x1002),
        PipeRole::Hauptverteilerleitung,
    );
    p2.nominal_dn = 80;
    p2.inner_diameter = Length::from_mm(85.0);
    p2.length = Length::from_m(8.0);
    p2.c_factor = Some(120.0);
    p2.fittings = vec![
        FittingCount::new(FittingKind::TStueck, 1),
        FittingCount::new(FittingKind::Bogen, 2),
    ];
    p2.extra_equivalent_length = Length::from_m(0.5);
    p2.geometry_source = GeometrySource::Stored;
    net.insert_pipe(p2);

    let mut p3 = Pipe::new(
        PipeId::from_uuid(uuid(0x2003)),
        "V1",
        id(0x1001),
        id(0x1003),
        PipeRole::Verteilerleitung,
    );
    p3.nominal_dn = 65;
    p3.inner_diameter = Length::from_mm(68.9);
    p3.length = Length::from_m(7.2);
    p3.fittings = vec![FittingCount::new(FittingKind::Bogen, 4)];
    p3.geometry_source = GeometrySource::Synthesized;
    net.insert_pipe(p3);

    let mut p4 = Pipe::new(
        PipeId::from_uuid(uuid(0x2004)),
        "R1.1",
        id(0x1003),
        id(0x1005),
        PipeRole::Strangrohr,
    );
    p4.nominal_dn = 32;
    p4.inner_diameter = Length::from_mm(35.8);
    p4.length = Length::from_m(3.0);
    p4.fittings = vec![FittingCount::new(FittingKind::Schieber, 1)];
    p4.geometry_source = GeometrySource::RuleGenerated("arm-over".into());
    net.insert_pipe(p4);

    let mut p5 = Pipe::new(
        PipeId::from_uuid(uuid(0x2005)),
        "F1",
        id(0x1004),
        id(0x1002),
        PipeRole::FallSteigrohr,
    );
    p5.nominal_dn = 50;
    p5.inner_diameter = Length::from_mm(54.0);
    p5.length = Length::from_m(9.5);
    p5.geometry_source = GeometrySource::Stored;
    net.insert_pipe(p5);

    // Sprinklers at the two branch ends.
    let mut s1 = Emitter::new(
        EmitterId::from_uuid(uuid(0x3001)),
        "S1",
        EmitterKind::Sprinkler,
        id(0x1005),
    );
    s1.label = "Sprinkler S1 Produktion".into();
    s1.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    s1.min_pressure = Some(Pressure::from_bar(0.5));
    s1.coverage_area_m2 = Some(10.0);
    s1.type_name = Some("Sprinkler S1 Produktion".into());
    net.insert_emitter(s1);

    let mut s2 = Emitter::new(
        EmitterId::from_uuid(uuid(0x3002)),
        "S2",
        EmitterKind::Sprinkler,
        id(0x1004),
    );
    s2.min_pressure = None; // policy default (design standard fills it)
    s2.coverage_area_m2 = Some(10.0);
    net.insert_emitter(s2);

    // Supply: fixed pressure, plus pump and wet alarm valve next to it.
    let mut supply = Supply::new(SupplyId::from_uuid(uuid(0x4001)), "E0", id(0x1000));
    supply.kind = SupplyKind::Curve(vec![
        SupplyPoint {
            flow: Flow::from_l_min(0.0),
            pressure: Pressure::from_bar(6.5),
        },
        SupplyPoint {
            flow: Flow::from_l_min(1500.0),
            pressure: Pressure::from_bar(4.0),
        },
    ]);
    net.insert_supply(supply);

    let mut pump = Pump::new(PumpId::from_uuid(uuid(0x5001)), "P1");
    pump.label = "Feuerlöschpumpe".into();
    pump.node = Some(id(0x1000));
    pump.speed = 1.0;
    pump.curve = vec![
        CurvePoint {
            flow: Flow::from_l_min(0.0),
            head_m: Length::from_m(70.0),
        },
        CurvePoint {
            flow: Flow::from_l_min(1500.0),
            head_m: Length::from_m(45.0),
        },
    ];
    net.insert_pump(pump);

    let mut valve = Valve::new(ValveId::from_uuid(uuid(0x6001)), "AV1", ValveKind::WetAlarm);
    valve.from = Some(id(0x1000));
    valve.to = Some(id(0x1001));
    valve.catalog_ref = Some("seamless.N_".into());
    net.insert_valve(valve);

    // Design area with both sprinklers as members.
    let mut area = DesignArea::new(
        DesignAreaId::from_uuid(uuid(0x7001)),
        "Deckenschutz",
        10.0,
        260.0,
    );
    area.storage_height_m = 0.0;
    area.max_protection_area_m2 = 9.0;
    area.sprinkler_count = 36;
    area.floor_count = 1;
    area.max_spacing_m = 3.0;
    area.members = vec![
        EmitterId::from_uuid(uuid(0x3001)),
        EmitterId::from_uuid(uuid(0x3002)),
    ];
    if let Some(e) = project
        .network
        .emitters
        .get_mut(&EmitterId::from_uuid(uuid(0x3001)))
    {
        e.design_area = Some(area.id);
    }
    if let Some(e) = project
        .network
        .emitters
        .get_mut(&EmitterId::from_uuid(uuid(0x3002)))
    {
        e.design_area = Some(area.id);
    }
    project.design_areas.push(area);

    // Results (as a solved run would store them).
    let mut results = Results::new("compat=Classic2009;c=120;hw=6.05e5");
    results.node.insert(
        NodeId::from_uuid(uuid(0x1000)),
        NodeResult {
            pressure: Pressure::from_bar(6.2),
            velocity_pressure: None,
            head_m: Some(Length::from_m(66.5)),
            connected: true,
        },
    );
    results.node.insert(
        NodeId::from_uuid(uuid(0x1005)),
        NodeResult {
            pressure: Pressure::from_bar(1.2),
            velocity_pressure: Some(Pressure::from_bar(0.08)),
            head_m: Some(Length::from_m(17.8)),
            connected: true,
        },
    );
    results.pipe.insert(
        PipeId::from_uuid(uuid(0x2004)),
        spri_model::PipeResult {
            flow: Flow::from_l_min(1131.4),
            velocity_m_s: 3.12,
            friction_loss: Pressure::from_bar(0.42),
            static_loss: Pressure::from_bar(0.098),
            total_loss: Pressure::from_bar(0.518),
        },
    );
    results.emitter.insert(
        EmitterId::from_uuid(uuid(0x3001)),
        spri_model::EmitterResult {
            flow: Flow::from_l_min(1131.4),
            pressure: Pressure::from_bar(1.2),
            connected: true,
        },
    );
    results.summary = Summary {
        total_demand: Flow::from_l_min(2262.8),
        total_supply: Flow::from_l_min(2270.0),
        min_node_pressure: Pressure::from_bar(1.2),
        max_node_pressure: Pressure::from_bar(6.2),
        iterations: Some(7),
        converged: true,
    };
    results.warnings.push(Warning {
        code: "velocity-high".into(),
        message: "pipe R1.1 velocity 3.12 m/s exceeds 5 m/s? no — under limit; example warning"
            .into(),
    });
    project.results = Some(results);

    // Lossless legacy overflow (fields the typed model doesn't cover yet).
    project.legacy.insert(
        "spr.gridLimits".into(),
        serde_json::json!({"grid": 12000.0, "minDensity": 10.0, "maxArea": 500.0, "floors": 1}),
    );
    project.legacy.insert(
        "spr.outputConfig".into(),
        serde_json::json!({"names": ["Projektdaten und Ergebnisse"], "flags": [2]}),
    );

    project
}

#[test]
fn five_pipe_example_project_snapshot() {
    let project = example_project();
    insta::assert_json_snapshot!("five_pipe_example_project", project);
}

#[test]
fn example_project_validates_clean() {
    let project = example_project();
    let issues = project.validate();
    assert!(issues.is_empty(), "unexpected issues: {issues:#?}");
}
