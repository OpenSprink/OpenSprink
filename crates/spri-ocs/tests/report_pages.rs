//! Report page acceptance.
//!
//! One test only: it changes the process-wide print language to German, which
//! must not leak into the other test binaries. The page model itself is
//! tested next to its implementation (`calc::report_pages`), where the plan
//! and the shared `SupplyDiagram` are visible.

#![forbid(unsafe_code)]

use spri_model::{DesignArea, DesignAreaId, Node, NodeId, Pipe, PipeId, PipeRole, Project};
use spri_ocs::calc::{export_formats, ReportMeta};
use spri_ocs::i18n;
use spri_ocs::setup::{PluginSettings, SystemType, SETTINGS_KEY};
use spri_ocs::units::{self, Quantity};

fn project_with_pages() -> Project {
    let mut project = Project::new();
    project.header.object_name = "Example object".to_string();
    project.header.project_number = "P-EXAMPLE".to_string();
    project.header.operator = "Example Client GmbH".to_string();
    project.header.street = "Client Street 2".to_string();
    project.header.city = "11111 Client City".to_string();
    project.header.building_name = "Example building".to_string();
    project.header.date = "01.02.2026".to_string();
    project.header.clerk = "Example Clerk".to_string();
    project.header.installer_name = "Example Installer Ltd".to_string();
    project.header.installer_street = "Installer Street 1".to_string();
    project.header.installer_city = "22222 Installer City".to_string();
    project
        .design_areas
        .push(DesignArea::new(DesignAreaId::new(), "0", 5.0, 180.0));
    let from = NodeId::new();
    let to = NodeId::new();
    project.network.insert_node(Node::new(from, "1"));
    project.network.insert_node(Node::new(to, "2"));
    let mut pipe = Pipe::new(PipeId::new(), "V 1-1", from, to, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    project.network.insert_pipe(pipe);
    project
}

#[test]
fn report_pages_follow_the_german_print_convention_and_the_page_model() {
    let _ = i18n::language();
    i18n::set_language("de");

    // C5: one formatter -> decimal comma, no thousands separator.
    assert_eq!(
        units::Units::Metric.format_value(Quantity::Pressure, 1234.5678, 3),
        "1234,568"
    );
    assert_eq!(
        units::format_number_in("de", -0.00004, 4),
        "-0,0000",
        "the printed sign of a value that rounds to zero is preserved"
    );
    assert_eq!(units::format_number_in("en", 1234.5678, 3), "1234.568");

    let mut project = project_with_pages();
    let meta = ReportMeta {
        drawing_file: "example.dwg".to_string(),
        generated_at: "01.02.2026 10:00:00 UTC".to_string(),
        available_bar: Some(9.593),
        required_bar: Some(4.0),
        supply_flow_l_min: Some(5269.5),
        ..ReportMeta::default()
    };
    let html = String::from_utf8(export_formats::html_bytes(&project, &meta))
        .expect("HTML report is UTF-8");

    // C1: cover plus table plus diagram, each with a project/drawing/page
    // header; page numbers use the comma-free integer formatter.
    assert!(html.contains("class=\"report-page cover-page\""));
    assert!(html.contains("class=\"report-page table-page\""));
    assert!(html.contains("class=\"report-page diagram-page\""));
    assert!(
        html.contains("Zeichnung: example.dwg"),
        "page header must name the drawing"
    );
    assert!(
        html.contains("Seite 1 von"),
        "page header must say page n of m"
    );

    // Two address blocks, checkboxes and the calculated-for row.
    assert!(html.contains("Errichter"));
    assert!(html.contains("Betreiber"));
    assert!(html.contains("Example Installer Ltd"));
    assert!(html.contains("Example Client GmbH"));
    assert!(html.contains("☒") && html.contains("☐"));
    assert!(html.contains("Berechnet für"));
    assert!(html.contains("Druck am Sprinkler"));
    assert!(html.contains("Pumpendruck"));
    assert!(html.contains("Sachbearbeiter"));
    // Five system-type checkboxes (one ticked, four empty).
    assert!(html.contains("Nassanlage") && html.contains("Trockenanlage"));

    // C4: shipped flags produce the optional lists.
    assert!(html.contains("Äquivalentlängentabelle"));
    assert!(html.contains("Formstückliste"));
    assert!(html.contains("Rohrliste"));

    // C5 in the rendered document: pressure 9.593 bar prints as 9,59.
    assert!(
        html.contains("9,59"),
        "German report must use the decimal comma"
    );
    assert!(
        !html.contains("9.59"),
        "German report must not use a decimal point"
    );

    // C5 in CSV: the same formatter reaches the table export.
    let csv = export_formats::csv_text(&project);
    assert!(
        csv.contains("0,00"),
        "CSV must use the print formatter: {csv}"
    );
    assert!(!csv.contains("0.00"), "CSV must not use a decimal point");

    // Deluge cover fields (`ProjectHeader::deluge_description`/`deluge_size`).
    // The system type is a stored project setting: a
    // project without one never borrows the process-wide session state.
    let settings = PluginSettings {
        system: SystemType::Deluge,
        ..PluginSettings::default()
    };
    project.legacy.insert(
        SETTINGS_KEY.to_string(),
        serde_json::to_value(settings).expect("deluge settings"),
    );
    project.header.deluge_description = "Sprühflut Halle".to_string();
    project.header.deluge_size = "DN 100".to_string();
    let deluge = String::from_utf8(export_formats::html_bytes(&project, &meta))
        .expect("HTML report is UTF-8");
    assert!(deluge.contains("Bezeichnung SWLA"));
    assert!(deluge.contains("Sprühflut Halle"));
    assert!(deluge.contains("Größe SWLA"));
    assert!(deluge.contains("DN 100"));

    i18n::set_language("en");
}
