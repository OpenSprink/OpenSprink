//! Mock-host tests for the drawing commands.

use std::collections::{HashMap, VecDeque};

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::acadrust::entities::{Line, LwPolyline};
use ocs_plugin_api::host::acadrust::types::{Vector2, Vector3};
use ocs_plugin_api::host::acadrust::{BlockRecord, Layer, TextStyle};
use ocs_plugin_api::host::{
    CommandStep, Document, DocumentReader, EntityPage, EntityType, ExtendedDataRecord, Handle,
    HostApi, InteractiveCommand, ReaderEntity, TableOperation, XRecordEntry,
};
use spri_model::{PipeRole, ValveKind};

use super::area::apply_design_area;
use super::pipes::{apply_pipe_run, PipeParams};
use super::supply::{self, SupplyParams};
use super::symbols::apply_valve;
use super::symbols::{apply_sprinklers, SprinklerParams};
use super::*;
use crate::persist::{
    load_project, read_stamp, AreaStamp, EntityStamp, PipeStamp, SupplyKindToken, SupplyStamp,
};

/// In-process host that really stores entities, XDATA and XRecords.
struct MockHost {
    doc: Document,
    xdata: HashMap<(u64, String), ExtendedDataRecord>,
    undo: Vec<String>,
    records: HashMap<String, Vec<XRecordEntry>>,
    dialogs: VecDeque<DialogResponse>,
    /// How often the (broken) `HostApi::show_dialog` was called.
    dialog_calls: usize,
    interactive: Option<Box<dyn InteractiveCommand>>,
    info: Vec<String>,
    errors: Vec<String>,
    selection: Vec<Handle>,
}

impl Default for MockHost {
    fn default() -> Self {
        Self {
            doc: Document::new(),
            xdata: HashMap::new(),
            undo: Vec::new(),
            records: HashMap::new(),
            dialogs: VecDeque::new(),
            dialog_calls: 0,
            interactive: None,
            info: Vec::new(),
            errors: Vec::new(),
            selection: Vec::new(),
        }
    }
}

impl MockHost {
    fn take_interactive(&mut self) -> Box<dyn InteractiveCommand> {
        self.interactive
            .take()
            .expect("a draw command must start an interactive command")
    }

    fn handles(&self) -> Vec<Handle> {
        self.doc
            .entities()
            .map(|entity| entity.common().handle)
            .collect()
    }
}

impl HostApi for MockHost {
    fn tab_index(&self) -> usize {
        0
    }

    fn document(&self) -> &Document {
        &self.doc
    }

    fn document_mut(&mut self) -> &mut Document {
        &mut self.doc
    }

    fn add_entity(&mut self, entity: EntityType) -> Handle {
        self.doc.add_entity(entity).unwrap_or(Handle::NULL)
    }

    fn update_entity(&mut self, entity: EntityType) -> bool {
        let handle = entity.common().handle;
        match self.doc.get_entity_mut(handle) {
            Some(slot) => {
                *slot = entity;
                true
            }
            None => false,
        }
    }

    fn remove_entity(&mut self, handle: Handle) -> bool {
        self.xdata.retain(|(h, _), _| *h != handle.value());
        self.doc.remove_entity(handle).is_some()
    }

    fn bump_geometry(&mut self) {}

    fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
        self.xdata.get(&(handle.value(), app_name.to_string()))
    }

    fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
        if self.doc.get_entity(handle).is_none() {
            return false;
        }
        self.xdata
            .insert((handle.value(), record.application_name.clone()), record);
        true
    }

    fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
        self.xdata
            .remove(&(handle.value(), app_name.to_string()))
            .is_some()
    }

    fn query_entities(&mut self, _query: &str) -> Result<EntityPage, String> {
        let entities: Vec<EntityType> = self
            .doc
            .entities()
            .filter(|entity| {
                let handle = entity.common().handle.value();
                self.xdata.keys().any(|(h, _)| *h == handle)
                    || entity
                        .common()
                        .extended_data
                        .get_record(crate::persist::XDATA_APP)
                        .is_some()
            })
            .cloned()
            .collect();
        let count = entities.len() as u64;
        Ok(EntityPage {
            entities,
            count,
            next_offset: None,
        })
    }

    fn push_undo(&mut self, label: &str) {
        self.undo.push(label.to_string());
    }

    fn selection(&self) -> Vec<Handle> {
        self.selection.clone()
    }

    fn set_selection(&mut self, handles: &[Handle]) -> Result<(), String> {
        self.selection = handles.to_vec();
        Ok(())
    }

    fn set_dirty(&mut self) {}

    fn push_info(&mut self, msg: &str) {
        self.info.push(msg.to_string());
    }

    fn push_output(&mut self, _msg: &str) {}

    fn push_error(&mut self, msg: &str) {
        self.errors.push(msg.to_string());
    }

    fn start_interactive(&mut self, command: Box<dyn InteractiveCommand>) {
        self.interactive = Some(command);
    }

    fn plugin_state_any(&self, _plugin_id: &str) -> Option<&(dyn std::any::Any + Send + Sync)> {
        None
    }

    fn plugin_state_any_mut(
        &mut self,
        _plugin_id: &str,
    ) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
        None
    }

    fn ensure_plugin_state_any(
        &mut self,
        _plugin_id: &'static str,
        _init: &mut dyn FnMut() -> Box<dyn std::any::Any + Send + Sync>,
    ) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
        None
    }

    fn document_reader(&self) -> Box<dyn DocumentReader + '_> {
        Box::new(EmptyReader)
    }

    fn table_operation(&mut self, operation: TableOperation) -> Result<Handle, String> {
        match operation {
            TableOperation::LayerCreate { config } => {
                let mut layer = Layer::new(config.name);
                if let Some(color) = config.color {
                    layer.color = color;
                }
                self.doc
                    .layers
                    .add(layer)
                    .map_err(|error| error.to_string())?;
            }
            TableOperation::TextStyleCreate { config } => {
                let mut style = TextStyle::new(config.name);
                if let Some(height) = config.height {
                    style.height = height;
                }
                self.doc
                    .text_styles
                    .add(style)
                    .map_err(|error| error.to_string())?;
            }
            TableOperation::BlockCreate {
                name,
                entities,
                erase_originals,
                ..
            } => {
                if erase_originals {
                    for handle in entities {
                        self.remove_entity(handle);
                    }
                }
                self.doc
                    .block_records
                    .add(BlockRecord::new(name))
                    .map_err(|error| error.to_string())?;
            }
            _ => {}
        }
        Ok(Handle::new(self.undo.len() as u64 + 1))
    }

    fn create_xrecord(
        &mut self,
        dictionary_path: &[&str],
        name: &str,
        entries: Vec<XRecordEntry>,
    ) -> Result<Handle, String> {
        let key = record_key(dictionary_path, name);
        if self.records.contains_key(&key) {
            return Err("record exists".to_string());
        }
        self.records.insert(key, entries);
        Ok(Handle::new(1))
    }

    fn read_xrecord(
        &self,
        dictionary_path: &[&str],
        name: &str,
    ) -> Result<Vec<XRecordEntry>, String> {
        self.records
            .get(&record_key(dictionary_path, name))
            .cloned()
            .ok_or_else(|| "record missing".to_string())
    }

    fn update_xrecord(
        &mut self,
        dictionary_path: &[&str],
        name: &str,
        entries: Vec<XRecordEntry>,
    ) -> Result<Handle, String> {
        let key = record_key(dictionary_path, name);
        match self.records.entry(key) {
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                entry.insert(entries);
                Ok(Handle::new(1))
            }
            std::collections::hash_map::Entry::Vacant(_) => Err("record missing".to_string()),
        }
    }

    fn show_dialog(&mut self, _dialog: ocs_plugin_api::dialog::DialogDef) -> DialogResponse {
        // Match the real OCS host: open the dialog but return Cancelled at once.
        self.dialog_calls += 1;
        self.dialogs
            .pop_front()
            .unwrap_or(DialogResponse::Cancelled)
    }
}

