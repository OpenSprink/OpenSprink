//! End-to-end data tests for the equivalent-length table manager
//! (`SPRI_AEQUIVAL`, …103). They use the same storage helpers the
//! dialogs call and a temp directory instead of the real user library.

#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use spri_catalog::aequival::{
    export_native_table, AequivalFile, TableRow, UserEquivalentTable, UserTableLibrary,
};
use spri_ocs::features::aequival_manager::{
    library_entries, library_path_for_home, load_library, save_library, EntryKind, FEATURE,
};

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "spri-aequival-{}-{}-{}",
        std::process::id(),
        tag,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create temp dir");
    path
}

fn table() -> UserEquivalentTable {
    UserEquivalentTable {
        id: 1001,
        name: "Synthetic user table".to_string(),
        group: "Site".to_string(),
        rows: vec![TableRow {
            dn: 20,
            inner_diameter_mm: 21.6,
            tee_m: 1.25,
            elbow_welded_m: 0.30,
            elbow_m: 0.63,
            gate_m: 0.0,
            check_m: 0.0,
            wet_alarm_m: 0.0,
            dry_alarm_m: 0.0,
            deluge_m: 0.0,
        }],
    }
}

#[test]
fn the_feature_registers_the_catalog_command_and_icon() {
    assert!(FEATURE.commands.contains(&"SPRI_AEQUIVAL"));
    assert_eq!(FEATURE.tools.len(), 1);
    assert_eq!(FEATURE.tools[0].command, "SPRI_AEQUIVAL");
    assert_eq!(FEATURE.tools[0].label, "ribbon.aequival");
    assert!(!FEATURE.tools[0].icon.is_empty());
}

#[test]
fn user_library_round_trips_through_the_json_file() {
    let home = temp_dir("roundtrip");
    let path = library_path_for_home(&home);
    let mut library = UserTableLibrary::new();
    library.upsert(table());
    save_library(&path, &library).expect("save library");
    assert!(path.is_file());
    let loaded = load_library(&path).expect("load library");
    assert_eq!(loaded, library);
}

#[test]
fn a_dat_section_imports_and_exports_every_column() {
    let directory = temp_dir("dat");
    let dat = directory.join("AEQUIVAL.dat");
    // Synthetic sample written by the test (no vendor data).
    fs::write(
        &dat,
        "[VERSION]\nVersion = 6.00\n\n\
         [AEQUI_00]\nID = 7\nAnzahl = 1\nGroupNr = 2\n\
         Name_0 = Synthetic imported table\n\
         D_00 = 20\nA_00 = 0\nU_00 = 21.6\nT_00 = 1.25\nB_00 = 0.30\n\
         W_00 = 0.63\nS_00 = 0.10\nK_00 = 0.40\nN_00 = 0.60\n\
         R_00 = 0.80\nP_00 = 1.10\n",
    )
    .expect("write synthetic DAT");

    let bytes = fs::read(&dat).expect("read DAT");
    let file = AequivalFile::parse(&bytes).expect("parse DAT");
    let mut library = UserTableLibrary::new();
    let ids = library.import_aequival(&file, "Imported");
    assert_eq!(ids.len(), 1);
    let table = library.get_by_id(ids[0]).expect("imported table");
    let row = &table.rows[0];
    assert_eq!(row.dn, 20);
    assert!((row.inner_diameter_mm - 21.6).abs() < 1e-9);
    assert!((row.tee_m - 1.25).abs() < 1e-9);
    assert!((row.elbow_welded_m - 0.30).abs() < 1e-9);
    assert!((row.elbow_m - 0.63).abs() < 1e-9);
    assert!((row.gate_m - 0.10).abs() < 1e-9);
    assert!((row.check_m - 0.40).abs() < 1e-9);
    assert!((row.wet_alarm_m - 0.60).abs() < 1e-9);
    assert!((row.dry_alarm_m - 0.80).abs() < 1e-9);
    assert!((row.deluge_m - 1.10).abs() < 1e-9);

    let exported = export_native_table(table);
    let back = UserEquivalentTable::from_native(&exported).expect("native round trip");
    assert_eq!(back.rows, table.rows);
    let _ = fs::remove_dir_all(&directory);
}

#[test]
fn built_in_and_open_tables_are_read_only_and_user_tables_are_not() {
    let mut library = UserTableLibrary::new();
    library.upsert(table());
    let entries = library_entries(&library);
    assert!(entries
        .iter()
        .any(|entry| entry.kind == EntryKind::BuiltIn && !entry.kind.is_editable()));
    assert!(entries
        .iter()
        .any(|entry| entry.kind == EntryKind::Open && !entry.kind.is_editable()));
    let user = entries
        .iter()
        .find(|entry| entry.kind == EntryKind::User)
        .expect("user table listed");
    assert!(user.kind.is_editable());
    assert_eq!(user.key(), "u-1001");
    assert_eq!(user.group, "Site");
}
