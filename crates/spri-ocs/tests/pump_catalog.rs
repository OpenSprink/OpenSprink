//! End-to-end data tests for `SPRI_PUMPCAT`.
//!
//! These exercise the same storage helpers the dialogs call: add/edit/delete
//! round-trip through the user JSON file, import with each merge policy, and
//! JSON/DAT export re-imports. Temp directories are used instead of touching
//! the real user catalog.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use spri_catalog::pumps::{MergeAction, MergePolicy, PumpCatalog};
use spri_ocs::features::pump_catalog::{
    catalog_path_for_home, delete_pump, draft_from_entry, export_dat, export_json, import_bytes,
    load_catalog, new_draft, read_catalog_bytes, save_catalog, upsert_pump,
};

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "spri-pumpcat-{}-{}-{}",
        std::process::id(),
        tag,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create temp dir");
    path
}

fn pump_count(catalog: &PumpCatalog) -> usize {
    catalog.pumps.len()
}

#[test]
fn add_edit_delete_round_trip_through_the_json_file() {
    let home = temp_dir("roundtrip");
    let path = catalog_path_for_home(&home);
    let mut catalog = load_catalog(&path).expect("empty catalog");
    assert!(catalog.pumps.is_empty());

    let mut draft = new_draft();
    draft.name = "KSB Etanorm".to_string();
    draft.manufacturer = "KSB".to_string();
    draft.notes = "VdS P 4840412".to_string();
    draft.speed_rpm = Some(1450.0);
    draft.curve_lpm_bar = vec![(0.0, 4.2), (500.0, 4.0), (1000.0, 3.6)];
    let added = upsert_pump(&mut catalog, &draft).expect("add pump");
    assert_eq!(added.id, 1);
    save_catalog(&path, &catalog).expect("save catalog");
    assert!(path.is_file(), "first use creates the JSON file");

    let loaded = load_catalog(&path).expect("reload catalog");
    assert_eq!(pump_count(&loaded), 1);
    let pump = &loaded.pumps[0];
    assert_eq!(pump.notes, "KSB Etanorm");
    assert_eq!(pump.manufacturer.as_deref(), Some("KSB"));
    assert_eq!(pump.speed_rpm, Some(1450.0));
    assert_eq!(
        pump.curve_points_l_min_bar(),
        vec![(0.0, 4.2), (500.0, 4.0), (1000.0, 3.6)]
    );

    // Edit keeps the id and position, changes the fields.
    let mut catalog = loaded;
    let mut edit = draft_from_entry(&catalog.pumps[0]);
    edit.name = "KSB Etanorm (edited)".to_string();
    edit.curve_lpm_bar[1] = (500.0, 3.9);
    let edited = upsert_pump(&mut catalog, &edit).expect("edit pump");
    assert_eq!(edited.id, 1);
    save_catalog(&path, &catalog).expect("save edit");
    let loaded = load_catalog(&path).expect("reload edit");
    assert_eq!(loaded.pumps.len(), 1);
    assert_eq!(loaded.pumps[0].notes, "KSB Etanorm (edited)");
    assert_eq!(loaded.pumps[0].curve_points_l_min_bar()[1], (500.0, 3.9));

    // Delete round-trips through the file as well.
    let mut catalog = loaded;
    let removed = delete_pump(&mut catalog, 1).expect("delete pump");
    assert_eq!(removed.notes, "KSB Etanorm (edited)");
    save_catalog(&path, &catalog).expect("save delete");
    let loaded = load_catalog(&path).expect("reload delete");
    assert!(loaded.pumps.is_empty());

    let _ = fs::remove_dir_all(home);
}

fn catalog_with(id: u32, name: &str) -> PumpCatalog {
    let mut catalog = PumpCatalog::new();
    let mut draft = new_draft();
    draft.id = None;
    draft.name = name.to_string();
    draft.curve_lpm_bar = vec![(0.0, 4.0), (500.0, 3.5), (1000.0, 3.0)];
    let entry = upsert_pump(&mut catalog, &draft).expect("source pump");
    // `upsert_pump` allocates id 1 for the first pump; shift it to `id` when
    // the test needs a specific one.
    if id != entry.id {
        let mut draft = draft_from_entry(&catalog.pumps[0]);
        catalog.pumps.clear();
        draft.id = Some(id);
        upsert_pump(&mut catalog, &draft).expect("renumbered pump");
    }
    catalog
}

