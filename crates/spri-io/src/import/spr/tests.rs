//! Tests for the `.SPR` importer.
//!
//! Synthetic unit tests on hand-built `SprFile` values (no input files
//! needed).

use std::collections::{BTreeMap, BTreeSet};

use crate::spr::{
    BerechnungGroup, CAnlageDat, CExtElObj, CGittMax, COutFlagsArray, CProjDat, CRohrObj,
    CSchutzObj, CSpriObj, CSprinkCalc, CSubRohr, ContentsStream, IntOrDouble, ObjHeader,
    PipeListStream, ProjectStream, ProjektdatenStream, SchutzRow, SprFile, SprProject, SprRef,
    SprinklerStream, StreamKind, VersionStream,
};
use spri_model::Severity as IssueSeverity;

use super::*;

// ---------------------------------------------------------------------------
// Synthetic fixture helpers
// ---------------------------------------------------------------------------

fn hdr(title: &str) -> ObjHeader {
    ObjHeader {
        hdr: 7,
        title: title.to_string(),
        words: vec![0],
    }
}

fn r(name: &str, i1: i32, i2: i32) -> SprRef {
    SprRef {
        element_name: name.to_string(),
        element_index: i1,
        role_code: i2,
    }
}

#[allow(clippy::too_many_arguments)]
fn seg(
    index: i32,
    dn: i32,
    len: f64,
    total: f64,
    height: f64,
    sl: f64,
    id_mm: f64,
    section: i32,
    from: SprRef,
    to: SprRef,
) -> CSubRohr {
    CSubRohr {
        segment_index: index,
        c_wert: 120.0,
        unknown_obj_0x18: 2,
        dn,
        section_group_id: section,
        unknown_design_value_0x28: id_mm,
        length_m: len,
        total_length_m: total,
        height_m: height,
        unknown_double_0x48: sl,
        unknown_obj_0x50: 0,
        elbow_count: 0,
        tee_count: 0,
        unknown_fitting_0x5c: 0,
        gate_valve_count: 0,
        check_valve_count: 0,
        valve_count: 0,
        unknown_flag_0x8c: 0,
        unknown_label_0x90: None,
        ref_from: from,
        ref_to: to,
    }
}

#[allow(clippy::too_many_arguments)]
fn elem(
    name: &str,
    letter: &str,
    role_code: i32,
    number: i32,
    from: SprRef,
    to: SprRef,
    sub_pipes: Vec<CSubRohr>,
) -> CRohrObj {
    CRohrObj {
        header: hdr(name),
        unknown_obj_0x78: 1,
        number_zero_based: number,
        role_code,
        c_wert: 120.0,
        element_name: name.to_string(),
        role_letter: letter.to_string(),
        element_name_copy: name.to_string(),
        unknown_obj_0x58: Some(0),
        ref_from: from,
        ref_to: to,
        sub_count: sub_pipes.len() as u32,
        sub_pipes,
    }
}

fn pipe_list(title: &str, pipes: Vec<CRohrObj>) -> StreamKind {
    StreamKind::PipeList(PipeListStream {
        header: hdr(title),
        list_field1: pipes.len() as i32,
        list_field2: pipes.len() as i32,
        count: pipes.len() as u32,
        pipes,
        size: 0,
        log: None,
    })
}

fn projektdaten() -> StreamKind {
    let proj = CProjDat {
        header: hdr("Projektdaten"),
        project_number: "---".to_string(),
        operator: "Test GmbH".to_string(),
        operator_street: "Teststraße 1".to_string(),
        operator_city: "12345 Teststadt".to_string(),
        object: "Werk".to_string(),
        building: "Halle 1".to_string(),
        date: "01.01.24".to_string(),
        clerk: "Muster".to_string(),
        unknown_s09: String::new(),
        unknown_s10: String::new(),
        c_wert_text: "120".to_string(),
        pipe_din: "2448/2458".to_string(),
        hydrant_water: "---".to_string(),
        unknown_obj_0x98: 1,
        unknown_obj_0x9c: 0,
        unknown_obj_0xb0: 32,
        unknown_s14: String::new(),
        unknown_s15: String::new(),
        unknown_obj_0xa8: Some(0),
        unknown_obj_0xa0: Some(0),
        unknown_obj_0xa4: Some(0),
        unknown_double_0xb8: Some(0.0),
        unknown_obj_0xb4: Some(0),
        operator_name_dup: None,
        operator_street_dup: None,
        operator_city_dup: None,
        unknown_obj_0x54: Some(0),
        unknown_obj_0xac: Some(0),
    };
    let gittmax = CGittMax {
        unknown_u16_0x4: 0,
        unknown_grid_0x10: 12000.0,
        min_water_density_mm_per_min: 10.0,
        unknown_grid_0x20: 0.0,
        unknown_grid_0x28: 0.0,
        unknown_grid_0x30: 500.0,
        unknown_grid_0x38: 1.0,
        unknown_obj_0x40: 0,
        floors: 1,
        unknown_u16_0x48: 1,
        unknown_u16_0x4c: 0,
        unknown_u16_0x50: 0,
        unknown_u8_0x54: 0,
        unknown_u8_0x58: 0,
    };
    StreamKind::Projektdaten(Box::new(ProjektdatenStream {
        header: hdr("PROJEKT 1"),
        proj,
        gittmax: Some(gittmax),
        tail: None,
        size: 0,
        log: None,
    }))
}

