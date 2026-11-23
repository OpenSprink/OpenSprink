//! Property tests: small random networks round-trip losslessly through JSON.
//!
//! Every finite `f64`, string and UUID must survive `Project → JSON → Project`
//! unchanged (the model's persistence contract).

use proptest::prelude::*;
use spri_model::{
    CurvePoint, DesignArea, DesignAreaId, Emitter, EmitterId, EmitterKind, Flow, GeometrySource,
    KFactor, Length, Node, NodeId, Pipe, PipeId, PipeRole, Pressure, Project, Pump, PumpId, Supply,
    SupplyId, SupplyKind, SupplyPoint, Valve, ValveId, ValveKind,
};
use uuid::Uuid;

/// Deterministic UUID from a 128-bit constant (stable across runs).
fn uuid_of(tag: u128, index: u128) -> Uuid {
    Uuid::from_u128((tag << 64) | index)
}

const ROLE_COUNT: usize = 6; // the five legacy roles + Other('S')

fn role_at(i: usize) -> PipeRole {
    match i % ROLE_COUNT {
        0 => PipeRole::Strangrohr,
        1 => PipeRole::Verteilerleitung,
        2 => PipeRole::Hauptverteilerleitung,
        3 => PipeRole::FallSteigrohr,
        4 => PipeRole::Zuleitung,
        _ => PipeRole::Other('S'),
    }
}

/// Raw generated data before it is assembled into a [`Project`].
/// Named types keep the proptest strategy within `clippy::type-complexity` limits.
#[derive(Debug)]
struct Fixture {
    header: (String, String, f64, f64, f64, f64),
    nodes: Vec<(f64, f64, f64, String, bool)>,
    pipes: Vec<(u16, u16, f64, f64, i32, u8)>,
    emitters: Vec<(u16, f64, f64, u8)>,
    supply: Option<(u8, bool)>,
}

/// Assemble a project from generated primitive data.
fn build_project(data: Fixture) -> Project {
    let (project_number, operator, density, area_m2, duration, hose) = data.header;
    let mut project = Project::new();
    project.header.project_number = project_number;
    project.header.operator = operator;
    project.header.design_density_mm_min = density;
    project.header.design_area_m2 = area_m2;
    project.header.design_duration_min = duration;
    project.header.hose_allowance_l_min = hose;

    let node_count = data.nodes.len().max(1);
    for (i, (x, y, z, number, stored)) in data.nodes.into_iter().enumerate() {
        let mut node = Node::new(NodeId::from_uuid(uuid_of(0x01, i as u128)), number);
        node.position = Some([x, y, z]);
        node.elevation = Length::from_m(z);
        node.geometry_source = if stored {
            GeometrySource::Stored
        } else {
            GeometrySource::Synthesized
        };
        project.network.insert_node(node);
    }
    let node_ids: Vec<NodeId> = project.network.nodes.keys().copied().collect();

    for (i, (from, to, length_m, diameter_mm, dn, role_i)) in data.pipes.into_iter().enumerate() {
        let from = node_ids[from as usize % node_count];
        let to = node_ids[to as usize % node_count];
        let mut pipe = Pipe::new(
            PipeId::from_uuid(uuid_of(0x02, i as u128)),
            format!("R{}", i + 1),
            from,
            to,
            role_at(role_i as usize),
        );
        pipe.length = Length::from_m(length_m);
        pipe.inner_diameter = Length::from_mm(diameter_mm);
        pipe.nominal_dn = dn;
        pipe.c_factor = Some(120.0);
        pipe.material = Some("the default table".to_string());
        if i % 3 == 0 {
            pipe.fittings.push(spri_model::FittingCount::new(
                spri_model::FittingKind::Bogen,
                2,
            ));
        }
        project.network.insert_pipe(pipe);
    }

    for (i, (node, k, exponent, kind)) in data.emitters.into_iter().enumerate() {
        let emitter_kind = match kind % 4 {
            0 => EmitterKind::Sprinkler,
            1 => EmitterKind::Nozzle,
            2 => EmitterKind::Hydrant,
            _ => EmitterKind::External,
        };
        let mut emitter = Emitter::new(
            EmitterId::from_uuid(uuid_of(0x03, i as u128)),
            format!("S{}", i + 1),
            emitter_kind,
            node_ids[node as usize % node_count],
        );
        emitter.k_factor = KFactor::from_l_min_bar(k, exponent);
        emitter.min_pressure = if kind % 2 == 0 {
            Some(Pressure::from_pa(k)) // any finite value
        } else {
            None // policy default (spri-design resolves it)
        };
        emitter.coverage_area_m2 = Some(exponent);
        project.network.insert_emitter(emitter);
    }

    if let Some((pressure_bar, curved)) = data.supply {
        let supply_node = node_ids[0];
        let mut supply = Supply::new(SupplyId::from_uuid(uuid_of(0x04, 0)), "E0", supply_node);
        if curved {
            supply.kind = SupplyKind::Curve(vec![
                SupplyPoint {
                    flow: Flow::from_l_min(0.0),
                    pressure: Pressure::from_bar(pressure_bar as f64),
                },
                SupplyPoint {
                    flow: Flow::from_l_min(1000.0),
                    pressure: Pressure::from_bar(pressure_bar as f64 / 2.0),
                },
            ]);
        } else {
            supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(pressure_bar as f64));
        }
        project.network.insert_supply(supply);

        let mut pump = Pump::new(PumpId::from_uuid(uuid_of(0x05, 0)), "P1");
        pump.node = Some(supply_node);
        pump.curve = vec![CurvePoint {
            flow: Flow::from_l_min(500.0),
            head_m: Length::from_m(45.0),
        }];
        project.network.insert_pump(pump);

        let mut valve = Valve::new(
            ValveId::from_uuid(uuid_of(0x06, 0)),
            "V1",
            ValveKind::WetAlarm,
        );
        valve.from = Some(supply_node);
        valve.to = Some(node_ids[node_count - 1]);
        project.network.insert_valve(valve);

        // Design area referencing the first emitter, when one exists.
        if let Some(first_emitter) = project.network.emitters.keys().next().copied() {
            let mut area =
                DesignArea::new(DesignAreaId::from_uuid(uuid_of(0x07, 0)), "S1", 10.0, 260.0);
            area.members.push(first_emitter);
            if let Some(emitter) = project.network.emitters.get_mut(&first_emitter) {
                emitter.design_area = Some(area.id);
            }
            project.design_areas.push(area);
        }
    }

    project
}

