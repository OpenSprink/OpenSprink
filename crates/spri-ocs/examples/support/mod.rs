//! Shared headless OCS host and demo-drawing builders.
//!
//! The host is a real in-process [`HostApi`] over an OCS `Document`: entities
//! and their `SPRINKLER_OCS` XDATA live in the document, the NOD project
//! record lives in the named-object dictionary, and table operations really
//! create layers, text styles and block definitions. The demo builders drive
//! the plugin's own commands (`SPRI_PIPE_APPLY`, `SPRI_SPRINKLER_APPLY`, …)
//! and the plugin's own persistence functions, so the resulting file is
//! exactly what the interactive commands write.
//!
//! Drawing units are metres (the plugin's convention), nominal diameters are
//! millimetres, pressures are bar.

#![forbid(unsafe_code)]
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use ocs_plugin_api::host::acadrust::entities::{Block, BlockEnd};
use ocs_plugin_api::host::acadrust::objects::{Dictionary, ObjectType};
use ocs_plugin_api::host::acadrust::{AppId, BlockRecord, Layer, LineType, TextStyle};
use ocs_plugin_api::host::{
    Document, DocumentReader, EntityPage, EntityType, ExtendedDataRecord, Handle, HostApi,
    InteractiveCommand, TableOperation, XRecord, XRecordEntry, XRecordRead, XRecordUpdate,
};
use spri_model::{NodeId, Pressure, Project, Supply, SupplyId, SupplyKind};
use spri_ocs::persist::{self, EntityStamp};
use spri_ocs::setup;

/// One committed undo step: the whole drawing as it was **before** the step,
/// plus the label the plugin gave it (the command or dialog title).
///
/// The snapshot is the same state the real OCS history keeps for a
/// plugin-owned step ([`ocs-fork/src/app/history.rs`] `HistorySnapshot`):
/// entities with their XDATA, the object/XRecord store (element records and the
/// NOD project record), tables and the handle counter. It is deliberately
/// whole-document: undo in the real host restores stamps **and** records in one
/// step, so a test that calls [`HeadlessHost::undo`] means the same as pressing
/// UNDO in OCS.
#[derive(Clone, Debug)]
pub struct UndoStep {
    /// Step label (e.g. `SPRI_CALC`, the dialog title, `Open Sprink`).
    pub label: String,
    /// The drawing before the step.
    pub doc: Document,
}

/// An open undo scope: the pre-mutation snapshot plus whether a
/// `begin_undo_group` holds it (the real host's `pending.held`).
struct PendingUndo {
    label: String,
    doc: Document,
    held: bool,
}

/// A headless OCS host backed by a real `Document`.
pub struct HeadlessHost {
    /// The drawing.
    pub doc: Document,
    /// Command-line info messages captured during dispatch.
    pub info: Vec<String>,
    /// Command-line errors captured during dispatch.
    pub errors: Vec<String>,
    /// Current selection (display only).
    selection: Vec<Handle>,
    /// Labels of the undo groups opened so far (`begin_undo_group`).
    pub undo_groups: Vec<String>,
    /// Number of undo groups currently open (0 after balanced begin/end).
    pub open_undo_groups: usize,
    /// Filesystem path exposed through `HostApi::document_path` (import tests).
    pub path: Option<PathBuf>,
    /// The interactive command the plugin started last (tests drive it like a user).
    pub interactive: Option<Box<dyn InteractiveCommand>>,
    /// Committed undo steps, oldest first (`HeadlessHost::undo` pops the last).
    pub undo_stack: Vec<UndoStep>,
    /// Steps undone and re-armed for `HeadlessHost::redo`, oldest first.
    pub redo_stack: Vec<UndoStep>,
    /// The scope being recorded (open `push_undo`/group).
    pending_undo: Option<PendingUndo>,
}

impl Default for HeadlessHost {
    fn default() -> Self {
        Self::new()
    }
}

impl HeadlessHost {
    /// New empty drawing host.
    pub fn new() -> Self {
        // Tests never open a desktop viewer for an exported report.
        std::env::set_var("SPRI_NO_VIEWER", "1");
        Self {
            doc: Document::new(),
            info: Vec::new(),
            errors: Vec::new(),
            selection: Vec::new(),
            undo_groups: Vec::new(),
            open_undo_groups: 0,
            path: None,
            interactive: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pending_undo: None,
        }
    }

    /// Wrap an already-loaded drawing.
    pub fn from_document(doc: Document) -> Self {
        Self {
            doc,
            info: Vec::new(),
            errors: Vec::new(),
            selection: Vec::new(),
            undo_groups: Vec::new(),
            open_undo_groups: 0,
            path: None,
            interactive: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pending_undo: None,
        }
    }