fn schutz() -> StreamKind {
    let row = |area: f64, sprinklers: i32| SchutzRow {
        storage_height_m: 0.0,
        min_water_density_mm_per_min: if area > 0.0 { 5.0 } else { 0.0 },
        design_area_m2: area,
        max_protection_area_m2: if area > 0.0 { 6.0 } else { 0.0 },
        sprinklers_in_design_area: sprinklers,
        additional_sprinklers: 0,
        hydrants_count: 0,
        floors: 1,
        max_sprinkler_spacing_m: if area > 0.0 { 2.66 } else { 0.0 },
    };
    StreamKind::Schutz(CSchutzObj {
        header: hdr("Decken-/Regalschutz"),
        rows: vec![
            row(260.0, 30),
            row(0.0, 0),
            row(0.0, 0),
            row(0.0, 0),
            row(0.0, 0),
        ],
        size: 0,
        log: None,
    })
}

fn sprinkler_stream() -> StreamKind {
    let t = |name: &str, k: f64, label: &str| CSpriObj {
        header: hdr(name),
        unknown_legacy_i32: None,
        name: name.to_string(),
        unknown_d1: 0.0,
        unknown_d2: Some(0.0),
        unknown_d3: 0.0,
        unknown_d4: 0.0,
        unknown_obj_0x88: 15,
        unknown_obj_0x8c: 0,
        unknown_obj_0x90: 0,
        unknown_obj_0x98: 0,
        unknown_obj_0x9c: 0,
        unknown_obj_0xa0: 0,
        design_area_m2: 10.0,
        water_density_mm_per_min: 9.0,
        negative_water_outflow_rate: -90.0,
        k_factor: IntOrDouble::Double(k),
        unknown_obj_0xd8: 0,
        label: Some(label.to_string()),
        min_pressure_bar: Some(0.5),
        unknown_extra_d1: Some(16.0),
        unknown_extra_d2: Some(120.0),
    };
    StreamKind::Sprinkler(SprinklerStream {
        header: hdr("Sprinkler-Liste"),
        list_field1: 1,
        count: 1,
        records: vec![t("S1", 80.0, "Sprinkler S1 Produktion")],
        size: 0,
        log: None,
    })
}

/// The synthetic network:
///
/// ```text
/// E0 ── Z1 ── V1 ── R1 ──(S1)── R1        (elevations 0 / 1 / 2 / 2.5 / 2.5)
/// ```
///
/// `R1` segment 2 is outside the stored calculation (`i20 == -1`, no inner
/// diameter) so the fallback path is exercised.
fn synthetic_file() -> SprFile {
    let z1 = elem(
        "Z1",
        "Z",
        6,
        0,
        r("V1", 0, 4),
        r("E0", -1, 7),
        vec![seg(
            0,
            100,
            5.0,
            8.0,
            -1.0,
            0.0,
            107.1,
            4,
            r("V1", 0, 4),
            r("E0", -1, 7),
        )],
    );
    let mut z1_segs = z1.sub_pipes.clone();
    z1_segs[0].gate_valve_count = 1;
    let z1 = CRohrObj {
        sub_pipes: z1_segs,
        ..z1
    };

    let v1 = elem(
        "V1",
        "V",
        4,
        0,
        r("Z1", 0, 6),
        r("R1", 0, 2),
        vec![seg(
            0,
            80,
            10.0,
            14.0,
            1.0,
            2.0,
            82.5,
            4,
            r("Z1", 0, 6),
            r("R1", 0, 2),
        )],
    );
    let mut v1_segs = v1.sub_pipes.clone();
    v1_segs[0].elbow_count = 2;
    v1_segs[0].tee_count = 1;
    let v1 = CRohrObj {
        sub_pipes: v1_segs,
        ..v1
    };

    let mut seg0 = seg(
        0,
        50,
        6.0,
        7.0,
        0.5,
        0.0,
        53.0,
        3,
        r("V1", 0, 4),
        r("S1", 0, 1),
    );
    seg0.elbow_count = 1;
    seg0.unknown_fitting_0x5c = 1; // open slot → report + legacy
    seg0.unknown_flag_0x8c = 1; // open flag → report + legacy
    seg0.unknown_label_0x90 = Some("Druckleitung".to_string());
    let seg1 = seg(
        1,
        50,
        3.0,
        0.0,
        0.0,
        0.0,
        0.0, // no stored inner diameter → inherit DN 50 from seg0
        -1,  // outside the stored calculation
        r("S1", 0, 1),
        r("S1", 0, 1),
    );
    let r1 = elem(
        "R1",
        "R",
        2,
        0,
        r("V1", 0, 4),
        r("S1", 0, 1),
        vec![seg0, seg1],
    );

    let streams = vec![
        ProjectStream {
            path: "PROJEKT 1/VERSION/Version".to_string(),
            kind: StreamKind::Version(VersionStream {
                data_version: 425,
                version_text: "425".to_string(),
                size: 8,
                log: None,
            }),
        },
        ProjectStream {
            path: "PROJEKT 1/PROJEKTDATEN/Projektdaten".to_string(),
            kind: projektdaten(),
        },
        ProjectStream {
            path: "PROJEKT 1/ANLAGE/Stempelfeld".to_string(),
            kind: StreamKind::Stempelfeld(CAnlageDat {
                header: hdr("Arbeitsweise"),
                unknown_obj_0x48: 0,
                unknown_legacy_dummy: None,
                unknown_obj_0x50: 0,
                unknown_obj_0xc0: 0,
                unknown_double_0x58: 10.0,
                unknown_obj_0xc4: 0,
                unknown_obj_0xc8: 0,
                unknown_obj_0xcc: 0,
                unknown_double_0xd0: 0.0,
                unknown_double_0xd8: 0.0,
                unknown_obj_0xe0: 0,
                unknown_blk1: vec![0; 4],
                unknown_blk2: vec![0; 4],
                size: 0,
                log: None,
            }),
        },
        ProjectStream {
            path: "PROJEKT 1/REGALSCHUTZ/Schutz".to_string(),
            kind: schutz(),
        },
        ProjectStream {
            path: "PROJEKT 1/SPRINKLER/Sprinkler".to_string(),
            kind: sprinkler_stream(),
        },
        ProjectStream {
            path: "PROJEKT 1/EXTELEM/ExtElem".to_string(),
            kind: StreamKind::ExtElem(crate::spr::ExtElemStream {
                header: hdr("Externes Element"),
                list_field1: 1,
                count: 1,
                elements: vec![CExtElObj {
                    header: hdr("X1"),
                    unknown_legacy_i32: None,
                    id: "X1".to_string(),
                    unknown_d1: 0.0,
                    unknown_d2: 0.0,
                    unknown_d3: 0.0,
                    unknown_d4: 0.0,
                    unknown_obj_0xa4: 0,
                    unknown_obj_0xa0: 0,
                    unknown_d5: 0.0,
                    unknown_d6: 0.0,
                    unknown_d7: 0.0,
                    unknown_0x60: IntOrDouble::Double(150.0),
                    label: Some(" ".to_string()),
                }],
                size: 0,
                log: None,
            }),
        },
        ProjectStream {
            path: "PROJEKT 1/STRANGROHRE/Strangrohre".to_string(),
            kind: pipe_list("Strangrohre", vec![r1]),
        },
        ProjectStream {
            path: "PROJEKT 1/VERTEILERLEITUNGEN/Verteilerleitungen".to_string(),
            kind: pipe_list("Verteilerleitungen", vec![v1]),
        },
        ProjectStream {
            path: "PROJEKT 1/ZULEITUNG/Zuleitung".to_string(),
            kind: pipe_list("Zuleitung", vec![z1]),
        },
        ProjectStream {
            path: "PROJEKT 1/DRUCKSEITEN/Kennungen".to_string(),
            kind: StreamKind::Kennungen(COutFlagsArray {
                strings: vec!["Ausgabe-Protokolle:".to_string()],
                flags: vec![2],
                size: 0,
                log: None,
            }),
        },
        ProjectStream {
            path: "PROJEKT 1/ERGEBNISSE/Berechnung".to_string(),
            kind: StreamKind::Berechnung(CSprinkCalc {
                unknown_obj_0x1e0: 356,
                unknown_double_0x1e8: 0.5,
                unknown_double_0x1f0: 20.45,
                unknown_blk_a: vec![1, 0, 61, 2],
                unknown_blk_b: vec![1, 0, 61, 2],
                unknown_obj_0x4d8: 356,
                unknown_label_0x4b4: Some(String::new()),
                unknown_label_0x4d4: Some(" R 61- S6".to_string()),
                unknown_double_0x8c0: 0.5,
                unknown_count1_0x41c: 395,
                group: BerechnungGroup {
                    unknown_d_0x1a8: 0.0,
                    unknown_d_0x1b0: 0.0,
                    unknown_d_0x1b8: 0.0,
                    unknown_d_0x1c0: Some(0.0),
                    unknown_d_0x1c8: Some(0.0),
                    unknown_d_0x890: 0.0,
                    unknown_d_0x898: 0.0,
                    unknown_d_0x8a0: 0.0,
                    unknown_d_0x8a8: 0.0,
                    unknown_i_0x1d0: 0,
                    last_index: -1,
                },
                rows: Vec::new(),
                size: 0,
                log: None,
            }),
        },
    ];

    SprFile {
        root_contents: Some(ContentsStream {}),
        projects: vec![SprProject {
            name: "PROJEKT 1".to_string(),
            file_version: 425,
            streams,
        }],
    }
}

