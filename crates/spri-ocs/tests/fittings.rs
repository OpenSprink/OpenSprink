//! Pipe fittings, Sonderlänge and equivalent lengths.
//!
//! Exercises the real pipe / `SPRI_EDIT` dialogs through a host that captures
//! the interactive command (the shared headless host deliberately ignores
//! `start_interactive`), then checks the stamps, the gather hook and the
//! calculation.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::any::Any;
use std::collections::HashMap;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{
    CommandStep, Document, DocumentReader, EntityPage, EntityType, ExtendedDataRecord, Handle,
    HostApi, InteractiveCommand, TableOperation, XRecord, XRecordEntry,
};
use spri_hydraulics::types::LinkLaw;
use spri_model::FittingKind;
use spri_ocs::persist::{self, EntityStamp, StampedEntity};
use support::HeadlessHost;

/// Headless host that keeps the interactive command so a test can drive its
/// dialog exactly as the OCS UI would.
struct DialogHost {
    inner: HeadlessHost,
    interactive: Option<Box<dyn InteractiveCommand>>,
}

impl DialogHost {
    fn new() -> Self {
        Self {
            inner: HeadlessHost::new(),
            interactive: None,
        }
    }

    /// Route one plugin command (draw then calc).
    fn run(&mut self, command: &str) -> bool {
        spri_ocs::draw::dispatch(self, command) || spri_ocs::calc::dispatch(self, command)
    }

    fn take_interactive(&mut self) -> Box<dyn InteractiveCommand> {
        self.interactive
            .take()
            .expect("the command must start an interactive command")
    }

    fn stamped(&mut self) -> Vec<StampedEntity> {
        persist::find_stamped_entities(self).expect("find stamped entities")
    }
}

impl HostApi for DialogHost {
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
        self.interactive = Some(command);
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
        self.inner.table_operation(operation)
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
}

fn choice(index: usize) -> DialogValue {
    DialogValue::Choice {
        index,
        text: String::new(),
    }
}

fn fitting_values(index: usize) -> HashMap<String, DialogValue> {
    let mut values = HashMap::new();
    // Do not rely on the process-wide last-used pipe defaults: another test
    // in this binary may have changed them.
    values.insert("role".to_string(), choice(0));
    values.insert("dn".to_string(), DialogValue::Number(50.0));
    values.insert("series".to_string(), DialogValue::Text("DIN".to_string()));
    values.insert("fstart_kind".to_string(), choice(index));
    values.insert("fstart_n".to_string(), DialogValue::Number(2.0));
    values.insert("fend_kind".to_string(), choice(0));
    values.insert("fend_n".to_string(), DialogValue::Number(1.0));
    values.insert("zlaenge".to_string(), DialogValue::Number(0.25));
    values.insert("aequi".to_string(), choice(0));
    values
}

/// Run the dialog of `command`, submit `values` and return the dispatched
/// follow-up command.
fn submit_dialog(
    mut command: Box<dyn InteractiveCommand>,
    values: HashMap<String, DialogValue>,
) -> String {
    let dialog = command.modal_dialog().expect("settings dialog");
    assert!(dialog_has(&dialog, "fstart_kind"));
    assert!(dialog_has(&dialog, "fstart_n"));
    assert!(dialog_has(&dialog, "fend_kind"));
    assert!(dialog_has(&dialog, "fend_n"));
    assert!(dialog_has(&dialog, "zlaenge"));
    assert!(dialog_has(&dialog, "aequi"));
    match command.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::NeedPoint => {}
        other => panic!("dialog must continue picking, got {other:?}"),
    }
    // Two points: one pipe segment, committed with the second point.
    let _ = command.on_point([0.0, 0.0, 0.0]);
    match command.on_point([10.0, 0.0, 0.0]) {
        CommandStep::Dispatch(payload) => payload,
        other => panic!("expected a dispatch, got {other:?}"),
    }
}

fn dialog_has(dialog: &DialogDef, id: &str) -> bool {
    dialog.rows.iter().any(|row| {
        row.controls.iter().any(|control| match control {
            DialogControl::Choice { id: field, .. }
            | DialogControl::Number { id: field, .. }
            | DialogControl::Text { id: field, .. }
            | DialogControl::Checkbox { id: field, .. } => field == id,
            _ => false,
        })
    })
}

fn first_pipe_stamp(host: &mut DialogHost) -> persist::PipeStamp {
    host.stamped()
        .into_iter()
        .find_map(|item| match item.stamp {
            EntityStamp::Pipe(stamp) => Some(stamp),
            _ => None,
        })
        .expect("a pipe stamp")
}

fn pipe_stamps(host: &mut DialogHost) -> Vec<persist::PipeStamp> {
    host.stamped()
        .into_iter()
        .filter_map(|item| match item.stamp {
            EntityStamp::Pipe(stamp) => Some(stamp),
            _ => None,
        })
        .collect()
}

