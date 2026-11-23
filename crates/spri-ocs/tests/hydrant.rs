//! End-to-end tests for `SPRI_HYDRANT`.
//!
//! A hydrant is a fixed node demand: its flow must appear in the supply total
//! exactly once, and an inactive hydrant must contribute nothing.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, EntityType};
use spri_model::EmitterKind;
use spri_ocs::persist::{read_stamp, EntityStamp};

/// Dispatch a command through the real plugin entry point.
fn dispatch(host: &mut support::HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

/// One DN50 pipe from the supply at `(0,0,0)` to `(10,0,0)`, 5 bar supply.
fn base_network() -> support::HeadlessHost {
    let mut host = support::HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    assert!(
        dispatch(
            &mut host,
            "SPRI_PIPE_APPLY V|50|DIN|0.000000,0.000000,0.000000|10.000000,0.000000,0.000000"
        ),
        "pipe command"
    );
    assert!(
        dispatch(&mut host, "SPRI_SUPPLY_APPLY 5|0.000000,0.000000,0.000000"),
        "supply command"
    );
    host
}

/// Place a hydrant at the middle of the pipe and calculate.
fn calculated_with_hydrant(flow_lpm: f64, active: bool) -> support::HeadlessHost {
    let mut host = base_network();
    let command = format!(
        "SPRI_HYDRANT_APPLY {flow_lpm}|{}||Yard hydrant|10.000000,0.000000,0.000000",
        u8::from(active)
    );
    assert!(dispatch(&mut host, &command), "hydrant command");
    assert!(host.errors.is_empty(), "hydrant errors: {:?}", host.errors);
    assert!(dispatch(&mut host, "SPRI_CALC"), "calculate command");
    assert!(host.errors.is_empty(), "calc errors: {:?}", host.errors);
    host
}

#[test]
fn hydrant_symbol_block_is_created_on_demand() {
    let host = calculated_with_hydrant(400.0, true);
    assert!(
        host.doc
            .block_records
            .get(spri_ocs::features::hydrant::HYDRANT_BLOCK)
            .is_some(),
        "the NFPA hydrant block must be built on demand"
    );
    let handle = host
        .doc
        .entities()
        .find_map(|entity| match entity {
            EntityType::Insert(insert)
                if insert.block_name == spri_ocs::features::hydrant::HYDRANT_BLOCK =>
            {
                Some(entity.common().handle)
            }
            _ => None,
        })
        .expect("hydrant insert");
    let stamp = read_stamp(&host, handle)
        .expect("read stamp")
        .expect("hydrant stamp");
    let EntityStamp::Emitter(stamp) = stamp else {
        panic!("hydrant must be an emitter stamp");
    };
    assert_eq!(
        stamp.extra.get("ekind").map(String::as_str),
        Some("hydrant")
    );
    assert_eq!(
        stamp.extra.get("flow").map(String::as_str),
        Some("400.000000")
    );
    assert_eq!(stamp.active, Some(true));
}

#[test]
fn active_hydrant_adds_exactly_its_flow_to_the_supply_total() {
    let host = calculated_with_hydrant(400.0, true);
    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let results = project.results.as_ref().expect("results");

    let hydrant = project
        .network
        .emitters
        .values()
        .find(|emitter| emitter.kind == EmitterKind::Hydrant)
        .expect("hydrant in the gathered network");
    let hydrant_result = results.emitter.get(&hydrant.id).expect("hydrant result");
    assert!(
        (hydrant_result.flow.l_min() - 400.0).abs() < 1e-6,
        "hydrant flow {} l/min",
        hydrant_result.flow.l_min()
    );
    assert!(
        (results.summary.total_supply.l_min() - 400.0).abs() < 1e-3,
        "supply total {} l/min must be the hydrant flow",
        results.summary.total_supply.l_min()
    );
}

#[test]
fn inactive_hydrant_adds_nothing() {
    let host = calculated_with_hydrant(400.0, false);
    let project = spri_ocs::persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let results = project.results.as_ref().expect("results");

    let hydrant = project
        .network
        .emitters
        .values()
        .find(|emitter| emitter.kind == EmitterKind::Hydrant)
        .expect("inactive hydrant still exists in the model");
    assert_eq!(hydrant.min_flow.l_min(), 0.0);
    let hydrant_result = results.emitter.get(&hydrant.id).expect("hydrant result");
    assert_eq!(hydrant_result.flow.l_min(), 0.0);
    assert!(
        results.summary.total_supply.l_min().abs() < 1e-3,
        "inactive hydrant must not add supply flow, got {} l/min",
        results.summary.total_supply.l_min()
    );
}
