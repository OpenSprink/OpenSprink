//! W6-ISO2: isometric delivery, part 2.
//!
//! Exercises the real plugin entry point on the shared headless host:
//! valve/pump/hydrant 3-D blocks, the plan ↔ iso layer switch, the riser
//! command and the sprinkler-drop command (geometry and hydraulic elevation).

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::any::Any;

use ocs_plugin_api::host::{
    BuiltinPlugin, CommandOutcome, CommandRequest, Document, DocumentReader, EntityPage,
    EntityType, ExtendedDataRecord, Handle, HostApi, InteractiveCommand, TableOperation, XRecord,
    XRecordEntry,
};
use spri_model::PipeRole;
use spri_ocs::persist::{self, EntityStamp};
use spri_symbols::{Library, SymbolRole};
use support::HeadlessHost;

/// Serialize tests that touch the process-wide iso view state.
static VIEW_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Dispatch a command through the real plugin entry point.
fn dispatch(host: &mut dyn HostApi, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

#[test]
fn valve_pump_and_hydrant_blocks_carry_plan_and_3d_bodies() {
    let mut host = HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");

    for (role, plan, body) in [
        (
            SymbolRole::WetAlarmValve,
            spri_ocs::setup::bootstrap::VALVE_PLAN_LAYER,
            spri_ocs::setup::bootstrap::VALVE_3D_LAYER,
        ),
        (
            SymbolRole::Pump,
            spri_ocs::setup::bootstrap::PUMP_PLAN_LAYER,
            spri_ocs::setup::bootstrap::PUMP_3D_LAYER,
        ),
    ] {
        for library in Library::ALL {
            let name = spri_ocs::setup::block_name(library, role);
            let layers: Vec<String> = host
                .doc
                .entities_in_block(&name)
                .map(|entity| entity.common().layer.clone())
                .collect();
            assert!(
                layers.iter().any(|layer| layer == plan),
                "{name} has no plan layer {plan}: {layers:?}"
            );
            assert!(
                layers.iter().any(|layer| layer == body),
                "{name} has no 3-D layer {body}: {layers:?}"
            );
            assert!(
                host.doc
                    .entities_in_block(&name)
                    .any(|entity| matches!(entity, EntityType::Face3D(_))),
                "{name} has no 3-D face geometry"
            );
        }
    }

    let hydrant = spri_ocs::features::hydrant::HYDRANT_BLOCK;
    let layers: Vec<String> = host
        .doc
        .entities_in_block(hydrant)
        .map(|entity| entity.common().layer.clone())
        .collect();
    assert!(
        layers
            .iter()
            .any(|layer| layer == spri_ocs::setup::bootstrap::HYDRANT_PLAN_LAYER),
        "{hydrant} has no plan layer: {layers:?}"
    );
    assert!(
        layers
            .iter()
            .any(|layer| layer == spri_ocs::setup::bootstrap::HYDRANT_3D_LAYER),
        "{hydrant} has no 3-D layer: {layers:?}"
    );
    assert!(
        host.doc
            .entities_in_block(hydrant)
            .any(|entity| matches!(entity, EntityType::Face3D(_))),
        "{hydrant} has no 3-D face geometry"
    );
}

#[test]
fn riser_draws_a_vertical_stamped_pipe_with_z() {
    let mut host = HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    assert!(dispatch(
        &mut host,
        "SPRI_PIPE_APPLY V|50|DIN|0.000000,0.000000,3.000000|10.000000,0.000000,3.000000"
    ));
    assert!(
        dispatch(
            &mut host,
            "SPRI_RISER_APPLY 1.5|50|10.000000,0.000000,3.000000"
        ),
        "riser command"
    );
    assert!(host.errors.is_empty(), "riser errors: {:?}", host.errors);

    let stamped = persist::find_stamped_entities(&mut host).expect("stamped entities");
    let riser = stamped
        .iter()
        .find_map(|item| match &item.stamp {
            EntityStamp::Pipe(stamp) if stamp.role == Some(PipeRole::FallSteigrohr) => {
                Some(item.handle)
            }
            _ => None,
        })
        .expect("vertical riser pipe");
    let Some(EntityType::Line(line)) = host.doc.get_entity(riser) else {
        panic!("riser must be a LINE");
    };
    assert!(
        (line.start.z - 3.0).abs() < 1e-9,
        "start z {}",
        line.start.z
    );
    assert!((line.end.z - 4.5).abs() < 1e-9, "end z {}", line.end.z);
    assert!((line.start.x - 10.0).abs() < 1e-9);
    assert!((line.start.y).abs() < 1e-9);
}

#[test]
fn sprinkler_drop_sets_the_head_and_the_hydraulic_elevation() {
    let mut host = HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    assert!(dispatch(
        &mut host,
        "SPRI_PIPE_APPLY V|50|DIN|0.000000,0.000000,3.000000|5.000000,0.000000,3.000000"
    ));
    assert!(dispatch(
        &mut host,
        "SPRI_SUPPLY_APPLY 5|0.000000,0.000000,3.000000"
    ));

    let params = spri_ocs::features::iso::DropParams {
        drop_m: -0.3,
        ..spri_ocs::features::iso::DropParams::default()
    };
    let command = spri_ocs::features::iso::encode_drop_apply(&params, &[[5.0, 0.0, 3.0]]);
    assert!(dispatch(&mut host, &command), "drop command");
    assert!(host.errors.is_empty(), "drop errors: {:?}", host.errors);

    // The insert sits at the head elevation (branch 3.0 m − 0.3 m drop).
    let insert = host
        .doc
        .entities()
        .find_map(|entity| match entity {
            EntityType::Insert(insert) if insert.block_name.contains("SPRINKLER") => Some(insert),
            _ => None,
        })
        .expect("sprinkler insert");
    assert!(
        (insert.insert_point.z - 2.7).abs() < 1e-9,
        "head z {}",
        insert.insert_point.z
    );

    // The vertical drop pipe connects branch and head.
    let stamped = persist::find_stamped_entities(&mut host).expect("stamped entities");
    let drop = stamped
        .iter()
        .find_map(|item| match &item.stamp {
            EntityStamp::Pipe(stamp) if stamp.role == Some(PipeRole::FallSteigrohr) => {
                Some(item.handle)
            }
            _ => None,
        })
        .expect("drop pipe");
    let Some(EntityType::Line(line)) = host.doc.get_entity(drop) else {
        panic!("drop pipe must be a LINE");
    };
    assert!((line.start.z - 3.0).abs() < 1e-9, "branch z");
    assert!((line.end.z - 2.7).abs() < 1e-9, "head z");

    assert!(dispatch(&mut host, "SPRI_CALC"), "calculate");
    assert!(host.errors.is_empty(), "calc errors: {:?}", host.errors);
    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let emitter = project
        .network
        .emitters
        .values()
        .next()
        .expect("gathered emitter");
    let node = project
        .network
        .nodes
        .get(&emitter.node)
        .expect("emitter node");
    assert!(
        (node.elevation.m() - 2.7).abs() < 1e-9,
        "hydraulic elevation {} m",
        node.elevation.m()
    );
}

#[test]
fn iso_corners_reorient_plan_symbols_and_plan_restores_them() {
    let _guard = VIEW_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_VIEW plan"), "plan first");
    let (handle, before) = host
        .doc
        .entities()
        .find_map(|entity| match entity {
            EntityType::Insert(insert) if insert.common.layer.as_str() == "SPRI-SPRINKLER" => {
                Some((insert.common.handle, insert.rotation))
            }
            _ => None,
        })
        .expect("a plan symbol insert");
    assert!(dispatch(&mut host, "SPRI_VIEW iso_right"), "iso right");
    let Some(EntityType::Insert(rotated)) = host.doc.get_entity(handle) else {
        panic!("symbol insert");
    };
    assert!(
        (rotated.rotation - (before - std::f64::consts::FRAC_PI_2)).abs() < 1e-9,
        "rotation {} -> {}",
        before,
        rotated.rotation
    );
    assert!(dispatch(&mut host, "SPRI_VIEW plan"), "plan view");
    let Some(EntityType::Insert(restored)) = host.doc.get_entity(handle) else {
        panic!("symbol insert");
    };
    assert!((restored.rotation - before).abs() < 1e-9);
}

#[test]
fn view_switch_freezes_and_thaws_the_symbol_layers() {
    let _guard = VIEW_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut host = ViewHost::new();
    assert!(dispatch(&mut host, "SPRI_VIEW plan"), "plan first");
    assert!(dispatch(&mut host, "SPRI_VIEW iso"), "iso view");
    for name in spri_ocs::setup::bootstrap::VIEW_PLAN_LAYERS {
        assert!(host.frozen(name), "iso must freeze {name}");
    }
    for name in spri_ocs::setup::bootstrap::SYMBOL_3D_LAYERS {
        assert!(!host.frozen(name), "iso must thaw {name}");
    }
    assert_eq!(
        host.view_commands.last().map(String::as_str),
        Some("-VIEW SWISO")
    );

    assert!(dispatch(&mut host, "SPRI_VIEW plan"), "plan view");
    for name in spri_ocs::setup::bootstrap::SYMBOL_3D_LAYERS {
        assert!(host.frozen(name), "plan must freeze {name}");
    }
    for name in spri_ocs::setup::bootstrap::VIEW_PLAN_LAYERS {
        assert!(!host.frozen(name), "plan must thaw {name}");
    }
    assert_eq!(
        host.view_commands.last().map(String::as_str),
        Some("-VIEW TOP")
    );
}

// ---------------------------------------------------------------------------
// Host wrapper that supports LayerModify and records `run_command`
// ---------------------------------------------------------------------------

/// Headless host that applies layer freeze/thaw and records view commands.
struct ViewHost {
    inner: HeadlessHost,
    view_commands: Vec<String>,
}

impl ViewHost {
    fn new() -> Self {
        Self {
            inner: HeadlessHost::new(),
            view_commands: Vec::new(),
        }
    }

    fn frozen(&self, name: &str) -> bool {
        self.inner
            .doc
            .layers
            .get(name)
            .map(|layer| layer.flags.frozen)
            .unwrap_or(false)
    }
}

impl HostApi for ViewHost {
    fn tab_index(&self) -> usize {
        self.inner.tab_index()
    }

    fn document(&self) -> &Document {
        self.inner.document()
    }

    fn document_mut(&mut self) -> &mut Document {
        self.inner.document_mut()
    }

    fn add_entity(&mut self, entity: EntityType) -> Handle {
        self.inner.add_entity(entity)
    }

    fn update_entity(&mut self, entity: EntityType) -> bool {
        self.inner.update_entity(entity)
    }

    fn remove_entity(&mut self, handle: Handle) -> bool {
        self.inner.remove_entity(handle)
    }

    fn bump_geometry(&mut self) {
        self.inner.bump_geometry();
    }

    fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
        self.inner.read_record(handle, app_name)
    }

    fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
        self.inner.write_record(handle, record)
    }

    fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
        self.inner.remove_record(handle, app_name)
    }

    fn push_undo(&mut self, label: &str) {
        self.inner.push_undo(label);
    }

    fn begin_undo_group(&mut self, label: &str) {
        self.inner.begin_undo_group(label);
    }

    fn end_undo_group(&mut self) {
        self.inner.end_undo_group();
    }

    fn query_entities(&mut self, query: &str) -> Result<EntityPage, String> {
        self.inner.query_entities(query)
    }

    fn set_dirty(&mut self) {
        self.inner.set_dirty();
    }

    fn push_info(&mut self, msg: &str) {
        self.inner.push_info(msg);
    }

    fn push_output(&mut self, msg: &str) {
        self.inner.push_output(msg);
    }

    fn push_error(&mut self, msg: &str) {
        self.inner.push_error(msg);
    }

    fn start_interactive(&mut self, command: Box<dyn InteractiveCommand>) {
        self.inner.start_interactive(command);
    }

    fn plugin_state_any(&self, plugin_id: &str) -> Option<&(dyn Any + Send + Sync)> {
        self.inner.plugin_state_any(plugin_id)
    }

    fn plugin_state_any_mut(&mut self, plugin_id: &str) -> Option<&mut (dyn Any + Send + Sync)> {
        self.inner.plugin_state_any_mut(plugin_id)
    }

    fn ensure_plugin_state_any(
        &mut self,
        plugin_id: &'static str,
        init: &mut dyn FnMut() -> Box<dyn Any + Send + Sync>,
    ) -> Option<&mut (dyn Any + Send + Sync)> {
        self.inner.ensure_plugin_state_any(plugin_id, init)
    }

    fn document_reader(&self) -> Box<dyn DocumentReader + '_> {
        self.inner.document_reader()
    }

    fn selection(&self) -> Vec<Handle> {
        self.inner.selection()
    }

    fn set_selection(&mut self, handles: &[Handle]) -> Result<(), String> {
        self.inner.set_selection(handles)
    }

    fn table_operation(&mut self, operation: TableOperation) -> Result<Handle, String> {
        match operation {
            TableOperation::LayerModify { config } => {
                let Some(layer) = self.inner.doc.layers.get_mut(&config.name) else {
                    return Err(format!("layer {:?} does not exist", config.name));
                };
                if let Some(frozen) = config.frozen {
                    layer.flags.frozen = frozen;
                }
                if let Some(off) = config.off {
                    layer.flags.off = off;
                }
                if let Some(locked) = config.locked {
                    layer.flags.locked = locked;
                }
                Ok(layer.handle)
            }
            other => self.inner.table_operation(other),
        }
    }

    fn create_xrecord(
        &mut self,
        dictionary_path: &[&str],
        name: &str,
        entries: Vec<XRecordEntry>,
    ) -> Result<Handle, String> {
        self.inner.create_xrecord(dictionary_path, name, entries)
    }

    fn read_xrecord(
        &self,
        dictionary_path: &[&str],
        name: &str,
    ) -> Result<Vec<XRecordEntry>, String> {
        self.inner.read_xrecord(dictionary_path, name)
    }

    fn update_xrecord(
        &mut self,
        dictionary_path: &[&str],
        name: &str,
        entries: Vec<XRecordEntry>,
    ) -> Result<Handle, String> {
        self.inner.update_xrecord(dictionary_path, name, entries)
    }

    fn delete_xrecord(&mut self, dictionary_path: &[&str], name: &str) -> Result<XRecord, String> {
        self.inner.delete_xrecord(dictionary_path, name)
    }

    fn set_reference_only(&mut self, handle: Handle, reference_only: bool) -> Result<(), String> {
        self.inner.set_reference_only(handle, reference_only)
    }

    fn run_command(&mut self, request: CommandRequest) -> Result<CommandOutcome, String> {
        let line = match request {
            CommandRequest::Run { line } | CommandRequest::RunQuiet { line } => line,
            _ => return Err("only whole command lines are supported".to_string()),
        };
        self.view_commands.push(line);
        Ok(CommandOutcome {
            status: "completed".to_string(),
            ..CommandOutcome::default()
        })
    }
}