fn codes(report: &ImportReport) -> BTreeSet<&'static str> {
    report.notes.iter().map(|n| n.code).collect()
}

// ---------------------------------------------------------------------------
// Synthetic unit tests
// ---------------------------------------------------------------------------

#[test]
fn sprinkler_rows_carry_the_design_density_and_the_arm_over() {
    // The stored run's sprinkler row (`d9`/`d10` set) holds the arm-over
    // (`d3`/`d4` length, `d1` inner diameter) and the type catalogue holds the
    // design density `CSpriObj`. Both decide the required flow
    // `max(area·density, K·p_min^n)` and the hydraulic length, so both must
    // reach the model.
    let mut file = synthetic_file();
    for project in &mut file.projects {
        for stream in &mut project.streams {
            let StreamKind::Berechnung(calc) = &mut stream.kind else {
                continue;
            };
            let mut row = crate::spr::BerechnungRow {
                s1: "R 1- S1".to_string(),
                s2: "Druckleitung".to_string(),
                s3: None,
                unknown_obj_0x268: 2,
                design_value: 27.2,
                node_i2: 0,
                node_i3: 0,
                node_i4: 0,
                node_i5: 0,
                unknown_result_d2: 1.0,
                unknown_obj_0x58c: 0.0,
                dn: 25,
                length_m: 0.5,
                total_length_m: 1.27,
                unknown_result_d5: 0.02943,
                unknown_result_d6: 0.0,
                unknown_result_d7: 0.31,
                unknown_result_d8: 0.0,
                unknown_result_d9: 80.0,
                unknown_result_d10: 270.0,
                c_wert: Some(120.0),
            };
            row.unknown_result_d9 = 80.0;
            calc.rows.push(row);
        }
    }
    let result = spr_to_project(&file, 0).expect("import");
    let emitters: Vec<&spri_model::Emitter> = result.project.network.emitters.values().collect();
    assert!(!emitters.is_empty());
    for emitter in emitters {
        // `CSpriObj` density = 9.0 mm/min in the synthetic file.
        assert_eq!(emitter.density_mm_min, Some(9.0), "design density");
        let connection = emitter.connection.as_ref().expect("arm-over");
        assert!(
            (connection.equivalent_length_m - 1.27).abs() < 1e-9,
            "stored arm-over length (incl. fittings): {}",
            connection.equivalent_length_m
        );
        assert_eq!(connection.nominal_dn, 25, "row's inner diameter wins");
        assert_eq!(connection.c_factor, Some(120.0));
        // `d5 = 0.02943 bar` is the connection's stored static head; with the
        // default 1000 kg/m³ that is exactly 0.3 m and positive = head above
        // the tee.
        assert!(
            (connection.height_m - 0.3).abs() < 1e-9,
            "stored d5 becomes the connection height: {}",
            connection.height_m
        );
    }
}

