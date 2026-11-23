//! Unit tests for the legacy drawing encoder.

use super::*;
use crate::dwg::{
    decode_legacy, reassemble, LegacyGeometry, LegacyRecord, LegacyValue, SpricadObject,
};
use crate::import::dwg::import;
use spri_model::{
    Emitter, EmitterConnection, EmitterKind, KFactor, Length, Node, Pipe, Pressure, Supply,
    SupplyKind, Valve,
};

fn project() -> Project {
    let mut project = Project::new();
    project.header.building_name = "Example Building".to_string();
    project.header.object_name = "Example 1".to_string();
    project.header.storage_type = "Rack".to_string();
    project.header.date = "01.01.2020".to_string();
    project.header.design_density_mm_min = 5.0;
    project.header.design_area_m2 = 180.0;
    project.header.c_value_default = 120.0;

    let mut n0 = Node::new(spri_model::NodeId::new(), "N0");
    n0.position = Some([0.0, 0.0, 0.0]);
    let n0_id = n0.id;
    project.network.insert_node(n0);
    let mut n1 = Node::new(spri_model::NodeId::new(), "N1");
    n1.position = Some([4.0, 0.0, 1.0]);
    let n1_id = n1.id;
    project.network.insert_node(n1);
    let mut n2 = Node::new(spri_model::NodeId::new(), "N2");
    n2.position = Some([4.0, 3.0, 1.0]);
    let n2_id = n2.id;
    project.network.insert_node(n2);

    let mut pipe = Pipe::new(
        spri_model::PipeId::new(),
        "R1",
        n0_id,
        n1_id,
        PipeRole::Verteilerleitung,
    );
    pipe.nominal_dn = 80;
    pipe.length = Length::from_m(4.0);
    pipe.c_factor = Some(120.0);
    pipe.sub_number = "1".to_string();
    project.network.insert_pipe(pipe);
    let mut branch = Pipe::new(
        spri_model::PipeId::new(),
        "R2",
        n1_id,
        n2_id,
        PipeRole::Strangrohr,
    );
    branch.nominal_dn = 32;
    branch.length = Length::from_m(3.0);
    branch.sub_number = "2".to_string();
    project.network.insert_pipe(branch);

    let mut sprinkler = Emitter::new(
        spri_model::EmitterId::new(),
        "S1",
        EmitterKind::Sprinkler,
        n1_id,
    );
    sprinkler.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    sprinkler.coverage_area_m2 = Some(12.0);
    sprinkler.density_mm_min = Some(5.0);
    sprinkler.label = "Sprinkler1".to_string();
    sprinkler.connection = Some(EmitterConnection {
        equivalent_length_m: 0.0,
        nominal_dn: 20,
        c_factor: Some(120.0),
        height_m: 0.0,
        elbow_count: 0,
        series: None,
    });
    project.network.insert_emitter(sprinkler);
    let mut last = Emitter::new(
        spri_model::EmitterId::new(),
        "S2",
        EmitterKind::Sprinkler,
        n2_id,
    );
    last.k_factor = KFactor::from_l_min_bar(1250.0, 0.5);
    last.coverage_area_m2 = Some(10.0);
    project.network.insert_emitter(last);

    let mut valve = Valve::new(spri_model::ValveId::new(), "NAV 1", ValveKind::WetAlarm);
    valve.from = Some(n1_id);
    valve.to = Some(n1_id);
    project.network.insert_valve(valve);

    let mut supply = Supply::new(spri_model::SupplyId::new(), "E0", n0_id);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(0.5));
    project.network.insert_supply(supply);
    project
}

fn legacy_values(entity: &EncodedEntity) -> Vec<LegacyValue> {
    let mut values = vec![
        LegacyValue::Int16(entity.type_code),
        LegacyValue::Int16(entity.object_id),
        LegacyValue::Int16(entity.flag),
    ];
    let mut outer = PAYLOAD_TAG.to_vec();
    outer.push(1);
    values.push(LegacyValue::Binary(outer));
    if !entity.payload.is_empty() {
        values.push(LegacyValue::Int16(entity.payload.len() as i16));
        for chunk in entity.payload.chunks(127) {
            values.push(LegacyValue::Binary(chunk.to_vec()));
        }
    }
    values
}

fn decode(entity: &EncodedEntity) -> Option<SpricadObject> {
    let record = reassemble(&legacy_values(entity)).expect("record framing");
    let geometry = match entity.geometry {
        EncodedGeometry::Line { start, end } => LegacyGeometry {
            start,
            end,
            point: [
                (start[0] + end[0]) * 0.5,
                (start[1] + end[1]) * 0.5,
                (start[2] + end[2]) * 0.5,
            ],
        },
        EncodedGeometry::Circle { center, .. } => LegacyGeometry {
            start: center,
            end: center,
            point: center,
        },
    };
    decode_legacy(&record, geometry, 0x100).expect("decode")
}

