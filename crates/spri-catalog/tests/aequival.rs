//! Tests for the `AEQUIVAL.dat` parser.

use spri_catalog::{default_equivalent_table, AequivalFile, CatalogError, CatalogLookup};
use spri_model::{FittingKind, ValveKind};

/// A minimal but structurally complete exchange file (two tables, two rows
/// each) — exercises the parser without any external file.
fn synthetic_file() -> String {
    "\
[VERSION]\r
Version=5.23\r
\r
[ALLGEM]\r
Aktuell   =  0\r
AnzDatSatz=  2\r
\r
[AEQUI_00]\r
Name_0 =VDS; test welded.\r
ID     =1\r
GroupNr=0\r
;\r
Anzahl =2\r
;\r
D_00   = 15,  20\r
A_00   =0,   0\r
U_00   =16.00,  21.60\r
T_00   =0.98,   1.25\r
B_00   =0.24,   0.30\r
W_00   =0.49,   0.63\r
S_00   =0.00,   0.00\r
K_00   =0.00,   0.00\r
N_00   =0.00,   0.00\r
R_00   =0.00,   0.00\r
P_00   =0.00,   0.00\r
\r
[AEQUI_01]\r
Name_0 =VDS; test seamless.\r
ID     =2\r
GroupNr=0\r
Anzahl =2\r
D_00   = 15,  20\r
A_00   =0,   0\r
U_00   =16.00,  21.60\r
T_00   =0.98,   1.25\r
B_00   =0.24,   0.30\r
W_00   =0.49,   0.63\r
S_00   =0.00,   0.38\r
K_00   =0.00,   2.42\r
N_00   =0.00,   8.50\r
R_00   =0.00,   0.00\r
P_00   =0.00,   3.10\r
\r
[GROUPS]\r
G_00=Alle\r
"
    .to_string()
}

#[test]
fn parses_synthetic_file_into_typed_tables() {
    let file = AequivalFile::parse(synthetic_file().as_bytes()).expect("parse succeeds");
    assert_eq!(file.version, "5.23");
    assert_eq!(file.active_index, 0);
    assert_eq!(file.groups, vec!["Alle".to_string()]);
    assert_eq!(file.tables.len(), 2);
    assert_eq!(file.tables[0].id, 1);
    assert_eq!(file.tables[1].name, "VDS; test seamless.");

    let welded = &file.tables[0];
    assert_eq!(welded.rows().len(), 2);
    assert_eq!(welded.row(15).unwrap().inner_diameter_mm, 16.00);
    // Exact-DN lookup only: DN 17 is not interpolated.
    assert!(welded.row(17).is_none());
    assert!(welded.inner_diameter(17).is_none());

    let seamless = &file.tables[1];
    assert_eq!(
        seamless.inner_diameter(20).unwrap().mm(),
        21.60,
        "U_ column → inner diameter"
    );
    assert_eq!(
        seamless
            .equivalent_length(20, FittingKind::Schieber)
            .unwrap()
            .m(),
        0.38,
        "S_ column"
    );
    assert_eq!(
        seamless.alarm_valve(20, ValveKind::WetAlarm).unwrap().m(),
        8.50,
        "N_ column"
    );
    assert_eq!(
        seamless.alarm_valve(20, ValveKind::Deluge).unwrap().m(),
        3.10,
        "P_ column"
    );
    // `FittingKind::Ventil` has no single column (→ alarm_valve).
    assert!(seamless
        .equivalent_length(20, FittingKind::Ventil)
        .is_none());
    // No column for Sonstiges/Other either.
    assert!(seamless
        .equivalent_length(20, FittingKind::Sonstiges)
        .is_none());
    assert!(seamless
        .equivalent_length(20, FittingKind::Other('X'))
        .is_none());
}

#[test]
fn conversion_table_id_is_1_based_with_the_field3_override() {
    let file = AequivalFile::parse(synthetic_file().as_bytes()).expect("parse succeeds");
    // File value 2 → reader `-= 1` → index 1 = the first table.
    let table = file.table_by_conversion_id(2, 0).expect("table 2");
    assert_eq!(table.id, 2);
    // `4` with field3 > 0 → field3, then `-= 1`.
    let table = file.table_by_conversion_id(4, 2).expect("override");
    assert_eq!(table.id, 2);
    // Out of range → missing-table error.
    let error = file.table_by_conversion_id(9, 0).expect_err("no table 9");
    assert!(matches!(error, CatalogError::TableMissing { index: 8, .. }));
    assert!(error.to_string().contains("nicht vorhanden"));
}

