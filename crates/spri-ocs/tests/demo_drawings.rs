//! Acceptance test: read the three generated demo drawings back
//! through the OCS codec, then run the plugin's own `SPRI_CHECK` and
//! `SPRI_CALC` logic on them.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use ocs_plugin_api::host::EntityType;
use spri_model::{Network, NodeId};
use spri_ocs::persist::{self, EntityStamp};
use support::HeadlessHost;

/// Path of a committed fixture.
fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(format!("demo_{name}.dxf"))
}

/// Ensure the fixture exists; regenerate from the shared builder when a fresh
/// checkout has no committed file yet.
fn ensure_fixture(name: &str) -> PathBuf {
    let path = fixture_path(name);
    // Rebuild a committed fixture when the setup layer scheme has grown since
    // it was written (e.g. SPRI-FITTING-3D); fixtures are generated
    // demo drawings, not source data.
    let stale = path.exists()
        && support::read_dxf(&path)
            .map(|document| {
                spri_ocs::setup::LAYERS
                    .iter()
                    .any(|layer| !document.layers.contains(layer.name))
            })
            .unwrap_or(true);
    if !path.exists() || stale {
        let host = match name {
            "tree" => support::build_tree(),
            "grid" => support::build_grid(),
            "loop" => support::build_loop(),
            other => panic!("unknown fixture {other}"),
        }
        .expect("build demo drawing");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create fixtures dir");
        }
        support::write_dxf(&path, &host).expect("write demo drawing");
    }
    path
}

/// One drawing's verified results.
struct DrawingSummary {
    supply_lpm: f64,
    demand_lpm: f64,
    min_pressure_bar: f64,
    max_pressure_bar: f64,
    design_area_sprinklers: usize,
    cycles: i64,
}

/// Read the DXF, run `SPRI_CHECK` + `SPRI_CALC`, and return the verified
/// summary. Panics with the captured command-line text on any failure.
fn verify_drawing(name: &str) -> DrawingSummary {
    let path = ensure_fixture(name);
    let document = support::read_dxf(&path).expect("read DXF");
    let mut host = HeadlessHost::from_document(document);

    // The drawing must carry the full setup a `SPRI_SETUP` run creates.
    for layer in spri_ocs::setup::LAYERS {
        assert!(
            host.doc.layers.contains(layer.name),
            "{name}: setup layer {} missing",
            layer.name
        );
    }
    for block in [
        spri_ocs::setup::BLOCK_SPRINKLER,
        spri_ocs::setup::BLOCK_SUPPLY,
        spri_ocs::setup::BLOCK_VALVE,
    ] {
        assert!(
            host.doc.block_records.contains(block),
            "{name}: setup block {block} missing"
        );
    }
    let stamped = persist::find_stamped_entities(&mut host).expect("discover stamps");
    for kind in ["pipe", "emitter", "supply"] {
        assert!(
            stamped.iter().any(|item| item.stamp.kind() == kind),
            "{name}: no `{kind}` XDATA stamp found"
        );
    }
    assert!(
        persist::load_project(&host)
            .expect("load project record")
            .is_some(),
        "{name}: NOD project record missing"
    );

    assert!(
        spri_ocs::calc::dispatch(&mut host, "SPRI_CHECK"),
        "{name}: SPRI_CHECK not handled"
    );
    let check_errors = host.take_errors();
    assert!(
        check_errors.is_empty(),
        "{name}: SPRI_CHECK errors: {check_errors:?}\ninfo: {:?}",
        host.info
    );
    let check_info = host.info.join("\n");
    assert!(
        check_info.contains("SPRI_CHECK: OK"),
        "{name}: no OK line; output: {check_info}"
    );

    assert!(
        spri_ocs::calc::dispatch(&mut host, "SPRI_CALC"),
        "{name}: SPRI_CALC not handled"
    );
    let calc_errors = host.take_errors();
    assert!(
        calc_errors.is_empty(),
        "{name}: SPRI_CALC errors: {calc_errors:?}\ninfo: {:?}",
        host.info
    );

    let project = persist::load_project(&host)
        .expect("load project record")
        .expect("project record present");
    let results = project.results.as_ref().expect("stored results");
    assert!(results.summary.converged, "{name}: solver did not converge");

    let area = project.design_areas.first().expect("design area present");
    assert!(
        (4..=8).contains(&area.members.len()),
        "{name}: design area has {} sprinklers, expected 4..=8",
        area.members.len()
    );

    let mut min_pressure = f64::INFINITY;
    let mut max_pressure = f64::NEG_INFINITY;
    for id in &area.members {
        let emitter = results
            .emitter
            .get(id)
            .unwrap_or_else(|| panic!("{name}: no result for design-area sprinkler {id}"));
        let pressure = emitter.pressure.bar();
        assert!(
            pressure > 0.0,
            "{name}: design-area sprinkler {id} has non-positive pressure {pressure}"
        );
        min_pressure = min_pressure.min(pressure);
        max_pressure = max_pressure.max(pressure);
    }

    // Mass balance: what the supply injects must equal what the active
    // design-area sprinklers discharge.
    let demand = results.summary.total_demand.m3_s();
    let supply = results.summary.total_supply.m3_s();
    let tolerance = 1e-9_f64.max(demand.abs() * 1e-6);
    assert!(
        (supply - demand).abs() <= tolerance,
        "{name}: mass balance supply {supply} m³/s vs demand {demand} m³/s"
    );

    DrawingSummary {
        supply_lpm: results.summary.total_supply.l_min(),
        demand_lpm: results.summary.total_demand.l_min(),
        min_pressure_bar: min_pressure,
        max_pressure_bar: max_pressure,
        design_area_sprinklers: area.members.len(),
        cycles: independent_cycles(&project.network),
    }
}