fn record_key(path: &[&str], name: &str) -> String {
    format!("{}/{}", path.join("/"), name)
}

struct EmptyReader;

impl DocumentReader for EmptyReader {
    fn entity_count(&self) -> usize {
        0
    }

    fn for_each_entity(&self, _f: &mut dyn FnMut(ReaderEntity<'_>)) {}

    fn layer_name(&self, _handle: Handle) -> Option<&str> {
        None
    }

    fn app_id_name(&self, _handle: Handle) -> Option<&str> {
        None
    }
}

/// Draw a pipe run like a user: the first point, then every further point commits its
/// segment at once (`SPRI_PIPE_SEGMENT`) and the command continues; Enter ends it.
fn draw_pipe_run(host: &mut MockHost, points: &[[f64; 3]]) {
    let mut command = host.take_interactive();
    for (index, point) in points.iter().enumerate() {
        match command.on_point(*point) {
            CommandStep::NeedPoint if index == 0 => {}
            CommandStep::Dispatch(script) if index > 0 => {
                assert!(dispatch(host, &script), "{script}");
                command = host.take_interactive();
            }
            other => panic!("point {index}: unexpected {other:?}"),
        }
    }
    assert!(matches!(command.on_enter(), CommandStep::Done));
}

/// Drive a single-point symbol command to its dispatch string.
fn point(host: &mut MockHost, pick: [f64; 3]) -> String {
    let mut command = host.take_interactive();
    match command.on_point(pick) {
        CommandStep::Dispatch(script) => script,
        other => panic!("expected Dispatch, got {other:?}"),
    }
}

/// Drive a selection command to its dispatch string.
fn select(host: &mut MockHost, handles: Vec<Handle>) -> String {
    let mut command = host.take_interactive();
    assert!(command.is_selection_gathering());
    assert!(matches!(
        command.on_selection_complete(handles),
        CommandStep::NeedPoint
    ));
    match command.on_enter() {
        CommandStep::Dispatch(script) => script,
        other => panic!("expected Dispatch, got {other:?}"),
    }
}

fn pipe_stamps(host: &MockHost) -> Vec<PipeStamp> {
    host.handles()
        .into_iter()
        .filter_map(|handle| match read_stamp(host, handle) {
            Ok(Some(EntityStamp::Pipe(stamp))) => Some(stamp),
            _ => None,
        })
        .collect()
}

fn emitter_stamps(host: &MockHost) -> Vec<crate::persist::EmitterStamp> {
    host.handles()
        .into_iter()
        .filter_map(|handle| match read_stamp(host, handle) {
            Ok(Some(EntityStamp::Emitter(stamp))) => Some(stamp),
            _ => None,
        })
        .collect()
}

fn insert_handles(host: &MockHost, block: &str) -> Vec<Handle> {
    host.doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Insert(insert) if insert.block_name == block => {
                Some(entity.common().handle)
            }
            _ => None,
        })
        .collect()
}

fn add_line(host: &mut MockHost, start: [f64; 2], end: [f64; 2]) -> Handle {
    host.add_entity(EntityType::Line(Line::from_points(
        Vector3::new(start[0], start[1], 0.0),
        Vector3::new(end[0], end[1], 0.0),
    )))
}

fn add_polyline(host: &mut MockHost, points: &[[f64; 2]]) -> Handle {
    let polyline = LwPolyline::from_points(
        points
            .iter()
            .map(|point| Vector2::new(point[0], point[1]))
            .collect(),
    );
    host.add_entity(EntityType::LwPolyline(polyline))
}

#[test]
fn ribbon_group_lists_the_drawing_tools_with_svg_icons() {
    let group = ribbon_group().expect("draw ribbon group");
    assert_eq!(group.title, "Draw");
    let mut ids = Vec::new();
    for item in &group.tools {
        let (tool, large) = match item {
            RibbonItem::LargeTool(tool) => (tool, true),
            RibbonItem::LabeledTool(tool) => (tool, false),
            RibbonItem::Tool(tool) => (tool, false),
            _ => panic!("unexpected ribbon item"),
        };
        ids.push(tool.id);
        assert!(
            matches!(tool.icon, ocs_plugin_api::ribbon::IconKind::Svg(_)),
            "{} must use an embedded SVG icon",
            tool.id
        );
        assert_eq!(
            large,
            matches!(tool.id, "SPRI_PIPE" | "SPRI_SPRINKLER"),
            "only the main draw actions are large tools"
        );
    }
    for expected in [
        "SPRI_PIPE",
        "SPRI_CONVERT",
        "SPRI_EDIT",
        "SPRI_BRANCH",
        "SPRI_DISTRIBUTION",
        "SPRI_MAIN",
        "SPRI_SPRINKLER",
        "SPRI_SUPPLY",
        "SPRI_VALVE",
        "SPRI_DESIGNAREA",
    ] {
        assert!(ids.contains(&expected), "missing {expected}");
    }
    // Undo point is the `U` option of the pipe command.
    assert!(!ids.contains(&"SPRI_PIPE_UNDO"));
}

#[test]
fn pipe_command_creates_one_stamped_line_per_segment() {
    let mut host = MockHost::default();
    assert!(dispatch(&mut host, "SPRI_PIPE R 50 DIN"));
    draw_pipe_run(
        &mut host,
        &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 5.0, 0.0]],
    );

    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let stamps = pipe_stamps(&host);
    assert_eq!(stamps.len(), 2);
    for stamp in &stamps {
        assert_eq!(stamp.role, Some(PipeRole::Strangrohr));
        assert_eq!(stamp.nominal_dn_mm, Some(50));
        assert_eq!(stamp.series.as_deref(), Some("DIN"));
        assert!(stamp.run.is_some());
    }
    assert_ne!(stamps[0].id, stamps[1].id);
    // One undo step per segment, so Esc/Undo work segment by segment.
    assert_eq!(host.undo, vec!["SPRI: pipes".to_string(); 2]);
    assert!(host.doc.layers.contains("SPRI-PIPE-R"));
}

#[test]
fn pipe_command_cancel_with_one_point_writes_nothing() {
    let mut host = MockHost::default();
    assert!(dispatch(&mut host, "SPRI_PIPE V 80"));
    let mut command = host.take_interactive();
    assert!(matches!(
        command.on_point([1.0, 2.0, 0.0]),
        CommandStep::NeedPoint
    ));
    assert!(matches!(command.on_enter(), CommandStep::Done));
    assert!(pipe_stamps(&host).is_empty());
    assert!(host.undo.is_empty());
}

#[test]
fn every_pipe_role_uses_its_own_layer() {
    for (role, layer) in [
        (PipeRole::Strangrohr, "SPRI-PIPE-R"),
        (PipeRole::Verteilerleitung, "SPRI-PIPE-V"),
        (PipeRole::Hauptverteilerleitung, "SPRI-PIPE-H"),
        (PipeRole::FallSteigrohr, "SPRI-PIPE-F"),
        (PipeRole::Zuleitung, "SPRI-PIPE-Z"),
    ] {
        let mut host = MockHost::default();
        let params = PipeParams {
            role,
            dn_mm: 32,
            series: "DIN".to_string(),
            ..PipeParams::default()
        };
        apply_pipe_run(&mut host, &params, &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]).expect("pipe run");
        let stamped = pipe_stamps(&host);
        assert_eq!(stamped.len(), 1);
        let handle = host
            .handles()
            .into_iter()
            .find(|handle| matches!(read_stamp(&host, *handle), Ok(Some(EntityStamp::Pipe(_)))));
        let entity = host
            .doc
            .get_entity(handle.expect("stamped line"))
            .expect("entity");
        assert_eq!(entity.common().layer, layer);
    }
}

