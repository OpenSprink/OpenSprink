//! Mock-host tests for `SPRI_CHECK` / `SPRI_CALC` and the result labels.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use ocs_plugin_api::dialog::{DialogResponse, DialogValue};
use ocs_plugin_api::host::acadrust::entities::{Insert, Line};
use ocs_plugin_api::host::acadrust::types::Vector3;
use ocs_plugin_api::host::{
    CommandStep, Document, DocumentReader, EntityPage, EntityType, ExtendedDataRecord, Handle,
    HostApi, InteractiveCommand, ReaderEntity, XRecord, XRecordEntry, XRecordRead, XRecordUpdate,
};
use spri_model::{
    EmitterId, NodeId, PipeId, Pressure, Project, Supply, SupplyId, SupplyKind, ValveKind,
};

use crate::draw::supply::SupplyParams;
use crate::persist::{
    self, EmitterStamp, EntityStamp, PipeStamp, SupplyKindToken, SupplyStamp, XDATA_APP,
};

use super::{labels, run_calc, run_check};

/// The label toggle is process state; serialize the tests that use it.
fn test_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct MockHost {
    doc: Document,
    info: Vec<String>,
    errors: Vec<String>,
    records: HashMap<Handle, ExtendedDataRecord>,
    xrecords: HashMap<(String, String), Vec<XRecordEntry>>,
    selection: Vec<Handle>,
    next_handle: u64,
}

impl Default for MockHost {
    fn default() -> Self {
        Self {
            doc: Document::new(),
            info: Vec::new(),
            errors: Vec::new(),
            records: HashMap::new(),
            xrecords: HashMap::new(),
            selection: Vec::new(),
            next_handle: 0x100,
        }
    }
}

impl MockHost {
    fn allocate(&mut self) -> Handle {
        let handle = Handle::new(self.next_handle);
        self.next_handle += 1;
        handle
    }

    fn add_stamped_line(&mut self, a: [f64; 3], b: [f64; 3], stamp: EntityStamp) -> Handle {
        let mut line = Line::from_coords(a[0], a[1], a[2], b[0], b[1], b[2]);
        line.common.handle = self.allocate();
        let handle = line.common.handle;
        line.common.extended_data.upsert_record(stamp.to_record());
        self.doc
            .add_entity(EntityType::Line(line))
            .expect("add line");
        self.records.insert(handle, stamp.to_record());
        handle
    }