/// Independent cycles (`E - V + C`) of the pipe graph.
fn independent_cycles(network: &Network) -> i64 {
    let mut parent: HashMap<NodeId, NodeId> = HashMap::new();
    for pipe in network.pipes.values() {
        for node in [pipe.from, pipe.to] {
            parent.entry(node).or_insert(node);
        }
    }
    if parent.is_empty() {
        return 0;
    }

    fn find(parent: &mut HashMap<NodeId, NodeId>, node: NodeId) -> NodeId {
        let mut current = node;
        loop {
            let next = *parent.get(&current).expect("known node");
            if next == current {
                return current;
            }
            current = next;
        }
    }

    let nodes: Vec<NodeId> = parent.keys().copied().collect();
    for pipe in network.pipes.values() {
        let a = find(&mut parent, pipe.from);
        let b = find(&mut parent, pipe.to);
        if a != b {
            parent.insert(a, b);
        }
    }
    let components = nodes
        .into_iter()
        .filter(|node| find(&mut parent, *node) == *node)
        .count() as i64;
    network.pipes.len() as i64 - parent.len() as i64 + components
}

#[test]
fn tree_drawing_checks_and_calculates() {
    let summary = verify_drawing("tree");
    assert_eq!(
        summary.cycles, 0,
        "tree must be acyclic, got {} independent cycle(s)",
        summary.cycles
    );
    println!(
        "tree: supply {:.2} l/min, demand {:.2} l/min, sprinkler pressure min/max {:.3}/{:.3} bar, \
         {} design-area sprinkler(s), {} cycle(s)",
        summary.supply_lpm,
        summary.demand_lpm,
        summary.min_pressure_bar,
        summary.max_pressure_bar,
        summary.design_area_sprinklers,
        summary.cycles
    );
}

#[test]
fn grid_drawing_checks_and_calculates() {
    let summary = verify_drawing("grid");
    assert!(
        summary.cycles >= 1,
        "grid must contain a loop, got {} independent cycle(s)",
        summary.cycles
    );
    println!(
        "grid: supply {:.2} l/min, demand {:.2} l/min, sprinkler pressure min/max {:.3}/{:.3} bar, \
         {} design-area sprinkler(s), {} cycle(s)",
        summary.supply_lpm,
        summary.demand_lpm,
        summary.min_pressure_bar,
        summary.max_pressure_bar,
        summary.design_area_sprinklers,
        summary.cycles
    );
}

