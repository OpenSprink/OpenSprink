//! Tests for the drawing-persistence module.
//!
//! The `MockHost` copies the minimal in-process host from `lib.rs` and adds
//! record/XRecord storage plus
//! `query_entities`, so the module's public API can run end to end. The
//! `DocumentHost` at the bottom backs the same API with a real OCS document
//! and is used for the DXF save → load round-trip.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::io::Cursor;

use ocs_plugin_api::host::acadrust::objects::{Dictionary, ObjectType, XRecord};
use ocs_plugin_api::host::acadrust::{AppId, DxfReader, DxfWriter, Line};
use ocs_plugin_api::host::{
    Document, DocumentReader, EntityPage, EntityType, ExtendedDataRecord, Handle, HostApi,
    InteractiveCommand, ReaderEntity, XRecordEntry, XRecordRead, XRecordUpdate,
};
use spri_model::{
    DesignAreaId, EmitterId, GeometrySource, PipeId, PipeRole, Project, SupplyId, ValveId,
    ValveKind,
};

use super::find::find_stamped_entities_paged;
use super::project::{decode_project_entries, encode_project_entries};
use super::*;

fn extra() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert("vendor".to_string(), "acme".to_string());
    map
}

fn all_stamps() -> Vec<EntityStamp> {
    vec![
        EntityStamp::Pipe(PipeStamp {
            id: PipeId::new(),
            role: Some(PipeRole::Strangrohr),
            nominal_dn_mm: Some(50),
            series: Some("AQUA-01".to_string()),
            geometry: Some(GeometrySource::RuleGenerated("arm-over".to_string())),
            run: Some(PipeId::new()),
            extra: extra(),
        }),
        EntityStamp::Emitter(EmitterStamp {
            id: EmitterId::new(),
            k_factor_lpm_bar_n: Some(80.0),
            min_pressure_bar: Some(1.0),
            active: Some(true),
            design_area_number: Some("1".to_string()),
            extra: extra(),
        }),
        EntityStamp::Valve(ValveStamp {
            id: ValveId::new(),
            kind: Some(ValveKind::WetAlarm),
            extra: extra(),
        }),
        EntityStamp::Supply(SupplyStamp {
            id: SupplyId::new(),
            kind: Some(SupplyKindToken::Curve),
            extra: extra(),
        }),
        EntityStamp::Pump(PumpStamp {
            id: spri_model::PumpId::new(),
            extra: extra(),
        }),
        EntityStamp::Area(AreaStamp {
            id: DesignAreaId::new(),
            number: Some("Deckenschutz".to_string()),
            extra: extra(),
        }),
        EntityStamp::Result(ResultStamp {
            id: Some(uuid::Uuid::new_v4()),
            extra: extra(),
        }),
        EntityStamp::Result(ResultStamp {
            id: None,
            extra: BTreeMap::new(),
        }),
    ]
}

#[test]
fn every_stamp_kind_round_trips_through_xdata() {
    for stamp in all_stamps() {
        let record = stamp.to_record();
        assert_eq!(record.application_name, XDATA_APP);
        assert_eq!(
            record.values.first(),
            Some(&ocs_plugin_api::host::XDataValue::String(format!(
                "v={STAMP_VERSION}"
            )))
        );
        let back = EntityStamp::from_record(&record).expect("stamp must parse");
        assert_eq!(back, stamp);
        assert_eq!(back.kind(), stamp.kind());
        assert_eq!(back.id(), stamp.id());
    }
}

#[test]
fn old_supply_stamp_with_element_pump_loads_as_a_pump() {
    let id = spri_model::PumpId::new();
    let mut record = ExtendedDataRecord::new(XDATA_APP);
    for token in [
        format!("v={STAMP_VERSION}"),
        "kind=supply".to_string(),
        format!("id={}", id.as_uuid()),
        "element=pump".to_string(),
        "speed=1.2".to_string(),
    ] {
        record.add_value(ocs_plugin_api::host::XDataValue::String(token));
    }
    let back = EntityStamp::from_record(&record).expect("old pump stamp must parse");
    match back {
        EntityStamp::Pump(stamp) => {
            assert_eq!(stamp.id, id);
            assert_eq!(stamp.extra.get("speed"), Some(&"1.2".to_string()));
            assert_eq!(stamp.extra.get("element"), Some(&"pump".to_string()));
        }
        other => panic!("expected pump, got {other:?}"),
    }
}