    fn add_stamped_insert(&mut self, at: [f64; 3], block: &str, stamp: EntityStamp) -> Handle {
        let mut insert = Insert::new(block, Vector3::new(at[0], at[1], at[2]));
        insert.common.handle = self.allocate();
        let handle = insert.common.handle;
        insert.common.extended_data.upsert_record(stamp.to_record());
        self.doc
            .add_entity(EntityType::Insert(insert))
            .expect("add insert");
        self.records.insert(handle, stamp.to_record());
        handle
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
        self.doc.add_entity(entity).unwrap_or_default()
    }
    fn bump_geometry(&mut self) {}
    fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
        self.records
            .get(&handle)
            .filter(|record| record.application_name == app_name)
    }
    fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
        if self.doc.get_entity(handle).is_none() {
            return false;
        }
        if let Some(entity) = self.doc.get_entity_mut(handle) {
            entity
                .common_mut()
                .extended_data
                .upsert_record(record.clone());
        }
        self.records.insert(handle, record);
        true
    }
    fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
        match self.records.get(&handle) {
            Some(record) if record.application_name == app_name => {
                self.records.remove(&handle);
                true
            }
            _ => false,
        }
    }
    fn query_entities(&mut self, query: &str) -> Result<EntityPage, String> {
        let offset = query_number(query, "offset").unwrap_or(0) as usize;
        let limit = query_number(query, "limit").unwrap_or(100) as usize;
        let matching: Vec<EntityType> = self
            .doc
            .entities()
            .filter(|entity| {
                entity
                    .common()
                    .extended_data
                    .get_record(XDATA_APP)
                    .is_some()
            })
            .cloned()
            .collect();
        let total = matching.len();
        let end = (offset + limit).min(total);
        let entities = if offset < total {
            matching[offset..end].to_vec()
        } else {
            Vec::new()
        };
        Ok(EntityPage {
            entities,
            count: total as u64,
            next_offset: (end < total).then_some(end as u64),
        })
    }
    fn remove_entity(&mut self, handle: Handle) -> bool {
        self.records.remove(&handle);
        self.doc.remove_entity(handle).is_some()
    }
    fn set_selection(&mut self, handles: &[Handle]) -> Result<(), String> {
        self.selection = handles.to_vec();
        Ok(())
    }
    fn set_reference_only(&mut self, _handle: Handle, _reference_only: bool) -> Result<(), String> {
        Ok(())
    }
    fn show_dialog(
        &mut self,
        _dialog: ocs_plugin_api::dialog::DialogDef,
    ) -> ocs_plugin_api::dialog::DialogResponse {
        ocs_plugin_api::dialog::DialogResponse::Submitted(HashMap::new())
    }
    fn push_undo(&mut self, _label: &str) {}
    fn set_dirty(&mut self) {}
    fn push_info(&mut self, msg: &str) {
        self.info.push(msg.to_string());
    }
    fn push_output(&mut self, _msg: &str) {}
    fn push_error(&mut self, msg: &str) {
        self.errors.push(msg.to_string());
    }
    fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {}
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
    fn read_xrecords(
        &self,
        reads: &[XRecordRead],
    ) -> Result<Vec<Result<Vec<XRecordEntry>, String>>, String> {
        Ok(reads
            .iter()
            .map(|read| {
                let path: Vec<&str> = read.dictionary_path.iter().map(String::as_str).collect();
                self.read_xrecord(&path, &read.name)
            })
            .collect())
    }
    fn update_xrecords(
        &mut self,
        updates: &[XRecordUpdate],
    ) -> Result<Vec<Result<Handle, String>>, String> {
        Ok(updates
            .iter()
            .map(|update| {
                let path: Vec<&str> = update.dictionary_path.iter().map(String::as_str).collect();
                self.update_xrecord(&path, &update.name, update.entries.clone())
            })
            .collect())
    }
    fn create_xrecord(
        &mut self,
        dictionary_path: &[&str],
        name: &str,
        entries: Vec<XRecordEntry>,
    ) -> Result<Handle, String> {
        let key = (dictionary_path.join("/"), name.to_string());
        if self.xrecords.contains_key(&key) {
            return Err("already exists".to_string());
        }
        self.xrecords.insert(key, entries);
        Ok(self.allocate())
    }
    fn read_xrecord(
        &self,
        dictionary_path: &[&str],
        name: &str,
    ) -> Result<Vec<XRecordEntry>, String> {
        self.xrecords
            .get(&(dictionary_path.join("/"), name.to_string()))
            .cloned()
            .ok_or_else(|| "xrecord not found".to_string())
    }
    fn update_xrecord(
        &mut self,
        dictionary_path: &[&str],
        name: &str,
        entries: Vec<XRecordEntry>,
    ) -> Result<Handle, String> {
        match self
            .xrecords
            .get_mut(&(dictionary_path.join("/"), name.to_string()))
        {
            Some(slot) => {
                *slot = entries;
                Ok(Handle::new(0x900))
            }
            None => Err("xrecord not found".to_string()),
        }
    }
    fn delete_xrecord(&mut self, dictionary_path: &[&str], name: &str) -> Result<XRecord, String> {
        self.xrecords
            .remove(&(dictionary_path.join("/"), name.to_string()))
            .map(|entries| {
                let mut record = XRecord::new();
                record.entries = entries;
                record
            })
            .ok_or_else(|| "xrecord not found".to_string())
    }
    fn list_xrecords(&self, dictionary_path: &[&str]) -> Result<Vec<String>, String> {
        let path = dictionary_path.join("/");
        Ok(self
            .xrecords
            .keys()
            .filter(|(candidate, _)| *candidate == path)
            .map(|(_, name)| name.clone())
            .collect())
    }
}