#[test]
fn loop_drawing_checks_and_calculates() {
    let summary = verify_drawing("loop");
    assert!(
        summary.cycles >= 1,
        "loop must contain a ring, got {} independent cycle(s)",
        summary.cycles
    );
    println!(
        "loop: supply {:.2} l/min, demand {:.2} l/min, sprinkler pressure min/max {:.3}/{:.3} bar, \
         {} design-area sprinkler(s), {} cycle(s)",
        summary.supply_lpm,
        summary.demand_lpm,
        summary.min_pressure_bar,
        summary.max_pressure_bar,
        summary.design_area_sprinklers,
        summary.cycles
    );
}

/// Text values of the regenerated result entities.
fn result_texts(host: &mut HeadlessHost) -> Vec<String> {
    let found = persist::find_stamped_entities(host).expect("discovery");
    found
        .iter()
        .filter(|item| matches!(item.stamp, EntityStamp::Result(_)))
        .filter_map(|item| match host.doc.get_entity(item.handle) {
            Some(EntityType::Text(text)) => Some(text.value.clone()),
            _ => None,
        })
        .collect()
}

/// A node/sprinkler presentation number (`N12`, `S7`).
fn is_number_label(text: &str) -> bool {
    let mut characters = text.chars();
    matches!(characters.next(), Some('N' | 'S'))
        && characters.clone().next().is_some()
        && characters.all(|character| character.is_ascii_digit())
}

#[test]
fn tree_labels_show_node_and_sprinkler_numbers_without_results() {
    let path = ensure_fixture("tree");
    let document = support::read_dxf(&path).expect("read DXF");
    let mut host = HeadlessHost::from_document(document);

    assert!(
        spri_ocs::calc::dispatch(&mut host, "SPRI_CHECK"),
        "SPRI_CHECK not handled"
    );
    assert!(
        host.take_errors().is_empty(),
        "SPRI_CHECK errors: {:?}",
        host.errors
    );

    // Labels are on by default; toggle off and on so one regeneration runs on
    // the checked topology. No calculation has stored results yet.
    if spri_ocs::calc::labels_enabled() {
        assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_LABELS"));
    }
    assert!(!spri_ocs::calc::labels_enabled());
    assert!(spri_ocs::calc::dispatch(&mut host, "SPRI_LABELS"));
    assert!(spri_ocs::calc::labels_enabled());

    let texts = result_texts(&mut host);
    assert!(
        texts.iter().all(|text| is_number_label(text)),
        "without results only node/sprinkler numbers are expected, got {texts:?}"
    );
    let drawn_nodes: BTreeSet<String> = texts
        .iter()
        .filter(|text| text.starts_with('N'))
        .cloned()
        .collect();
    let drawn_emitters: BTreeSet<String> = texts
        .iter()
        .filter(|text| text.starts_with('S'))
        .cloned()
        .collect();
    assert_eq!(
        drawn_emitters.len(),
        16,
        "tree has 16 sprinklers, drawn {drawn_emitters:?}"
    );
    assert!(!drawn_nodes.is_empty());

    // Calculate once and compare the drawing numbering with the model the
    // report prints (`Node::number`, `Emitter::number`).
    assert!(
        spri_ocs::calc::dispatch(&mut host, "SPRI_CALC"),
        "SPRI_CALC not handled"
    );
    assert!(
        host.take_errors().is_empty(),
        "SPRI_CALC errors: {:?}",
        host.errors
    );
    let project = persist::load_project(&host)
        .expect("load project record")
        .expect("project record present");
    let expected_nodes: BTreeSet<String> = project
        .network
        .nodes
        .values()
        .map(|node| node.number.clone())
        .collect();
    let expected_emitters: BTreeSet<String> = project
        .network
        .emitters
        .values()
        .map(|emitter| emitter.number.clone())
        .collect();
    assert_eq!(drawn_nodes, expected_nodes);
    assert_eq!(drawn_emitters, expected_emitters);
}