#[test]
fn unknown_keys_are_preserved_and_reemitted() {
    let stamp = EntityStamp::Pipe(PipeStamp {
        id: PipeId::new(),
        role: None,
        nominal_dn_mm: None,
        series: None,
        geometry: None,
        run: None,
        extra: extra(),
    });
    let record = stamp.to_record();
    let back = EntityStamp::from_record(&record).expect("stamp must parse");
    match &back {
        EntityStamp::Pipe(pipe) => assert_eq!(pipe.extra.get("vendor"), Some(&"acme".to_string())),
        other => panic!("expected pipe, got {other:?}"),
    }
    // Re-emitting keeps the unknown field.
    let again = back.to_record();
    assert!(again.values.iter().any(|value| matches!(
        value,
        ocs_plugin_api::host::XDataValue::String(token) if token == "vendor=acme"
    )));
}

#[test]
fn malformed_stamps_are_typed_errors_not_panics() {
    fn record(values: &[&str]) -> ExtendedDataRecord {
        let mut record = ExtendedDataRecord::new(XDATA_APP);
        for value in values {
            record.add_value(ocs_plugin_api::host::XDataValue::String(
                (*value).to_string(),
            ));
        }
        record
    }

    // Empty / no version.
    assert!(matches!(
        EntityStamp::from_record(&record(&[])),
        Err(PersistError::MissingVersion)
    ));

    // Wrong application.
    let mut wrong = record(&["v=1", "kind=pipe"]);
    wrong.application_name = "OTHER_APP".to_string();
    assert!(matches!(
        EntityStamp::from_record(&wrong),
        Err(PersistError::WrongApplication { .. })
    ));

    // Future version.
    assert!(matches!(
        EntityStamp::from_record(&record(&["v=9", "kind=pipe"])),
        Err(PersistError::UnsupportedStampVersion { found: 9, .. })
    ));

    // Unknown kind.
    assert!(matches!(
        EntityStamp::from_record(&record(&["v=1", "kind=gizmo"])),
        Err(PersistError::UnknownKind(kind)) if kind == "gizmo"
    ));

    // Required id missing.
    assert!(matches!(
        EntityStamp::from_record(&record(&["v=1", "kind=pipe"])),
        Err(PersistError::MissingField { key: "id", .. })
    ));

    // Malformed UUID.
    assert!(matches!(
        EntityStamp::from_record(&record(&["v=1", "kind=pipe", "id=not-a-uuid"])),
        Err(PersistError::InvalidValue { key: "id", .. })
    ));

    // Non-string value.
    let mut non_string = record(&["v=1", "kind=pipe"]);
    non_string.add_value(ocs_plugin_api::host::XDataValue::Integer32(7));
    assert!(matches!(
        EntityStamp::from_record(&non_string),
        Err(PersistError::NonStringValue)
    ));

    // Token without `=` after the version.
    assert!(matches!(
        EntityStamp::from_record(&record(&["v=1", "kind=pipe", "loose"])),
        Err(PersistError::MalformedField { .. })
    ));

    // Bad typed value.
    let mut emitter = record(&[
        "v=1",
        "kind=emitter",
        "id=00000000-0000-0000-0000-000000000001",
        "k=not-a-number",
    ]);
    emitter.application_name = XDATA_APP.to_string();
    assert!(matches!(
        EntityStamp::from_record(&emitter),
        Err(PersistError::InvalidValue { key: "k", .. })
    ));
}

#[test]
fn checksum_matches_the_standard_crc32_vector() {
    // The canonical CRC-32/IEEE check value for "123456789".
    assert_eq!(project_checksum(b"123456789"), 0xCBF4_3926);
}