fn query_number(query: &str, key: &str) -> Option<u64> {
    let needle = format!("\"{key}\":");
    let start = query.find(&needle)? + needle.len();
    let rest = &query[start..];
    let end = rest
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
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

fn pipe_stamp(id: PipeId, dn: i32) -> EntityStamp {
    EntityStamp::Pipe(PipeStamp {
        id,
        role: Some(spri_model::PipeRole::Strangrohr),
        nominal_dn_mm: Some(dn),
        series: None,
        geometry: None,
        run: None,
        extra: Default::default(),
    })
}

fn emitter_stamp(id: EmitterId) -> EntityStamp {
    EntityStamp::Emitter(EmitterStamp {
        id,
        k_factor_lpm_bar_n: Some(80.0),
        min_pressure_bar: Some(1.0),
        active: None,
        design_area_number: None,
        extra: Default::default(),
    })
}

fn supply_stamp(id: SupplyId) -> EntityStamp {
    EntityStamp::Supply(SupplyStamp {
        id,
        kind: Some(SupplyKindToken::Fixed),
        extra: Default::default(),
    })
}

/// Three-branch tree with a 4 bar supply; no design area → all sprinklers.
fn build_three_branch(host: &mut MockHost) -> (SupplyId, Vec<EmitterId>) {
    let supply_id = SupplyId::new();
    let main = PipeId::new();
    let left = PipeId::new();
    let right = PipeId::new();
    let riser = PipeId::new();

    host.add_stamped_line([0.0, 0.0, 0.0], [0.0, 10.0, 0.0], pipe_stamp(main, 50));
    host.add_stamped_line([0.0, 10.0, 0.0], [-5.0, 10.0, 0.0], pipe_stamp(left, 32));
    host.add_stamped_line([0.0, 10.0, 0.0], [5.0, 10.0, 0.0], pipe_stamp(right, 32));
    host.add_stamped_line([0.0, 10.0, 0.0], [0.0, 15.0, 0.0], pipe_stamp(riser, 32));

    host.add_stamped_insert([0.0, 0.0, 0.0], "SPRI_SUPPLY", supply_stamp(supply_id));

    let emitters: Vec<EmitterId> = (0..3).map(|_| EmitterId::new()).collect();
    for (id, at) in emitters
        .iter()
        .zip([[-5.0, 10.0, 0.0], [5.0, 10.0, 0.0], [0.0, 15.0, 0.0]])
    {
        host.add_stamped_insert(at, "SPRI_SPRINKLER", emitter_stamp(*id));
    }
    (supply_id, emitters)
}

fn stored_project(supply_id: SupplyId) -> Project {
    let mut project = Project::new();
    project.header.project_number = "W4-B".to_string();
    let mut supply = Supply::new(supply_id, "E0", NodeId::new());
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(4.0));
    project.network.insert_supply(supply);
    project
}

#[test]
fn calc_solves_three_branch_network_and_writes_labels() {
    let _guard = test_lock();
    labels::reset_for_test();
    let mut host = MockHost::default();
    let (supply_id, emitters) = build_three_branch(&mut host);
    persist::save_project(&mut host, &stored_project(supply_id)).expect("seed project");

    run_calc(&mut host);
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let results = project.results.expect("results stored");
    assert!(results.summary.converged);
    assert_eq!(results.emitter.len(), emitters.len());
    assert_eq!(results.pipe.len(), 4);
    assert!(results.summary.total_demand.l_min() > 0.0);

    // Result display (UI_DESIGN §3): one colour-overlay line per pipe, a 4-swatch legend with
    // a title and 4 texts, one ring on the critical sprinkler, plus labels (pipe labels are
    // skipped where a pipe is too short to carry one).
    let found = persist::find_stamped_entities(&mut host).expect("discovery");
    let display = found
        .iter()
        .filter(|item| matches!(item.stamp, EntityStamp::Result(_)))
        .count();
    let minimum = results.pipe.len() + 4 + 5 + 1;
    assert!(
        display >= minimum,
        "expected at least {minimum} display entities, found {display}"
    );
}

#[test]
fn broken_topology_is_reported_and_calc_refuses() {
    let mut host = MockHost::default();
    // A pipe and a sprinkler that is not on it; no supply at all.
    host.add_stamped_line(
        [0.0, 0.0, 0.0],
        [10.0, 0.0, 0.0],
        pipe_stamp(PipeId::new(), 50),
    );
    host.add_stamped_insert(
        [10.0, 5.0, 0.0],
        "SPRI_SPRINKLER",
        emitter_stamp(EmitterId::new()),
    );

    run_check(&mut host);
    let output = format!("{}\n{}", host.info.join("\n"), host.errors.join("\n"));
    assert!(output.contains("SPRI-E-TOP-002"), "output: {output}");
    assert!(output.contains("SPRI-E-TOP-008"), "output: {output}");
    assert!(!host.selection.is_empty(), "offending entities selected");

    host.errors.clear();
    run_calc(&mut host);
    assert!(
        host.errors
            .iter()
            .any(|error| error.contains("no results written")),
        "errors: {:?}",
        host.errors
    );
    let project = persist::load_project(&host).expect("load");
    assert!(project.and_then(|project| project.results).is_none());
}

