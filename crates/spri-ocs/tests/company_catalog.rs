//! End-to-end data tests for the company library (`SPRI_COMPANYCAT`,
//! `UI-114`/`UI-115`). They use the same storage helpers the dialogs call and a
//! temp directory instead of the real user catalog.

#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use spri_ocs::features::company_catalog::{
    catalog_path_for_home, load_catalog, save_catalog, CompanyCatalog, CompanyDraft, CompanyType,
};

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "spri-companycat-{}-{}-{}",
        std::process::id(),
        tag,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).expect("create temp dir");
    path
}

#[test]
fn company_records_round_trip_through_the_json_file() {
    let home = temp_dir("roundtrip");
    let path = catalog_path_for_home(&home);
    let mut catalog = load_catalog(&path).expect("empty catalog");
    assert!(catalog.companies.is_empty());

    let installer = catalog
        .upsert(&CompanyDraft {
            id: None,
            name: "Example Installer Ltd".to_string(),
            street: "Installer Street 1".to_string(),
            city: "22222 Installer City".to_string(),
            kind: CompanyType::Installer,
        })
        .expect("add installer");
    let planner = catalog
        .upsert(&CompanyDraft {
            id: None,
            name: "Example Planner".to_string(),
            street: String::new(),
            city: String::new(),
            kind: CompanyType::Planner,
        })
        .expect("add planner");
    assert_eq!(installer.id, "c-0001");
    assert_eq!(planner.id, "c-0002");
    save_catalog(&path, &catalog).expect("save catalog");
    assert!(path.is_file(), "first use creates the JSON file");

    let loaded = load_catalog(&path).expect("reload catalog");
    assert_eq!(loaded, catalog);
    assert_eq!(loaded.companies[0].kind, CompanyType::Installer);
    assert_eq!(loaded.companies[1].kind, CompanyType::Planner);
}

#[test]
fn copy_and_delete_operate_on_the_catalog_file() {
    let home = temp_dir("copydelete");
    let path = catalog_path_for_home(&home);
    let mut catalog = CompanyCatalog::new();
    catalog
        .upsert(&CompanyDraft {
            id: None,
            name: "Example Installer Ltd".to_string(),
            street: "Installer Street 1".to_string(),
            city: "22222 Installer City".to_string(),
            kind: CompanyType::Installer,
        })
        .expect("add installer");
    save_catalog(&path, &catalog).expect("save catalog");

    let copy = catalog.copy_entry(0).expect("copy");
    assert_eq!(copy.id, "c-0002");
    assert_eq!(copy.lines(), catalog.companies[0].lines());
    save_catalog(&path, &catalog).expect("save copy");
    assert_eq!(load_catalog(&path).expect("reload").companies.len(), 2);

    let removed = catalog.remove(0).expect("delete");
    assert_eq!(removed.id, "c-0001");
    save_catalog(&path, &catalog).expect("save delete");
    let loaded = load_catalog(&path).expect("reload");
    assert_eq!(loaded.companies.len(), 1);
    assert_eq!(loaded.companies[0].id, "c-0002");
}

#[test]
fn all_four_record_types_are_stored_language_neutrally() {
    let mut catalog = CompanyCatalog::new();
    for kind in CompanyType::ALL {
        catalog
            .upsert(&CompanyDraft {
                id: None,
                name: format!("Company {}", kind.index() + 1),
                street: "Street".to_string(),
                city: "City".to_string(),
                kind,
            })
            .expect("add company");
    }
    let json = catalog.to_json().expect("serialize");
    for key in ["Installer", "Planner", "Operator", "Other"] {
        assert!(json.contains(key), "JSON stores the type {key}");
    }
    let back = CompanyCatalog::from_json(&json).expect("parse");
    assert_eq!(
        back.companies.iter().map(|c| c.kind).collect::<Vec<_>>(),
        CompanyType::ALL
    );
}