#[test]
fn pipe_dialog_writes_fittings_and_calculation_prices_them() {
    let mut host = DialogHost::new();
    assert!(host.run("SPRI_PIPE"));
    let command = host.take_interactive();

    // Choice 1 is Bogen (see FITTING_CHOICES): two 90° welded elbows.
    let payload = submit_dialog(command, fitting_values(1));
    assert!(host.run(&payload), "SPRI_PIPE_APPLY must be handled");

    let stamp = first_pipe_stamp(&mut host);
    assert_eq!(stamp.extra.get("fstart").map(String::as_str), Some("B"));
    assert_eq!(stamp.extra.get("fstart_n").map(String::as_str), Some("2"));
    assert_eq!(stamp.extra.get("fend"), None);
    assert_eq!(
        stamp.extra.get("zlaenge").map(String::as_str),
        Some("0.250000")
    );
    assert_eq!(stamp.extra.get("aequi").map(String::as_str), Some("2"));

    // Values survive the XDATA record round-trip.
    let record = EntityStamp::Pipe(stamp.clone()).to_record();
    let decoded = EntityStamp::from_record(&record).expect("decode stamp");
    assert_eq!(decoded, EntityStamp::Pipe(stamp));

    // Build the smallest solvable network around the pipe.
    assert!(host.run("SPRI_SUPPLY_APPLY 4|0,0,0"));
    assert!(host.run("SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant|10,0,0"));
    assert!(host.run("SPRI_CALC"));
    assert!(
        host.inner.errors.is_empty(),
        "SPRI_CALC errors: {:?}",
        host.inner.errors
    );

    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let stored = project
        .network
        .pipes
        .values()
        .find(|pipe| !pipe.fittings.is_empty())
        .expect("gathered pipe with fittings");
    assert_eq!(stored.fittings.len(), 1);
    assert_eq!(stored.fittings[0].kind, FittingKind::Bogen);
    assert_eq!(stored.fittings[0].count, 2);
    assert!((stored.extra_equivalent_length.m() - 0.25).abs() < 1e-12);

    let catalog = spri_catalog::default_equivalent_table();
    let elbow_m = catalog
        .equivalent_length(50, FittingKind::Bogen)
        .expect("Bogen column at DN 50")
        .m();
    let (network, _) = spri_calc::build_hyd_network_with_table(
        &project,
        &catalog,
        &spri_calc::CalcOptions::default(),
    )
    .expect("build hydraulics");
    let pipe_link = network
        .links
        .iter()
        .find_map(|link| match &link.law {
            LinkLaw::Pipe { equiv_length_m, .. } => Some(*equiv_length_m),
            _ => None,
        })
        .expect("one pipe link");
    let expected = 2.0 * elbow_m + 0.25;
    assert!(
        (pipe_link - expected).abs() < 1e-9,
        "2 elbows + Sonderlänge: {pipe_link} m vs {expected} m"
    );
}

#[test]
fn edit_changes_fittings_on_several_pipes() {
    let mut host = DialogHost::new();
    assert!(host.run("SPRI_PIPE_APPLY R|50|DIN|0,0,0|10,0,0"));
    assert!(host.run("SPRI_PIPE_APPLY R|40|DIN|0,5,0|10,5,0"));
    let handles = host
        .stamped()
        .into_iter()
        .map(|item| item.handle)
        .collect::<Vec<_>>();
    assert_eq!(handles.len(), 2);

    let list = handles
        .iter()
        .map(|handle| handle.value().to_string())
        .collect::<Vec<_>>()
        .join(",");
    assert!(host.run(&format!("SPRI_EDIT {list}")));
    let mut command = host.take_interactive();
    let dialog = command.modal_dialog().expect("edit dialog");
    assert!(dialog_has(&dialog, "fstart_kind"));
    assert!(dialog_has(&dialog, "c"));

    let mut values = HashMap::new();
    values.insert("fstart_kind".to_string(), choice(3)); // T-Stück
    values.insert("fstart_n".to_string(), DialogValue::Number(1.0));
    values.insert("fend_kind".to_string(), choice(4)); // Winkel
    values.insert("fend_n".to_string(), DialogValue::Number(2.0));
    values.insert("zlaenge".to_string(), DialogValue::Number(0.75));
    values.insert("aequi".to_string(), choice(0));
    values.insert("c".to_string(), DialogValue::Number(120.0));
    let apply = match command.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::Dispatch(payload) => payload,
        other => panic!("edit must dispatch, got {other:?}"),
    };
    assert!(host.run(&apply));

    let stamps = pipe_stamps(&mut host);
    assert_eq!(stamps.len(), 2);
    for stamp in stamps {
        assert_eq!(stamp.extra.get("fstart").map(String::as_str), Some("T"));
        assert_eq!(stamp.extra.get("fstart_n").map(String::as_str), Some("1"));
        assert_eq!(stamp.extra.get("fend").map(String::as_str), Some("W"));
        assert_eq!(stamp.extra.get("fend_n").map(String::as_str), Some("2"));
        assert_eq!(
            stamp.extra.get("zlaenge").map(String::as_str),
            Some("0.750000")
        );
    }
}
