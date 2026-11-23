//! Unit tests for the DWG → model mapping.

use super::*;
use crate::dwg::{
    SpricadHydrant, SpricadPipe, SpricadProjectData, SpricadPump, SpricadSprinkler, SpricadVersion,
};

fn pipe(handle: u64, p1: Point3, p2: Point3, length: f64, dn: f64, branch: bool) -> SpricadRecord {
    SpricadRecord {
        handle,
        owner: 0,
        layer: "ROHRE".to_string(),
        class: if branch { "Strangrohr" } else { "Rohr" }.to_string(),
        cpp_class: if branch { "ItDbBranchPipe" } else { "ItDbPipe" }.to_string(),
        is_entity: true,
        object: if branch {
            SpricadObject::BranchPipe(SpricadPipe {
                curve: crate::dwg::SpricadCurve {
                    p1,
                    p2,
                    p3: [0.0, 0.0, 1.0],
                    ..crate::dwg::SpricadCurve::default()
                },
                base: crate::dwg::SpricadPipeBase {
                    length_m: length,
                    dn_mm: dn,
                    c_value: 120.0,
                    extra_length_m: 0.25,
                    number: handle as i32,
                    ..crate::dwg::SpricadPipeBase::default()
                },
                is_branch: true,
            })
        } else {
            SpricadObject::Pipe(SpricadPipe {
                curve: crate::dwg::SpricadCurve {
                    p1,
                    p2,
                    p3: [0.0, 0.0, 1.0],
                    ..crate::dwg::SpricadCurve::default()
                },
                base: crate::dwg::SpricadPipeBase {
                    length_m: length,
                    dn_mm: dn,
                    c_value: 120.0,
                    extra_length_m: 0.25,
                    number: handle as i32,
                    ..crate::dwg::SpricadPipeBase::default()
                },
                is_branch: false,
            })
        },
        legacy_type_code: None,
        legacy_object_id: 0,
        legacy_flag: 0,
        legacy_payload: Vec::new(),
    }
}

fn sprinkler(handle: u64, point: Point3, k: f64, area: i32) -> SpricadRecord {
    SpricadRecord {
        handle,
        owner: 0,
        layer: "SPRINKLER".to_string(),
        class: "Sprinkler".to_string(),
        cpp_class: "ItDbSprinkler".to_string(),
        is_entity: true,
        object: SpricadObject::Sprinkler(SpricadSprinkler {
            curve: crate::dwg::SpricadCurve {
                p1: point,
                p3: [0.0, 0.0, 1.0],
                name: " Sprinkler1".to_string(),
                ..crate::dwg::SpricadCurve::default()
            },
            base: SpricadSprinklerBase {
                k_factor_l_min_bar_n: k,
                water_application_mm_min: 5.0,
                coverage_area_m2: 10.0,
                number: 1,
                design_area_number: area,
                active: true,
                min_pressure_bar: 0.5,
                ..SpricadSprinklerBase::default()
            },
            ..SpricadSprinkler::default()
        }),
        legacy_type_code: None,
        legacy_object_id: 0,
        legacy_flag: 0,
        legacy_payload: Vec::new(),
    }
}

fn project(pressure_bar: f64, area: i32) -> SpricadRecord {
    let mut data = SpricadProjectData {
        version: 1,
        project_number: "Demo 1".to_string(),
        operator1: "Example Operator".to_string(),
        units: 6,
        system_type: 1,
        design_area_number: area,
        pressure_at_pump_bar: pressure_bar,
        ..SpricadProjectData::default()
    };
    data.protection_columns[0] = crate::dwg::SpricadProtectionColumn {
        water_application_mm_min: 5.0,
        design_area_m2: 12.0,
        sprinkler_count: 2,
        max_spacing_m: 3.5,
        ..crate::dwg::SpricadProtectionColumn::default()
    };
    data.data_version = SpricadVersion {
        version: 2,
        major: 5,
        legacy: None,
        build: 3,
    };
    SpricadRecord {
        handle: 0x10,
        owner: 0,
        layer: String::new(),
        class: "ItDbProjectData".to_string(),
        cpp_class: "ItDbProjectData".to_string(),
        is_entity: false,
        object: SpricadObject::ProjectData(Box::new(data)),
        legacy_type_code: None,
        legacy_object_id: 0,
        legacy_flag: 0,
        legacy_payload: Vec::new(),
    }
}

#[test]
fn three_pipe_ends_at_one_point_share_one_node() {
    let records = vec![
        pipe(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], 1.0, 25.0, true),
        pipe(2, [2.0, 0.0, 0.0], [-1.0, 0.0, 0.0], 1.0, 32.0, false),
        pipe(3, [1.0, 1.0, 0.0], [0.0, -1.0, 0.0], 1.0, 32.0, false),
        sprinkler(4, [0.0, 0.0, 0.0], 80.0, 1),
        sprinkler(5, [2.0, 0.0, 0.0], 80.0, 1),
        sprinkler(6, [1.0, 1.0, 0.0], 80.0, 1),
    ];
    let result = import(&records);
    assert_eq!(result.project.network.pipes.len(), 3);
    assert_eq!(
        result.project.network.nodes.len(),
        4,
        "three ends merge at (1,0,0)"
    );
    let first = result
        .project
        .network
        .pipes
        .values()
        .find(|pipe| pipe.nominal_dn == 25)
        .unwrap();
    assert_eq!(first.nominal_dn, 25);
    assert_eq!(first.extra_equivalent_length.m(), 0.25);
    assert_eq!(first.geometry_source, GeometrySource::Stored);
    assert!(result.report.count(Severity::Unmapped) > 0);
}

