//! Acceptance tests: automatic numbering, stable numbers across a
//! recalculation, sub-numbers for a split run, deterministic `SPRI_RENUMBER`
//! and `SPRI_COMPACT`.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::BTreeMap;

use ocs_plugin_api::host::{BuiltinPlugin, EntityType};
use spri_geom::numbering::{base_of, sub_of};
use spri_model::PipeRole;
use spri_ocs::persist;
use support::HeadlessHost;

fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn project(host: &HeadlessHost) -> spri_model::Project {
    persist::load_project(host)
        .expect("load project")
        .expect("project record")
}

/// Pipe presentation numbers grouped by their base (`R1` → subs of R1).
fn pipe_runs(project: &spri_model::Project) -> BTreeMap<String, Vec<u32>> {
    let mut runs: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for pipe in project.network.pipes.values() {
        let (prefix, base) = base_of(&pipe.number)
            .unwrap_or_else(|| panic!("pipe number {:?} has no base", pipe.number));
        let sub = sub_of(&pipe.number)
            .unwrap_or_else(|| panic!("pipe number {:?} has no sub-number", pipe.number));
        runs.entry(format!("{prefix}{base}")).or_default().push(sub);
    }
    for subs in runs.values_mut() {
        subs.sort_unstable();
    }
    runs
}

