//! German language and US customary units end to end on the tree demo: the
//! command-line summary, the dock panel and the HTML report follow the
//! language and the display units while the stored model stays SI.
//!
//! One test function: the language and the session units are process-wide.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::dialog::DialogControl;
use spri_ocs::setup::{current_state, persist_to_drawing, set_current_state, Units};

fn panel_text(host: &support::HeadlessHost) -> String {
    let project = spri_ocs::persist::load_project(host).ok().flatten();
    let controls = spri_ocs::panel::build_controls(
        project.as_ref(),
        None,
        spri_ocs::panel::SupplyFigures::default(),
    );
    let mut text = String::new();
    collect(&controls, &mut text);
    text
}

fn collect(controls: &[DialogControl], out: &mut String) {
    for control in controls {
        out.push_str(&format!("{control:?}\n"));
    }
}

#[test]
fn german_and_us_units_reach_messages_panel_and_report() {
    let mut host = support::build_tree().expect("tree demo");
    let (header, mut settings) = current_state();

    // Metric English baseline.
    assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_CALC"));
    let metric = host.info.join("\n");
    assert!(
        metric.contains("l/min") && metric.contains(" bar"),
        "{metric}"
    );
    assert!(metric.contains("node(s)"), "{metric}");

    // US units, German language.
    settings.units = Units::Us;
    set_current_state(header.clone(), settings.clone());
    persist_to_drawing(&mut host, &header, &settings).expect("store US settings");
    spri_ocs::i18n::set_language("de");
    host.info.clear();
    assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_CALC"));
    let us_de = host.info.join("\n");
    assert!(us_de.contains("gpm") && us_de.contains("psi"), "{us_de}");
    assert!(
        !us_de.contains("l/min") && !us_de.contains(" bar"),
        "{us_de}"
    );
    assert!(
        us_de.contains("Knoten") && us_de.contains("Einspeisedruck"),
        "{us_de}"
    );
    assert!(!us_de.contains("{"), "unfilled placeholder: {us_de}");

    // The panel shows German titles and US units.
    let panel = panel_text(&host);
    assert!(
        panel.contains("Netz") && panel.contains("Ergebnis"),
        "{panel}"
    );
    assert!(panel.contains("psi") || panel.contains("gpm"), "{panel}");

    // The HTML report: German headings, US figures, one language only.
    // The HTML the export dialog writes (one export path).
    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let meta = spri_ocs::calc::results_window::report_meta(&host, &project);
    let html = String::from_utf8(spri_ocs::calc::export_formats::html_bytes(&project, &meta))
        .expect("UTF-8 report");
    assert!(html.contains("<html lang=\"de\">"));
    assert!(html.contains("<h2>Einspeisung</h2>") && html.contains("<h2>Rohrleitungen</h2>"));
    assert!(html.contains("(psi)") && html.contains("(gpm)") && html.contains("(ft)"));
    assert!(
        !html.contains("<h2>Pipes") && !html.contains("class=\"de\""),
        "one language only"
    );

    // The stored model stays SI: the project record still holds bar-based values.
    let project = spri_ocs::persist::load_project(&host)
        .ok()
        .flatten()
        .expect("project record");
    let results = project.results.expect("results");
    assert!(results.summary.total_supply.l_min() > 0.0);

    // Back to the defaults for any later test in this process.
    spri_ocs::i18n::set_language("en");
    settings.units = Units::Metric;
    set_current_state(header, settings);
}