#[test]
fn arm_over_c_is_the_majority_of_the_types_rows_and_d5_uses_the_legacy_constant() {
    // The per-type C comes from the majority of the type's rows (a first row
    // without `c_wert` must not win), and `d5` converts with the 0.0981 bar/m
    // the older profiles use, so `d5 = 0.0981` is exactly 1 m.
    let mut file = synthetic_file();
    for project in &mut file.projects {
        for stream in &mut project.streams {
            let StreamKind::Berechnung(calc) = &mut stream.kind else {
                continue;
            };
            for (c_wert, total_length_m) in [(None, 1.27), (Some(130.0), 1.27), (Some(130.0), 1.27)]
            {
                calc.rows.push(crate::spr::BerechnungRow {
                    s1: "R 1- S1".to_string(),
                    s2: "Druckleitung".to_string(),
                    s3: None,
                    unknown_obj_0x268: 2,
                    design_value: 27.2,
                    node_i2: 0,
                    node_i3: 0,
                    node_i4: 0,
                    node_i5: 0,
                    unknown_result_d2: 1.0,
                    unknown_obj_0x58c: 0.0,
                    dn: 25,
                    length_m: 0.5,
                    total_length_m,
                    unknown_result_d5: 0.0981,
                    unknown_result_d6: 0.0,
                    unknown_result_d7: 0.31,
                    unknown_result_d8: 0.0,
                    unknown_result_d9: 80.0,
                    unknown_result_d10: 270.0,
                    c_wert,
                });
            }
        }
    }
    let result = spr_to_project(&file, 0).expect("import");
    let mut found = 0;
    for emitter in result.project.network.emitters.values() {
        let Some(connection) = emitter.connection.as_ref() else {
            continue;
        };
        found += 1;
        assert_eq!(
            connection.c_factor,
            Some(130.0),
            "the majority C wins over the first row's missing value"
        );
        assert!(
            (connection.height_m - 1.0).abs() < 1e-9,
            "d5 = 0.0981 bar is exactly 1 m with the legacy constant, got {}",
            connection.height_m
        );
    }
    assert!(found > 0, "the fixture's emitters carry the arm-over");
}

#[test]
fn synthetic_topology_counts_and_validation() {
    let file = synthetic_file();
    let result = spr_to_project(&file, 0).expect("import");
    let p = &result.project;

    // 3 elements → 4 segments → 4 pipes; 5 junction classes → 5 nodes;
    // 2 sprinkler locations → 2 emitters; 1 supply.
    assert_eq!(p.network.pipes.len(), 4, "one Pipe per CSubRohr segment");
    assert_eq!(p.network.nodes.len(), 5);
    assert_eq!(p.network.emitters.len(), 2);
    assert_eq!(p.network.supplies.len(), 1);

    let issues = p.validate();
    let errors: Vec<_> = issues
        .iter()
        .filter(|i| i.severity == IssueSeverity::Error)
        .collect();
    assert!(errors.is_empty(), "validation errors: {errors:#?}");

    // Node numbering: junction names, emitter numbers on sprinkler nodes,
    // `E0` on the source.
    let numbers: BTreeSet<&str> = p
        .network
        .nodes
        .values()
        .map(|n| n.number.as_str())
        .collect();
    for expected in ["V1", "E0", "R1", "S1", "S2"] {
        assert!(
            numbers.contains(expected),
            "missing node {expected}: {numbers:?}"
        );
    }

    // Elevations accumulated from E0 (z = 0 there).
    let z_of = |number: &str| {
        p.network
            .nodes
            .values()
            .find(|n| n.number == number)
            .unwrap_or_else(|| panic!("node {number}"))
            .elevation
            .m()
    };
    assert!((z_of("E0") - 0.0).abs() < 1e-9);
    assert!((z_of("V1") - 1.0).abs() < 1e-9, "{}", z_of("V1"));
    assert!((z_of("R1") - 2.0).abs() < 1e-9, "{}", z_of("R1"));
    assert!((z_of("S1") - 2.5).abs() < 1e-9, "{}", z_of("S1"));

    // No coordinates anywhere.
    assert!(p.network.nodes.values().all(|n| n.position.is_none()));
    assert!(p
        .network
        .pipes
        .values()
        .all(|pp| pp.geometry_source == spri_model::GeometrySource::Synthesized));
}

