//! Tests for the open equivalent-length data and loader.
//!
//! The data files must contain only values transcribed from the cited public
//! sources.

use spri_catalog::{open_equivalent_table, open_equivalent_tables};
use spri_model::FittingKind;

#[test]
fn every_open_table_loads() {
    let tables = open_equivalent_tables().expect("all open tables parse");
    assert_eq!(tables.len(), 11, "one file per legacy table id");
    for (index, open) in tables.iter().enumerate() {
        assert_eq!(
            open.table.id,
            index as i32 + 1,
            "ids are 1-based and in order"
        );
        assert_eq!(open.source.units, "m");
        assert!(
            open.source.url.starts_with("https://"),
            "table {} has no public https source: {}",
            open.table.id,
            open.source.url
        );
        assert!(!open.slug.is_empty());
        assert!(
            matches!(open.source.c_factor, 120.0 | 140.0 | 150.0),
            "unexpected C factor {}",
            open.source.c_factor
        );
        assert!(
            !open.table.rows().is_empty(),
            "table {} is empty",
            open.table.id
        );
        for row in open.table.rows() {
            assert!(
                row.inner_diameter_mm > 0.0,
                "DN {} has no inner diameter",
                row.dn
            );
            assert!(row.tee_m >= 0.0 && row.elbow_welded_m >= 0.0 && row.elbow_m >= 0.0);
        }
        // The table is usable through the same lookup surface as the legacy one.
        let first = open.table.rows()[0].dn;
        assert!(open.table.inner_diameter(first).is_some());
    }
}

#[test]
fn loader_selects_a_table_by_id() {
    let table = open_equivalent_table(4).expect("FM Sch40 table");
    assert_eq!(table.table.id, 4);
    assert_eq!(table.source.table, "12(a)");
    assert_eq!(table.slug, "fm_ds3_0_table12a_sch40");
    assert_eq!(
        open_equivalent_table(99)
            .expect_err("no table 99")
            .to_string(),
        "no open equivalent-length table with id 99"
    );
}

#[test]
fn spot_values_are_transcribed_from_the_cited_tables() {
    // VdS CEA 4001 equivalent-length table (DN50 row).
    let vds = open_equivalent_table(1).expect("table 1");
    assert_eq!(
        vds.table
            .equivalent_length(50, FittingKind::TStueck)
            .unwrap()
            .m(),
        2.91
    );
    assert_eq!(
        vds.table
            .equivalent_length(50, FittingKind::Bogen)
            .unwrap()
            .m(),
        0.69
    );
    assert_eq!(
        vds.table
            .equivalent_length(50, FittingKind::Winkel)
            .unwrap()
            .m(),
        1.46
    );
    assert_eq!(
        vds.table
            .equivalent_length(50, FittingKind::Schieber)
            .unwrap()
            .m(),
        0.38
    );
    // the VdS table has no DN125 column; footnote 1 allows interpolation.
    assert_eq!(
        vds.table
            .equivalent_length(125, FittingKind::TStueck)
            .unwrap()
            .m(),
        7.36
    );

    // FM DS 3-0 Table 12(a): DN150 tee is 9.1 m.
    let fm = open_equivalent_table(4).expect("table 4");
    assert_eq!(
        fm.table
            .equivalent_length(150, FittingKind::TStueck)
            .unwrap()
            .m(),
        9.1
    );
    assert_eq!(
        fm.table
            .equivalent_length(20, FittingKind::Bogen)
            .unwrap()
            .m(),
        // Table 12(a) prints no medium-sweep value at DN 20: the standard elbow.
        0.6
    );
    assert_eq!(fm.table.inner_diameter(600).unwrap().mm(), 574.65);
    // FM has no wet/dry/deluge columns; deluge DN150 is the BERMAD 400E sheet.
    assert_eq!(
        fm.table
            .alarm_valve(150, spri_model::ValveKind::Deluge)
            .unwrap()
            .m(),
        27.4
    );

    // aquatherm red catalogue p. 20-21: OD25 (DN15) tee 0.98 m / elbow 0.67 m at C = 150,
    // stored keyed by DN on the C = 120 basis (× (120/150)^1.85; F-03/F-04).
    let aq = open_equivalent_table(7).expect("table 7");
    assert_eq!(
        aq.table
            .equivalent_length(15, FittingKind::TStueck)
            .unwrap()
            .m(),
        0.65
    );
    assert_eq!(
        aq.table
            .equivalent_length(15, FittingKind::Bogen)
            .unwrap()
            .m(),
        0.44
    );
    assert_eq!(aq.table.inner_diameter(15).unwrap().mm(), 18.0);

    // DN25 in table 01 is EN 10255 medium: 33.7 − 2 × 3.2 = 27.3 mm.
    assert_eq!(vds.table.inner_diameter(25).unwrap().mm(), 27.3);
}
