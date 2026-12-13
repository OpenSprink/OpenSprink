//! Supplies that cannot be selected: cleanup command, layer warning, block ghost.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, EntityType, HostApi, TableOperation};
use spri_model::network::{Node, Supply};
use spri_model::{NodeId, Project, SupplyId, SupplyKind};
use support::HeadlessHost;

fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn supply_stamps(host: &mut HeadlessHost) -> Vec<(u64, spri_ocs::persist::SupplyStamp)> {
    spri_ocs::persist::find_stamped_entities(host)
        .expect("find stamped entities")
        .into_iter()
        .filter_map(|item| match item.stamp {
            spri_ocs::persist::EntityStamp::Supply(stamp) => Some((item.handle.value(), stamp)),
            _ => None,
        })
        .collect()
}

#[test]
fn supply_remove_deletes_duplicates_and_numbers_in_one_step() {
    let mut host = HeadlessHost::new();
    assert!(dispatch(
        &mut host,
        "SPRI_PIPE_APPLY V|100|DIN|0,0,0|10,0,0"
    ));
    assert!(dispatch(&mut host, "SPRI_SUPPLY_APPLY 4|0,0,0"));
    assert!(dispatch(&mut host, "SPRI_SUPPLY_APPLY 4|0,0,0"));
    assert!(dispatch(&mut host, "SPRI_SUPPLY_APPLY 4|10,0,0"));
    assert_eq!(supply_stamps(&mut host).len(), 3);

    host.finish_undo_step();
    let depth = host.undo_depth();
    host.info.clear();
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_SUPPLY_REMOVE DUPLICATES"));
    host.finish_undo_step();
    assert_eq!(supply_stamps(&mut host).len(), 2, "one duplicate removed");
    assert_eq!(host.undo_depth(), depth + 1, "one undo step");
    assert!(host.info.join("\n").contains("deleted 1 supply"));

    host.undo();
    assert_eq!(supply_stamps(&mut host).len(), 3, "undo restores it");
    host.redo_all();
    assert_eq!(supply_stamps(&mut host).len(), 2);

    // Number the remaining symbol at the origin and remove it by number.
    let mut supplies = supply_stamps(&mut host);
    supplies.sort_by_key(|(handle, _)| *handle);
    let (handle, mut stamp) = supplies.remove(0);
    stamp.extra.insert("nr".to_string(), "E9".to_string());
    spri_ocs::persist::write_stamp(
        &mut host,
        ocs_plugin_api::host::Handle::new(handle),
        &spri_ocs::persist::EntityStamp::Supply(stamp),
    )
    .expect("write supply stamp");
    host.info.clear();
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_SUPPLY_REMOVE E9"));
    assert_eq!(supply_stamps(&mut host).len(), 1);
    assert!(host.info.join("\n").contains("E9"));
}

#[test]
fn a_supply_on_a_locked_layer_is_named_with_its_layer() {
    let mut host = support::build_tree().expect("tree demo");
    let supplies = supply_stamps(&mut host);
    assert_eq!(supplies.len(), 1);
    let handle = ocs_plugin_api::host::Handle::new(supplies[0].0);
    let layer = host
        .document()
        .get_entity(handle)
        .expect("supply entity")
        .common()
        .layer
        .clone();
    host.doc
        .layers
        .get_mut(&layer)
        .expect("supply layer")
        .flags
        .locked = true;

    host.info.clear();
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_CHECK"));
    let text = host.info.join("\n");
    assert!(text.contains("on layer"), "{text}");
    assert!(text.contains(&layer), "{text}");
    assert!(text.contains("locked"), "{text}");
}

#[test]
fn a_supply_inside_a_block_definition_is_ignored_with_its_block_name() {
    let mut host = HeadlessHost::new();
    assert!(dispatch(
        &mut host,
        "SPRI_PIPE_APPLY V|100|DIN|0,0,0|10,0,0"
    ));
    assert!(dispatch(&mut host, "SPRI_SUPPLY_APPLY 4|0,0,0"));
    let supplies = supply_stamps(&mut host);
    assert_eq!(supplies.len(), 1);
    let handle = ocs_plugin_api::host::Handle::new(supplies[0].0);
    host.table_operation(TableOperation::BlockCreate {
        name: "SYNTH_SUPPLY_BLOCK".to_string(),
        entities: vec![handle],
        base_point: [0.0, 0.0, 0.0],
        erase_originals: true,
        description: None,
    })
    .expect("block create");

    host.info.clear();
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_CHECK"));
    let text = host.info.join("\n");
    assert!(text.contains("inside block SYNTH_SUPPLY_BLOCK"), "{text}");
    assert!(text.contains("cannot be selected"), "{text}");
}

#[test]
fn a_project_record_supply_without_an_entity_is_named_and_ignored() {
    let mut host = HeadlessHost::new();
    let mut project = Project::new();
    let node = NodeId::new();
    project.network.insert_node(Node::new(node, "N1"));
    let mut supply = Supply::new(SupplyId::new(), "E7", node);
    supply.kind = SupplyKind::FixedPressure(spri_model::units::Pressure::from_bar(4.0));
    supply.defined = true;
    project.network.insert_supply(supply);
    spri_ocs::persist::save_project(&mut host, &project).expect("save project");

    host.info.clear();
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_CHECK"));
    let text = host.info.join("\n");
    assert!(text.contains("E7"), "{text}");
    assert!(text.contains("no longer in the drawing"), "{text}");
}

#[test]
fn supply_remove_is_not_confused_with_a_pipe_entity() {
    let mut host = HeadlessHost::new();
    assert!(dispatch(
        &mut host,
        "SPRI_PIPE_APPLY V|100|DIN|0,0,0|10,0,0"
    ));
    assert!(dispatch(&mut host, "SPRI_SUPPLY_REMOVE E1"));
    assert!(
        host.document()
            .entities()
            .any(|entity| matches!(entity, EntityType::Line(_))),
        "the command never removes a pipe"
    );
}
