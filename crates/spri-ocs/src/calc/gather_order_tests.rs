//! Regression tests for the gather-hook handlers; the end-to-end
//! paths are covered by the integration tests.

use std::collections::BTreeMap;

use ocs_plugin_api::host::Handle;
use spri_geom::EntityMap;
use spri_model::{Length, NodeId, Pipe, PipeId, PipeRole};

use super::{apply_stored_c_factors, apply_stored_inner_diameters};
use crate::persist::{EntityStamp, PipeStamp, StampedEntity};

fn pipe(id: PipeId, number: &str) -> Pipe {
    let node = NodeId::new();
    Pipe::new(id, number, node, node, PipeRole::Strangrohr)
}

fn stamped(id: PipeId, handle: u64, extra: &[(&str, &str)]) -> StampedEntity {
    StampedEntity {
        handle: Handle::new(handle),
        stamp: EntityStamp::Pipe(PipeStamp {
            id,
            role: Some(PipeRole::Strangrohr),
            nominal_dn_mm: Some(50),
            series: Some("DIN".to_string()),
            geometry: None,
            run: None,
            extra: extra
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect::<BTreeMap<_, _>>(),
        }),
    }
}

#[test]
fn unparsable_inner_diameter_override_keeps_the_element_value_and_warns() {
    let id = PipeId::new();
    let mut network = spri_model::Network::default();
    network.insert_pipe(pipe(id, "R1"));
    let mut stored = spri_model::Network::default();
    let mut old = pipe(id, "R1");
    old.inner_diameter_override = Some(Length::from_mm(60.0));
    stored.insert_pipe(old);

    let warnings = apply_stored_inner_diameters(
        &mut network,
        &stored,
        &[stamped(id, 7, &[("dovr", "keine-zahl")])],
        &EntityMap::default(),
    );

    assert_eq!(
        network.pipes[&id].inner_diameter_override,
        Some(Length::from_mm(60.0)),
        "junk in `dovr` must not drop the imported element diameter"
    );
    assert_eq!(warnings.len(), 1, "the malformed value warns");
    assert!(warnings[0].contains("keeping the stored element diameter"));
}

#[test]
fn zero_inner_diameter_override_clears_the_element_value() {
    let id = PipeId::new();
    let mut network = spri_model::Network::default();
    network.insert_pipe(pipe(id, "R1"));
    let mut stored = spri_model::Network::default();
    let mut old = pipe(id, "R1");
    old.inner_diameter_override = Some(Length::from_mm(60.0));
    stored.insert_pipe(old);

    let warnings = apply_stored_inner_diameters(
        &mut network,
        &stored,
        &[stamped(id, 7, &[("dovr", "0")])],
        &EntityMap::default(),
    );

    assert_eq!(network.pipes[&id].inner_diameter_override, None);
    assert!(warnings.is_empty());
}

#[test]
fn c_factor_override_applies_to_every_piece_of_a_split_line() {
    // One drawn LINE split at a symbol; the first piece
    // carries the stamp id, the second a generated id.
    let first = PipeId::new();
    let second = PipeId::new();
    let mut network = spri_model::Network::default();
    network.insert_pipe(pipe(first, "R1.1"));
    network.insert_pipe(pipe(second, "R1.2"));
    let stored = spri_model::Network::default();

    let mut entity_map = EntityMap::default();
    entity_map.pipes_of_entity.insert(9, vec![first, second]);

    apply_stored_c_factors(
        &mut network,
        &stored,
        &[stamped(first, 9, &[("c", "130")])],
        &entity_map,
    );

    assert_eq!(network.pipes[&first].c_factor, Some(130.0));
    assert_eq!(
        network.pipes[&second].c_factor,
        Some(130.0),
        "the second piece of the same LINE must use the same C"
    );
}

#[test]
fn clearing_c_factor_on_a_split_line_clears_every_piece() {
    // The Properties row writes `c = 0`. That is an explicit
    // clear and must drop both the element C and the stored-model fallback on
    // every piece of the split LINE, not only the stamped first piece.
    let first = PipeId::new();
    let second = PipeId::new();
    let mut network = spri_model::Network::default();
    let mut first_pipe = pipe(first, "R1.1");
    first_pipe.c_factor = Some(100.0);
    let mut second_pipe = pipe(second, "R1.2");
    second_pipe.c_factor = Some(100.0);
    network.insert_pipe(first_pipe);
    network.insert_pipe(second_pipe);
    let mut stored = spri_model::Network::default();
    let mut stored_first = pipe(first, "R1.1");
    stored_first.c_factor = Some(100.0);
    let mut stored_second = pipe(second, "R1.2");
    stored_second.c_factor = Some(100.0);
    stored.insert_pipe(stored_first);
    stored.insert_pipe(stored_second);

    let mut entity_map = EntityMap::default();
    entity_map.pipes_of_entity.insert(9, vec![first, second]);

    apply_stored_c_factors(
        &mut network,
        &stored,
        &[stamped(first, 9, &[("c", "0")])],
        &entity_map,
    );

    assert_eq!(network.pipes[&first].c_factor, None);
    assert_eq!(
        network.pipes[&second].c_factor, None,
        "clearing C must clear the stored fallback on every piece"
    );
}

#[test]
fn stored_c_factor_is_the_fallback_for_an_imported_pipe() {
    // No stamp key (the import wrote the value into the
    // model); the stored element value still wins over the project default.
    let id = PipeId::new();
    let mut network = spri_model::Network::default();
    network.insert_pipe(pipe(id, "R1"));
    let mut stored = spri_model::Network::default();
    let mut old = pipe(id, "R1");
    old.c_factor = Some(100.0);
    stored.insert_pipe(old);

    apply_stored_c_factors(
        &mut network,
        &stored,
        &[stamped(id, 3, &[])],
        &EntityMap::default(),
    );

    assert_eq!(network.pipes[&id].c_factor, Some(100.0));
}