#[test]
fn iso_corner_rotates_the_label_text_entities_in_the_drawing() {
    let _guard = VIEW_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut host = support::build_tree().expect("tree demo");
    assert!(dispatch(&mut host, "SPRI_VIEW plan"), "plan first");
    assert!(dispatch(&mut host, "SPRI_CALC"), "calculate/labels");
    let label = host
        .doc
        .entities()
        .find_map(|entity| match entity {
            EntityType::Text(text) if text.common.layer == "SPRI-RESULT" => {
                Some((text.common.handle, text.rotation))
            }
            _ => None,
        })
        .expect("label text entity");
    assert!(dispatch(&mut host, "SPRI_VIEW iso_right"), "iso right");
    // SPRI_LABELS removes and re-emits the text entities, so compare the
    // rotations of the new labels with the old one.
    let after: Vec<f64> = host
        .doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Text(text) if text.common.layer == "SPRI-RESULT" => Some(text.rotation),
            _ => None,
        })
        .collect();
    assert!(!after.is_empty(), "labels re-emitted");
    assert!(
        after
            .iter()
            .any(|rotation| { (rotation - (label.1 - std::f64::consts::FRAC_PI_2)).abs() < 1e-9 }),
        "no label rotated by -90°: before {} after {after:?}",
        label.1
    );
    assert!(dispatch(&mut host, "SPRI_VIEW plan"), "plan restore");
    let restored: Vec<f64> = host
        .doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Text(text) if text.common.layer == "SPRI-RESULT" => Some(text.rotation),
            _ => None,
        })
        .collect();
    assert!(restored
        .iter()
        .any(|rotation| (rotation - label.1).abs() < 1e-9));
}

