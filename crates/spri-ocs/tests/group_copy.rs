//! End-to-end tests for `SPRI_GROUP_COPY` (`PIP-16`): copies are new elements
//! with their own ids, keep their data, get new numbers and form one undo
//! group.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::BTreeSet;

use ocs_plugin_api::host::{BuiltinPlugin, EntityType, Handle};
use spri_ocs::persist::{self, EntityStamp, StampedEntity};
use support::HeadlessHost;

fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn stamped(host: &mut HeadlessHost) -> Vec<StampedEntity> {
    persist::find_stamped_entities(host).expect("stamped entities")
}

fn handles_of(items: &[StampedEntity], keep: impl Fn(&EntityStamp) -> bool) -> Vec<Handle> {
    items
        .iter()
        .filter(|item| keep(&item.stamp))
        .map(|item| item.handle)
        .collect()
}

fn ids(items: &[StampedEntity]) -> BTreeSet<uuid::Uuid> {
    items.iter().filter_map(|item| item.stamp.id()).collect()
}

fn payload(handles: &[Handle], filter: &str, delta: &str) -> String {
    let list = handles
        .iter()
        .map(|handle| handle.value().to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!("SPRI_GROUP_COPY_APPLY {list}|{filter}|{delta}")
}

#[test]
fn copying_pipes_and_sprinklers_makes_new_elements_with_the_same_data() {
    let mut host = support::build_tree().expect("tree demo");
    // These checks count display entities; the drafting pipe labels are not part of them.
    spri_ocs::features::dispatch(&mut host, "SPRI_PIPE_LABELS off");
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let before = stamped(&mut host);
    let originals = handles_of(&before, |stamp| {
        matches!(stamp, EntityStamp::Pipe(_) | EntityStamp::Emitter(_))
    });
    assert!(originals.len() > 3);
    let groups_before = host.undo_groups.len();

    assert!(dispatch(&mut host, &payload(&originals, "", "0.5,100,0")));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    // One undo group, balanced.
    assert_eq!(host.undo_groups.len(), groups_before + 1);
    // The whole command is one group, labelled with the command
    // (lib.rs dispatch groups every command).
    assert!(
        host.undo_groups
            .last()
            .is_some_and(|label| label.starts_with("SPRI_")),
        "{:?}",
        host.undo_groups.last()
    );
    assert_eq!(host.open_undo_groups, 0);

    let after = stamped(&mut host);
    assert_eq!(after.len(), before.len() + originals.len());
    let old_ids = ids(&before);
    let new: Vec<&StampedEntity> = after
        .iter()
        .filter(|item| item.stamp.id().is_some_and(|id| !old_ids.contains(&id)))
        .collect();
    assert_eq!(new.len(), originals.len(), "every copy has a new id");
    let elements: Vec<StampedEntity> = after
        .iter()
        .filter(|item| !matches!(item.stamp, EntityStamp::Result(_)))
        .cloned()
        .collect();
    assert_eq!(ids(&elements).len(), elements.len(), "all ids unique");

    // The data is kept: same multiset of (role, DN, series) and K-factors.
    let pipe_data = |items: &[&StampedEntity]| {
        let mut data: Vec<_> = items
            .iter()
            .filter_map(|item| match &item.stamp {
                EntityStamp::Pipe(pipe) => Some((
                    pipe.role.map(|r| r.legacy_letter()),
                    pipe.nominal_dn_mm,
                    pipe.series.clone(),
                )),
                _ => None,
            })
            .collect();
        data.sort();
        data
    };
    let old_items: Vec<&StampedEntity> = before
        .iter()
        .filter(|item| originals.contains(&item.handle))
        .collect();
    assert_eq!(pipe_data(&old_items), pipe_data(&new));
    let k_values = |items: &[&StampedEntity]| {
        let mut k: Vec<i64> = items
            .iter()
            .filter_map(|item| match &item.stamp {
                EntityStamp::Emitter(emitter) => emitter
                    .k_factor_lpm_bar_n
                    .map(|k| (k * 1000.0).round() as i64),
                _ => None,
            })
            .collect();
        k.sort_unstable();
        k
    };
    assert_eq!(k_values(&old_items), k_values(&new));

    // Geometry moved by the displacement; the originals did not move.
    let line_start = |host: &HeadlessHost, handle: Handle| match host.doc.get_entity(handle) {
        Some(EntityType::Line(line)) => Some((line.start.x, line.start.y)),
        _ => None,
    };
    let first_pipe_old = old_items
        .iter()
        .find(|item| matches!(item.stamp, EntityStamp::Pipe(_)))
        .map(|item| item.handle)
        .expect("a pipe");
    let (x, y) = line_start(&host, first_pipe_old).expect("original line");
    let moved = new
        .iter()
        .filter_map(|item| line_start(&host, item.handle))
        .any(|(nx, ny)| (nx - (x + 0.5)).abs() < 1e-9 && (ny - (y + 100.0)).abs() < 1e-9);
    assert!(
        moved,
        "a copied pipe starts at the original start + (0.5, 100)"
    );

    // No copied stamp carries the original's stored presentation number.
    let numbers = |items: &[&StampedEntity]| -> usize {
        items
            .iter()
            .filter(|item| match &item.stamp {
                EntityStamp::Pipe(pipe) => pipe.extra.contains_key("nr"),
                EntityStamp::Emitter(emitter) => emitter.extra.contains_key("nr"),
                _ => false,
            })
            .count()
    };
    assert_eq!(numbers(&new), 0);
}

#[test]
fn filters_limit_the_copy_and_other_elements_are_ignored() {
    let mut host = support::build_tree().expect("tree demo");
    // These checks count display entities; the drafting pipe labels are not part of them.
    spri_ocs::features::dispatch(&mut host, "SPRI_PIPE_LABELS off");
    assert!(dispatch(&mut host, "SPRI_CALC"));
    let before = stamped(&mut host);
    // All stamped handles are offered; only sprinklers match the filter.
    let everything = handles_of(&before, |_| true);
    let sprinklers = before
        .iter()
        .filter(|item| matches!(item.stamp, EntityStamp::Emitter(_)))
        .count();
    assert!(sprinklers > 0);

    assert!(dispatch(
        &mut host,
        &payload(&everything, "kind=sprinkler", "0,5,0")
    ));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let after = stamped(&mut host);
    assert_eq!(after.len(), before.len() + sprinklers);
    let emitters = |items: &[StampedEntity]| {
        items
            .iter()
            .filter(|item| matches!(item.stamp, EntityStamp::Emitter(_)))
            .count()
    };
    assert_eq!(emitters(&after), 2 * sprinklers);
}

#[test]
fn a_copied_network_gets_its_own_numbers_on_the_next_calculation() {
    let mut host = support::build_tree().expect("tree demo");
    // These checks count display entities; the drafting pipe labels are not part of them.
    spri_ocs::features::dispatch(&mut host, "SPRI_PIPE_LABELS off");
    assert!(dispatch(&mut host, "SPRI_CALC"));
    let before = stamped(&mut host);
    let originals = persist::load_project(&host)
        .expect("project")
        .expect("record");
    let count_before = originals.network.emitters.len();
    let pipes_before = originals.network.pipes.len();
    let everything = handles_of(&before, |_| true);

    // The whole network incl. its supply 100 m further: a second, complete
    // and independent network (a floating copy would be a topology error).
    assert!(dispatch(&mut host, &payload(&everything, "", "0,100,0")));
    assert!(host.errors.is_empty(), "copy errors: {:?}", host.errors);
    assert!(dispatch(&mut host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "calc errors: {:?}", host.errors);

    let project = persist::load_project(&host)
        .expect("project")
        .expect("record");
    let numbers: Vec<&str> = project
        .network
        .emitters
        .values()
        .map(|emitter| emitter.number.as_str())
        .collect();
    assert_eq!(numbers.len(), 2 * count_before, "{numbers:?}");
    let unique: BTreeSet<&str> = numbers.iter().copied().collect();
    assert_eq!(unique.len(), numbers.len(), "numbers unique: {numbers:?}");
    assert!(numbers.iter().all(|number| !number.is_empty()));
    assert_eq!(project.network.pipes.len(), 2 * pipes_before);
    let pipe_numbers: BTreeSet<&str> = project
        .network
        .pipes
        .values()
        .map(|pipe| pipe.number.as_str())
        .collect();
    assert_eq!(pipe_numbers.len(), project.network.pipes.len());
    assert_eq!(project.network.supplies.len(), 2);
}

#[test]
fn malformed_payloads_and_empty_selections_are_reported() {
    let mut host = support::build_tree().expect("tree demo");
    // These checks count display entities; the drafting pipe labels are not part of them.
    spri_ocs::features::dispatch(&mut host, "SPRI_PIPE_LABELS off");
    assert!(dispatch(&mut host, "SPRI_GROUP_COPY_APPLY 1,2|kind=pipe"));
    assert!(host
        .errors
        .iter()
        .any(|line| line.contains("malformed payload")));
    host.errors.clear();
    assert!(dispatch(
        &mut host,
        "SPRI_GROUP_COPY_APPLY 1|kind=pipe|1,2,x"
    ));
    assert!(host
        .errors
        .iter()
        .any(|line| line.contains("malformed payload")));
    host.errors.clear();
    assert!(dispatch(&mut host, "SPRI_GROUP_COPY kind=bogus"));
    assert!(host
        .errors
        .iter()
        .any(|line| line.contains("unknown element kind")));
}