    /// Drain and return the captured errors.
    pub fn take_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.errors)
    }

    // ── undo / redo ──────────────────────────────────────────────────
    //
    // Mirrors `ocs-fork/src/app/plugin_host.rs` (`push_undo`,
    // `begin_undo_group`, `end_undo_group`, `ensure_xrecord_undo_scope`) and
    // `ocs-fork/src/app/history.rs` (`push_undo_snapshot`,
    // `finish_pending_history`, `undo_steps`): one open scope collects each
    // mutation, `push_undo` joins a held group, a scope-less mutation opens
    // its own scope, and a scope that changed nothing is dropped.

    /// Commit the open scope as one undo step, dropping it when the drawing did
    /// not change (the real host's `finish_pending_history` early return).
    /// Committing clears the redo stack (the real `push_undo_entry`).
    fn finish_pending_undo(&mut self) {
        let Some(pending) = self.pending_undo.take() else {
            return;
        };
        if pending.doc == self.doc {
            return;
        }
        self.undo_stack.push(UndoStep {
            label: pending.label,
            doc: pending.doc,
        });
        self.redo_stack.clear();
        self.trim_undo_history();
    }

    /// Real host's history cap: `OCS_HISTORY_MAX_ENTRIES`, default 256
    /// (`ocs-fork/src/app/history.rs:14`). `0` keeps everything (tests).
    fn history_entry_limit() -> usize {
        use std::sync::OnceLock;
        static LIMIT: OnceLock<usize> = OnceLock::new();
        *LIMIT.get_or_init(|| {
            std::env::var("OCS_HISTORY_MAX_ENTRIES")
                .ok()
                .and_then(|value| value.parse::<usize>().ok())
                .map(|entries| if entries == 0 { usize::MAX } else { entries })
                .unwrap_or(256)
        })
    }

    fn trim_undo_history(&mut self) {
        let limit = Self::history_entry_limit();
        while self.undo_stack.len() + self.redo_stack.len() > limit {
            let discarded = if !self.undo_stack.is_empty() {
                self.undo_stack.remove(0)
            } else {
                self.redo_stack.remove(0)
            };
            drop(discarded);
        }
    }

    /// Snapshot the drawing before a scope-less mutation (the real host's
    /// `ensure_xrecord_undo_scope`): a mutation nobody grouped still becomes
    /// one undo step of its own.
    fn ensure_undo_scope(&mut self, label: &str) {
        if self.pending_undo.is_none() {
            self.push_undo(label);
        }
    }

    /// Close the open scope now, as the real host does at a command/message
    /// boundary (`finish_all_pending_history`). Tests that write through the
    /// typed writers (properties records, stamps) outside a dispatch call this
    /// before they take an [`Self::undo_depth`] mark.
    pub fn finish_undo_step(&mut self) {
        if self
            .pending_undo
            .as_ref()
            .is_some_and(|pending| pending.held)
        {
            return;
        }
        self.finish_pending_undo();
    }

    /// Step back one undo step. Returns its label, `None` when nothing is left.
    ///
    /// The current drawing becomes the redo step, exactly like the real
    /// `undo_steps` (before side applied, the same delta rides to the redo
    /// stack).
    pub fn undo(&mut self) -> Option<String> {
        self.finish_pending_undo();
        let step = self.undo_stack.pop()?;
        let label = step.label.clone();
        let current = std::mem::replace(&mut self.doc, step.doc);
        self.redo_stack.push(UndoStep {
            label: label.clone(),
            doc: current,
        });
        Some(label)
    }

    /// Step forward one undone step. Returns its label, `None` when nothing
    /// is left. A new mutation clears the redo stack, so this only walks the
    /// steps [`Self::undo`] just produced.
    pub fn redo(&mut self) -> Option<String> {
        self.finish_pending_undo();
        let step = self.redo_stack.pop()?;
        let label = step.label.clone();
        let current = std::mem::replace(&mut self.doc, step.doc);
        self.undo_stack.push(UndoStep {
            label: label.clone(),
            doc: current,
        });
        Some(label)
    }

    /// Number of committed undo steps.
    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    /// Number of re-armed redo steps.
    pub fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    /// Undo labels, oldest first (the shape of the real history dropdown).
    pub fn undo_labels(&self) -> Vec<&str> {
        self.undo_stack
            .iter()
            .map(|step| step.label.as_str())
            .collect()
    }

    /// Undo until only `depth` steps remain (a test's "back to the state
    /// before this command").
    pub fn undo_to(&mut self, depth: usize) {
        while self.undo_stack.len() > depth {
            if self.undo().is_none() {
                break;
            }
        }
    }

    /// Redo every step that is armed.
    pub fn redo_all(&mut self) {
        while self.redo().is_some() {}
    }

    /// Register an APPID if missing, so XDATA survives DXF/DWG round-trips.
    fn ensure_app_id(&mut self, name: &str) {
        if !self.doc.app_ids.contains(name) {
            let mut app = AppId::new(name);
            app.handle = self.doc.allocate_handle();
            let _ = self.doc.app_ids.add(app);
        }
    }

    fn xrecord_dictionary_at_or_create(&mut self, path: &[&str]) -> Result<Handle, String> {
        let root = self.doc.header.named_objects_dict_handle;
        if !matches!(self.doc.objects.get(&root), Some(ObjectType::Dictionary(_))) {
            return Err("the drawing has no named-object dictionary".to_string());
        }
        let mut current = root;
        for fragment in path {
            let existing = match self.doc.objects.get(&current) {
                Some(ObjectType::Dictionary(dictionary)) => dictionary.get(fragment),
                _ => return Err(format!("dictionary {current} does not exist")),
            };
            match existing {
                Some(child) => {
                    if !matches!(
                        self.doc.objects.get(&child),
                        Some(ObjectType::Dictionary(_))
                    ) {
                        return Err(format!("dictionary entry {fragment:?} is not a dictionary"));
                    }
                    current = child;
                }
                None => {
                    let child = self.doc.allocate_handle();
                    let mut dictionary = Dictionary::new();
                    dictionary.handle = child;
                    dictionary.owner = current;
                    self.doc
                        .objects
                        .insert(child, ObjectType::Dictionary(dictionary));
                    if let Some(ObjectType::Dictionary(entries)) =
                        self.doc.objects.get_mut(&current)
                    {
                        entries.add_entry(fragment.to_string(), child);
                    }
                    current = child;
                }
            }
        }
        Ok(current)
    }

    fn xrecord_dictionary_at(&self, path: &[&str]) -> Result<Handle, String> {
        let mut current = self.doc.header.named_objects_dict_handle;
        for fragment in path {
            let Some(ObjectType::Dictionary(dictionary)) = self.doc.objects.get(&current) else {
                return Err(format!("dictionary {current} does not exist"));
            };
            current = dictionary
                .get(fragment)
                .ok_or_else(|| format!("dictionary {fragment:?} does not exist"))?;
        }
        Ok(current)
    }

    fn xrecord_entries(&self, path: &[&str], name: &str) -> Result<Vec<XRecordEntry>, String> {
        let dictionary = self.xrecord_dictionary_at(path)?;
        let Some(ObjectType::Dictionary(entries)) = self.doc.objects.get(&dictionary) else {
            return Err(format!("dictionary {dictionary} does not exist"));
        };
        let handle = entries
            .get(name)
            .ok_or_else(|| format!("XRecord {name:?} does not exist"))?;
        match self.doc.objects.get(&handle) {
            Some(ObjectType::XRecord(record)) => Ok(record.entries.clone()),
            _ => Err(format!("dictionary entry {name:?} is not an XRecord")),
        }
    }
}

