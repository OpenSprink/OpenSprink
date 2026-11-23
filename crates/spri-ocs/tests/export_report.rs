//! End-to-end test of the report on the tree demo drawing.
//!
//! There is one export path: `SPRI_REPORT` and the Report
//! buttons open the export dialog (`SPRI_RESULTS_EXPORT`), whose HTML writer
//! is `export_formats::html_bytes` with `results_window::report_meta`. The
//! content checks below run on exactly those bytes.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

#[test]
fn report_without_results_prints_the_hint_and_writes_nothing() {
    let mut host = support::HeadlessHost::new();
    assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_REPORT"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let hint = spri_ocs::i18n::t("rw.the_drawing_has_no_project");
    assert!(
        host.info.iter().any(|message| message == hint),
        "info: {:?}",
        host.info
    );
}

#[test]
fn export_tree_report_contains_verdict_and_all_rows() {
    // Built in memory from the shared demo builder (never writes fixtures).
    let mut host = support::build_tree().expect("build tree demo");
    assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_CALC"));
    assert!(
        host.errors.is_empty(),
        "SPRI_CALC errors: {:?}",
        host.errors
    );

    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    assert!(project.results.is_some(), "SPRI_CALC must store results");
    let pipe_count = project.network.pipes.len();
    let sprinkler_count = project.network.emitters.len();
    assert!(pipe_count > 0);
    assert!(sprinkler_count > 0);

    // SPRI_REPORT opens the export dialog; it writes nothing by itself.
    let info_before = host.info.len();
    assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_REPORT"));
    assert!(
        host.errors.is_empty(),
        "SPRI_REPORT errors: {:?}",
        host.errors
    );
    assert!(
        !host.info[info_before..]
            .iter()
            .any(|message| message.contains("wrote")),
        "SPRI_REPORT must not write a file: {:?}",
        host.info
    );

    let meta = spri_ocs::calc::results_window::report_meta(&host, &project);
    let html = String::from_utf8(spri_ocs::calc::export_formats::html_bytes(&project, &meta))
        .expect("UTF-8 report");

    assert!(html.contains("Hydraulic calculation report"));
    assert!(
        html.contains("Water supply adequate"),
        "the tree demo (5 bar supply) must report a sufficient supply"
    );
    assert!(html.contains("Required pressure at the source"));
    assert!(html.contains("Total calculated demand at the source"));
    assert!(html.contains("Available pressure at the source"));
    assert_eq!(
        html.matches("class=\"pipe-row\"").count(),
        pipe_count,
        "one HTML row per pipe"
    );
    assert_eq!(
        html.matches("class=\"sprinkler-row\"").count(),
        sprinkler_count,
        "one HTML row per sprinkler"
    );

    // Completeness: every required section is present for the tree demo.
    for section in [
        "<h2>Water supply</h2>",
        "<h2>Design areas</h2>",
        "<h2>Water supply and system demand</h2>",
        "<h2>Pipes</h2>",
        "<h2>Sprinklers</h2>",
        "<h2>Nodes</h2>",
        "<h2>Hydrants</h2>",
        "<h2>Four most demanding sprinklers (density check)</h2>",
        "<h2>Warnings</h2>",
    ] {
        assert!(html.contains(section), "missing report section {section}");
    }
    // Header fields, columns, node/sprinkler columns.
    assert!(html.contains("Hazard class"));
    assert!(html.contains("Max. area per sprinkler"));
    assert!(html.contains("Sprinkler pipe size"));
    assert!(html.contains("Elevation change (m)"));
    assert!(html.contains("Notes"));
    assert!(html.contains("Elevation (m)"));
    assert!(html.contains("Pressure (bar)"));
    // the tree design area has exactly four sprinklers.
    assert_eq!(
        html.matches("class=\"density-row\"").count(),
        4,
        "the four density sprinklers of the design area"
    );
    // inline SVG with the operating point and the required duty point.
    assert!(html.contains("<svg class=\"chart\""), "chart SVG missing");
    assert!(
        html.contains("class=\"operating-point\""),
        "operating point missing"
    );
    assert!(html.contains("Operating point:"));
    assert!(
        html.contains("class=\"required-point\""),
        "required point missing"
    );

    // The CSV of the same export: BOM, one section per table.
    let csv = spri_ocs::calc::export_formats::csv_text(&project);
    assert!(csv.starts_with('\u{feff}'), "CSV carries a BOM");
}
