//! Contract tests for the open valve and pipe data.
//!
//! These tests are deliberately data-facing: they load every compiled-in TOML
//! file through the public loaders and check the properties a citation-bearing
//! catalog must have.

use spri_catalog::{
    inner_diameter_mm, open_pipe_series, open_pipes, open_valve, open_valves, open_valves_by_kind,
    open_valves_by_manufacturer, OpenValveKind,
};

#[test]
fn every_valve_record_has_a_public_citation() {
    let valves = open_valves().expect("open valve data");
    assert!(valves.len() >= 50, "only {} valve records", valves.len());
    for valve in &valves {
        assert!(
            valve.source.url.starts_with("https://"),
            "{} {}: {}",
            valve.manufacturer,
            valve.name,
            valve.source.url
        );
        assert_eq!(valve.source.retrieved.len(), 10);
        assert!(!valve.source.document.trim().is_empty());
        assert!(!valve.source.revision.trim().is_empty());
        assert!(!valve.source.page.trim().is_empty());
        assert!(!valve.source.table.trim().is_empty());
        assert!(valve.equivalent_length_m > 0.0);
        assert!(valve.as_c120() >= valve.equivalent_length_m);
    }
}

#[test]
fn all_four_valve_categories_have_several_manufacturers() {
    for kind in [
        OpenValveKind::Check,
        OpenValveKind::WetAlarm,
        OpenValveKind::DryAlarm,
        OpenValveKind::Deluge,
    ] {
        let valves = open_valves_by_kind(kind).expect("kind lookup");
        assert!(
            valves.len() >= 5,
            "{} has only {} records",
            kind.as_str(),
            valves.len()
        );
        let mut makers: Vec<&str> = valves
            .iter()
            .map(|valve| valve.manufacturer.as_str())
            .collect();
        makers.sort_unstable();
        makers.dedup();
        assert!(
            makers.len() >= 2,
            "{} has only one manufacturer",
            kind.as_str()
        );
    }
}

#[test]
fn c100_records_convert_to_c120() {
    let vxr = open_valves_by_manufacturer("Viking")
        .expect("Viking")
        .into_iter()
        .find(|valve| valve.name.contains("VXR") && valve.dn == 100)
        .expect("VXR DN100");
    assert!((vxr.basis_c - 100.0).abs() < f64::EPSILON);
    let expected = 6.4 * 1.2_f64.powf(1.852);
    assert!((vxr.as_c120() - expected).abs() < 0.01);
}

#[test]
fn wet_alarm_dn100_has_several_independent_products() {
    let products = open_valves_by_kind(OpenValveKind::WetAlarm)
        .expect("wet alarm")
        .into_iter()
        .filter(|valve| valve.dn == 100)
        .collect::<Vec<_>>();
    assert!(products.len() >= 4, "only {} products", products.len());
    // Independent manufacturers agree on the 5.2-7.3 m band.
    for valve in &products {
        assert!(
            (4.0..=9.0).contains(&valve.as_c120()),
            "{}: {} m",
            valve.name,
            valve.as_c120()
        );
    }
}

#[test]
fn lookup_returns_none_for_an_unpublished_size() {
    assert!(open_valve(OpenValveKind::Check, 999)
        .expect("lookup")
        .is_none());
}

#[test]
fn every_pipe_row_is_consistent_and_cited() {
    let pipes = open_pipes().expect("open pipe data");
    assert!(pipes.len() >= 50, "only {} pipe rows", pipes.len());
    for pipe in &pipes {
        assert!(pipe.source.url.starts_with("https://"));
        assert_eq!(pipe.source.retrieved.len(), 10);
        assert!((pipe.od_mm - 2.0 * pipe.wall_mm - pipe.id_mm).abs() <= 0.3);
    }
}

#[test]
fn gf_and_tata_agree_on_the_en10255_medium_bore() {
    let rows = open_pipe_series("EN 10255", "medium").expect("EN 10255 medium");
    for dn in [15, 20, 25, 32, 40, 50, 65, 80, 100] {
        let gf = rows
            .iter()
            .find(|pipe| pipe.manufacturer == "Georg Fischer" && pipe.dn == dn)
            .expect("GF row");
        let tata = rows
            .iter()
            .find(|pipe| pipe.manufacturer == "Tata Steel" && pipe.dn == dn)
            .expect("Tata row");
        assert_eq!(gf.od_mm, tata.od_mm, "DN{dn} OD");
        assert_eq!(gf.wall_mm, tata.wall_mm, "DN{dn} wall");
    }
}

#[test]
fn dn25_is_27_3_mm_in_en10255_medium() {
    let id = inner_diameter_mm("EN 10255", "medium", 25)
        .expect("lookup")
        .expect("EN 10255 medium DN25");
    assert_eq!(id, 27.3);
}

#[test]
fn normal_wall_covers_dn32_to_dn600() {
    let rows = open_pipe_series("EN 10220", "normal wall (DIN 2458)").expect("normal wall");
    let dns: Vec<i32> = rows.iter().map(|pipe| pipe.dn).collect();
    for dn in [
        32, 40, 50, 65, 80, 100, 125, 150, 200, 250, 300, 350, 400, 450, 500, 600,
    ] {
        assert!(dns.contains(&dn), "missing DN{dn}");
    }
}

#[test]
fn minimax_covers_the_wet_dry_and_deluge_rows() {
    let valves = open_valves_by_manufacturer("Minimax").expect("Minimax");
    let mut wet: Vec<(i32, f64)> = valves
        .iter()
        .filter(|valve| valve.kind == OpenValveKind::WetAlarm)
        .map(|valve| (valve.dn, valve.equivalent_length_m))
        .collect();
    wet.sort_by_key(|(dn, _)| *dn);
    assert_eq!(wet, vec![(80, 4.6), (100, 5.4), (150, 9.6), (200, 11.2)]);
    let mut dry: Vec<(i32, f64)> = valves
        .iter()
        .filter(|valve| valve.kind == OpenValveKind::DryAlarm)
        .map(|valve| (valve.dn, valve.equivalent_length_m))
        .collect();
    dry.sort_by_key(|(dn, _)| *dn);
    assert_eq!(dry, vec![(80, 7.3), (100, 7.89), (150, 11.59)]);
    let mut deluge: Vec<(i32, f64)> = valves
        .iter()
        .filter(|valve| valve.kind == OpenValveKind::Deluge)
        .map(|valve| (valve.dn, valve.equivalent_length_m))
        .collect();
    deluge.sort_by_key(|(dn, _)| *dn);
    assert_eq!(deluge, vec![(50, 3.1), (80, 7.1), (100, 12.0)]);
}