#[test]
fn bare_v1_version_token_is_accepted_for_compatibility() {
    let id = PipeId::new();
    let mut record = ExtendedDataRecord::new(XDATA_APP);
    record.add_value(ocs_plugin_api::host::XDataValue::String("v1".to_string()));
    record.add_value(ocs_plugin_api::host::XDataValue::String(
        "kind=pipe".to_string(),
    ));
    record.add_value(ocs_plugin_api::host::XDataValue::String(format!("id={id}")));
    let stamp = EntityStamp::from_record(&record).expect("bare v1 must parse");
    assert_eq!(stamp.id(), Some(id.as_uuid()));
}

#[test]
fn chunking_handles_every_boundary() {
    assert_eq!(
        chunk_text("", 10).expect("empty text"),
        Vec::<String>::new()
    );
    assert_eq!(chunk_text("a", 10).expect("one char"), vec!["a"]);
    assert_eq!(
        chunk_text("0123456789", 10).expect("exactly limit"),
        vec!["0123456789"]
    );
    let split = chunk_text("0123456789a", 10).expect("limit + 1");
    assert_eq!(split, vec!["0123456789", "a"]);
    assert!(matches!(
        chunk_text("a", 0),
        Err(PersistError::ZeroChunkLimit)
    ));
    assert_eq!(
        chunk_text("", 0).expect("empty at zero"),
        Vec::<String>::new()
    );

    // Unicode scalar values, not bytes, define the boundary.
    let unicode = "äöüß";
    assert_eq!(
        chunk_text(unicode, 2).expect("unicode"),
        vec!["äö".to_string(), "üß".to_string()]
    );
}

#[test]
fn five_megabyte_text_chunks_and_joins_exactly() {
    let text = "x".repeat(5 * 1024 * 1024);
    let chunks = chunk_text(&text, PROJECT_CHUNK_CHARS).expect("5 MB must chunk");
    assert_eq!(
        chunks.len(),
        text.len().div_ceil(PROJECT_CHUNK_CHARS),
        "one chunk per 2000 characters"
    );
    assert!(chunks
        .iter()
        .all(|chunk| chunk.chars().count() <= PROJECT_CHUNK_CHARS));
    assert_eq!(join_chunks(&chunks), text);

    // The full record envelope (headers + checksum) survives at 5 MB too.
    let entries = encode_project_entries(&text).expect("5 MB record must encode");
    assert_eq!(
        decode_project_entries(&entries).expect("5 MB record must decode"),
        text
    );
}

#[test]
fn project_record_survives_chunking_and_checksum() {
    // Make the JSON comfortably larger than one chunk.
    let mut project = Project::new();
    project.tables = spri_catalog::project_tables::native_default_tables();
    project.header.project_number = "P-42".to_string();
    project.header.object_name = "x".repeat(4_500);

    let json = project.to_json().expect("serialize");
    assert!(json.chars().count() > PROJECT_CHUNK_CHARS);

    let entries = encode_project_entries(&json).expect("encode");
    let decoded = decode_project_entries(&entries).expect("decode");
    assert_eq!(decoded, json);
}