#[test]
fn synthetic_pipe_fields() {
    let file = synthetic_file();
    let result = spr_to_project(&file, 0).expect("import");
    let p = &result.project;

    let by_number: BTreeMap<&str, &spri_model::Pipe> = p
        .network
        .pipes
        .values()
        .map(|pp| (pp.number.as_str(), pp))
        .collect();

    let z = by_number["Z 1-1"];
    assert_eq!(z.role, spri_model::PipeRole::Zuleitung);
    assert_eq!(z.nominal_dn, 100);
    assert!((z.inner_diameter.mm() - 107.1).abs() < 1e-9);
    assert!((z.length.m() - 5.0).abs() < 1e-9);
    assert!((z.extra_equivalent_length.m() - 0.0).abs() < 1e-9);
    assert_eq!(z.fittings.len(), 1);
    assert_eq!(z.fittings[0].kind, spri_model::FittingKind::Schieber);
    assert_eq!(z.c_factor, Some(120.0));
    // Element-stored `laenge_gesamt` 8.0 − length 5.0 − Sonderlänge 0.0.
    assert!(
        (z.fittings_length_override.expect("element length").m() - 3.0).abs() < 1e-9,
        "stored fitting length"
    );

    let v = by_number["V 1-1"];
    assert_eq!(v.role, spri_model::PipeRole::Verteilerleitung);
    assert!(
        (v.extra_equivalent_length.m() - 2.0).abs() < 1e-9,
        "Sonderlänge"
    );
    assert_eq!(v.fittings.len(), 2); // 2 B + 1 T

    // Element-stored `laenge_gesamt` 14.0 − length 10.0 − Sonderlänge 2.0.
    assert!(
        (v.fittings_length_override.expect("element length").m() - 2.0).abs() < 1e-9,
        "stored fitting length excludes the Sonderlänge"
    );

    let r11 = by_number["R 1-1"];
    assert_eq!(r11.role, spri_model::PipeRole::Strangrohr);
    assert_eq!(r11.nominal_dn, 50);
    assert!((r11.inner_diameter.mm() - 53.0).abs() < 1e-9);
    assert!((r11.length.m() - 6.0).abs() < 1e-9);
    assert_eq!(r11.label, "Druckleitung"); // `CSubRohr.s+0x90` remark
    assert_eq!(r11.fittings.len(), 1);
    assert_eq!(r11.fittings[0].kind, spri_model::FittingKind::Bogen);
    assert!(
        (r11.fittings_length_override.expect("element length").m() - 1.0).abs() < 1e-9,
        "element-stored fitting length 7.0 − 6.0"
    );

    // Unconnected segment: length kept, inner diameter inherited from the
    // other DN 50 segment of the same file.
    let r12 = by_number["R 1-2"];
    assert!((r12.length.m() - 3.0).abs() < 1e-9);
    assert!((r12.inner_diameter.mm() - 53.0).abs() < 1e-9);
}

#[test]
fn an_inconsistent_stored_total_warns_and_keeps_table_pricing() {
    // `laenge_gesamt < length + Sonderlänge` used to become
    // `fittings_length_override = Some(0)` with no warning, charging zero
    // fitting loss. Keep `None` (table pricing) and report the row.
    let mut file = synthetic_file();
    if let StreamKind::PipeList(list) = &mut file.projects[0].streams[8].kind {
        // Z 1-1: geometric length 5.0 m, Sonderlänge 0.0 m.
        list.pipes[0].sub_pipes[0].total_length_m = 1.0;
    } else {
        panic!("expected the Zuleitung pipe list");
    }
    let result = spr_to_project(&file, 0).expect("import");
    let pipe = result
        .project
        .network
        .pipes
        .values()
        .find(|pipe| pipe.number == "Z 1-1")
        .expect("Z 1-1 imported");
    assert_eq!(
        pipe.fittings_length_override, None,
        "a stale total must not become Some(0)"
    );
    let note = result
        .report
        .notes
        .iter()
        .find(|note| note.code == "total-length-inconsistent")
        .expect("inconsistent total reported");
    assert_eq!(note.element.as_deref(), Some("Z 1-1"));
    assert!(note.message.contains("instead of being clamped to 0"));
}

#[test]
fn spr_import_pins_the_sprinkler_exponent_to_one_half() {
    // Documented limitation: `CSpriObj` has no Lechler/nozzle flag, so `.SPR`
    // always imports n = 0.5 even when the type name says Lechler. Remove this
    // test when the flag is decoded.
    let mut file = synthetic_file();
    for project in &mut file.projects {
        for stream in &mut project.streams {
            if let StreamKind::Sprinkler(list) = &mut stream.kind {
                for record in &mut list.records {
                    record.name = "Lechler".to_string();
                    record.label = Some("Lechler Düse".to_string());
                }
            }
        }
    }
    let result = spr_to_project(&file, 0).expect("import");
    assert!(!result.project.network.emitters.is_empty());
    for emitter in result.project.network.emitters.values() {
        assert_eq!(
            emitter.k_factor.exponent(),
            0.5,
            ".SPR cannot represent the 0.4 Lechler exponent"
        );
    }
}

