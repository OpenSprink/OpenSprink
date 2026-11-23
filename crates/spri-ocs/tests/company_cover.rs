//! A company record is copied into the project
//! header, and the cover keeps printing that project copy after the library
//! entry is deleted (``/`` self-contained-project rule).

#![forbid(unsafe_code)]

use std::collections::HashMap;

use ocs_plugin_api::dialog::DialogValue;
use spri_model::Project;
use spri_ocs::calc::{export_formats, ReportMeta};
use spri_ocs::features::company_catalog::{Company, CompanyType};
use spri_ocs::setup::dialog::parse_cover_submitted_with;

fn choice(index: usize) -> DialogValue {
    DialogValue::Choice {
        index,
        text: String::new(),
    }
}

#[test]
fn choosing_a_company_copies_it_and_deleting_the_library_entry_keeps_the_cover() {
    let mut companies = vec![
        Company::new(
            "c-0001",
            "Copy Installer Ltd",
            "Installer Street 1",
            "22222 Installer City",
            CompanyType::Installer,
        ),
        Company::new(
            "c-0002",
            "Copy Client GmbH",
            "Client Street 2",
            "11111 Client City",
            CompanyType::Operator,
        ),
    ];
    let current = spri_model::ProjectHeader::with_water_defaults();
    let mut values = HashMap::new();
    values.insert("installer_company".to_string(), choice(1));
    values.insert("operator_company".to_string(), choice(2));
    let header = parse_cover_submitted_with(&values, &current, &companies);

    // The project stored the copied lines and only the source reference.
    assert_eq!(
        header.installer_lines(),
        [
            "Copy Installer Ltd",
            "Installer Street 1",
            "22222 Installer City"
        ]
    );
    assert_eq!(header.installer_company_id, "c-0001");
    assert_eq!(
        header.operator_lines(),
        ["Copy Client GmbH", "Client Street 2", "11111 Client City"]
    );

    // Delete every library entry: the project and its cover are unchanged.
    companies.clear();
    let mut project = Project::new();
    project.header = header.clone();
    let html = String::from_utf8(export_formats::html_bytes(&project, &ReportMeta::default()))
        .expect("HTML report is UTF-8");
    for text in [
        "Copy Installer Ltd",
        "Installer Street 1",
        "22222 Installer City",
        "Copy Client GmbH",
        "Client Street 2",
        "11111 Client City",
    ] {
        assert!(html.contains(text), "cover lost {text:?} after deletion");
    }

    // And the header survives a project-file round trip with every line.
    let json = project.to_json().expect("serialize");
    let back = Project::from_json(&json).expect("parse");
    assert_eq!(back.header, header);
}
