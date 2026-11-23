//! Drafting pipe labels in the conventional drafting style: label and length above every pipe, DN below, along
//! the pipe; they follow the geometry and can be switched off.

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, EntityType, HostApi};
use spri_ocs::features::pipe_labels::PIPE_LABEL_LAYER;

fn labels(host: &support::HeadlessHost) -> Vec<(String, f64)> {
    host.doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Text(text) if text.common.layer == PIPE_LABEL_LAYER => {
                Some((text.value.clone(), text.rotation))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn every_pipe_gets_its_length_and_dn_along_it_and_follows_edits() {
    let mut host = support::build_tree().expect("tree");
    let plugin = spri_ocs::SpriPlugin::new();
    assert!(plugin.dispatch(&mut host, "SPRI_CHECK"));
    let found = labels(&host);
    // The main H (0,0)-(20,0) at z=4 is one line, but the branch tees every 5 m make it four
    // hydraulic segments: each is labelled with its own length, horizontal, DN 100.
    assert!(
        found
            .iter()
            .any(|(text, rotation)| text.ends_with("5.00 m") && rotation.abs() < 1e-9),
        "{found:?}"
    );
    assert!(found.iter().any(|(text, _)| text == "DN 100"), "{found:?}");
    // The branches run along y: their labels are turned along them.
    assert!(
        found.iter().any(|(text, rotation)| text == "DN 32"
            && (rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-9),
        "{found:?}"
    );
    let count = found.len();

    // Shorten one branch segment in the drawing; the next command relabels it.
    let branch = host
        .doc
        .entities()
        .find_map(|entity| match entity {
            EntityType::Line(line)
                if line.common.layer == "SPRI-PIPE-R"
                    && (line.start.x - 5.0).abs() < 1e-9
                    && line.start.y.abs() < 1e-9 =>
            {
                Some(line.clone())
            }
            _ => None,
        })
        .expect("branch from the main");
    let old = branch.start.distance(&branch.end);
    let mut moved = branch.clone();
    moved.end.y = branch.start.y + old / 2.0;
    host.update_entity(EntityType::Line(moved));
    assert!(plugin.dispatch(&mut host, "SPRI_PANEL"));
    let after = labels(&host);
    assert_eq!(
        after.len(),
        count,
        "one label set per pipe, none left behind"
    );
    assert!(
        after
            .iter()
            .any(|(text, _)| text.ends_with(&format!("{:.2} m", old / 2.0))),
        "{after:?}"
    );

    // Off removes them; on brings them back.
    assert!(plugin.dispatch(&mut host, "SPRI_PIPE_LABELS off"));
    assert!(labels(&host).is_empty());
    assert!(plugin.dispatch(&mut host, "SPRI_PANEL"));
    assert!(labels(&host).is_empty(), "stay off");
    assert!(plugin.dispatch(&mut host, "SPRI_PIPE_LABELS on"));
    assert_eq!(labels(&host).len(), count);
}

#[test]
fn an_unchanged_drawing_keeps_its_labels_and_a_millimetre_drawing_gets_mm_labels() {
    let mut host = support::build_tree().expect("tree");
    let plugin = spri_ocs::SpriPlugin::new();
    assert!(plugin.dispatch(&mut host, "SPRI_CHECK"));
    let handles = |host: &support::HeadlessHost| -> Vec<_> {
        host.doc
            .entities()
            .filter(|entity| entity.common().layer == PIPE_LABEL_LAYER)
            .map(|entity| entity.common().handle)
            .collect()
    };
    let before = handles(&host);
    assert!(!before.is_empty());
    // Regenerating an unchanged drawing redraws nothing: the same label entities stay.
    let project = spri_ocs::persist::load_project(&host)
        .expect("load")
        .unwrap_or_default();
    spri_ocs::features::pipe_labels::regenerate(&mut host, &project).expect("labels");
    assert_eq!(handles(&host), before);

    // The same network in millimetres: lengths read the same, text is 1000 times taller.
    let metre_height = host
        .doc
        .entities()
        .find_map(|entity| match entity {
            EntityType::Text(text) if text.common.layer == PIPE_LABEL_LAYER => Some(text.height),
            _ => None,
        })
        .expect("label");
    let metre_texts = {
        let mut texts: Vec<String> = labels(&host).into_iter().map(|(text, _)| text).collect();
        texts.sort();
        texts
    };
    for entity in host.doc.entities_mut() {
        if let EntityType::Line(line) = entity {
            line.start = line.start * 1000.0;
            line.end = line.end * 1000.0;
        } else if let EntityType::Insert(insert) = entity {
            insert.insert_point = insert.insert_point * 1000.0;
        }
    }
    host.doc.header.insertion_units = 4;
    spri_ocs::features::pipe_labels::regenerate(&mut host, &project).expect("labels");
    let mut mm_texts: Vec<String> = labels(&host).into_iter().map(|(text, _)| text).collect();
    mm_texts.sort();
    assert_eq!(mm_texts, metre_texts);
    let mm_height = host
        .doc
        .entities()
        .find_map(|entity| match entity {
            EntityType::Text(text) if text.common.layer == PIPE_LABEL_LAYER => Some(text.height),
            _ => None,
        })
        .expect("label");
    assert!(
        (mm_height - metre_height * 1000.0).abs() < 1e-6,
        "{mm_height} vs {metre_height}"
    );
}