#[test]
fn synthetic_emitters_supply_header_and_areas() {
    let file = synthetic_file();
    let result = spr_to_project(&file, 0).expect("import");
    let p = &result.project;

    let emitters: Vec<&spri_model::Emitter> = p.network.emitters.values().collect();
    assert_eq!(emitters.len(), 2);
    for e in &emitters {
        assert_eq!(e.kind, spri_model::EmitterKind::Sprinkler);
        assert!((e.k_factor.l_min_bar() - 80.0).abs() < 1e-9);
        assert_eq!(e.type_name.as_deref(), Some("S1"));
        assert_eq!(e.label, "Sprinkler S1 Produktion");
        assert!((e.min_pressure.expect("stored min pressure").bar() - 0.5).abs() < 1e-9);
        assert!((e.coverage_area_m2.expect("stored area") - 10.0).abs() < 1e-9);
        let connection = e.connection.as_ref().expect("stored sprinkler connection");
        assert_eq!(connection.nominal_dn, 15, "stored arm-over ID 16.0 mm");
        assert_eq!(connection.c_factor, Some(120.0));
        assert_eq!(connection.equivalent_length_m, 0.0, ".SPR stores no length");
        assert!(p.network.nodes.contains_key(&e.node));
    }

    let supply = p.network.supplies.values().next().expect("supply");
    assert_eq!(supply.number, "E0");
    assert!(matches!(
        supply.kind,
        spri_model::SupplyKind::FixedPressure(p) if p.pa() == 0.0
    ));

    let h = &p.header;
    assert_eq!(h.project_number, "---");
    assert_eq!(h.operator, "Test GmbH");
    assert_eq!(h.street, "Teststraße 1");
    assert_eq!(h.city, "12345 Teststadt");
    assert_eq!(h.object_name, "Werk");
    assert_eq!(h.building_name, "Halle 1");
    assert_eq!(h.date, "01.01.24");
    assert_eq!(h.clerk, "Muster");
    assert_eq!(h.c_value_default, 120.0);
    assert_eq!(h.pipe_standard, "2448/2458");
    // `CGittMax` holds the density the reports print.
    assert_eq!(h.design_density_mm_min, 10.0);
    assert_eq!(h.design_area_m2, 260.0);

    assert_eq!(p.design_areas.len(), 1, "only the configured coverage row");
    assert_eq!(p.design_areas[0].number, "Deckenschutz");
    assert_eq!(p.design_areas[0].sprinkler_count, 30);
    assert_eq!(p.design_areas[0].floor_count, 1);
    assert!((p.design_areas[0].max_spacing_m - 2.66).abs() < 1e-9);
    // membership is not stored in `.SPR` → no emitter assigned
    assert!(p.design_areas[0].members.is_empty());
    assert!(p.network.emitters.values().all(|e| e.design_area.is_none()));
}

#[test]
fn synthetic_report_and_legacy_are_lossless() {
    let mut file = synthetic_file();
    // The element-level `refTo` of `R1` points at an external element while
    // the segment ref still names the sprinkler — both are recorded, and the
    // external ref must be reported (`i2 == 8`).
    if let StreamKind::PipeList(list) = &mut file.projects[0].streams[6].kind {
        list.pipes[0].ref_to = r("X1", 0, 8);
    } else {
        panic!("expected a pipe list");
    }
    let result = spr_to_project(&file, 0).expect("import");
    let p = &result.project;
    let c = codes(&result.report);

    for expected in [
        "supply-pressure-defaulted",
        "geometry-synthesized",
        "sprinkler-instance-numbers-generated",
        "pumps-not-in-spr",
        "standard-not-in-spr",
        "design-area-membership-not-stored",
        "coverage-row-unused",
        "header-fields-unmapped",
        "segment-fields-unmapped",
        "inner-diameter-defaulted",
        "inner-diameter-from-segment-field",
        "total-length-in-legacy",
        "unconnected-segment",
        "external-element-ref",
        "ref-mismatch-element-vs-segment",
        "stored-results-cached",
    ] {
        assert!(
            c.contains(expected),
            "missing report note {expected}: {c:?}"
        );
    }

    for key in [
        "spr.gridLimits",
        "spr.stampSheet",
        "spr.outputConfig",
        "spr.extElements",
        "spr.sprinklerTypes",
        "spr.results",
        "spr.headerUnmapped",
        "spr.pipeElements",
        "spr.segmentsUnmapped",
        "spr.version",
    ] {
        assert!(p.legacy.contains_key(key), "missing legacy key {key}");
    }

    let seg_unmapped = &p.legacy["spr.segmentsUnmapped"];
    assert_eq!(
        seg_unmapped["total_length_m"]
            .as_array()
            .expect("array")
            .len(),
        4
    );
    assert_eq!(
        seg_unmapped["fitting_0x5c"]
            .as_array()
            .expect("array")
            .len(),
        4
    );
    assert_eq!(
        seg_unmapped["flag_0x8c"].as_array().expect("array").len(),
        4
    );
    // element file order = stream order: R1 seg0, R1 seg1, V1 seg0, Z1 seg0
    assert_eq!(seg_unmapped["section_group_id"][1], -1);
    assert_eq!(
        p.legacy["spr.gridLimits"]["min_water_density_mm_per_min"],
        10.0
    );

    // The report entries name the element they refer to where they have one.
    let unconnected = result
        .report
        .notes
        .iter()
        .find(|n| n.code == "unconnected-segment")
        .expect("note");
    assert_eq!(unconnected.element.as_deref(), Some("R 1-2"));
}

#[test]
fn external_element_becomes_a_k_law_hydrant_emitter() {
    let mut file = synthetic_file();
    // Reference the `ExtElem` group from R1's end, like the known `H 1- X2`
    // rows (`i2 == 8`), and give it a minimum pressure of 5 bar.
    if let StreamKind::PipeList(list) = &mut file.projects[0].streams[6].kind {
        let last = list.pipes[0].sub_pipes.len() - 1;
        list.pipes[0].ref_to = r("X1", 0, 8);
        list.pipes[0].sub_pipes[last].ref_to = r("X1", 0, 8);
    } else {
        panic!("expected a pipe list");
    }
    if let StreamKind::ExtElem(ext) = &mut file.projects[0].streams[5].kind {
        ext.elements[0].unknown_d1 = 5.0;
        ext.elements[0].unknown_obj_0xa4 = 25;
        ext.elements[0].unknown_0x60 = IntOrDouble::Double(150.0);
    } else {
        panic!("expected the ExtElem stream");
    }

    let result = spr_to_project(&file, 0).expect("import");
    let hydrants: Vec<_> = result
        .project
        .network
        .emitters
        .values()
        .filter(|emitter| emitter.kind == spri_model::EmitterKind::Hydrant)
        .collect();
    assert_eq!(
        hydrants.len(),
        1,
        "one emitter per referenced ExtElem group"
    );
    let hydrant = hydrants[0];
    assert!((hydrant.k_factor.l_min_bar() - 150.0).abs() < 1e-9);
    assert!((hydrant.min_pressure.expect("d1").bar() - 5.0).abs() < 1e-9);
    assert_eq!(hydrant.number, "X1");
    assert_eq!(hydrant.type_name.as_deref(), Some("X1"));
    assert_eq!(
        hydrant.min_flow.l_min(),
        0.0,
        "an ExtElem group has no prescribed flow: it is a K-law outlet"
    );
    assert!(!hydrant.is_fixed_demand());
    assert!(hydrant.is_pressure_dependent());
    assert!(
        !codes(&result.report).contains(&"external-elements-unmapped"),
        "a referenced K>0 group is imported, not reported as unmapped"
    );
}