fn arb_header() -> impl Strategy<Value = (String, String, f64, f64, f64, f64)> {
    (
        "[A-Za-z0-9 -]{0,20}",
        "[A-Za-z0-9 äöüÄÖÜ -]{0,20}",
        0.0f64..50.0,
        1.0f64..5000.0,
        0.0f64..240.0,
        0.0f64..2000.0,
    )
}

fn arb_fixture() -> impl Strategy<Value = Fixture> {
    (
        arb_header(),
        proptest::collection::vec(
            (
                -1.0e4f64..1.0e4,
                -1.0e4f64..1.0e4,
                -1.0e3f64..1.0e3,
                "[A-Za-z0-9]{0,10}",
                any::<bool>(),
            ),
            1..8,
        ),
        proptest::collection::vec(
            (
                0u16..16,
                0u16..16,
                0.01f64..1000.0,
                6.0f64..610.0,
                15i32..310,
                0u8..16,
            ),
            0..12,
        ),
        proptest::collection::vec((0u16..16, 20.0f64..400.0, 0.3f64..0.7, 0u8..8), 0..8),
        (0u8..2, any::<bool>()).prop_map(|(p, c)| Some((p, c))),
    )
        .prop_map(|(header, nodes, pipes, emitters, supply)| Fixture {
            header,
            nodes,
            pipes,
            emitters,
            supply,
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// A small random project survives `to_json` → `from_json` unchanged,
    /// and serialization is deterministic (same project → same bytes).
    #[test]
    fn small_projects_roundtrip_json(data in arb_fixture()) {
        let project = build_project(data);
        let json = project.to_json().expect("serialize");
        let back = Project::from_json(&json).expect("deserialize");
        // `Pipe.inner_diameter` is a derived, non-serialized cache; compare the
        // stored model without it.
        let mut expected = project.clone();
        for pipe in expected.network.pipes.values_mut() {
            pipe.inner_diameter = spri_model::Length::zero();
        }
        let mut back = back;
        for pipe in back.network.pipes.values_mut() {
            pipe.inner_diameter = spri_model::Length::zero();
        }
        prop_assert_eq!(&expected, &back);
        // Determinism: a second serialization is byte-identical.
        let json2 = back.to_json().expect("serialize");
        prop_assert_eq!(&json, &json2);
    }
}