#[test]
fn rejects_malformed_input() {
    // Missing Anzahl.
    let no_annot = synthetic_file().replace("Anzahl =2", ";");
    let error = AequivalFile::parse(no_annot.as_bytes()).expect_err("Anzahl required");
    assert!(matches!(error, CatalogError::Missing { .. }), "{error}");

    // A non-numeric value in a column block.
    let bad_number = synthetic_file().replace("U_00   =16.00,  21.60", "U_00   =16.00, abc");
    let error = AequivalFile::parse(bad_number.as_bytes()).expect_err("number required");
    assert!(matches!(error, CatalogError::Parse { .. }), "{error}");

    // No AEQUI sections at all.
    let empty = "[VERSION]\nVersion=1\n";
    let error = AequivalFile::parse(empty.as_bytes()).expect_err("tables required");
    assert!(matches!(error, CatalogError::Missing { .. }), "{error}");
}

#[test]
fn allocation_free_accessor_matches_the_built_in_table() {
    // `seamless_inner_diameter_mm` is the one seamless DN→ID lookup the
    // importers use; it must agree with the default table.
    let table = default_equivalent_table();
    for row in table.rows() {
        assert_eq!(
            spri_catalog::seamless_inner_diameter_mm(row.dn),
            Some(row.inner_diameter_mm),
            "DN {}",
            row.dn
        );
    }
    assert_eq!(spri_catalog::seamless_inner_diameter_mm(17), None);
    // Outside the table's DN range the open seamless pipe data answer:
    // DIN 2440 medium DN 15 = 21.3 − 2 × 2.65, EN 10220 DN 300 = 323.9 − 2 × 7.1.
    assert_eq!(spri_catalog::seamless_inner_diameter_mm(15), Some(16.0));
    let dn300 = spri_catalog::seamless_inner_diameter_mm(300).expect("DN 300");
    assert!((dn300 - 309.7).abs() < 0.05, "{dn300}");
}

#[test]
fn default_table_lookups() {
    // Also exercise the `CatalogLookup` object-safe trait surface that
    // `spri-calc` consumes (`&dyn CatalogLookup`).
    fn via_trait(table: &dyn CatalogLookup, dn: i32) -> Option<f64> {
        table.inner_diameter(dn).map(|length| length.mm())
    }
    let table = default_equivalent_table();
    assert_eq!(via_trait(&table, 32), Some(35.90));
    assert_eq!(via_trait(&table, 17), None);
    assert_eq!(table.id, 2);
    // DN 20…250 from the VdS table, DN 15 and DN 300…600 from manufacturer
    // data and the fitted extension.
    assert_eq!(table.rows().len(), 19);
    // Seamless DIN 2440 bore at DN32 (welded EN 10220 is 37.80).
    assert_eq!(table.inner_diameter(32).unwrap().mm(), 35.90);
    assert_eq!(table.inner_diameter(600).unwrap().mm(), 585.0);
    assert!(table.inner_diameter(17).is_none());
    // VdS CEA 4001 equivalent-length table: DN50 T/B/W = 2.91 / 0.69 / 1.46.
    assert_eq!(
        table
            .equivalent_length(50, FittingKind::TStueck)
            .unwrap()
            .m(),
        2.91
    );
    assert_eq!(
        table.equivalent_length(50, FittingKind::Bogen).unwrap().m(),
        0.69
    );
    assert_eq!(
        table
            .equivalent_length(50, FittingKind::Winkel)
            .unwrap()
            .m(),
        1.46
    );
    // Alarm-valve columns N/R/P = wet/dry/deluge from manufacturer data
    // (0 where no manufacturer publishes the size).
    assert_eq!(table.alarm_valve(50, ValveKind::WetAlarm).unwrap().m(), 0.0);
    assert_eq!(
        table.alarm_valve(80, ValveKind::DryAlarm).unwrap().m(),
        7.30
    );
    assert_eq!(
        table.alarm_valve(150, ValveKind::Deluge).unwrap().m(),
        27.40
    );
    assert_eq!(table.alarm_valve(50, ValveKind::Check).unwrap().m(), 2.42);
    // The CatalogLookup trait surfaces the same numbers.
    assert_eq!(
        table.alarm_valve(100, ValveKind::WetAlarm).unwrap().m(),
        5.40
    );
}

// ---------------------------------------------------------------------------
// File-based tests (reference data directory, read-only)
// ---------------------------------------------------------------------------

#[test]
fn corrupt_active_index_is_an_error_not_index_zero() {
    // CLEAN-01 (a2): `[ALLGEM] Aktuell` used to fall back to index 0 silently.
    let text = synthetic_file().replace("Aktuell   =  0", "Aktuell   =  zero");
    let error = AequivalFile::parse(text.as_bytes()).expect_err("must reject");
    match error {
        CatalogError::Parse { message, .. } => {
            assert!(message.contains("Aktuell"), "{message}");
        }
        other => panic!("expected Parse, got {other:?}"),
    }
}
