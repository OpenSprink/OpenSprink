//! The Properties "Inner diameter" row is editable, the
//! override round-trips through the drawing (PipeStamp → gather → model) and the
//! calculation uses it; clearing the row returns to the table value.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_ocs::persist::{self, EntityStamp};

#[test]
fn inner_diameter_override_round_trips_and_is_used_by_the_calculation() {
    let mut host = support::build_tree().expect("tree demo");
    // First run fills the project tables and creates the element records.
    assert!(
        spri_ocs::SpriPlugin::new().dispatch(&mut host, "SPRI_CALC"),
        "baseline SPRI_CALC handled"
    );
    assert!(host.take_errors().is_empty());

    let found = persist::find_stamped_entities(&mut host).expect("find stamps");
    let pipe_id = found
        .iter()
        .find_map(|item| match &item.stamp {
            EntityStamp::Pipe(stamp) => Some(stamp.id),
            _ => None,
        })
        .expect("a stamped pipe");
    let record = persist::read_element_record(&host, pipe_id.as_uuid())
        .expect("read pipe record")
        .expect("pipe record");
    let table_diameter = record
        .real(persist::PIPE_INNER_DIAMETER)
        .expect("diameter row")
        .expect("table diameter on the first run");
    assert_eq!(
        record
            .text(persist::PIPE_INNER_DIAMETER_SOURCE)
            .expect("source row"),
        Some("table")
    );

    // The user enters a diameter in Properties.
    let override_mm = table_diameter + 10.0;
    let mut entered = record.clone();
    entered.set_real(persist::PIPE_INNER_DIAMETER, override_mm);
    persist::write_element_record(&mut host, &entered).expect("write pipe record");
    assert!(
        spri_ocs::SpriPlugin::new().dispatch(&mut host, "SPRI_CALC"),
        "SPRI_CALC with override handled"
    );
    assert!(host.take_errors().is_empty());

    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let pipe = project
        .network
        .pipes
        .get(&pipe_id)
        .expect("calculated pipe");
    let stored = pipe
        .inner_diameter_override
        .expect("override in the gathered model");
    assert!(
        (stored.mm() - override_mm).abs() < 1e-9,
        "override {} mm vs entered {override_mm} mm",
        stored.mm()
    );
    let standard = spri_ocs::setup::PluginSettings::default().standard.label();
    let used_mm = spri_calc::pipe_inner_diameter_mm(standard, &project.tables, pipe)
        .expect("calculation diameter");
    assert!(
        (used_mm - override_mm).abs() < 1e-9,
        "calculation used {used_mm} mm, not the override {override_mm} mm"
    );

    let updated = persist::read_element_record(&host, pipe_id.as_uuid())
        .expect("read pipe record")
        .expect("pipe record");
    assert_eq!(
        updated
            .text(persist::PIPE_INNER_DIAMETER_SOURCE)
            .expect("source row"),
        Some("element")
    );

    // Clearing the row (`0`) removes the override; the table applies again.
    let mut cleared = updated;
    cleared.set_real(persist::PIPE_INNER_DIAMETER, 0.0);
    persist::write_element_record(&mut host, &cleared).expect("write cleared record");
    assert!(
        spri_ocs::SpriPlugin::new().dispatch(&mut host, "SPRI_CALC"),
        "SPRI_CALC after clear handled"
    );
    assert!(host.take_errors().is_empty());

    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let pipe = project
        .network
        .pipes
        .get(&pipe_id)
        .expect("calculated pipe");
    assert!(
        pipe.inner_diameter_override.is_none(),
        "clearing the Properties row must remove the override"
    );
    let cleared = persist::read_element_record(&host, pipe_id.as_uuid())
        .expect("read pipe record")
        .expect("pipe record");
    assert_eq!(
        cleared
            .text(persist::PIPE_INNER_DIAMETER_SOURCE)
            .expect("source row"),
        Some("table")
    );
    assert_eq!(
        cleared
            .real(persist::PIPE_INNER_DIAMETER)
            .expect("diameter"),
        Some(table_diameter)
    );
}