#[test]
fn label_toggle_is_reversible() {
    let _guard = test_lock();
    labels::reset_for_test();
    let mut host = MockHost::default();
    let (supply_id, _) = build_three_branch(&mut host);
    persist::save_project(&mut host, &stored_project(supply_id)).expect("seed");

    run_calc(&mut host);
    let has_labels = |host: &mut MockHost| {
        persist::find_stamped_entities(host)
            .expect("discovery")
            .iter()
            .any(|item| match &item.stamp {
                EntityStamp::Result(stamp) => {
                    stamp.extra.get("display_kind").map(String::as_str) != Some("fitting3d")
                }
                _ => false,
            })
    };
    assert!(has_labels(&mut host));

    super::run_labels(&mut host);
    assert!(!has_labels(&mut host));
    super::run_labels(&mut host);
    assert!(has_labels(&mut host));
}

#[test]
fn design_area_limits_results_but_keeps_the_master_network() {
    let _guard = test_lock();
    labels::reset_for_test();
    let mut host = MockHost::default();
    let (supply_id, emitters) = build_three_branch(&mut host);
    let mut project = stored_project(supply_id);
    let area_id = spri_model::DesignAreaId::new();
    let mut area = spri_model::DesignArea::new(area_id, "S1", 5.0, 72.0);
    area.members = emitters[..2].to_vec();
    project.design_areas.push(area);
    persist::save_project(&mut host, &project).expect("seed project with area");

    run_calc(&mut host);
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    let stored = persist::load_project(&host)
        .expect("load project")
        .expect("project");
    assert_eq!(stored.network.emitters.len(), 3, "master network kept");
    let results = stored.results.expect("results");
    assert_eq!(results.emitter.len(), 2, "only the design area flows");
}

#[test]
fn fallback_area_is_announced_when_no_choice_is_stored() {
    let _guard = test_lock();
    labels::reset_for_test();
    let mut host = MockHost::default();
    let (supply_id, emitters) = build_three_branch(&mut host);
    let mut project = stored_project(supply_id);
    let mut first = spri_model::DesignArea::new(spri_model::DesignAreaId::new(), "1", 5.0, 144.0);
    first.members = emitters[..2].to_vec();
    let mut second = spri_model::DesignArea::new(spri_model::DesignAreaId::new(), "2", 10.0, 200.0);
    second.members = emitters[2..].to_vec();
    project.design_areas = vec![first, second];
    persist::save_project(&mut host, &project).expect("seed two areas");

    run_calc(&mut host);
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    let info = host.info.join("\n");
    assert!(
        info.contains("Design area 1 (144 m²) calculated"),
        "fallback area announcement missing: {info}"
    );
    assert!(info.contains("SPRI_PROJECT"), "{info}");

    let stored = persist::load_project(&host)
        .expect("load project")
        .expect("project");
    let results = stored.results.expect("results");
    assert_eq!(results.emitter.len(), 2, "the first area was calculated");
}

#[test]
fn design_area_choice_uses_the_modal_dialog_phase() {
    let mut command = super::DesignAreaChoiceCommand::new(vec![
        "1 (2 sprinkler)".to_string(),
        "2 (1 sprinkler)".to_string(),
    ]);
    let dialog = command.modal_dialog().expect("modal dialog");
    assert!(!dialog.rows.is_empty());
    let mut values = HashMap::new();
    values.insert(
        "area".to_string(),
        DialogValue::Choice {
            index: 1,
            text: "2 (1 sprinkler)".to_string(),
        },
    );
    match command.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::Dispatch(script) => {
            assert_eq!(crate::command_line::decode(&script), "SPRI_CALC_APPLY 1")
        }
        other => panic!("expected Dispatch, got {other:?}"),
    }
    assert!(command.modal_dialog().is_none(), "dialog must not reopen");
}