#[test]
fn no_such_project_is_an_error() {
    let file = synthetic_file();
    match spr_to_project(&file, 7) {
        Err(ImportError::NoSuchProject { index: 7, count: 1 }) => {}
        other => panic!("expected NoSuchProject, got {other:?}"),
    }
}

#[test]
fn dangling_ref_is_reported_not_fatal() {
    let mut file = synthetic_file();
    // `V1` now ends at an element that does not exist.
    if let StreamKind::PipeList(list) = &mut file.projects[0].streams[6].kind {
        list.pipes[0].ref_to = r("R9", 8, 2);
        let last = list.pipes[0].sub_pipes.len() - 1;
        list.pipes[0].sub_pipes[last].ref_to = r("R9", 8, 2);
    } else {
        panic!("expected a pipe list");
    }
    let result = spr_to_project(&file, 0).expect("import must stay best-effort");
    assert!(codes(&result.report).contains("dangling-ref"));
}

#[test]
fn missing_e0_is_inconsistent() {
    let mut file = synthetic_file();
    if let StreamKind::PipeList(list) = &mut file.projects[0].streams[8].kind {
        // `Zuleitung` stream: point the supply end somewhere else.
        list.pipes[0].ref_to = r("V1", 0, 4);
        list.pipes[0].sub_pipes[0].ref_to = r("V1", 0, 4);
    } else {
        panic!("expected the Zuleitung pipe list");
    }
    match spr_to_project(&file, 0) {
        Err(ImportError::Inconsistent { element, .. }) => assert_eq!(element, "E0"),
        other => panic!("expected Inconsistent(E0), got {:?}", other.map(|_| ())),
    }
}

// ---------------------------------------------------------------------------
// Stage tests — one per pipeline stage where practical
// ---------------------------------------------------------------------------

/// Runs the pipeline up to and including stage 4 (`build_node_classes`).
fn importer_through_node_classes(file: &SprFile) -> Importer<'_> {
    let mut imp = Importer::new(&file.projects[0]);
    imp.collect_elements().expect("element registry");
    imp.build_boundary_graph();
    imp.build_node_classes();
    imp
}

#[test]
fn stage_collect_elements_builds_the_registry() {
    let file = synthetic_file();
    let mut imp = Importer::new(&file.projects[0]);
    imp.collect_elements().expect("element registry");

    // stream order: Strangrohre (R1), Verteilerleitungen (V1), Zuleitung (Z1)
    let keys: Vec<(i32, i32)> = imp.elems.iter().map(|e| e.key).collect();
    assert_eq!(keys, [(2, 0), (4, 0), (6, 0)]);
    // boundary ids: R1 has 2 segments → 3 boundaries, V1/Z1 → 2 each = 7
    let bases: Vec<usize> = imp.elems.iter().map(|e| e.base).collect();
    assert_eq!(bases, [0, 3, 5]);
    assert_eq!(imp.elems[0].boundary(2), 2); // R1 ends at boundary 2
    assert_eq!(imp.elems[2].boundary(1), 6); // Z1 ends at boundary 6
    assert_eq!(imp.elems[0].role, spri_model::PipeRole::Strangrohr);
    assert_eq!(imp.elems[0].number, 1);
    assert_eq!(imp.elems[0].label(), "R1");
}

#[test]
fn stage_boundary_graph_joins_mutual_junctions() {
    let file = synthetic_file();
    let imp = importer_through_node_classes(&file);
    let (r1, v1, z1) = (&imp.elems[0], &imp.elems[1], &imp.elems[2]);
    let class_of = |e: &Elem, b: usize| imp.class_root[e.boundary(b)];

    // `R1.from = V1` ⇔ `V1.to = R1`: R1's start meets V1's end.
    assert_eq!(class_of(r1, 0), class_of(v1, 1));
    // `Z1.from = V1` ⇔ `V1.from = Z1`: both starts meet
    assert_eq!(class_of(z1, 0), class_of(v1, 0));
    // `Z1.to = E0`: the supply end is the source class
    assert_eq!(class_of(z1, 1), imp.class_root[imp.graph.source]);
    // sprinkler locations stay their own junctions (one emitter each)
    assert_ne!(class_of(r1, 1), class_of(r1, 2));
    assert_ne!(class_of(r1, 1), class_of(r1, 0));
    // five classes in first-appearance order (boundary 0 of R1 first, the
    // source class second because boundary 1 of R1 is a sprinkler and
    // boundary 1 of V1 comes later)
    assert_eq!(imp.roots_in_order.len(), 5);
}