impl HostApi for HeadlessHost {
    fn tab_index(&self) -> usize {
        0
    }

    fn document_path(&self, _tab_id: u64) -> Option<PathBuf> {
        self.path.clone()
    }

    fn document(&self) -> &Document {
        &self.doc
    }

    fn document_mut(&mut self) -> &mut Document {
        // A caller that takes mutable access outside a scope (a test's direct
        // edit, a helper that bypasses the typed writers) still gets one undo
        // step of its own.
        self.ensure_undo_scope("Edit");
        &mut self.doc
    }

    fn add_entity(&mut self, entity: EntityType) -> Handle {
        self.ensure_undo_scope("Add entity");
        self.doc.add_entity(entity).unwrap_or(Handle::NULL)
    }

    fn update_entity(&mut self, entity: EntityType) -> bool {
        self.ensure_undo_scope("Update entity");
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
        self.ensure_undo_scope("Erase entity");
        self.doc.remove_entity(handle).is_some()
    }

    fn bump_geometry(&mut self) {}

    fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
        self.doc
            .get_entity(handle)?
            .common()
            .extended_data
            .get_record(app_name)
    }

    fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
        self.ensure_undo_scope("Write XDATA");
        let app = record.application_name.clone();
        self.ensure_app_id(&app);
        let Some(entity) = self.doc.get_entity_mut(handle) else {
            return false;
        };
        entity.common_mut().extended_data.upsert_record(record);
        true
    }

    fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
        self.ensure_undo_scope("Remove XDATA");
        let Some(entity) = self.doc.get_entity_mut(handle) else {
            return false;
        };
        entity
            .common_mut()
            .extended_data
            .remove_record(app_name)
            .is_some()
    }

    fn query_entities(&mut self, query: &str) -> Result<EntityPage, String> {
        let offset = query_number(query, "offset").unwrap_or(0) as usize;
        let limit = (query_number(query, "limit").unwrap_or(10_000) as usize).max(1);
        let app = query_string(query, "xdata_app");
        let matching: Vec<EntityType> = self
            .doc
            .entities()
            .filter(|entity| match &app {
                Some(app) => entity.common().extended_data.get_record(app).is_some(),
                None => true,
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

    fn push_undo(&mut self, label: &str) {
        // An open group swallows every further push (real host: `undo_group_open`
        // → return). A scope-less step closes before the next one starts
        // (`push_undo_snapshot` → `finish_pending_history`).
        if self
            .pending_undo
            .as_ref()
            .is_some_and(|pending| pending.held)
        {
            return;
        }
        self.finish_pending_undo();
        self.pending_undo = Some(PendingUndo {
            label: label.to_string(),
            doc: self.doc.clone(),
            held: false,
        });
    }

    fn begin_undo_group(&mut self, label: &str) {
        self.undo_groups.push(label.to_string());
        self.open_undo_groups += 1;
        self.push_undo(label);
        if let Some(pending) = self.pending_undo.as_mut() {
            pending.held = true;
        }
    }

    fn end_undo_group(&mut self) {
        self.open_undo_groups = self.open_undo_groups.saturating_sub(1);
        // Only the outermost group closes the step (real host: `undo_group_open`
        // then `held = false; finish_pending_history`).
        if !self
            .pending_undo
            .as_ref()
            .is_some_and(|pending| pending.held)
        {
            return;
        }
        if let Some(pending) = self.pending_undo.as_mut() {
            pending.held = false;
        }
        self.finish_pending_undo();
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

    fn set_selection(&mut self, handles: &[Handle]) -> Result<(), String> {
        self.selection = handles.to_vec();
        Ok(())
    }

    fn selection(&self) -> Vec<Handle> {
        self.selection.clone()
    }

    fn set_reference_only(&mut self, _handle: Handle, _reference_only: bool) -> Result<(), String> {
        Ok(())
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
        Box::new(ocs_plugin_api::host::CadDocumentReader(&self.doc))
    }

    fn table_operation(&mut self, operation: TableOperation) -> Result<Handle, String> {
        match operation {
            TableOperation::LayerCreate { config } => {
                let mut layer = Layer::new(config.name.clone());
                layer.handle = self.doc.allocate_handle();
                if let Some(color) = config.color {
                    layer.color = color;
                }
                if let Some(linetype) = config.linetype {
                    layer.line_type = linetype;
                }
                if let Some(description) = config.description {
                    layer.description = description;
                }
                if let Some(frozen) = config.frozen {
                    layer.flags.frozen = frozen;
                }
                self.doc
                    .layers
                    .add(layer)
                    .map_err(|error| error.to_string())?;
                Ok(self
                    .doc
                    .layers
                    .get(&config.name)
                    .map(|layer| layer.handle)
                    .unwrap_or(Handle::NULL))
            }
            TableOperation::LayerModify { config } => {
                let Some(layer) = self.doc.layers.get_mut(&config.name) else {
                    return Err(format!("layer {:?} does not exist", config.name));
                };
                if let Some(frozen) = config.frozen {
                    layer.flags.frozen = frozen;
                }
                if let Some(off) = config.off {
                    layer.flags.off = off;
                }
                Ok(layer.handle)
            }
            TableOperation::TextStyleCreate { config } => {
                let mut style = TextStyle::new(config.name.clone());
                style.handle = self.doc.allocate_handle();
                if let Some(height) = config.height {
                    style.height = height;
                }
                if let Some(width_factor) = config.width_factor {
                    style.width_factor = width_factor;
                }
                if let Some(font_file) = config.font_file {
                    style.font_file = font_file;
                }
                self.doc
                    .text_styles
                    .add(style)
                    .map_err(|error| error.to_string())?;
                Ok(self
                    .doc
                    .text_styles
                    .get(&config.name)
                    .map(|style| style.handle)
                    .unwrap_or(Handle::NULL))
            }
            TableOperation::LinetypeCreate {
                name, description, ..
            } => {
                // The headless host only needs the table entry; the dash
                // pattern matters for rendering, which it does not do.
                let mut linetype = LineType::new(name.clone());
                linetype.handle = self.doc.allocate_handle();
                linetype.description = description;
                self.doc
                    .line_types
                    .add(linetype)
                    .map_err(|error| error.to_string())?;
                Ok(self
                    .doc
                    .line_types
                    .get(&name)
                    .map(|linetype| linetype.handle)
                    .unwrap_or(Handle::NULL))
            }
            TableOperation::BlockCreate {
                name,
                entities,
                base_point,
                erase_originals,
                description,
            } => self.create_block(
                &name,
                &entities,
                base_point,
                erase_originals,
                description.as_deref(),
            ),
            _ => Err("unsupported table operation".to_string()),
        }
    }

    fn create_xrecord(
        &mut self,
        dictionary_path: &[&str],
        name: &str,
        entries: Vec<XRecordEntry>,
    ) -> Result<Handle, String> {
        self.ensure_undo_scope("Create XRecord");
        let dictionary = self.xrecord_dictionary_at_or_create(dictionary_path)?;
        if let Some(ObjectType::Dictionary(entries_map)) = self.doc.objects.get(&dictionary) {
            if entries_map.get(name).is_some() {
                return Err(format!("XRecord {name:?} already exists"));
            }
        }
        let handle = self.doc.allocate_handle();
        let mut record = XRecord::named(name);
        record.handle = handle;
        record.owner = dictionary;
        record.entries = entries;
        self.doc.objects.insert(handle, ObjectType::XRecord(record));
        if let Some(ObjectType::Dictionary(entries_map)) = self.doc.objects.get_mut(&dictionary) {
            entries_map.add_entry(name.to_string(), handle);
        }
        Ok(handle)
    }

    fn read_xrecord(
        &self,
        dictionary_path: &[&str],
        name: &str,
    ) -> Result<Vec<XRecordEntry>, String> {
        self.xrecord_entries(dictionary_path, name)
    }

    fn update_xrecord(
        &mut self,
        dictionary_path: &[&str],
        name: &str,
        entries: Vec<XRecordEntry>,
    ) -> Result<Handle, String> {
        self.ensure_undo_scope("Update XRecord");
        let dictionary = self.xrecord_dictionary_at(dictionary_path)?;
        let Some(ObjectType::Dictionary(entries_map)) = self.doc.objects.get(&dictionary) else {
            return Err(format!("dictionary {dictionary} does not exist"));
        };
        let handle = entries_map
            .get(name)
            .ok_or_else(|| format!("XRecord {name:?} does not exist"))?;
        match self.doc.objects.get_mut(&handle) {
            Some(ObjectType::XRecord(record)) => {
                record.entries = entries;
                Ok(handle)
            }
            _ => Err(format!("dictionary entry {name:?} is not an XRecord")),
        }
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
}

impl HeadlessHost {
    /// Create a real block definition from model-space entities, following the
    /// OCS block contract (BLOCK marker + owned entities + ENDBLK).
    fn create_block(
        &mut self,
        name: &str,
        entities: &[Handle],
        base_point: [f64; 3],
        erase_originals: bool,
        description: Option<&str>,
    ) -> Result<Handle, String> {
        if self.doc.block_records.get(name).is_some() {
            return Err(format!("block {name:?} already exists"));
        }
        let sources: Vec<EntityType> = entities
            .iter()
            .filter_map(|handle| self.doc.get_entity(*handle).cloned())
            .collect();
        if sources.is_empty() {
            return Err(format!("block {name:?} needs geometry"));
        }

        let br_handle = self.doc.allocate_handle();
        let block_handle = self.doc.allocate_handle();
        let end_handle = self.doc.allocate_handle();
        let base = ocs_plugin_api::host::acadrust::types::Vector3::new(
            base_point[0],
            base_point[1],
            base_point[2],
        );

        let mut record = BlockRecord::new(name);
        record.handle = br_handle;
        record.block_entity_handle = block_handle;
        record.block_end_handle = end_handle;
        record.base_point = base;
        if let Some(description) = description {
            record.description = description.to_string();
        }
        self.doc
            .block_records
            .add(record)
            .map_err(|error| error.to_string())?;

        let mut marker = Block::new(name, base);
        marker.common.handle = block_handle;
        marker.common.owner_handle = br_handle;
        marker.description = description.unwrap_or("").to_string();
        self.doc
            .add_entity(EntityType::Block(marker))
            .map_err(|error| error.to_string())?;

        for mut entity in sources {
            entity.common_mut().handle = Handle::NULL;
            entity.common_mut().owner_handle = br_handle;
            self.doc
                .add_entity(entity)
                .map_err(|error| error.to_string())?;
        }

        let mut end = BlockEnd::new();
        end.common.handle = end_handle;
        end.common.owner_handle = br_handle;
        self.doc
            .add_entity(EntityType::BlockEnd(end))
            .map_err(|error| error.to_string())?;

        if erase_originals {
            for handle in entities {
                self.doc.remove_entity(*handle);
            }
        }
        Ok(br_handle)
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

fn query_string(query: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":\"");
    let start = query.find(&needle)? + needle.len();
    let rest = &query[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

// ---------------------------------------------------------------------------
// Demo builders
// ---------------------------------------------------------------------------

/// Build result: a human-readable error message.
pub type BuildResult<T> = Result<T, String>;

/// Tree system (Baum): riser + DN100 main + 4 tapering branches, 4 sprinklers
/// each at 3 m spacing, elevation 4 m, 5 bar supply.
pub fn build_tree() -> BuildResult<HeadlessHost> {
    let mut host = HeadlessHost::new();
    ensure_setup(&mut host)?;
    let z = 4.0;

    pipe(&mut host, "F", 100, &[[0.0, 0.0, 0.0], [0.0, 0.0, z]])?;
    pipe(&mut host, "H", 100, &[[0.0, 0.0, z], [20.0, 0.0, z]])?;

    let mut sprinklers = Vec::new();
    for x in [5.0, 10.0, 15.0, 20.0] {
        // Branch line (Strangrohr): DN32 near the main, DN25 after 6 m.
        pipe(&mut host, "R", 32, &[[x, 0.0, z], [x, 6.0, z]])?;
        pipe(&mut host, "R", 25, &[[x, 6.0, z], [x, 12.0, z]])?;
        for y in [3.0, 6.0, 9.0, 12.0] {
            sprinklers.push([x, y, z]);
        }
    }
    sprinklers_at(&mut host, &sprinklers)?;
    supply(&mut host, 5.0, [0.0, 0.0, 0.0])?;
    seed_supply_project(&mut host, "demo tree", 5.0)?;

    // Remote corner: the four sprinklers on the farthest branch (x = 20 m).
    let area: Vec<_> = sprinklers
        .iter()
        .filter(|point| point[0] == 20.0)
        .map(|point| sprinkler_handle_at(&host, *point))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "tree: remote sprinkler handle missing".to_string())?;
    design_area(&mut host, "1", &area)?;

    finish(host)
}

/// Dry pipe system for the water delivery time (`SPRI_DELIVERY`), NFPA 13
/// ordinary hazard group 2.
///
/// Supply 5.0 bar at the origin; DN100 riser to 4.5 m with the dry pipe valve
/// at 1.2 m; DN100 main 30 m long; six branch lines each side (x = 5 … 30 m),
/// DN32 for the first 6 m and DN25 for the last 6 m, four K80 sprinklers per
/// line at 3 m (48 sprinklers). Design area 1: the twelve sprinklers of the
/// three farthest lines on the +y side. Project data: NFPA 13, dry, OH2,
/// 8.1 mm/min over 139 m² (0.20 gpm/ft² over 1500 ft²).
pub fn build_dry() -> BuildResult<HeadlessHost> {
    let mut host = HeadlessHost::new();
    ensure_setup(&mut host)?;
    let z = 4.5;

    pipe(&mut host, "F", 100, &[[0.0, 0.0, 0.0], [0.0, 0.0, z]])?;
    pipe(&mut host, "H", 100, &[[0.0, 0.0, z], [30.0, 0.0, z]])?;
    let mut sprinklers = Vec::new();
    for x in [5.0, 10.0, 15.0, 20.0, 25.0, 30.0] {
        for side in [1.0, -1.0] {
            pipe(&mut host, "R", 32, &[[x, 0.0, z], [x, 6.0 * side, z]])?;
            pipe(
                &mut host,
                "R",
                25,
                &[[x, 6.0 * side, z], [x, 12.0 * side, z]],
            )?;
            for y in [3.0, 6.0, 9.0, 12.0] {
                sprinklers.push([x, y * side, z]);
            }
        }
    }
    sprinklers_at(&mut host, &sprinklers)?;
    dispatch(
        &mut host,
        &format!(
            "SPRI_VALVE_APPLY dry|0|1||{}",
            format_point([0.0, 0.0, 1.2])
        ),
    )?;
    supply(&mut host, 5.0, [0.0, 0.0, 0.0])?;
    seed_supply_project(&mut host, "demo dry", 5.0)?;

    let area: Vec<_> = sprinklers
        .iter()
        .filter(|point| point[0] >= 20.0 && point[1] > 0.0)
        .map(|point| sprinkler_handle_at(&host, *point))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "dry: remote sprinkler handle missing".to_string())?;
    design_area(&mut host, "1", &area)?;

    let mut project = persist::load_project(&host)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "dry: project record missing".to_string())?;
    project.header.hazard_class = "OH2".to_string();
    project.header.design_density_mm_min = 8.1;
    project.header.design_area_m2 = 139.0;
    let settings = spri_ocs::setup::dialog::PluginSettings {
        standard: spri_ocs::setup::dialog::Standard::Nfpa,
        system: spri_ocs::setup::dialog::SystemType::Dry,
        ..Default::default()
    };
    project.legacy.insert(
        spri_ocs::setup::SETTINGS_KEY.to_string(),
        serde_json::to_value(settings).map_err(|error| error.to_string())?,
    );
    persist::save_project(&mut host, &project).map_err(|error| error.to_string())?;

    finish(host)
}

/// Grid system (Gitter): two DN65 cross mains 12 m apart, five DN32 branch
/// lines, four sprinklers per branch, supply at one cross-main end.
pub fn build_grid() -> BuildResult<HeadlessHost> {
    let mut host = HeadlessHost::new();
    ensure_setup(&mut host)?;

    // Cross mains (Verteilerleitung).
    pipe(&mut host, "V", 65, &[[0.0, 0.0, 0.0], [0.0, 12.0, 0.0]])?;
    pipe(&mut host, "V", 65, &[[12.0, 0.0, 0.0], [12.0, 12.0, 0.0]])?;

    let mut sprinklers = Vec::new();
    for y in [0.0, 3.0, 6.0, 9.0, 12.0] {
        pipe(&mut host, "R", 32, &[[0.0, y, 0.0], [12.0, y, 0.0]])?;
        for x in [2.4, 4.8, 7.2, 9.6] {
            sprinklers.push([x, y, 0.0]);
        }
    }
    sprinklers_at(&mut host, &sprinklers)?;
    supply(&mut host, 5.0, [0.0, 0.0, 0.0])?;
    seed_supply_project(&mut host, "demo grid", 5.0)?;

    // Remote corner: the two branch lines farthest from the supply end.
    let area: Vec<_> = sprinklers
        .iter()
        .filter(|point| point[1] >= 9.0)
        .map(|point| sprinkler_handle_at(&host, *point))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "grid: remote sprinkler handle missing".to_string())?;
    design_area(&mut host, "1", &area)?;

    finish(host)
}

/// Loop system (Ring): rectangular DN80 ring main 15 m × 12 m, six DN32
/// branch lines with three sprinklers each, supply at one corner.
pub fn build_loop() -> BuildResult<HeadlessHost> {
    let mut host = HeadlessHost::new();
    ensure_setup(&mut host)?;

    // Ring main (Ringhauptleitung), closed.
    pipe(
        &mut host,
        "V",
        80,
        &[
            [0.0, 0.0, 0.0],
            [15.0, 0.0, 0.0],
            [15.0, 12.0, 0.0],
            [0.0, 12.0, 0.0],
            [0.0, 0.0, 0.0],
        ],
    )?;

    let mut sprinklers = Vec::new();
    for x in [2.5, 7.5, 12.5] {
        // Bottom branches, into the ring interior.
        pipe(&mut host, "R", 32, &[[x, 0.0, 0.0], [x, 3.6, 0.0]])?;
        for y in [1.2, 2.4, 3.6] {
            sprinklers.push([x, y, 0.0]);
        }
        // Top branches, down from the top ring side.
        pipe(&mut host, "R", 32, &[[x, 12.0, 0.0], [x, 8.4, 0.0]])?;
        for y in [10.8, 9.6, 8.4] {
            sprinklers.push([x, y, 0.0]);
        }
    }
    sprinklers_at(&mut host, &sprinklers)?;
    supply(&mut host, 5.0, [0.0, 0.0, 0.0])?;
    seed_supply_project(&mut host, "demo loop", 5.0)?;

    // Remote corner: the six sprinklers on the two right-hand branches.
    let area: Vec<_> = sprinklers
        .iter()
        .filter(|point| point[0] == 12.5)
        .map(|point| sprinkler_handle_at(&host, *point))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "loop: remote sprinkler handle missing".to_string())?;
    design_area(&mut host, "1", &area)?;

    finish(host)
}

/// Symbol showcase: every element kind the plugin places, on a horizontal main, a vertical
/// riser and a branch line, for looking at the 2-D and 3-D symbols (not a hydraulic case).
pub fn build_symbols() -> BuildResult<HeadlessHost> {
    let mut host = HeadlessHost::new();
    ensure_setup(&mut host)?;
    let z = 4.0;
    pipe(&mut host, "F", 100, &[[0.0, 0.0, 0.0], [0.0, 0.0, z]])?;
    pipe(&mut host, "H", 100, &[[0.0, 0.0, z], [24.0, 0.0, z]])?;
    pipe(&mut host, "R", 32, &[[20.0, 0.0, z], [20.0, 8.0, z]])?;
    supply(&mut host, 5.0, [0.0, 0.0, 0.0])?;
    // The riser carries a gate valve (vertical alignment).
    dispatch(
        &mut host,
        "SPRI_VALVE_APPLY gate|0|1||0.000000,0.000000,2.000000",
    )?;
    for (kind, x) in [
        ("gate", 2.0),
        ("butterfly", 4.0),
        ("wet", 6.0),
        ("dry", 8.0),
        ("deluge", 10.0),
        ("check", 12.0),
    ] {
        dispatch(
            &mut host,
            &format!("SPRI_VALVE_APPLY {kind}|0|1||{}", format_point([x, 0.0, z])),
        )?;
    }
    let before = host.errors.len();
    spri_ocs::features::dispatch(
        &mut host,
        &format!(
            "SPRI_PUMP_APPLY ||2900|0:8,1000:6,2000:3|{}",
            format_point([15.0, 0.0, z])
        ),
    );
    if host.errors.len() > before {
        return Err(host.errors[before..].join("; "));
    }
    for (kind, y) in [("pendant", 2.0), ("upright", 4.0), ("sidewall", 6.0)] {
        dispatch(
            &mut host,
            &format!(
                "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|{kind}|{}",
                format_point([20.0, y, z])
            ),
        )?;
    }
    finish(host)
}

fn finish(host: HeadlessHost) -> BuildResult<HeadlessHost> {
    if !host.errors.is_empty() {
        return Err(host.errors.join("; "));
    }
    Ok(host)
}

fn ensure_setup(host: &mut HeadlessHost) -> BuildResult<()> {
    setup::bootstrap(host).map_err(|error| format!("SPRI_SETUP: {error}"))?;
    Ok(())
}

fn dispatch(host: &mut HeadlessHost, command: &str) -> BuildResult<()> {
    let before = host.errors.len();
    if !spri_ocs::draw::dispatch(host, command) && !spri_ocs::calc::dispatch(host, command) {
        return Err(format!("unhandled plugin command {command:?}"));
    }
    let errors = host.errors[before..].join("; ");
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Draw a pipe run (one `LINE` per point pair).
fn pipe(host: &mut HeadlessHost, role: &str, dn_mm: i32, points: &[[f64; 3]]) -> BuildResult<()> {
    let mut command = format!("SPRI_PIPE_APPLY {role}|{dn_mm}|DIN");
    for point in points {
        command.push('|');
        command.push_str(&format_point(*point));
    }
    dispatch(host, &command)
}

/// Place sprinklers (K80, exponent 0.5, 0.5 bar minimum, pendant).
fn sprinklers_at(host: &mut HeadlessHost, points: &[[f64; 3]]) -> BuildResult<()> {
    let mut command = "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant".to_string();
    for point in points {
        command.push('|');
        command.push_str(&format_point(*point));
    }
    dispatch(host, &command)
}

/// Place the fixed-pressure supply symbol.
fn supply(host: &mut HeadlessHost, pressure_bar: f64, point: [f64; 3]) -> BuildResult<()> {
    dispatch(
        host,
        &format!("SPRI_SUPPLY_APPLY {pressure_bar}|{}", format_point(point)),
    )
}

/// Create the design area from sprinkler handles.
fn design_area(host: &mut HeadlessHost, number: &str, handles: &[Handle]) -> BuildResult<()> {
    let list = handles
        .iter()
        .map(|handle| handle.value().to_string())
        .collect::<Vec<_>>()
        .join(",");
    dispatch(host, &format!("SPRI_DESIGNAREA_APPLY {number}|{list}"))
}

fn format_point(point: [f64; 3]) -> String {
    format!("{:.6},{:.6},{:.6}", point[0], point[1], point[2])
}

/// Find the sprinkler insert at exactly `point` (metres).
pub fn sprinkler_handle_at(host: &HeadlessHost, point: [f64; 3]) -> Option<Handle> {
    host.doc.entities().find_map(|entity| match entity {
        EntityType::Insert(insert)
            if matches!(
                persist::read_stamp(host, entity.common().handle),
                Ok(Some(EntityStamp::Emitter(_)))
            ) && distance(
                [
                    insert.insert_point.x,
                    insert.insert_point.y,
                    insert.insert_point.z,
                ],
                point,
            ) < 1e-6 =>
        {
            Some(entity.common().handle)
        }
        _ => None,
    })
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Find the supply stamp written by `SPRI_SUPPLY_APPLY`.
///
/// Inserts are identified by their XDATA stamp, not their block name: the
/// symbol libraries use role blocks (`SPRI_SYM_<LIB>_SUPPLY`) and the legacy
/// `SPRI_SUPPLY` block is only a fallback for old drawings.
fn supply_id(host: &HeadlessHost) -> Option<SupplyId> {
    host.doc.entities().find_map(|entity| {
        if let Ok(Some(EntityStamp::Supply(stamp))) =
            persist::read_stamp(host, entity.common().handle)
        {
            return Some(stamp.id);
        }
        None
    })
}

/// Seed the NOD project record with the supply's authoritative pressure.
///
/// The drawing commands stamp only the symbol; the model's `Supply` (kind and
/// pressure) is authoritative in the project record, exactly as the plugin
/// documents it.
fn seed_supply_project(host: &mut HeadlessHost, title: &str, pressure_bar: f64) -> BuildResult<()> {
    let id = supply_id(host).ok_or_else(|| format!("{title}: supply stamp missing"))?;
    let mut project = Project::new();
    project.header.project_number = title.to_string();
    let mut supply = Supply::new(id, "E0", NodeId::new());
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(pressure_bar));
    project.network.insert_supply(supply);
    persist::save_project(host, &project).map_err(|error| error.to_string())
}

// ---------------------------------------------------------------------------
// DXF / DWG output
// ---------------------------------------------------------------------------

/// Write the drawing as DXF (the OCS codec's writer).
pub fn write_dxf(path: &Path, host: &HeadlessHost) -> BuildResult<()> {
    let bytes = ocs_plugin_api::host::document::DxfWriter::new(&host.doc)
        .write_to_vec()
        .map_err(|error| format!("DXF write: {error}"))?;
    std::fs::write(path, bytes).map_err(|error| format!("write {}: {error}", path.display()))
}

/// Write the drawing as DWG, when the codec can encode it.
pub fn write_dwg(path: &Path, host: &HeadlessHost) -> BuildResult<()> {
    let bytes = ocs_plugin_api::host::document::DwgWriter::write_to_vec(&host.doc)
        .map_err(|error| format!("DWG write: {error}"))?;
    std::fs::write(path, bytes).map_err(|error| format!("write {}: {error}", path.display()))
}

/// Read a DXF back through the OCS codec.
pub fn read_dxf(path: &Path) -> BuildResult<Document> {
    ocs_plugin_api::host::document::DxfReader::from_file(path)
        .map_err(|error| format!("DXF open: {error}"))?
        .read()
        .map_err(|error| format!("DXF read: {error}"))
}