fn text_values(host: &HeadlessHost) -> Vec<String> {
    host.doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Text(text) => Some(text.value.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn placing_elements_assigns_role_pipe_numbers_and_sprinkler_numbers() {
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    let project = project(&host);
    assert!(!project.network.pipes.is_empty());
    for pipe in project.network.pipes.values() {
        let (prefix, base) = base_of(&pipe.number)
            .unwrap_or_else(|| panic!("pipe number {:?} has no base", pipe.number));
        assert_eq!(
            prefix,
            pipe.role.legacy_letter().to_ascii_uppercase(),
            "PIP-11: role letter in {:?}",
            pipe.number
        );
        assert!(base > 0, "positive pipe number {:?}", pipe.number);
        assert!(
            sub_of(&pipe.number).is_some_and(|sub| sub > 0),
            "PIP-05: sub-number in {:?}",
            pipe.number
        );
    }

    // Sprinklers S1…SN without gaps.
    let mut sprinkler_numbers: Vec<u32> = project
        .network
        .emitters
        .values()
        .map(|emitter| {
            let (prefix, base) = base_of(&emitter.number)
                .unwrap_or_else(|| panic!("sprinkler number {:?}", emitter.number));
            assert_eq!(prefix, 'S');
            base
        })
        .collect();
    sprinkler_numbers.sort_unstable();
    assert_eq!(
        sprinkler_numbers,
        (1..=project.network.emitters.len() as u32).collect::<Vec<_>>()
    );

    // Nodes N1…NN, supplies and valves numbered too.
    let mut node_numbers: Vec<u32> = project
        .network
        .nodes
        .values()
        .map(|node| base_of(&node.number).expect("node number").1)
        .collect();
    node_numbers.sort_unstable();
    assert_eq!(
        node_numbers,
        (1..=project.network.nodes.len() as u32).collect::<Vec<_>>()
    );
    assert!(project
        .network
        .supplies
        .values()
        .all(|supply| base_of(&supply.number).is_some_and(|(prefix, _)| prefix == 'E')));
}

#[test]
fn a_recalculation_keeps_existing_numbers() {
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_CALC"));
    let mut before = project(&host);

    let pipe_id = *before.network.pipes.keys().next().expect("pipe");
    let emitter_id = *before.network.emitters.keys().next().expect("emitter");
    let node_id = *before.network.nodes.keys().next().expect("node");
    before.network.pipes.get_mut(&pipe_id).expect("pipe").number = "R9.7".to_string();
    before
        .network
        .emitters
        .get_mut(&emitter_id)
        .expect("emitter")
        .number = "S42".to_string();
    before.network.nodes.get_mut(&node_id).expect("node").number = "N77".to_string();
    persist::save_project(&mut host, &before).expect("save edited numbers");

    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let after = project(&host);
    assert_eq!(after.network.pipes[&pipe_id].number, "R9.7");
    assert_eq!(after.network.emitters[&emitter_id].number, "S42");
    assert_eq!(after.network.nodes[&node_id].number, "N77");
}

#[test]
fn a_split_run_gets_sub_numbers() {
    // The tree builder splits every branch line when the sprinklers are
    // placed, so each branch is one run with several sub-numbered segments.
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let project = project(&host);

    let runs = pipe_runs(&project);
    let split = runs
        .iter()
        .find(|(base, subs)| base.starts_with('R') && subs.len() > 1)
        .unwrap_or_else(|| panic!("no split branch run in {runs:?}"));
    assert_eq!(
        *split.1,
        (1..=split.1.len() as u32).collect::<Vec<_>>(),
        "sub-numbers must be contiguous 1…n"
    );
}

#[test]
fn renumber_is_deterministic_and_labels_show_the_new_numbers() {
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_CALC"));

    assert!(dispatch(&mut host, "SPRI_RENUMBER_APPLY"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let first = project(&host);

    assert!(dispatch(&mut host, "SPRI_RENUMBER_APPLY"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let second = project(&host);

    let numbering = |project: &spri_model::Project| {
        let pipes: BTreeMap<String, String> = project
            .network
            .pipes
            .iter()
            .map(|(id, pipe)| (id.to_string(), pipe.number.clone()))
            .collect();
        let emitters: BTreeMap<String, String> = project
            .network
            .emitters
            .iter()
            .map(|(id, emitter)| (id.to_string(), emitter.number.clone()))
            .collect();
        let nodes: BTreeMap<String, String> = project
            .network
            .nodes
            .iter()
            .map(|(id, node)| (id.to_string(), node.number.clone()))
            .collect();
        (pipes, emitters, nodes)
    };
    assert_eq!(
        numbering(&first),
        numbering(&second),
        "renumber must be stable"
    );

    // The result labels are regenerated from the model numbers.
    if spri_ocs::calc::labels_enabled() {
        assert!(dispatch(&mut host, "SPRI_LABELS")); // off
    }
    assert!(dispatch(&mut host, "SPRI_LABELS")); // on + regenerate
    let texts = text_values(&host);
    let node_number = first
        .network
        .nodes
        .values()
        .map(|node| node.number.clone())
        .find(|number| !number.is_empty())
        .expect("node number");
    let sprinkler_number = first
        .network
        .emitters
        .values()
        .map(|emitter| emitter.number.clone())
        .find(|number| !number.is_empty())
        .expect("sprinkler number");
    assert!(
        texts.contains(&node_number),
        "node label {node_number:?} missing from {texts:?}"
    );
    assert!(
        texts.contains(&sprinkler_number),
        "sprinkler label {sprinkler_number:?} missing from {texts:?}"
    );
}

#[test]
fn compact_closes_gaps_and_keeps_the_order() {
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_CALC"));
    let mut loaded = project(&host);

    // Deliberately leave gaps: S1, S4, S7 …, pipe runs R10, R20 … and nodes
    // N1, N4, N7 …
    let mut emitter_ids: Vec<_> = loaded.network.emitters.keys().copied().collect();
    emitter_ids.sort();
    for (index, id) in emitter_ids.iter().enumerate() {
        loaded.network.emitters.get_mut(id).expect("emitter").number =
            format!("S{}", index * 3 + 1);
    }
    let mut pipe_ids: Vec<_> = loaded.network.pipes.keys().copied().collect();
    pipe_ids.sort();
    for (index, id) in pipe_ids.iter().enumerate() {
        let pipe = loaded.network.pipes.get_mut(id).expect("pipe");
        let prefix = pipe.role.legacy_letter().to_ascii_uppercase();
        let role_base = match pipe.role {
            PipeRole::Strangrohr => 100,
            PipeRole::Verteilerleitung => 200,
            PipeRole::Hauptverteilerleitung => 300,
            PipeRole::FallSteigrohr => 400,
            PipeRole::Zuleitung => 500,
            PipeRole::Other(_) => 600,
        };
        pipe.number = format!("{prefix}{}.1", role_base + index);
    }
    let mut node_ids: Vec<_> = loaded.network.nodes.keys().copied().collect();
    node_ids.sort();
    for (index, id) in node_ids.iter().enumerate() {
        loaded.network.nodes.get_mut(id).expect("node").number = format!("N{}", index * 3 + 1);
    }
    persist::save_project(&mut host, &loaded).expect("save gapped numbering");

    assert!(dispatch(&mut host, "SPRI_COMPACT"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let compacted = project(&host);

    let mut sprinklers: Vec<u32> = compacted
        .network
        .emitters
        .values()
        .map(|emitter| base_of(&emitter.number).expect("sprinkler").1)
        .collect();
    sprinklers.sort_unstable();
    assert_eq!(
        sprinklers,
        (1..=compacted.network.emitters.len() as u32).collect::<Vec<_>>()
    );

    for role in [
        PipeRole::Strangrohr,
        PipeRole::Verteilerleitung,
        PipeRole::Hauptverteilerleitung,
        PipeRole::FallSteigrohr,
        PipeRole::Zuleitung,
    ] {
        let mut bases: Vec<u32> = compacted
            .network
            .pipes
            .values()
            .filter(|pipe| pipe.role == role)
            .map(|pipe| base_of(&pipe.number).expect("pipe").1)
            .collect();
        bases.sort_unstable();
        bases.dedup();
        assert_eq!(
            bases,
            (1..=bases.len() as u32).collect::<Vec<_>>(),
            "gaps remain for role {role:?}"
        );
    }

    let mut nodes: Vec<u32> = compacted
        .network
        .nodes
        .values()
        .map(|node| base_of(&node.number).expect("node").1)
        .collect();
    nodes.sort_unstable();
    assert_eq!(
        nodes,
        (1..=compacted.network.nodes.len() as u32).collect::<Vec<_>>()
    );
}