#[test]
fn stage_elevations_accumulate_from_the_source() {
    let file = synthetic_file();
    let imp = importer_through_node_classes(&file);
    let z = imp.accumulate_elevations();
    let class_of = |e: usize, b: usize| imp.class_root[imp.elems[e].boundary(b)];

    // z = 0 at E0, then the stored Δz per segment (synthetic fixture: Z1 −1 m,
    // V1 +1 m, R1 +0.5 m / 0 m)
    let source = imp.class_root[imp.graph.source];
    assert_eq!(z[&source], 0.0);
    assert!((z[&class_of(2, 0)] - 1.0).abs() < 1e-9, "Z1 start");
    assert!((z[&class_of(1, 1)] - 2.0).abs() < 1e-9, "V1 end");
    assert!((z[&class_of(0, 1)] - 2.5).abs() < 1e-9, "R1 sprinkler node");
    assert!((z[&class_of(0, 2)] - 2.5).abs() < 1e-9, "R1 end");
}

#[test]
fn stage_pipe_artifacts_default_inner_diameters() {
    let mut artifacts = PipeArtifacts::default();
    let v1 = r("V1", 0, 4);
    let s1 = r("S1", 0, 1);

    // 1. the stored segment value wins and needs no note
    let stored = seg(0, 50, 1.0, 1.0, 0.0, 0.0, 53.0, 0, v1.clone(), s1.clone());
    assert_eq!(artifacts.inner_diameter_mm(&stored, "R 1-1"), 53.0);
    assert!(artifacts.defaulted_ids.is_empty());

    // 2. a segment without a stored value inherits from the same DN
    artifacts.dn_from_file.insert(50, 53.0);
    let missing = seg(1, 50, 1.0, 0.0, 0.0, 0.0, 0.0, -1, s1.clone(), s1.clone());
    assert_eq!(artifacts.inner_diameter_mm(&missing, "R 1-2"), 53.0);
    assert_eq!(artifacts.defaulted_ids[&50], (1, "R 1-2".to_string()));

    // 3. a DN the file never stores falls back to the legacy AEQUI table
    let fallback = seg(2, 40, 1.0, 0.0, 0.0, 0.0, 0.0, -1, s1.clone(), s1.clone());
    assert_eq!(artifacts.inner_diameter_mm(&fallback, "R 1-3"), 41.8);
    assert_eq!(artifacts.defaulted_ids[&40], (1, "R 1-3".to_string()));

    // `record_segment` fills the legacy overflow and the report lists
    artifacts.record_segment(&missing, "R 1-2");
    assert_eq!(artifacts.seg_section, [-1]);
    assert_eq!(artifacts.unconnected, ["R 1-2"]);
    assert_eq!(artifacts.len_total, [0.0]);
}

// ---------------------------------------------------------------------------
// Deterministic ids + zero-length risers
// ---------------------------------------------------------------------------

/// All element ids of a project (as strings) — used to compare two imports.
fn element_ids(project: &spri_model::Project) -> BTreeSet<String> {
    project
        .network
        .nodes
        .keys()
        .map(|id| format!("node:{id}"))
        .chain(project.network.pipes.keys().map(|id| format!("pipe:{id}")))
        .chain(
            project
                .network
                .emitters
                .keys()
                .map(|id| format!("emitter:{id}")),
        )
        .chain(
            project
                .network
                .supplies
                .keys()
                .map(|id| format!("supply:{id}")),
        )
        .collect()
}

#[test]
fn deterministic_ids_same_file_same_project() {
    let file = synthetic_file();
    let first = spr_to_project(&file, 0).expect("import").project;
    let second = spr_to_project(&file, 0).expect("import").project;
    assert_eq!(
        first.to_json().expect("json"),
        second.to_json().expect("json"),
        "importing the same file twice must give the identical project (task I-11)"
    );
    assert_eq!(element_ids(&first), element_ids(&second));

    // Different content (one length changed) → no shared element id.
    let mut other = synthetic_file();
    if let StreamKind::PipeList(list) = &mut other.projects[0].streams[6].kind {
        list.pipes[0].sub_pipes[0].length_m = 6.5;
    } else {
        panic!("expected the Strangrohre pipe list");
    }
    let changed = spr_to_project(&other, 0).expect("import").project;
    let shared: Vec<String> = element_ids(&first)
        .intersection(&element_ids(&changed))
        .cloned()
        .collect();
    assert!(
        shared.is_empty(),
        "two files with different content must not share ids: {shared:?}"
    );
}

#[test]
fn zero_length_riser_uses_the_height_difference() {
    // One project's `V 4-2` stores length 0 m with Δz = -1 m: a vertical piece
    // whose length is missing.
    let mut file = synthetic_file();
    if let StreamKind::PipeList(list) = &mut file.projects[0].streams[6].kind {
        let seg = &mut list.pipes[0].sub_pipes[1];
        seg.length_m = 0.0;
        seg.height_m = -1.5;
    } else {
        panic!("expected the Strangrohre pipe list");
    }
    let result = spr_to_project(&file, 0).expect("import");
    let pipe = result
        .project
        .network
        .pipes
        .values()
        .find(|pipe| pipe.number == "R 1-2")
        .expect("imported segment");
    assert!(
        (pipe.length.m() - 1.5).abs() < 1e-9,
        "riser length must be |Δz|, got {}",
        pipe.length.m()
    );
    let note = result
        .report
        .notes
        .iter()
        .find(|n| n.code == "zero-length-riser-from-height")
        .expect("riser note");
    assert_eq!(note.severity, crate::import::report::Severity::Guessed);
    assert_eq!(note.element.as_deref(), Some("R 1-2"));
    assert!(
        result
            .project
            .validate()
            .iter()
            .all(|issue| issue.severity != spri_model::Severity::Error),
        "the riser must not leave a zero-length connector"
    );
}