#[test]
fn encode_decode_import_roundtrip_keeps_pipe_and_sprinkler_fields() {
    let original = project();
    let drawing = encode(&original);
    let records: Vec<crate::dwg::SpricadRecord> = drawing
        .entities
        .iter()
        .enumerate()
        .filter_map(|(index, entity)| {
            decode(entity).map(|object| crate::dwg::SpricadRecord {
                handle: 0x100 + index as u64,
                owner: 0,
                layer: entity.layer.clone(),
                class: format!("IDAT0792:{}", entity.type_code),
                cpp_class: format!("IDAT0792:{}", entity.type_code),
                is_entity: true,
                object,
                legacy_type_code: Some(entity.type_code),
                legacy_object_id: entity.object_id,
                legacy_flag: entity.flag,
                legacy_payload: entity.payload.clone(),
            })
        })
        .collect();
    let imported = import(&records);
    let back = &imported.project;

    assert_eq!(back.header.building_name, "Example Building");
    assert_eq!(back.header.object_name, "Example 1");
    assert_eq!(back.header.storage_type, "Rack");
    assert_eq!(back.header.date, "01.01.2020");
    assert_eq!(back.header.design_density_mm_min, 5.0);
    assert_eq!(back.header.design_area_m2, 180.0);

    let mut pipes: Vec<_> = back.network.pipes.values().collect();
    pipes.sort_by_key(|pipe| pipe.number.clone());
    assert_eq!(pipes.len(), 2, "{:?}", drawing.warnings);
    assert_eq!(pipes[0].number, "R1");
    assert_eq!(pipes[0].nominal_dn, 80);
    assert_eq!(pipes[0].length.m(), 4.0);
    assert_eq!(pipes[0].c_factor, Some(120.0));
    assert_eq!(pipes[0].sub_number, "1");
    assert_eq!(pipes[1].number, "R2");
    assert_eq!(pipes[1].role, PipeRole::Strangrohr);
    assert_eq!(pipes[1].nominal_dn, 32);

    let mut sprinklers: Vec<_> = back
        .network
        .emitters
        .values()
        .filter(|emitter| emitter.kind == EmitterKind::Sprinkler)
        .collect();
    sprinklers.sort_by_key(|emitter| emitter.number.clone());
    assert_eq!(sprinklers.len(), 2);
    assert_eq!(sprinklers[0].number, "S1");
    assert_eq!(sprinklers[0].k_factor.l_min_bar(), 80.0);
    assert_eq!(sprinklers[0].coverage_area_m2, Some(12.0));
    assert_eq!(sprinklers[0].density_mm_min, Some(5.0));
    assert_eq!(sprinklers[0].label, "Sprinkler1");
    let connection = sprinklers[0].connection.as_ref().expect("connection");
    assert_eq!(connection.nominal_dn, 20);
    assert_eq!(connection.c_factor, Some(120.0));
    assert!((sprinklers[1].k_factor.l_min_bar() - 1250.0).abs() < 1e-9);

    assert_eq!(back.network.valves.len(), 1);
    assert_eq!(
        back.network.valves.values().next().unwrap().kind,
        ValveKind::WetAlarm
    );
}

#[test]
fn retained_source_payload_is_written_back_byte_exact() {
    let mut original = project();
    let first = encode(&original);
    let pipe = original
        .network
        .pipes
        .values()
        .find(|pipe| pipe.number == "R1")
        .expect("R1");
    let encoded = first
        .entities
        .iter()
        .find(|entity| entity.element == pipe.id.to_string())
        .expect("encoded R1");
    let mut payload = encoded.payload.clone();
    payload.push(0xAA); // an unknown trailing byte the decoder never maps

    original.legacy.insert(
        "dwg.legacy.records".to_string(),
        serde_json::json!([{
            "type": 53,
            "objectId": encoded.object_id,
            "flag": 0,
            "layer": "ROHRE",
            "payload": encode_hex(&payload),
            "elements": [pipe.id.to_string()],
        }]),
    );
    let again = encode(&original);
    let entity = again
        .entities
        .iter()
        .find(|entity| entity.element == pipe.id.to_string())
        .expect("encoded R1 again");
    assert!(entity.matches_source);
    assert_eq!(entity.payload, payload);
    assert!(entity.payload.ends_with(&[0xAA]));
}

#[test]
fn dxf_has_r2000_header_and_idat_xdata() {
    let dxf = to_dxf(&project());
    assert!(dxf.contains("$ACADVER\r\n1\r\nAC1015"));
    assert!(dxf.contains("\r\n2\r\nENTITIES\r\n"));
    assert!(dxf.contains("\r\n2\r\nAPPID\r\n"));
    assert!(dxf.contains("\r\n2\r\nIDAT0792\r\n"));
    assert!(dxf.contains("\r\n1001\r\nIDAT0792\r\n"));
    assert!(dxf.contains("\r\n0\r\nLINE\r\n"));
    assert!(dxf.contains("\r\n0\r\nCIRCLE\r\n"));
    assert!(dxf.ends_with("\r\n0\r\nEOF\r\n"));
}

#[test]
fn empty_project_still_writes_a_project_record() {
    let drawing = encode(&Project::new());
    assert_eq!(drawing.entities.len(), 1);
    assert_eq!(drawing.entities[0].type_code, 55);
    assert_eq!(drawing.entities[0].payload.len(), PROJECT_PAYLOAD_LEN);
}

#[test]
fn every_encoded_entity_reassemble_checks_its_length() {
    let drawing = encode(&project());
    assert!(drawing.warnings.is_empty(), "{:?}", drawing.warnings);
    for entity in &drawing.entities {
        let record: LegacyRecord =
            reassemble(&legacy_values(entity)).expect("framing with declared length");
        assert_eq!(record.type_code, entity.type_code);
        assert_eq!(record.payload, entity.payload);
    }
}
