//! Valve/pump numbers appear with the labels.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, EntityType};

#[test]
fn a_placed_pump_gets_its_number_label() {
    let mut host = support::build_tree().expect("tree demo");
    let plugin = spri_ocs::SpriPlugin::new();
    // Tank-free tree: put the pump on the DN100 main between riser and branch.
    assert!(plugin.dispatch(
        &mut host,
        "SPRI_PUMP_APPLY ||1|0:8,1000:7,2000:5|7.500000,0.000000,4.000000"
    ));
    assert!(plugin.dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(plugin.dispatch(&mut host, "SPRI_LABELS_SETUP_APPLY all=on"));
    let project = spri_ocs::persist::load_project(&host)
        .expect("read")
        .expect("record");
    let pump_number = project
        .network
        .pumps
        .values()
        .next()
        .expect("pump in model")
        .number
        .clone();
    let found = host.doc.entities().any(
        |entity| matches!(entity, EntityType::Text(text) if text.value.starts_with(&pump_number)),
    );
    assert!(found, "no label text for pump {pump_number}");
}