#[test]
fn curve_supply_calculates_and_the_verdict_uses_p_of_q() {
    let _guard = test_lock();
    labels::reset_for_test();
    let mut host = MockHost::default();
    let (supply_id, _) = build_three_branch(&mut host);
    let params = SupplyParams::MainTest {
        static_bar: 6.0,
        residual_bar: 4.0,
        test_flow_lpm: 1000.0,
        elevation_m: 0.0,
    };
    let supply_handle = host
        .doc
        .entities()
        .find(|entity| {
            matches!(
                entity,
                EntityType::Insert(insert) if insert.block_name == "SPRI_SUPPLY"
            )
        })
        .map(|entity| entity.common().handle)
        .expect("supply insert");
    let stamp = EntityStamp::Supply(SupplyStamp {
        id: supply_id,
        kind: Some(SupplyKindToken::Curve),
        extra: params.to_extra(),
    });
    assert!(host.write_record(supply_handle, stamp.to_record()));
    persist::save_project(&mut host, &stored_project(supply_id)).expect("seed project");

    run_calc(&mut host);
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let results = project.results.clone().expect("results stored");
    let supply = project.network.supplies.values().next().expect("supply");
    assert!(
        supply.label.contains("Flow test"),
        "label: {}",
        supply.label
    );
    let spri_model::SupplyKind::Curve(points) = &supply.kind else {
        panic!("expected a curve supply, got {:?}", supply.kind);
    };
    let curve: Vec<(f64, f64)> = points
        .iter()
        .map(|point| (point.flow.l_min(), point.pressure.bar()))
        .collect();
    let expected =
        crate::draw::supply::curve_pressure_bar(&curve, results.summary.total_supply.l_min())
            .expect("curve pressure");
    let (_, available) = super::export::operating_point(&project, &results).expect("available");
    assert!(
        (available - expected).abs() < 1e-9,
        "available {available} != p(Q) {expected}"
    );
}

#[test]
fn max_pressure_warning_falls_back_to_the_component_rating() {
    // Without a stricter design-basis limit the NFPA/FM
    // 175 psi component rating and the VdS 12 bar still warn.
    assert!(
        (spri_design::Standard::Nfpa13_2025.component_pressure_rating_bar() - 12.066).abs() < 0.001
    );
    assert_eq!(
        spri_design::Standard::VdsCea4001.component_pressure_rating_bar(),
        12.0
    );
}

#[test]
fn project_active_area_number_selects_the_area_without_a_dialog() {
    // One resolver with one precedence — the project dialog's
    // number, then the stored run area, then the first area.
    let mut project = Project::new();
    for number in ["1", "Halle 2"] {
        project.design_areas.push(spri_model::DesignArea::new(
            spri_model::DesignAreaId::new(),
            number,
            5.0,
            72.0,
        ));
    }
    assert_eq!(
        crate::features::dry::area_for_calculation(&project),
        Some(0),
        "without a choice the first area is current"
    );
    project.header.active_area_number = "Halle 2".to_string();
    assert_eq!(
        crate::features::dry::area_for_calculation(&project),
        Some(1)
    );
    project.header.active_area_number = " halle 2 ".to_string();
    assert_eq!(
        crate::features::dry::area_for_calculation(&project),
        Some(1)
    );
    project.header.active_area_number = "99".to_string();
    assert_eq!(
        crate::features::dry::area_for_calculation(&project),
        Some(0),
        "an unknown number falls back to the first area"
    );
}

#[test]
fn worst_sprinkler_flow_misses_raise_the_tolerance_warning() {
    // Warn when the designated worst sprinkler misses
    // its required flow by more than 0.1 l/min, in either direction.
    let mut project = Project::new();
    let node = NodeId::new();
    project
        .network
        .insert_node(spri_model::Node::new(node, "1"));
    let mut emitter = spri_model::Emitter::new(
        EmitterId::new(),
        "S1",
        spri_model::EmitterKind::Sprinkler,
        node,
    );
    emitter.k_factor = spri_model::KFactor::from_l_min_bar(80.0, 0.5);
    emitter.min_pressure = Some(Pressure::from_bar(1.0));
    let id = emitter.id;
    project.network.insert_emitter(emitter);

    let mut results = spri_model::Results::new("worst-test");
    results.emitter.insert(
        id,
        spri_model::results::EmitterResult {
            flow: spri_model::Flow::from_l_min(60.0),
            pressure: Pressure::from_bar(1.0),
            connected: true,
        },
    );
    super::add_policy_warnings(&mut results, &project, None, 0.0, None);
    let warning = results
        .warnings
        .iter()
        .find(|warning| warning.code == "worst-flow-undershot")
        .expect("undershoot warning");
    assert!(warning.message.contains("25.00"), "{}", warning.message);

    // 79.95 l/min is within 0.1 l/min of the 80 l/min requirement.
    let mut within = spri_model::Results::new("worst-test");
    within.emitter.insert(
        id,
        spri_model::results::EmitterResult {
            flow: spri_model::Flow::from_l_min(79.95),
            pressure: Pressure::from_bar(1.0),
            connected: true,
        },
    );
    super::add_policy_warnings(&mut within, &project, None, 0.0, None);
    assert!(!within
        .warnings
        .iter()
        .any(|warning| warning.code.starts_with("worst-flow-")));
}