#[test]
fn second_pipe_length_is_three_metres_total() {
    let records = vec![
        pipe(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], 1.0, 25.0, true),
        pipe(2, [1.0, 0.0, 0.0], [1.0, 0.0, 0.0], 2.0, 32.0, false),
        sprinkler(3, [0.0, 0.0, 0.0], 80.0, 1),
        sprinkler(4, [3.0, 0.0, 0.0], 80.0, 1),
    ];
    let result = import(&records);
    assert_eq!(result.project.network.pipes.len(), 2);
    assert_eq!(result.project.network.nodes.len(), 3);
    let total: f64 = result
        .project
        .network
        .pipes
        .values()
        .map(|pipe| pipe.length.m())
        .sum();
    assert!((total - 3.0).abs() < 1e-12);
}

#[test]
fn sprinkler_maps_k_pressure_coverage_and_area() {
    let records = vec![
        pipe(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], 2.0, 25.0, true),
        sprinkler(2, [0.0, 0.0, 0.0], 80.0, 1),
        sprinkler(3, [1.0, 0.0, 0.0], 80.0, 1),
        sprinkler(4, [2.0, 0.0, 0.0], 80.0, 1),
        project(10.0, 1),
    ];
    let result = import(&records);
    let emitter = result
        .project
        .network
        .emitters
        .values()
        .find(|emitter| {
            result
                .project
                .network
                .nodes
                .get(&emitter.node)
                .and_then(|node| node.position)
                == Some([1.0, 0.0, 0.0])
        })
        .unwrap();
    assert_eq!(emitter.k_factor.l_min_bar(), 80.0);
    assert_eq!(emitter.min_pressure.unwrap().bar(), 0.5);
    assert_eq!(emitter.coverage_area_m2, Some(10.0));
    assert_eq!(emitter.density_mm_min, Some(5.0));
    assert_eq!(emitter.connection.as_ref().unwrap().nominal_dn, 25);
    assert!(emitter.design_area.is_some());
    assert_eq!(result.project.header.project_number, "Demo 1");
    assert_eq!(result.project.header.design_area_m2, 12.0);
    assert_eq!(result.project.header.design_density_mm_min, 5.0);
    assert_eq!(result.project.network.supplies.len(), 1);
    let supply = result.project.network.supplies.values().next().unwrap();
    assert!(matches!(
        supply.kind,
        SupplyKind::FixedPressure(pressure) if (pressure.bar() - 10.0).abs() < 1e-12
    ));
    // The sprinkler splits the pipe into two pieces at its node.
    assert_eq!(result.project.network.nodes.len(), 3);
    assert_eq!(result.project.network.pipes.len(), 2);
    let emitter_node = result
        .project
        .network
        .emitters
        .values()
        .find(|emitter| {
            result
                .project
                .network
                .nodes
                .get(&emitter.node)
                .and_then(|node| node.position)
                == Some([1.0, 0.0, 0.0])
        })
        .unwrap()
        .node;
    let count = result
        .project
        .network
        .pipes
        .values()
        .filter(|pipe| pipe.from == emitter_node || pipe.to == emitter_node)
        .count();
    assert_eq!(count, 2, "both split pieces meet the sprinkler node");
}

#[test]
fn identical_input_gives_identical_project() {
    let records = vec![
        pipe(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], 2.0, 25.0, true),
        sprinkler(2, [0.0, 0.0, 0.0], 80.0, 1),
        sprinkler(3, [1.0, 0.0, 0.0], 80.0, 1),
        sprinkler(4, [2.0, 0.0, 0.0], 80.0, 1),
        project(10.0, 1),
    ];
    let a = import(&records);
    let b = import(&records);
    assert_eq!(a.project, b.project);
}

#[test]
fn pump_and_hydrant_are_mapped() {
    let records = vec![
        pipe(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], 2.0, 25.0, true),
        SpricadRecord {
            handle: 7,
            owner: 0,
            layer: "PUMPE".to_string(),
            class: "Pumpe".to_string(),
            cpp_class: "ItDbPump".to_string(),
            is_entity: true,
            object: SpricadObject::Pump(SpricadPump {
                curve: crate::dwg::SpricadCurve {
                    p1: [0.0, 0.0, 0.0],
                    ..crate::dwg::SpricadCurve::default()
                },
                name: "P1".to_string(),
                ..SpricadPump::default()
            }),
            legacy_type_code: None,
            legacy_object_id: 0,
            legacy_flag: 0,
            legacy_payload: Vec::new(),
        },
        SpricadRecord {
            handle: 8,
            owner: 0,
            layer: "HYDRANT".to_string(),
            class: "Hydrant".to_string(),
            cpp_class: "ItDbHydrant".to_string(),
            is_entity: true,
            object: SpricadObject::Hydrant(SpricadHydrant {
                curve: crate::dwg::SpricadCurve {
                    p1: [1.0, 0.0, 0.0],
                    ..crate::dwg::SpricadCurve::default()
                },
                base: SpricadSprinklerBase {
                    k_factor_l_min_bar_n: 80.0,
                    ..SpricadSprinklerBase::default()
                },
                flow_l_min: 300.0,
            }),
            legacy_type_code: None,
            legacy_object_id: 0,
            legacy_flag: 0,
            legacy_payload: Vec::new(),
        },
    ];
    let result = import(&records);
    assert_eq!(result.project.network.pumps.len(), 1);
    assert_eq!(result.project.network.emitters.len(), 1);
    let hydrant = result.project.network.emitters.values().next().unwrap();
    assert_eq!(hydrant.kind, EmitterKind::Hydrant);
    assert_eq!(hydrant.min_flow.l_min(), 300.0);
}