#[test]
fn automatic_elbow_gets_one_3d_body_and_redraw_does_not_accumulate() {
    let mut host = HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    // L-shaped run: two pipes meeting at (5,0,0).
    for (a, b) in [
        ([0.0, 0.0, 0.0], [5.0, 0.0, 0.0]),
        ([5.0, 0.0, 0.0], [5.0, 5.0, 0.0]),
    ] {
        let command = format!(
            "SPRI_PIPE_APPLY V|50|DIN|{:.3},{:.3},{:.3}|{:.3},{:.3},{:.3}",
            a[0], a[1], a[2], b[0], b[1], b[2]
        );
        assert!(dispatch(&mut host, &command), "pipe");
    }
    // One INSERT per fitting body on the fitting layer; the faces live in a shared block.
    let bodies = |host: &HeadlessHost| -> Vec<(String, [f64; 3], ocs_plugin_api::host::Handle)> {
        host.doc
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Insert(insert)
                    if insert.common.layer == spri_ocs::setup::bootstrap::FITTING_3D_LAYER =>
                {
                    Some((
                        insert.block_name.clone(),
                        [
                            insert.insert_point.x,
                            insert.insert_point.y,
                            insert.insert_point.z,
                        ],
                        insert.common.handle,
                    ))
                }
                _ => None,
            })
            .collect()
    };
    // New drawings start with the fittings hidden; the switch shows (and draws) them.
    let frozen = |host: &HeadlessHost| {
        host.doc
            .layers
            .get(spri_ocs::setup::bootstrap::FITTING_3D_LAYER)
            .is_some_and(|layer| layer.flags.frozen)
    };
    assert!(frozen(&host));
    assert!(dispatch(&mut host, "SPRI_CHECK"), "check");
    assert!(bodies(&host).is_empty(), "hidden fittings are not drawn");
    assert!(dispatch(&mut host, "SPRI_FITTINGS_3D"), "fitting bodies");
    assert!(!frozen(&host));
    let first = bodies(&host);
    assert_eq!(first.len(), 1, "one elbow: {first:?}");
    let (block, at, _) = &first[0];
    assert!(
        (at[0] - 5.0).abs() < 1e-9 && at[1].abs() < 1e-9,
        "at the elbow node: {at:?}"
    );
    // Both arms of the elbow are in the block: along -x and along +y from its origin.
    let record = host.doc.block_records.get(block).expect("body block");
    let corners: Vec<[f64; 3]> = record
        .entity_handles
        .iter()
        .filter_map(|handle| match host.doc.get_entity(*handle) {
            Some(EntityType::Face3D(face)) => Some([
                face.first_corner.x,
                face.first_corner.y,
                face.first_corner.z,
            ]),
            _ => None,
        })
        .collect();
    assert!(
        corners.iter().any(|c| c[0] < -0.03),
        "arm along the first pipe"
    );
    assert!(
        corners.iter().any(|c| c[1] > 0.03),
        "arm along the second pipe"
    );
    assert!(dispatch(&mut host, "SPRI_FITTINGS_3D on"), "redraw");
    assert_eq!(
        bodies(&host).iter().map(|b| b.2).collect::<Vec<_>>(),
        first.iter().map(|b| b.2).collect::<Vec<_>>(),
        "an unchanged network keeps its bodies"
    );
    assert!(dispatch(&mut host, "SPRI_FITTINGS_3D"), "toggle off");
    assert!(frozen(&host), "hidden again");
}

#[test]
fn new_drawings_show_2d_symbols_and_the_switch_shows_one_set() {
    let _guard = VIEW_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut host = ViewHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    for name in spri_ocs::setup::bootstrap::VIEW_3D_LAYERS {
        assert!(host.frozen(name), "a new drawing hides {name}");
    }
    assert!(dispatch(&mut host, "SPRI_SYMBOLS_3D"), "3D symbols");
    for name in spri_ocs::setup::bootstrap::SYMBOL_3D_LAYERS {
        assert!(!host.frozen(name), "3D shows {name}");
    }
    for name in spri_ocs::setup::bootstrap::VIEW_PLAN_LAYERS {
        assert!(host.frozen(name), "3D hides {name}");
    }
    assert!(
        host.frozen(spri_ocs::setup::bootstrap::FITTING_3D_LAYER),
        "fittings keep their own switch"
    );
    assert!(dispatch(&mut host, "SPRI_SYMBOLS_2D"), "2D symbols");
    for name in spri_ocs::setup::bootstrap::VIEW_PLAN_LAYERS {
        assert!(!host.frozen(name), "2D shows {name}");
    }
    assert!(host.view_commands.is_empty(), "the camera is not touched");
}