#[test]
fn foam_is_orthogonal_to_the_system_valve_column() {
    // The `Ventil` column is a pure function of the system
    // type. Foam (`ProjectHeader::foam_enabled`) must not force the deluge
    // column for a wet system.
    let mut wet_foam = Project::new();
    wet_foam.header.foam_enabled = true;
    wet_foam.legacy.insert(
        "ocs.plugin_settings".to_string(),
        serde_json::json!({ "system": "wet" }),
    );
    assert_eq!(super::live_valve_kind(&wet_foam), ValveKind::WetAlarm);

    let mut deluge_foam = Project::new();
    deluge_foam.header.foam_enabled = true;
    deluge_foam.legacy.insert(
        "ocs.plugin_settings".to_string(),
        serde_json::json!({ "system": "deluge" }),
    );
    assert_eq!(super::live_valve_kind(&deluge_foam), ValveKind::Deluge);

    // A report/CSV of a stored run reads the run snapshot, not those settings.
    deluge_foam.results = Some(spri_model::Results {
        run: Some(spri_model::RunSnapshot {
            valve_kind: Some(ValveKind::WetAlarm),
            ..spri_model::RunSnapshot::default()
        }),
        ..spri_model::Results::default()
    });
    assert_eq!(super::valve_kind(&deluge_foam), ValveKind::WetAlarm);
}

#[test]
fn live_options_take_the_settings_standard_and_the_header_law() {
    // The live builder (SPRI_CALC, area search, SPRI_SCHLUESSEL,
    // pipe dialog) resolves the pipe standard from the plugin settings, never
    // from the stale header mirror; friction law and C have no settings
    // counterpart and come from the header.
    let mut project = Project::new();
    project.header.standard = "VdS CEA 4001".to_string();
    project.header.friction_method = spri_model::FrictionMethod::DarcyWeisbach;
    project.header.c_value_default = 100.0;
    project.legacy.insert(
        "ocs.plugin_settings".to_string(),
        serde_json::json!({ "standard": "nfpa" }),
    );
    let options = super::calc_options_live(&project);
    assert_eq!(options.standard.as_deref(), Some("NFPA 13"));
    assert_eq!(
        options.friction_method,
        Some(spri_model::FrictionMethod::DarcyWeisbach)
    );
    assert_eq!(options.c_value_default, Some(100.0));
}

/// `SPRI_CHECK` lists a stored bore that differs from the table bore of the
/// pipe's DN and standard, and not one that equals it.
#[test]
fn stored_bore_deviations_list_only_differing_bores() {
    let mut project = spri_model::Project::new();
    project.tables = spri_calc::project_tables_for_standard(
        &spri_catalog::default_equivalent_table(),
        "VdS CEA 4001",
    );
    let standard = crate::setup::command::settings_of(&project)
        .standard
        .label();
    let mut add = |number: &str, dn: i32, bore: Option<f64>| {
        let mut pipe = spri_model::Pipe::new(
            spri_model::PipeId::new(),
            number,
            spri_model::NodeId::new(),
            spri_model::NodeId::new(),
            spri_model::PipeRole::Verteilerleitung,
        );
        pipe.nominal_dn = dn;
        pipe.inner_diameter_override = bore.map(spri_model::Length::from_mm);
        project.network.insert_pipe(pipe);
    };
    add("V1", 150, Some(107.9));
    add("V2", 100, None);
    let table_100 = {
        let mut probe = spri_model::Pipe::new(
            spri_model::PipeId::new(),
            "p",
            spri_model::NodeId::new(),
            spri_model::NodeId::new(),
            spri_model::PipeRole::Verteilerleitung,
        );
        probe.nominal_dn = 100;
        spri_calc::pipe_inner_diameter_mm(standard, &project.tables, &probe).expect("DN100")
    };
    let mut same = spri_model::Pipe::new(
        spri_model::PipeId::new(),
        "V3",
        spri_model::NodeId::new(),
        spri_model::NodeId::new(),
        spri_model::PipeRole::Verteilerleitung,
    );
    same.nominal_dn = 100;
    same.inner_diameter_override = Some(spri_model::Length::from_mm(table_100));
    project.network.insert_pipe(same);

    let lines = super::stored_bore_deviations(&project);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("V1") && lines[0].contains("107.9"),
        "{lines:?}"
    );
}