#[test]
fn convert_stamps_an_existing_line() {
    let mut host = MockHost::default();
    let handle = add_line(&mut host, [0.0, 0.0], [5.0, 0.0]);
    assert!(dispatch(&mut host, "SPRI_CONVERT R 40"));
    let script = select(&mut host, vec![handle]);
    assert!(dispatch(&mut host, &script));

    let stamps = pipe_stamps(&host);
    assert_eq!(stamps.len(), 1);
    assert_eq!(stamps[0].nominal_dn_mm, Some(40));
    assert_eq!(host.undo, vec!["SPRI: convert".to_string()]);
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
}

#[test]
fn convert_explodes_a_polyline_into_stamped_lines() {
    let mut host = MockHost::default();
    let handle = add_polyline(&mut host, &[[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]]);
    assert!(dispatch(&mut host, "SPRI_CONVERT R 25"));
    let script = select(&mut host, vec![handle]);
    assert!(dispatch(&mut host, &script));

    assert!(host.doc.get_entity(handle).is_none(), "polyline removed");
    let stamps = pipe_stamps(&host);
    assert_eq!(stamps.len(), 2);
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
}

#[test]
fn sprinkler_mid_pipe_splits_it_and_stamps_both_halves() {
    let mut host = MockHost::default();
    let params = PipeParams::default();
    apply_pipe_run(&mut host, &params, &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]]).expect("pipe run");
    let before = pipe_stamps(&host);
    assert_eq!(before.len(), 1);
    let old_id = before[0].id;

    let sprinkler = SprinklerParams::default();
    apply_sprinklers(&mut host, &sprinkler, &[[5.0, 0.0, 0.0]]).expect("sprinkler");

    let after = pipe_stamps(&host);
    assert_eq!(
        after.len(),
        2,
        "the original pipe is replaced by two halves"
    );
    for stamp in &after {
        assert_ne!(stamp.id, old_id);
        assert_eq!(stamp.role, Some(PipeRole::Strangrohr));
    }
    let emitters = emitter_stamps(&host);
    assert_eq!(emitters.len(), 1);
    assert_eq!(emitters[0].k_factor_lpm_bar_n, Some(80.0));
    assert_eq!(emitters[0].min_pressure_bar, Some(0.5));
    assert_eq!(emitters[0].active, Some(true));
    assert_eq!(
        emitters[0].extra.get("type").map(String::as_str),
        Some("pendant")
    );
    assert_eq!(emitters[0].extra.get("n").map(String::as_str), Some("0.5"));
    assert_eq!(
        insert_handles(&host, "SPRI_SYM_NFPA_SPRINKLER_PENDENT").len(),
        1
    );
    assert!(host.undo.iter().any(|label| label == "SPRI: sprinkler"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
}

#[test]
fn sprinkler_at_a_pipe_end_does_not_split() {
    let mut host = MockHost::default();
    apply_pipe_run(
        &mut host,
        &PipeParams::default(),
        &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
    )
    .expect("pipe run");
    apply_sprinklers(&mut host, &SprinklerParams::default(), &[[10.0, 0.0, 0.0]])
        .expect("sprinkler");
    assert_eq!(pipe_stamps(&host).len(), 1);
    assert_eq!(emitter_stamps(&host).len(), 1);
}

#[test]
fn sprinkler_drop_and_rise_draw_an_f_pipe_and_move_the_head() {
    for (drop_m, expected_z) in [(-0.5, -0.5), (0.5, 0.5)] {
        let mut host = MockHost::default();
        apply_pipe_run(
            &mut host,
            &PipeParams::default(),
            &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
        )
        .expect("pipe run");
        let params = SprinklerParams {
            drop_m,
            drop_dn_mm: 25,
            ..SprinklerParams::default()
        };
        apply_sprinklers(&mut host, &params, &[[5.0, 0.0, 0.0]]).expect("sprinkler");

        // The branch is split into two halves plus one vertical role-F drop/rise.
        let stamps = pipe_stamps(&host);
        assert_eq!(stamps.len(), 3, "drop {drop_m}: two halves and an F pipe");
        let mut falls = Vec::new();
        for handle in host.handles() {
            let Ok(Some(EntityStamp::Pipe(stamp))) = read_stamp(&host, handle) else {
                continue;
            };
            if stamp.role != Some(PipeRole::FallSteigrohr) {
                continue;
            }
            assert_eq!(stamp.nominal_dn_mm, Some(25));
            let Some(EntityType::Line(line)) = host.doc.get_entity(handle) else {
                panic!("the F pipe must be a LINE");
            };
            let dz = line.end.z - line.start.z;
            assert!((dz.abs() - 0.5).abs() < 1e-9, "drop {drop_m}: dz {dz}");
            assert!(
                (line.start.x - 5.0).abs() < 1e-9 && (line.start.y).abs() < 1e-9,
                "the F pipe starts at the branch point"
            );
            assert!(
                (line.end.z - expected_z).abs() < 1e-9,
                "drop {drop_m}: head z {} != {expected_z}",
                line.end.z
            );
            falls.push(handle);
        }
        assert_eq!(falls.len(), 1, "drop {drop_m}: exactly one F pipe");

        // The head insert sits at the far end of the F pipe, not on the branch.
        let inserts = insert_handles(&host, "SPRI_SYM_NFPA_SPRINKLER_PENDENT");
        assert_eq!(inserts.len(), 1);
        let Some(EntityType::Insert(insert)) = host.doc.get_entity(inserts[0]) else {
            panic!("expected the sprinkler insert");
        };
        assert!((insert.insert_point.x - 5.0).abs() < 1e-9);
        assert!(
            (insert.insert_point.z - expected_z).abs() < 1e-9,
            "drop {drop_m}: insert z {} != {expected_z}",
            insert.insert_point.z
        );
        assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    }
}

/// Save a minimal project so placement can read its standard.
fn set_project_standard(host: &mut MockHost, standard: &str) {
    let mut project = spri_model::Project::new();
    project.header.standard = standard.to_string();
    crate::persist::save_project(host, &project).expect("save project record");
}

#[test]
fn sprinkler_block_follows_the_project_standard() {
    let mut vds = MockHost::default();
    set_project_standard(&mut vds, "VdS CEA 4001");
    apply_sprinklers(&mut vds, &SprinklerParams::default(), &[[1.0, 2.0, 0.0]]).expect("sprinkler");
    assert_eq!(
        insert_handles(&vds, "SPRI_SYM_VDS_SPRINKLER_PENDENT").len(),
        1
    );
    assert!(insert_handles(&vds, "SPRI_SYM_NFPA_SPRINKLER_PENDENT").is_empty());

    let mut nfpa = MockHost::default();
    set_project_standard(&mut nfpa, "NFPA 13");
    apply_sprinklers(&mut nfpa, &SprinklerParams::default(), &[[1.0, 2.0, 0.0]])
        .expect("sprinkler");
    assert_eq!(
        insert_handles(&nfpa, "SPRI_SYM_NFPA_SPRINKLER_PENDENT").len(),
        1
    );
    assert!(insert_handles(&nfpa, "SPRI_SYM_VDS_SPRINKLER_PENDENT").is_empty());
}

#[test]
fn sprinkler_type_selects_the_symbol_role() {
    let mut host = MockHost::default();
    set_project_standard(&mut host, "VdS CEA 4001");
    let upright = SprinklerParams {
        type_name: "upright".to_string(),
        ..SprinklerParams::default()
    };
    apply_sprinklers(&mut host, &upright, &[[1.0, 2.0, 0.0]]).expect("upright");
    let sidewall = SprinklerParams {
        type_name: "sidewall".to_string(),
        ..SprinklerParams::default()
    };
    apply_sprinklers(&mut host, &sidewall, &[[3.0, 2.0, 0.0]]).expect("sidewall");
    assert_eq!(
        insert_handles(&host, "SPRI_SYM_VDS_SPRINKLER_UPRIGHT").len(),
        1
    );
    // The standard library has its own sidewall drawing (half circle on the axis).
    assert_eq!(
        insert_handles(&host, "SPRI_SYM_VDS_SPRINKLER_SIDEWALL").len(),
        1
    );
}

#[test]
fn sprinkler_insert_rotation_follows_a_thirty_degree_pipe() {
    let mut host = MockHost::default();
    let angle = std::f64::consts::PI / 6.0;
    let end = [10.0 * angle.cos(), 10.0 * angle.sin(), 0.0];
    apply_pipe_run(&mut host, &PipeParams::default(), &[[0.0, 0.0, 0.0], end]).expect("pipe run");
    let middle = [end[0] / 2.0, end[1] / 2.0, 0.0];
    apply_sprinklers(&mut host, &SprinklerParams::default(), &[middle]).expect("sprinkler");

    let handles = insert_handles(&host, "SPRI_SYM_NFPA_SPRINKLER_PENDENT");
    assert_eq!(handles.len(), 1);
    let entity = host.doc.get_entity(handles[0]).expect("insert");
    let EntityType::Insert(insert) = entity else {
        panic!("expected an insert");
    };
    assert!(
        (insert.rotation - angle).abs() < 1e-9,
        "rotation {} != {angle}",
        insert.rotation
    );
}

#[test]
fn valve_mid_pipe_splits_it_so_the_valve_sits_inline() {
    // The calculation prices a valve inline on a node between exactly two
    // pipes, so placing one mid-pipe must split the pipe.
    let mut host = MockHost::default();
    apply_pipe_run(
        &mut host,
        &PipeParams::default(),
        &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
    )
    .expect("pipe run");
    apply_valve(&mut host, ValveKind::WetAlarm, [4.0, 0.0, 0.0]).expect("valve");
    assert_eq!(
        pipe_stamps(&host).len(),
        2,
        "the pipe is split at the valve"
    );
    // The per-DN body block of the default DN 50 pipe.
    let valves = insert_handles(&host, "SPRI_SYM_NFPA_WET_ALARM_VALVE_DN50_B2");
    assert_eq!(valves.len(), 1);
    match host.document().get_entity(valves[0]) {
        Some(EntityType::Insert(insert)) => {
            assert!((insert.insert_point.x - 4.0).abs() < 1e-9);
            assert!(insert.insert_point.y.abs() < 1e-9);
        }
        other => panic!("expected the valve insert, got {other:?}"),
    }
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
}

#[test]
fn supply_and_valve_commands_insert_stamped_symbols() {
    let mut host = MockHost::default();
    assert!(dispatch(&mut host, "SPRI_SUPPLY 4.5"));
    let script = point(&mut host, [1.0, 2.0, 0.0]);
    assert!(dispatch(&mut host, &script));

    assert!(dispatch(&mut host, "SPRI_VALVE wet"));
    let script = point(&mut host, [3.0, 4.0, 0.0]);
    assert!(dispatch(&mut host, &script));

    let supply_handles = insert_handles(&host, "SPRI_SYM_NFPA_SUPPLY");
    assert_eq!(supply_handles.len(), 1);
    match read_stamp(&host, supply_handles[0]) {
        Ok(Some(EntityStamp::Supply(stamp))) => {
            assert_eq!(stamp.kind, Some(SupplyKindToken::Fixed));
            assert_eq!(
                stamp
                    .extra
                    .get("p")
                    .and_then(|value| value.parse::<f64>().ok()),
                Some(4.5)
            );
        }
        other => panic!("expected a supply stamp, got {other:?}"),
    }

    let valve_handles = insert_handles(&host, "SPRI_SYM_NFPA_WET_ALARM_VALVE");
    assert_eq!(valve_handles.len(), 1);
    match read_stamp(&host, valve_handles[0]) {
        Ok(Some(EntityStamp::Valve(stamp))) => {
            assert_eq!(stamp.kind, Some(ValveKind::WetAlarm));
        }
        other => panic!("expected a valve stamp, got {other:?}"),
    }
    assert!(host.undo.iter().any(|label| label == "SPRI: water supply"));
    assert!(host.undo.iter().any(|label| label == "SPRI: valve"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
}

#[test]
fn design_area_writes_the_project_record_and_stamps_the_boundary() {
    let mut host = MockHost::default();
    let sprinklers = SprinklerParams::default();
    apply_sprinklers(&mut host, &sprinklers, &[[0.0, 0.0, 0.0], [3.0, 0.0, 0.0]])
        .expect("sprinklers");
    let emitter_handles = insert_handles(&host, "SPRI_SYM_NFPA_SPRINKLER_PENDENT");
    assert_eq!(emitter_handles.len(), 2);
    let boundary = add_polyline(
        &mut host,
        &[[-1.0, -1.0], [4.0, -1.0], [4.0, 1.0], [-1.0, 1.0]],
    );

    let mut handles = emitter_handles.clone();
    handles.push(boundary);
    let id = apply_design_area(&mut host, "1", &handles).expect("design area");

    let project = load_project(&host)
        .expect("project read")
        .expect("project record");
    assert_eq!(project.design_areas.len(), 1);
    let area = &project.design_areas[0];
    assert_eq!(area.id, id);
    assert_eq!(area.number, "1");
    assert_eq!(area.members.len(), 2);
    assert_eq!(area.sprinkler_count, 2);

    for handle in &emitter_handles {
        match read_stamp(&host, *handle) {
            Ok(Some(EntityStamp::Emitter(stamp))) => {
                assert_eq!(stamp.design_area_number.as_deref(), Some("1"));
            }
            other => panic!("expected emitter stamp, got {other:?}"),
        }
    }
    match read_stamp(&host, boundary) {
        Ok(Some(EntityStamp::Area(AreaStamp {
            id: area_id,
            number,
            ..
        }))) => {
            assert_eq!(area_id, id);
            assert_eq!(number.as_deref(), Some("1"));
        }
        other => panic!("expected area stamp, got {other:?}"),
    }
    let entity = host.doc.get_entity(boundary).expect("boundary");
    assert_eq!(entity.common().layer, "SPRI-AREA");
    assert!(host.undo.iter().any(|label| label == "SPRI: design area"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
}

#[test]
fn design_area_without_sprinklers_is_refused() {
    let mut host = MockHost::default();
    let boundary = add_polyline(&mut host, &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]);
    let error = apply_design_area(&mut host, "1", &[boundary]).expect_err("must refuse");
    assert!(matches!(error, DrawError::NoSprinklers));
    assert!(load_project(&host).expect("read").is_none());
}

#[test]
fn malformed_apply_commands_report_an_error() {
    let mut host = MockHost::default();
    assert!(dispatch(&mut host, "SPRI_PIPE_APPLY R"));
    assert!(!host.errors.is_empty());
}

#[test]
fn dialog_defaults_come_from_the_settings() {
    let mut host = MockHost::default();
    assert!(dispatch(&mut host, "SPRI_PIPE"));
    assert_eq!(host.dialog_calls, 0, "show_dialog must never be used");
    let mut command = host.take_interactive();
    let dialog = command
        .modal_dialog()
        .expect("SPRI_PIPE must own a modal dialog");
    assert!(!dialog.rows.is_empty());
    let submitted = DialogResponse::Submitted(HashMap::from([
        (
            "role".to_string(),
            DialogValue::Choice {
                index: 4,
                text: "Zuleitung (supply pipe)".to_string(),
            },
        ),
        ("dn".to_string(), DialogValue::Number(100.0)),
        (
            "series".to_string(),
            DialogValue::Text("AQUA-01".to_string()),
        ),
    ]));
    assert!(matches!(
        command.on_dialog_response(submitted),
        CommandStep::NeedPoint
    ));
    assert!(command.modal_dialog().is_none(), "dialog must not reopen");
    assert!(matches!(
        command.on_point([0.0, 0.0, 0.0]),
        CommandStep::NeedPoint
    ));
    let script = match command.on_point([2.0, 0.0, 0.0]) {
        CommandStep::Dispatch(script) => script,
        other => panic!("expected the segment dispatch, got {other:?}"),
    };
    assert!(dispatch(&mut host, &script));
    let stamps = pipe_stamps(&host);
    assert_eq!(stamps.len(), 1);
    assert_eq!(stamps[0].role, Some(PipeRole::Zuleitung));
    assert_eq!(stamps[0].nominal_dn_mm, Some(100));
    assert_eq!(stamps[0].series.as_deref(), Some("AQUA-01"));
}

/// The real OCS `show_dialog` returns `Cancelled` at once and delivers no
/// values. Every settings command must instead own a modal dialog and enter its
/// picking phase after `on_dialog_response(Submitted)`.
#[test]
fn every_command_reaches_point_picking_after_a_submitted_dialog() {
    for command in [
        "SPRI_PIPE",
        "SPRI_BRANCH",
        "SPRI_CONVERT",
        "SPRI_SPRINKLER",
        "SPRI_SUPPLY",
        "SPRI_VALVE",
    ] {
        let mut host = MockHost::default();
        assert!(dispatch(&mut host, command));
        assert_eq!(
            host.dialog_calls, 0,
            "{command} called the non-blocking show_dialog"
        );
        let mut interactive = host.take_interactive();
        let dialog = interactive
            .modal_dialog()
            .unwrap_or_else(|| panic!("{command} must own a modal dialog"));
        assert!(!dialog.rows.is_empty(), "{command}: empty dialog");
        let step = interactive.on_dialog_response(DialogResponse::Submitted(HashMap::new()));
        assert!(
            matches!(step, CommandStep::NeedPoint),
            "{command} did not start picking: {step:?}"
        );
        assert!(
            interactive.modal_dialog().is_none(),
            "{command} re-opened its dialog"
        );
        assert_eq!(host.dialog_calls, 0);
    }
}

#[test]
fn edit_changes_dn_and_c_of_selected_pipes() {
    let mut host = MockHost::default();
    apply_pipe_run(
        &mut host,
        &PipeParams::default(),
        &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 5.0, 0.0]],
    )
    .expect("pipe run");
    let handles: Vec<Handle> = host
        .handles()
        .into_iter()
        .filter(|handle| matches!(read_stamp(&host, *handle), Ok(Some(EntityStamp::Pipe(_)))))
        .collect();
    assert_eq!(handles.len(), 2);
    host.set_selection(&handles).expect("selection");

    assert!(dispatch(&mut host, "SPRI_EDIT"));
    let mut command = host.take_interactive();
    let dialog = command.modal_dialog().expect("pipe edit dialog");
    assert!(
        dialog.title.contains("2 elements"),
        "title: {}",
        dialog.title
    );
    let submitted = DialogResponse::Submitted(HashMap::from([
        (
            "role".to_string(),
            DialogValue::Choice {
                index: 0,
                text: "Strangrohr (branch line)".to_string(),
            },
        ),
        ("dn".to_string(), DialogValue::Number(80.0)),
        ("series".to_string(), DialogValue::Text("DIN".to_string())),
        ("c".to_string(), DialogValue::Number(130.0)),
    ]));
    match command.on_dialog_response(submitted) {
        CommandStep::Dispatch(script) => assert_eq!(script, "SPRI_EDIT_APPLY"),
        other => panic!("expected Dispatch, got {other:?}"),
    }
    assert!(dispatch(&mut host, "SPRI_EDIT_APPLY"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    let stamps = pipe_stamps(&host);
    assert_eq!(stamps.len(), 2);
    for stamp in stamps {
        assert_eq!(stamp.nominal_dn_mm, Some(80));
        assert_eq!(
            stamp
                .extra
                .get("c")
                .and_then(|value| value.parse::<f64>().ok()),
            Some(130.0)
        );
    }
    assert!(host.undo.iter().any(|label| label == "SPRI: edit"));
}

#[test]
fn edit_material_project_default_writes_an_explicit_zero_c() {
    let mut host = MockHost::default();
    let params = PipeParams {
        c_factor: Some(130.0),
        ..PipeParams::default()
    };
    apply_pipe_run(&mut host, &params, &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]]).expect("pipe run");
    let handle = host.handles()[0];
    host.set_selection(&[handle]).expect("selection");

    // "Project default" (index 0) clears the stored C with an explicit 0.
    assert!(dispatch(&mut host, "SPRI_EDIT"));
    let mut command = host.take_interactive();
    let dialog = command.modal_dialog().expect("pipe edit dialog");
    let mut values = crate::setup::default_values(&dialog);
    values.insert(
        "hwmat".to_string(),
        DialogValue::Choice {
            index: 0,
            text: String::new(),
        },
    );
    assert!(matches!(
        command.on_dialog_response(DialogResponse::Submitted(values)),
        CommandStep::Dispatch(_)
    ));
    assert!(dispatch(&mut host, "SPRI_EDIT_APPLY"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let stamp = pipe_stamps(&host).pop().expect("pipe stamp");
    assert_eq!(
        stamp
            .extra
            .get("c")
            .and_then(|value| value.parse::<f64>().ok()),
        Some(0.0),
        "the edit dialog writes 0 for the project default (explicit clear)"
    );

    // A preset material (steel = 120) writes its C again.
    assert!(dispatch(&mut host, "SPRI_EDIT"));
    let mut command = host.take_interactive();
    let dialog = command.modal_dialog().expect("pipe edit dialog");
    let mut values = crate::setup::default_values(&dialog);
    values.insert(
        "hwmat".to_string(),
        DialogValue::Choice {
            index: 1,
            text: String::new(),
        },
    );
    assert!(matches!(
        command.on_dialog_response(DialogResponse::Submitted(values)),
        CommandStep::Dispatch(_)
    ));
    assert!(dispatch(&mut host, "SPRI_EDIT_APPLY"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let stamp = pipe_stamps(&host).pop().expect("pipe stamp");
    assert_eq!(
        stamp
            .extra
            .get("c")
            .and_then(|value| value.parse::<f64>().ok()),
        Some(120.0)
    );
}

#[test]
fn edit_with_empty_selection_asks_for_a_selection_then_continues() {
    let mut host = MockHost::default();
    apply_pipe_run(
        &mut host,
        &PipeParams::default(),
        &[[0.0, 0.0, 0.0], [5.0, 0.0, 0.0]],
    )
    .expect("pipe run");
    let handles: Vec<Handle> = host.handles();

    assert!(dispatch(&mut host, "SPRI_EDIT"));
    let mut select = host.take_interactive();
    assert!(select.is_selection_gathering());
    assert!(matches!(
        select.on_selection_complete(handles),
        CommandStep::NeedPoint
    ));
    let script = match select.on_enter() {
        CommandStep::Dispatch(script) => script,
        other => panic!("expected Dispatch, got {other:?}"),
    };
    assert!(crate::command_line::decode(&script).starts_with("SPRI_EDIT_SELECT "));
    assert!(dispatch(&mut host, &script));
    let command = host.take_interactive();
    assert!(command.modal_dialog().is_some(), "edit dialog must follow");
}

#[test]
fn edit_sprinkler_type_swaps_the_insert_block() {
    let mut host = MockHost::default();
    set_project_standard(&mut host, "NFPA 13");
    apply_sprinklers(&mut host, &SprinklerParams::default(), &[[1.0, 2.0, 0.0]])
        .expect("sprinkler");
    let handle = insert_handles(&host, "SPRI_SYM_NFPA_SPRINKLER_PENDENT")[0];
    host.set_selection(&[handle]).expect("selection");

    assert!(dispatch(&mut host, "SPRI_EDIT"));
    let mut command = host.take_interactive();
    assert!(command.modal_dialog().is_some());
    let submitted = DialogResponse::Submitted(HashMap::from([
        ("k".to_string(), DialogValue::Number(80.0)),
        ("pmin".to_string(), DialogValue::Number(0.5)),
        (
            "type".to_string(),
            DialogValue::Choice {
                index: 0,
                text: "upright".to_string(),
            },
        ),
        ("active".to_string(), DialogValue::Bool(true)),
    ]));
    match command.on_dialog_response(submitted) {
        CommandStep::Dispatch(script) => assert_eq!(script, "SPRI_EDIT_APPLY"),
        other => panic!("expected Dispatch, got {other:?}"),
    }
    assert!(dispatch(&mut host, "SPRI_EDIT_APPLY"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert_eq!(
        insert_handles(&host, "SPRI_SYM_NFPA_SPRINKLER_UPRIGHT").len(),
        1
    );
    assert!(insert_handles(&host, "SPRI_SYM_NFPA_SPRINKLER_PENDENT").is_empty());
}

#[test]
fn editing_several_sprinklers_transfers_only_the_changed_field() {
    let mut host = MockHost::default();
    let k80 = SprinklerParams::default();
    let k115 = SprinklerParams {
        k_factor_lpm_bar_n: 115.0,
        ..SprinklerParams::default()
    };
    apply_sprinklers(&mut host, &k80, &[[1.0, 2.0, 0.0]]).expect("k80");
    apply_sprinklers(&mut host, &k115, &[[5.0, 2.0, 0.0]]).expect("k115");
    let handles: Vec<Handle> = host
        .handles()
        .into_iter()
        .filter(|handle| {
            matches!(
                read_stamp(&host, *handle),
                Ok(Some(EntityStamp::Emitter(_)))
            )
        })
        .collect();
    assert_eq!(handles.len(), 2);
    host.set_selection(&handles).expect("selection");

    assert!(dispatch(&mut host, "SPRI_EDIT"));
    let mut command = host.take_interactive();
    let dialog = command.modal_dialog().expect("dialog");
    // Submit the dialog as shown, with only the minimum pressure changed.
    let mut values = crate::setup::default_values(&dialog);
    values.insert("pmin".to_string(), DialogValue::Number(1.2));
    match command.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::Dispatch(script) => assert_eq!(script, "SPRI_EDIT_APPLY"),
        other => panic!("expected Dispatch, got {other:?}"),
    }
    assert!(dispatch(&mut host, "SPRI_EDIT_APPLY"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let mut ks: Vec<f64> = handles
        .iter()
        .map(|handle| match read_stamp(&host, *handle) {
            Ok(Some(EntityStamp::Emitter(stamp))) => {
                assert_eq!(
                    stamp.min_pressure_bar,
                    Some(1.2),
                    "the changed field is transferred"
                );
                stamp.k_factor_lpm_bar_n.expect("k")
            }
            other => panic!("{other:?}"),
        })
        .collect();
    ks.sort_by(f64::total_cmp);
    assert_eq!(ks, [80.0, 115.0], "each sprinkler keeps its own K factor");
}

#[test]
fn editing_several_pipes_changes_the_role_and_keeps_each_size() {
    let mut host = MockHost::default();
    for (dn, y) in [(50, 0.0), (80, 5.0)] {
        let params = PipeParams {
            dn_mm: dn,
            ..PipeParams::default()
        };
        apply_pipe_run(&mut host, &params, &[[0.0, y, 0.0], [5.0, y, 0.0]]).expect("pipe");
    }
    let handles: Vec<Handle> = host
        .handles()
        .into_iter()
        .filter(|handle| matches!(read_stamp(&host, *handle), Ok(Some(EntityStamp::Pipe(_)))))
        .collect();
    assert_eq!(handles.len(), 2);
    host.set_selection(&handles).expect("selection");
    assert!(dispatch(&mut host, "SPRI_EDIT"));
    let mut command = host.take_interactive();
    let dialog = command.modal_dialog().expect("dialog");
    let mut values = crate::setup::default_values(&dialog);
    let Some(DialogValue::Choice { index, .. }) = values.get("role").cloned() else {
        panic!("role choice");
    };
    values.insert(
        "role".to_string(),
        DialogValue::Choice {
            index: (index + 1) % 5,
            text: String::new(),
        },
    );
    assert!(matches!(
        command.on_dialog_response(DialogResponse::Submitted(values)),
        CommandStep::Dispatch(_)
    ));
    assert!(dispatch(&mut host, "SPRI_EDIT_APPLY"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let mut sizes = Vec::new();
    for handle in &handles {
        match read_stamp(&host, *handle) {
            Ok(Some(EntityStamp::Pipe(stamp))) => {
                assert_ne!(stamp.role, Some(PipeRole::Strangrohr), "role changed");
                sizes.push(stamp.nominal_dn_mm.expect("dn"));
            }
            other => panic!("{other:?}"),
        }
    }
    sizes.sort_unstable();
    assert_eq!(sizes, [50, 80], "each pipe keeps its DN");
}

#[test]
fn pipe_dialog_offers_the_standards_size_variants() {
    let dialog = super::pipes::pipe_dialog(&PipeParams::default());
    let options = dialog
        .rows
        .iter()
        .flat_map(|row| row.controls.iter())
        .find_map(|control| match control {
            DialogControl::Choice { id, options, .. } if id == "series" => Some(options.clone()),
            _ => None,
        })
        .expect("variant choice");
    assert!(
        options.iter().any(|label| label.contains("EN 10255")),
        "{options:?}"
    );
    assert!(
        options.iter().any(|label| label.contains("EN 10217")),
        "{options:?}"
    );

    let mut values = HashMap::new();
    values.insert(
        "series".to_string(),
        DialogValue::Choice {
            index: 1,
            text: String::new(),
        },
    );
    let params = super::pipes::pipe_params_from_values(&values, &PipeParams::default());
    assert_eq!(params.series, "en10217");
}

#[test]
fn supply_dialog_shows_only_the_chosen_kinds_fields() {
    fn ids(dialog: &DialogDef) -> Vec<String> {
        dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .filter_map(|control| match control {
                DialogControl::Number { id, .. }
                | DialogControl::Choice { id, .. }
                | DialogControl::Table { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    let fixed = supply::supply_dialog(&SupplyParams::Fixed { pressure_bar: 4.0 }, &[], "", None);
    let fixed_ids = ids(&fixed);
    assert!(fixed_ids.contains(&"kind".to_string()));
    assert!(fixed_ids.contains(&"pressure".to_string()));
    for absent in ["ps", "pr", "qr", "dz", "tank_level", "pump", "points"] {
        assert!(
            !fixed_ids.contains(&absent.to_string()),
            "{absent} in fixed"
        );
    }

    let main = SupplyParams::MainTest {
        static_bar: 6.0,
        residual_bar: 4.0,
        test_flow_lpm: 1000.0,
        elevation_m: 0.0,
    };
    let main_ids = ids(&supply::supply_dialog(&main, &[], "", None));
    for present in ["ps", "pr", "qr", "dz"] {
        assert!(main_ids.contains(&present.to_string()), "{present} missing");
    }
    for absent in ["pressure", "tank_level", "pump", "points"] {
        assert!(!main_ids.contains(&absent.to_string()), "{absent} in main");
    }

    let tank = SupplyParams::Tank { level_m: 3.0 };
    let tank_ids = ids(&supply::supply_dialog(&tank, &[], "", None));
    assert!(tank_ids.contains(&"tank_level".to_string()));
    assert!(!tank_ids.contains(&"pressure".to_string()));
    assert!(!tank_ids.contains(&"pump".to_string()));

    // A catalog pump shows its curve read-only; the manual table is only for
    // the "manual curve" choice.
    let pump = SupplyParams::Pump {
        pump_id: "12".to_string(),
        pump_name: "Demo".to_string(),
        suction_bar: 0.0,
        tank_level_m: None,
        curve_lpm_bar: vec![(0.0, 4.0), (500.0, 3.0), (1000.0, 1.0)],
    };
    let catalog = supply::PumpChoice {
        id: "12".to_string(),
        name: "Demo".to_string(),
        group: "G".to_string(),
        points_lpm_bar: vec![(0.0, 5.0), (500.0, 4.0), (1000.0, 2.0)],
    };
    let catalog_dialog = supply::supply_dialog(&pump, &[catalog], "", None);
    assert!(!ids(&catalog_dialog).contains(&"points".to_string()));
    assert!(catalog_dialog.rows.iter().any(|row| {
        row.controls.iter().any(
        |control| matches!(control, DialogControl::InfoText { text, .. } if text.contains("Demo"))
    )
    }));
}

#[test]
fn supply_dialog_supports_main_test_and_pump_kinds() {
    let main = SupplyParams::MainTest {
        static_bar: 6.0,
        residual_bar: 4.0,
        test_flow_lpm: 1000.0,
        elevation_m: 0.0,
    };
    let dialog = supply::supply_dialog(&main, &[], "", None);
    assert!(dialog
        .rows
        .iter()
        .any(|row| row.controls.iter().any(|control| {
            // fixed / main test / pump / tank
            matches!(control, DialogControl::Choice { options, .. } if options.len() == 4)
        })));
    let pump = SupplyParams::Pump {
        pump_id: "12".to_string(),
        pump_name: "Demo".to_string(),
        suction_bar: 0.0,
        tank_level_m: None,
        curve_lpm_bar: vec![(0.0, 4.0), (500.0, 3.0), (1000.0, 1.0)],
    };
    let dialog = supply::supply_dialog(&pump, &[], "", None);
    assert!(dialog.rows.iter().any(|row| row
        .controls
        .iter()
        .any(|c| matches!(c, DialogControl::Table { .. }))));
}

#[test]
fn main_test_supply_stamp_rebuilds_curve_and_label() {
    let params = SupplyParams::MainTest {
        static_bar: 6.0,
        residual_bar: 4.0,
        test_flow_lpm: 1000.0,
        elevation_m: 0.0,
    };
    let stamp = SupplyStamp {
        id: spri_model::SupplyId::new(),
        kind: Some(params.kind_token()),
        extra: params.to_extra(),
    };
    assert_eq!(SupplyParams::from_stamp(&stamp), Some(params.clone()));
    let kind = supply::supply_kind_from_stamp(&stamp).expect("curve kind");
    match kind {
        spri_model::SupplyKind::Curve(points) => {
            assert_eq!(points.len(), supply::MAIN_TEST_CURVE_POINTS);
            let at_qr = points
                .iter()
                .find(|point| (point.flow.l_min() - 1000.0).abs() < 1e-9)
                .expect("Qr point");
            assert!((at_qr.pressure.bar() - 4.0).abs() < 1e-12);
        }
        other => panic!("expected curve, got {other:?}"),
    }
    assert!(supply::supply_label_from_stamp(&stamp)
        .expect("label")
        .contains("Flow test"));
}

#[test]
fn escape_keeps_the_drawn_segments_and_undo_steps_back_one_point() {
    let mut host = MockHost::default();
    assert!(dispatch(&mut host, "SPRI_PIPE R 50 DIN"));
    let mut command = host.take_interactive();
    let _ = command.on_point([0.0, 0.0, 0.0]);
    for point in [[5.0, 0.0, 0.0], [5.0, 5.0, 0.0]] {
        let CommandStep::Dispatch(script) = command.on_point(point) else {
            panic!("segment");
        };
        assert!(dispatch(&mut host, &script));
        command = host.take_interactive();
    }
    assert_eq!(pipe_stamps(&host).len(), 2, "drawn while picking");
    // Undo the last point: the second segment goes, drawing continues from (5,0).
    drop(command);
    assert!(dispatch(&mut host, "SPRI_PIPE_UNDO"));
    assert_eq!(pipe_stamps(&host).len(), 1);
    let mut command = host.take_interactive();
    let CommandStep::Dispatch(script) = command.on_point([10.0, 0.0, 0.0]) else {
        panic!("continues from the kept point");
    };
    assert!(dispatch(&mut host, &script), "{script}");
    assert!(crate::command_line::decode(&script).contains("5.000000,0.000000,0.000000"));
    // Esc (the host drops the command): both segments stay.
    let _ = host.take_interactive();
    assert_eq!(pipe_stamps(&host).len(), 2);
}

#[test]
fn convert_uses_lines_selected_before_the_command() {
    let mut host = MockHost::default();
    let first = add_line(&mut host, [0.0, 0.0], [5.0, 0.0]);
    let second = add_line(&mut host, [5.0, 0.0], [5.0, 4.0]);
    host.selection = vec![first, second];
    assert!(dispatch(&mut host, "SPRI_CONVERT"));
    let mut command = host.take_interactive();
    assert!(
        command.modal_dialog().is_some(),
        "the pipe dialog comes first"
    );
    let script = match command.on_dialog_response(DialogResponse::Submitted(HashMap::new())) {
        CommandStep::Dispatch(script) => script,
        other => panic!("a preselection converts right after the dialog, got {other:?}"),
    };
    assert!(script.starts_with("SPRI_CONVERT_APPLY"), "{script}");
    assert!(dispatch(&mut host, &script));
    assert_eq!(pipe_stamps(&host).len(), 2);
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
}

#[test]
fn convert_with_arguments_and_a_preselection_converts_at_once() {
    let mut host = MockHost::default();
    let line = add_line(&mut host, [0.0, 0.0], [5.0, 0.0]);
    host.selection = vec![line];
    assert!(dispatch(&mut host, "SPRI_CONVERT R 32"));
    assert!(host.interactive.is_none(), "no picking needed");
    let stamps = pipe_stamps(&host);
    assert_eq!(stamps.len(), 1);
    assert_eq!(stamps[0].nominal_dn_mm, Some(32));
}

fn add_foreign_insert(host: &mut MockHost, block: &str, at: [f64; 3]) -> Handle {
    use ocs_plugin_api::host::acadrust::entities::Insert;
    host.add_entity(EntityType::Insert(Insert::new(
        block,
        Vector3::new(at[0], at[1], at[2]),
    )))
}

#[test]
fn blocks_to_sprinklers_converts_every_insert_of_the_picked_block() {
    let mut host = MockHost::default();
    let picked = add_foreign_insert(&mut host, "ARCH_SPK", [0.0, 0.0, 3.0]);
    let twin = add_foreign_insert(&mut host, "ARCH_SPK", [4.0, 0.0, 3.0]);
    let other = add_foreign_insert(&mut host, "CHAIR", [8.0, 0.0, 0.0]);
    host.selection = vec![picked];
    assert!(dispatch(&mut host, "SPRI_BLOCKS_TO_SPRINKLERS"));
    let mut command = host.take_interactive();
    assert!(command.modal_dialog().is_some());
    let values = HashMap::from([("blockconv_same_name".to_string(), DialogValue::Bool(true))]);
    let script = match command.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::Dispatch(script) => script,
        other => panic!("a preselection converts right after the dialog, got {other:?}"),
    };
    assert!(dispatch(&mut host, &script));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    assert_eq!(emitter_stamps(&host).len(), 2);
    assert!(host.doc.get_entity(picked).is_none(), "original erased");
    assert!(
        host.doc.get_entity(twin).is_none(),
        "same-name insert erased"
    );
    assert!(
        host.doc.get_entity(other).is_some(),
        "other blocks untouched"
    );
}

#[test]
fn blocks_to_sprinklers_converts_only_the_selection() {
    let mut host = MockHost::default();
    let picked = add_foreign_insert(&mut host, "ARCH_SPK", [0.0, 0.0, 3.0]);
    let twin = add_foreign_insert(&mut host, "ARCH_SPK", [4.0, 0.0, 3.0]);
    host.selection = vec![picked];
    assert!(dispatch(&mut host, "SPRI_BLOCKS_TO_SPRINKLERS"));
    let mut command = host.take_interactive();
    let values = HashMap::from([("blockconv_same_name".to_string(), DialogValue::Bool(false))]);
    let script = match command.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::Dispatch(script) => script,
        other => panic!("expected the conversion, got {other:?}"),
    };
    assert!(dispatch(&mut host, &script));
    assert_eq!(emitter_stamps(&host).len(), 1);
    assert!(host.doc.get_entity(picked).is_none());
    assert!(
        host.doc.get_entity(twin).is_some(),
        "an unselected insert stays"
    );
}

#[test]
fn blocks_to_sprinklers_can_keep_the_originals_and_pick_after_the_dialog() {
    let mut host = MockHost::default();
    let picked = add_foreign_insert(&mut host, "ARCH_SPK", [0.0, 0.0, 3.0]);
    let twin = add_foreign_insert(&mut host, "ARCH_SPK", [4.0, 0.0, 3.0]);
    assert!(dispatch(&mut host, "SPRI_BLOCKS_TO_SPRINKLERS"));
    let mut command = host.take_interactive();
    let values = HashMap::from([
        ("blockconv_same_name".to_string(), DialogValue::Bool(false)),
        ("blockconv_erase".to_string(), DialogValue::Bool(false)),
    ]);
    assert!(matches!(
        command.on_dialog_response(DialogResponse::Submitted(values)),
        CommandStep::NeedPoint
    ));
    host.interactive = Some(command);
    let script = select(&mut host, vec![picked]);
    assert!(dispatch(&mut host, &script));
    assert_eq!(emitter_stamps(&host).len(), 1);
    assert!(host.doc.get_entity(picked).is_some(), "original kept");
    assert!(host.doc.get_entity(twin).is_some());
}

/// A reopened drawing lost the reference-only mark of the colour overlay, so a click on a
/// pipe selected the overlay line on top of it: the edit must open for the pipe.
#[test]
fn edit_of_a_selected_result_overlay_edits_its_pipe() {
    use ocs_plugin_api::host::acadrust::types::Vector3;
    let mut host = MockHost::default();
    apply_pipe_run(
        &mut host,
        &PipeParams::default(),
        &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
    )
    .expect("pipe run");
    let pipe = host.handles()[0];
    assert!(matches!(
        read_stamp(&host, pipe),
        Ok(Some(EntityStamp::Pipe(_)))
    ));
    let overlay = host.add_entity(EntityType::Line(
        ocs_plugin_api::host::acadrust::entities::Line::from_points(
            Vector3::new(2.0, 0.0, 0.0),
            Vector3::new(6.0, 0.0, 0.0),
        ),
    ));
    crate::persist::write_stamp(
        &mut host,
        overlay,
        &EntityStamp::Result(crate::persist::ResultStamp {
            // A calculation segment's id, not the drawn pipe's.
            id: Some(uuid::Uuid::from_u128(7)),
            extra: Default::default(),
        }),
    )
    .expect("overlay stamp");
    host.set_selection(&[overlay]).expect("selection");

    assert!(dispatch(&mut host, "SPRI_EDIT"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let command = host.take_interactive();
    let dialog = command.modal_dialog().expect("pipe edit dialog");
    assert!(dialog.title.contains("Pipe"), "title: {}", dialog.title);
}

/// While drawing a pipe: `E` + a height draws a vertical pipe and continues from its top;
/// `U` steps back; a typed number is a distance along the cursor direction.
#[test]
fn pipe_drawing_stays_a_point_step_and_undoes_with_ctrl_z() {
    use super::pipes::PipeCommand;
    use ocs_plugin_api::host::InteractiveInputKind;
    let mut command = PipeCommand::new(PipeParams::default()).with_units_per_metre(1000.0);
    assert_eq!(command.input_kind(), InteractiveInputKind::Point);
    // Ctrl+Z before any point is the document's.
    assert!(command.on_undo_step().is_none());
    assert!(matches!(
        command.on_point([0.0, 0.0, 3.0]),
        CommandStep::NeedPoint
    ));
    // Still a point step: ortho, polar and the elevation of the last point stay with the host.
    assert_eq!(command.input_kind(), InteractiveInputKind::Point);
    // Ctrl+Z forgets the start point.
    assert!(matches!(
        command.on_undo_step(),
        Some(CommandStep::NeedPoint)
    ));
    assert!(
        command.prompt().contains("reference"),
        "{}",
        command.prompt()
    );

    // The second click keeps its elevation in the drawn segment.
    command.on_point([0.0, 0.0, 3.0]);
    let CommandStep::Dispatch(line) = command.on_point([5.0, 0.0, 3.0]) else {
        panic!("expected the segment");
    };
    let decoded = crate::command_line::decode(&line);
    assert!(decoded.starts_with("SPRI_PIPE_SEGMENT "), "{decoded}");
    assert!(decoded.contains("|5.000000,0.000000,3.000000"), "{decoded}");

    // The run goes on in a new command from the segment's end: a point step whose Ctrl+Z
    // removes the drawn segment.
    let mut next =
        PipeCommand::continuing(PipeParams::default(), Default::default(), [5.0, 0.0, 3.0]);
    assert_eq!(next.input_kind(), InteractiveInputKind::Point);
    let Some(CommandStep::Dispatch(line)) = next.on_undo_step() else {
        panic!("expected the undo");
    };
    assert_eq!(crate::command_line::decode(&line), "SPRI_PIPE_UNDO");
}
