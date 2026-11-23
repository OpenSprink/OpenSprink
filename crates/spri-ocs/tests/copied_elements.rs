//! Elements copied with the host's Copy carry the original's stamp id; the plugin gives every
//! copy its own id before a command reads the network .

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::BTreeSet;

use ocs_plugin_api::host::{BuiltinPlugin, EntityType, HostApi};
use spri_ocs::persist::{self, EntityStamp};

/// Copy every stamped sprinkler insert by `dy` like OCS Copy does (geometry and XDATA).
fn copy_sprinklers(host: &mut support::HeadlessHost, dy: f64) -> usize {
    let copies: Vec<EntityType> = persist::find_stamped_entities(host)
        .expect("stamps")
        .into_iter()
        .filter(|item| matches!(item.stamp, EntityStamp::Emitter(_)))
        .filter_map(|item| host.document().get_entity(item.handle).cloned())
        .collect();
    let count = copies.len();
    for entity in copies {
        let EntityType::Insert(mut insert) = entity else {
            continue;
        };
        insert.common.handle = ocs_plugin_api::host::Handle::NULL;
        insert.insert_point.y += dy;
        host.add_entity(EntityType::Insert(insert));
    }
    count
}

fn emitter_ids(host: &mut support::HeadlessHost) -> Vec<String> {
    persist::find_stamped_entities(host)
        .expect("stamps")
        .into_iter()
        .filter_map(|item| match item.stamp {
            EntityStamp::Emitter(stamp) => Some(stamp.id.as_uuid().to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn copied_sprinklers_get_their_own_ids_on_the_next_command() {
    let mut host = support::build_tree().expect("tree");
    let originals = emitter_ids(&mut host);
    // Shift the copies along the branches (x = 5, 10, 15, 20) by half a spacing: on the pipe.
    let copied = copy_sprinklers(&mut host, -1.5);
    assert_eq!(copied, originals.len());
    let before: BTreeSet<String> = emitter_ids(&mut host).into_iter().collect();
    assert_eq!(
        before.len(),
        originals.len(),
        "copies share the original ids"
    );

    assert!(spri_ocs::SpriPlugin::new().dispatch(&mut host, "SPRI_CHECK"));
    let after = emitter_ids(&mut host);
    let unique: BTreeSet<&String> = after.iter().collect();
    assert_eq!(unique.len(), after.len(), "every sprinkler has its own id");
    assert!(
        originals.iter().all(|id| after.contains(id)),
        "the originals keep theirs"
    );
    assert!(
        host.info.iter().any(|line| line.contains("copied element")),
        "{:?}",
        host.info
    );
}