#[test]
fn import_honours_each_merge_policy() {
    let source = catalog_with(1, "Imported pump");
    let bytes = source.to_json().expect("source json").into_bytes();

    // Skip: existing pump kept, imported one dropped.
    let mut target = catalog_with(1, "Existing pump");
    let conflicts = import_bytes(&mut target, &bytes, MergePolicy::Skip).expect("skip import");
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].action, MergeAction::Skip);
    assert_eq!(target.pumps.len(), 1);
    assert_eq!(target.pumps[0].notes, "Existing pump");

    // Replace: the imported entry overwrites the existing id.
    let mut target = catalog_with(1, "Existing pump");
    let conflicts =
        import_bytes(&mut target, &bytes, MergePolicy::Replace).expect("replace import");
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].action, MergeAction::Replace);
    assert_eq!(target.pumps.len(), 1);
    assert_eq!(target.pumps[0].notes, "Imported pump");

    // Rename: both kept, the imported one gets a fresh id.
    let mut target = catalog_with(1, "Existing pump");
    let conflicts = import_bytes(&mut target, &bytes, MergePolicy::Rename).expect("rename import");
    assert_eq!(conflicts.len(), 1);
    assert!(matches!(conflicts[0].action, MergeAction::Rename { .. }));
    assert_eq!(target.pumps.len(), 2);
    assert_eq!(target.pumps[0].notes, "Existing pump");
    assert_eq!(target.pumps[1].notes, "Imported pump");
    assert_ne!(target.pumps[1].id, target.pumps[0].id);

    // A non-conflicting import appends without conflicts.
    let mut target = catalog_with(9, "Other pump");
    let conflicts = import_bytes(&mut target, &bytes, MergePolicy::Skip).expect("append import");
    assert!(conflicts.is_empty());
    assert_eq!(target.pumps.len(), 2);
}

#[test]
fn json_export_reimports_equal() {
    let home = temp_dir("json-export");
    let path = home.join("export.json");
    let catalog = catalog_with(3, "Export pump");
    export_json(&path, &catalog).expect("export json");
    let loaded = load_catalog(&path).expect("reload exported json");
    assert_eq!(loaded, catalog);
    let _ = fs::remove_dir_all(home);
}

#[test]
fn dat_export_reimports_the_curve() {
    let home = temp_dir("dat-export");
    let path = home.join("PUMPKENN.dat");
    let catalog = catalog_with(5, "Legacy pump");
    export_dat(&path, &catalog).expect("export dat");
    let bytes = fs::read(&path).expect("read exported dat");
    let loaded = read_catalog_bytes(&bytes).expect("parse exported dat");
    assert_eq!(loaded.pumps.len(), 1);
    assert_eq!(loaded.pumps[0].id, 5);
    assert_eq!(loaded.pumps[0].notes, "Legacy pump");
    let original = catalog.pumps[0].curve_points_l_min_bar();
    let reimported = loaded.pumps[0].curve_points_l_min_bar();
    assert_eq!(original.len(), reimported.len());
    for (original, reimported) in original.iter().zip(&reimported) {
        assert!(
            (original.0 - reimported.0).abs() < 1e-6,
            "{original:?} vs {reimported:?}"
        );
        assert!(
            (original.1 - reimported.1).abs() < 1e-6,
            "{original:?} vs {reimported:?}"
        );
    }

    // The exported DAT is itself importable with the same policies.
    let mut target = PumpCatalog::new();
    let conflicts = import_bytes(&mut target, &bytes, MergePolicy::Skip).expect("dat import");
    assert!(conflicts.is_empty());
    assert_eq!(target.pumps.len(), 1);
    assert_eq!(target.pumps[0].notes, "Legacy pump");

    let _ = fs::remove_dir_all(home);
}