#[test]
fn missing_and_corrupt_project_chunks_are_errors() {
    let mut project = Project::new();
    project.header.object_name = "x".repeat(4_500);
    let json = project.to_json().expect("serialize");
    let entries = encode_project_entries(&json).expect("encode");

    // Missing final chunk: the header still claims the full count.
    let mut missing = entries.clone();
    missing.pop();
    assert!(matches!(
        decode_project_entries(&missing),
        Err(PersistError::ChunkCountMismatch { .. })
    ));

    // Same length, different content → checksum error.
    let mut corrupt = entries.clone();
    let last = corrupt.last_mut().expect("record has entries");
    if let ocs_plugin_api::host::XRecordValue::String(token) = &mut last.value {
        let replacement = token.replacen("model=x", "model=y", 1);
        *token = replacement;
    }
    assert!(matches!(
        decode_project_entries(&corrupt),
        Err(PersistError::ChecksumMismatch { .. })
    ));

    // Truncated length header.
    let mut short = entries.clone();
    for entry in &mut short {
        if let ocs_plugin_api::host::XRecordValue::String(token) = &mut entry.value {
            if token.starts_with("length=") {
                *token = "length=1".to_string();
            }
        }
    }
    assert!(matches!(
        decode_project_entries(&short),
        Err(PersistError::LengthMismatch { .. })
    ));

    // Unknown envelope schema.
    let mut future = entries;
    for entry in &mut future {
        if let ocs_plugin_api::host::XRecordValue::String(token) = &mut entry.value {
            if token.starts_with("schema=") {
                *token = "schema=spri-ocs/9".to_string();
            }
        }
    }
    assert!(matches!(
        decode_project_entries(&future),
        Err(PersistError::UnsupportedProjectSchema { .. })
    ));
}

#[test]
fn migration_hook_accepts_v1_and_refuses_unknown() {
    let mut project = Project::new();
    project.tables = spri_catalog::project_tables::native_default_tables();
    let json = project.to_json().expect("serialize");
    assert_eq!(
        migrate_project(PROJECT_RECORD_VERSION, &json).expect("v1"),
        project
    );
    assert!(matches!(
        migrate_project(99, &json),
        Err(PersistError::UnsupportedProjectSchema { .. })
    ));
}

// ---------------------------------------------------------------------------
// Mock host (copied from `lib.rs` tests, extended with record storage)
// ---------------------------------------------------------------------------

struct MockHost {
    doc: Document,
    info: Vec<String>,
    errors: Vec<String>,
    records: HashMap<(Handle, String), ExtendedDataRecord>,
    xrecords: HashMap<(String, String), Vec<XRecordEntry>>,
    entities: Vec<EntityType>,
    page_size: Option<usize>,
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
            entities: Vec::new(),
            page_size: None,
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

    fn add_line(&mut self) -> Handle {
        let handle = self.allocate();
        let mut line = Line::from_coords(0.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        line.common.handle = handle;
        self.entities.push(EntityType::Line(line));
        handle
    }

    fn add_stamped_line(&mut self, stamp: &EntityStamp) -> Handle {
        let handle = self.add_line();
        let record = stamp.to_record();
        self.records
            .insert((handle, record.application_name.clone()), record.clone());
        if let Some(EntityType::Line(line)) = self
            .entities
            .iter_mut()
            .find(|entity| entity.common().handle == handle)
        {
            line.common.extended_data.upsert_record(record);
        }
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

    fn add_entity(&mut self, _entity: EntityType) -> Handle {
        self.add_line()
    }

    fn bump_geometry(&mut self) {}

    fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
        self.records.get(&(handle, app_name.to_string()))
    }

    fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
        if !self.entities.iter().any(|e| e.common().handle == handle) {
            return false;
        }
        self.records
            .insert((handle, record.application_name.clone()), record);
        true
    }

    fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
        self.records
            .remove(&(handle, app_name.to_string()))
            .is_some()
    }

    fn push_undo(&mut self, _label: &str) {}

    fn query_entities(&mut self, query: &str) -> Result<EntityPage, String> {
        let offset = query_number(query, "offset").unwrap_or(0) as usize;
        let limit = query_number(query, "limit").unwrap_or(100) as usize;
        let page = self.page_size.unwrap_or(limit).min(limit).max(1);

        let matching: Vec<EntityType> = self
            .entities
            .iter()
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
        let end = (offset + page).min(total);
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

    // Batched XRecord calls, so `save_project`/`load_project` exercise the
    // preferred v13 path instead of only the single-record fallback.
    fn read_xrecords(
        &self,
        reads: &[XRecordRead],
    ) -> Result<Vec<Result<Vec<XRecordEntry>, String>>, String> {
        Ok(reads
            .iter()
            .map(|read| {
                self.read_xrecord(
                    &read
                        .dictionary_path
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>(),
                    &read.name,
                )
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
                self.update_xrecord(
                    &update
                        .dictionary_path
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>(),
                    &update.name,
                    update.entries.clone(),
                )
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
        let key = (dictionary_path.join("/"), name.to_string());
        match self.xrecords.get_mut(&key) {
            Some(slot) => {
                *slot = entries;
                Ok(Handle::new(0x900))
            }
            None => Err("xrecord not found".to_string()),
        }
    }

    fn delete_xrecord(
        &mut self,
        dictionary_path: &[&str],
        name: &str,
    ) -> Result<ocs_plugin_api::host::XRecord, String> {
        self.xrecords
            .remove(&(dictionary_path.join("/"), name.to_string()))
            .map(|entries| {
                let mut record = ocs_plugin_api::host::XRecord::new();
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

#[test]
fn mock_host_round_trips_stamps_and_project() {
    let mut host = MockHost::default();
    let stamp = all_stamps().remove(0);
    let handle = host.add_line();
    write_stamp(&mut host, handle, &stamp).expect("write stamp");
    assert_eq!(
        read_stamp(&host, handle).expect("read stamp"),
        Some(stamp.clone())
    );
    assert!(remove_stamp(&mut host, handle).expect("remove stamp"));
    assert_eq!(read_stamp(&host, handle).expect("read after remove"), None);

    assert!(matches!(
        write_stamp(&mut host, Handle::new(0xDEAD), &stamp),
        Err(PersistError::HostRefused { .. })
    ));

    // Missing project on a fresh drawing.
    assert!(load_project(&host).expect("load missing").is_none());

    let mut project = Project::new();
    project.tables = spri_catalog::project_tables::native_default_tables();
    project.header.project_number = "P-42".to_string();
    project.header.object_name = "x".repeat(5_000);
    save_project(&mut host, &project).expect("save project");
    assert_eq!(
        load_project(&host).expect("load project"),
        Some(project.clone())
    );

    // Overwrite in place (create must not be used for an existing record).
    project.header.project_number = "P-43".to_string();
    save_project(&mut host, &project).expect("overwrite project");
    assert_eq!(
        load_project(&host).expect("load overwritten"),
        Some(project)
    );
}

#[test]
fn discovery_pages_through_every_stamped_entity() {
    let mut host = MockHost::default();
    let stamps = all_stamps();
    let handles: Vec<Handle> = stamps
        .iter()
        .map(|stamp| host.add_stamped_line(stamp))
        .collect();
    host.page_size = Some(2);

    let found = find_stamped_entities_paged(&mut host, 2).expect("discovery");
    assert_eq!(found.len(), stamps.len());
    assert_eq!(
        found.iter().map(|item| item.handle).collect::<Vec<_>>(),
        handles
    );
    assert_eq!(
        found
            .iter()
            .map(|item| item.stamp.clone())
            .collect::<Vec<_>>(),
        stamps
    );
}

// ---------------------------------------------------------------------------
// Real document + DXF save → load round-trip
// ---------------------------------------------------------------------------

/// Minimal `HostApi` over a real OCS [`Document`], enough for this module.
struct DocumentHost {
    doc: Document,
}

impl Default for DocumentHost {
    fn default() -> Self {
        Self {
            doc: Document::new(),
        }
    }
}

impl DocumentHost {
    fn from_document(doc: Document) -> Self {
        Self { doc }
    }

    fn dictionary_handle(&self, path: &[&str]) -> Option<Handle> {
        let mut current = self.doc.header.named_objects_dict_handle;
        for part in path {
            let dictionary = match self.doc.objects.get(&current)? {
                ObjectType::Dictionary(dictionary) => dictionary,
                _ => return None,
            };
            current = dictionary.get(part)?;
        }
        Some(current)
    }

    fn ensure_dictionary_path(&mut self, path: &[&str]) -> Handle {
        let mut current = self.doc.ensure_named_objects_dictionary();
        for part in path {
            let existing = match self.doc.objects.get(&current) {
                Some(ObjectType::Dictionary(dictionary)) => dictionary.get(part),
                _ => None,
            };
            if let Some(handle) = existing {
                current = handle;
                continue;
            }
            let handle = self.doc.allocate_handle();
            let mut dictionary = Dictionary::new();
            dictionary.handle = handle;
            dictionary.owner = current;
            self.doc
                .objects
                .insert(handle, ObjectType::Dictionary(dictionary));
            if let Some(ObjectType::Dictionary(parent)) = self.doc.objects.get_mut(&current) {
                parent.insert(*part, handle);
            }
            current = handle;
        }
        current
    }
}

impl HostApi for DocumentHost {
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
        self.doc.add_entity(entity).expect("add entity")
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
        let registered = self.doc.app_ids.get(XDATA_APP).is_some();
        if !registered {
            let _ = self.doc.app_ids.add(AppId::new(XDATA_APP));
        }
        match self.doc.get_entity_mut(handle) {
            Some(entity) => {
                entity.common_mut().extended_data.upsert_record(record);
                true
            }
            None => false,
        }
    }

    fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
        match self.doc.get_entity_mut(handle) {
            Some(entity) => entity
                .common_mut()
                .extended_data
                .remove_record(app_name)
                .is_some(),
            None => false,
        }
    }

    fn push_undo(&mut self, _label: &str) {}

    fn set_dirty(&mut self) {}

    fn push_info(&mut self, _msg: &str) {}

    fn push_output(&mut self, _msg: &str) {}

    fn push_error(&mut self, _msg: &str) {}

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

    fn create_xrecord(
        &mut self,
        dictionary_path: &[&str],
        name: &str,
        entries: Vec<XRecordEntry>,
    ) -> Result<Handle, String> {
        let dictionary_handle = self.ensure_dictionary_path(dictionary_path);
        if let Some(ObjectType::Dictionary(dictionary)) = self.doc.objects.get(&dictionary_handle) {
            if dictionary.get(name).is_some() {
                return Err("already exists".to_string());
            }
        }
        let handle = self.doc.allocate_handle();
        let mut record = XRecord::named(name);
        record.handle = handle;
        record.owner = dictionary_handle;
        record.entries = entries;
        self.doc.objects.insert(handle, ObjectType::XRecord(record));
        if let Some(ObjectType::Dictionary(dictionary)) =
            self.doc.objects.get_mut(&dictionary_handle)
        {
            dictionary.insert(name, handle);
        }
        Ok(handle)
    }

    fn read_xrecord(
        &self,
        dictionary_path: &[&str],
        name: &str,
    ) -> Result<Vec<XRecordEntry>, String> {
        let dictionary_handle = self
            .dictionary_handle(dictionary_path)
            .ok_or_else(|| "dictionary not found".to_string())?;
        let record_handle = match self.doc.objects.get(&dictionary_handle) {
            Some(ObjectType::Dictionary(dictionary)) => dictionary
                .get(name)
                .ok_or_else(|| "record not found".to_string())?,
            _ => return Err("not a dictionary".to_string()),
        };
        match self.doc.objects.get(&record_handle) {
            Some(ObjectType::XRecord(record)) => Ok(record.entries.clone()),
            _ => Err("not an XRecord".to_string()),
        }
    }

    fn update_xrecord(
        &mut self,
        dictionary_path: &[&str],
        name: &str,
        entries: Vec<XRecordEntry>,
    ) -> Result<Handle, String> {
        let dictionary_handle = self
            .dictionary_handle(dictionary_path)
            .ok_or_else(|| "dictionary not found".to_string())?;
        let record_handle = match self.doc.objects.get(&dictionary_handle) {
            Some(ObjectType::Dictionary(dictionary)) => dictionary
                .get(name)
                .ok_or_else(|| "record not found".to_string())?,
            _ => return Err("not a dictionary".to_string()),
        };
        match self.doc.objects.get_mut(&record_handle) {
            Some(ObjectType::XRecord(record)) => {
                record.entries = entries;
                Ok(record_handle)
            }
            _ => Err("not an XRecord".to_string()),
        }
    }

    fn delete_xrecord(
        &mut self,
        _dictionary_path: &[&str],
        _name: &str,
    ) -> Result<ocs_plugin_api::host::XRecord, String> {
        Err("not needed in this test host".to_string())
    }

    fn list_xrecords(&self, dictionary_path: &[&str]) -> Result<Vec<String>, String> {
        let dictionary_handle = self
            .dictionary_handle(dictionary_path)
            .ok_or_else(|| "dictionary not found".to_string())?;
        match self.doc.objects.get(&dictionary_handle) {
            Some(ObjectType::Dictionary(dictionary)) => Ok(dictionary
                .entries
                .iter()
                .map(|(name, _)| name.clone())
                .collect()),
            _ => Err("not a dictionary".to_string()),
        }
    }
}

#[test]
fn real_dxf_save_load_keeps_xdata_and_project_record() {
    let mut host = DocumentHost::default();
    let stamp = EntityStamp::Emitter(EmitterStamp {
        id: EmitterId::new(),
        k_factor_lpm_bar_n: Some(80.0),
        min_pressure_bar: Some(1.0),
        active: Some(true),
        design_area_number: Some("1".to_string()),
        extra: BTreeMap::new(),
    });

    let handle = host.add_entity(EntityType::Line(Line::from_coords(
        0.0, 0.0, 0.0, 10.0, 0.0, 0.0,
    )));
    write_stamp(&mut host, handle, &stamp).expect("write XDATA stamp");

    let mut project = Project::new();
    project.tables = spri_catalog::project_tables::native_default_tables();
    project.header.project_number = "DXF-1".to_string();
    project.header.object_name = "y".repeat(3_000);
    save_project(&mut host, &project).expect("write project record");

    // Real DXF write → read, as OCS's own tests do.
    let bytes = DxfWriter::new(&host.doc).write_to_vec().expect("DXF write");
    let reread = DxfReader::from_reader(Cursor::new(bytes))
        .expect("DXF reader")
        .read()
        .expect("DXF read");
    let loaded = DocumentHost::from_document(reread);

    assert_eq!(
        read_stamp(&loaded, handle).expect("read stamp after reload"),
        Some(stamp)
    );
    assert_eq!(
        load_project(&loaded).expect("load project after reload"),
        Some(project)
    );
}

// ---------------------------------------------------------------------------
// Editable element records
// ---------------------------------------------------------------------------

fn pipe_stamp_for(id: PipeId) -> EntityStamp {
    EntityStamp::Pipe(PipeStamp {
        id,
        role: Some(PipeRole::Strangrohr),
        nominal_dn_mm: Some(50),
        series: Some("DIN".to_string()),
        geometry: None,
        run: None,
        extra: BTreeMap::new(),
    })
}

#[test]
fn record_edit_wins_and_backfills_the_class_stamp() {
    let mut host = MockHost::default();
    let pipe_id = PipeId::new();
    let stamp = pipe_stamp_for(pipe_id);
    let handle = host.add_stamped_line(&stamp);

    // An old drawing has only the identity stamp.
    assert!(host.read_record(handle, PIPE_CLASS).is_none());
    assert!(read_element_record(&host, pipe_id.as_uuid())
        .expect("read")
        .is_none());

    let mut found = find_stamped_entities(&mut host).expect("discover");
    let (records, warnings) = sync_records(&mut host, &mut found, None).expect("backfill");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(host.read_record(handle, PIPE_CLASS).is_some());
    assert!(records.contains_key(&pipe_id.as_uuid()));

    // Simulate the host's Properties-panel write: only the record changes.
    let mut record = records[&pipe_id.as_uuid()].clone();
    record.set_integer(super::record::PIPE_DN, 80);
    record.set_real(super::record::PIPE_C_FACTOR, 140.0);
    record.set_text(super::record::PIPE_ROLE, "cross main");
    write_element_record(&mut host, &record).expect("record write");

    let mut found = find_stamped_entities(&mut host).expect("rediscover");
    let (_, warnings) = sync_records(&mut host, &mut found, None).expect("sync");
    assert!(warnings.is_empty(), "{warnings:?}");
    let EntityStamp::Pipe(pipe) = &found[0].stamp else {
        panic!("expected a pipe stamp");
    };
    assert_eq!(pipe.nominal_dn_mm, Some(80));
    assert_eq!(pipe.role, Some(PipeRole::Verteilerleitung));
    assert_eq!(pipe.extra.get("c").map(String::as_str), Some("140.000000"));
}

#[test]
fn invalid_choice_text_keeps_the_old_value_and_warns() {
    let mut host = MockHost::default();
    let pipe_id = PipeId::new();
    let stamp = pipe_stamp_for(pipe_id);
    let handle = host.add_stamped_line(&stamp);
    let mut found = find_stamped_entities(&mut host).expect("discover");
    let (records, _) = sync_records(&mut host, &mut found, None).expect("backfill");

    let mut record = records[&pipe_id.as_uuid()].clone();
    record.set_text(super::record::PIPE_ROLE, "no-such-role");
    write_element_record(&mut host, &record).expect("record write");

    let mut found = find_stamped_entities(&mut host).expect("rediscover");
    let (_, warnings) = sync_records(&mut host, &mut found, None).expect("sync");
    assert!(warnings.iter().any(|warning| warning.contains("role")));
    let EntityStamp::Pipe(pipe) = &found[0].stamp else {
        panic!("expected a pipe stamp");
    };
    assert_eq!(pipe.role, Some(PipeRole::Strangrohr), "old role kept");
    let _ = handle;
}

#[test]
fn result_rows_are_written_and_cleared() {
    use spri_model::results::{PipeResult, Results};
    use spri_model::units::{Flow, Length, Pressure};
    use spri_model::{Node, Pipe};

    let mut host = MockHost::default();
    let pipe_id = PipeId::new();
    let stamp = pipe_stamp_for(pipe_id);
    let _handle = host.add_stamped_line(&stamp);

    let mut project = Project::new();
    let a = spri_model::NodeId::new();
    let b = spri_model::NodeId::new();
    project.network.insert_node(Node::new(a, "1"));
    project.network.insert_node(Node::new(b, "2"));
    let mut pipe = Pipe::new(pipe_id, "R1", a, b, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.inner_diameter = Length::from_mm(53.0);
    pipe.length = Length::from_m(10.0);
    project.network.insert_pipe(pipe);
    write_element_record(&mut host, &record_from_stamp(&stamp, Some(&project))).expect("record");

    let mut results = Results::new("test");
    results.pipe.insert(
        pipe_id,
        PipeResult {
            flow: Flow::from_l_min(120.0),
            velocity_m_s: 2.5,
            friction_loss: Pressure::from_bar(0.4),
            static_loss: Pressure::zero(),
            total_loss: Pressure::from_bar(0.4),
        },
    );
    project.results = Some(results);
    write_result_rows(&mut host, &project).expect("result rows");

    let record = read_element_record(&host, pipe_id.as_uuid())
        .expect("read")
        .expect("record");
    assert_eq!(
        record.real(super::record::PIPE_FLOW).expect("flow"),
        Some(120.0)
    );
    assert_eq!(
        record.real(super::record::PIPE_VELOCITY).expect("v"),
        Some(2.5)
    );
    assert_eq!(
        record.real(super::record::PIPE_PRESSURE_LOSS).expect("dp"),
        Some(0.4)
    );

    project.results = None;
    write_result_rows(&mut host, &project).expect("clear result rows");
    let record = read_element_record(&host, pipe_id.as_uuid())
        .expect("read")
        .expect("record");
    assert!(record.get(super::record::PIPE_FLOW).is_none());
    assert!(record.get(super::record::PIPE_VELOCITY).is_none());
    assert!(record.get(super::record::PIPE_PRESSURE_LOSS).is_none());
}
