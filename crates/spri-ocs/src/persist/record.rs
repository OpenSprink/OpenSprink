//! Editable per-element property records for the OCS Properties window.
//!
//! The host's Properties panel renders a plugin-class section for a single
//! selected entity whose XDATA carries a **registered class key** and whose
//! class stamp links a **design XRecord**. This module owns both carriers:
//!
//! * the class XDATA key (`SPRI_PIPE`, `SPRI_SPRINKLER`, `SPRI_VALVE`,
//!   `SPRI_SUPPLY`) with values `[Integer32(schema_version), String(record)]`
//!   (the host's `resolve_plugin_class_binding`);
//! * one design record per element under the NOD sub-dictionary
//!   `SPRI_ELEMENTS`, named by the element UUID. Records alternate
//!   `(String name, value)` pairs, the layout `rows_from_entries` reads.
//!
//! # Single source of truth
//! The record holds the editable hydraulic values. The `SPRINKLER_OCS` XDATA
//! stamp remains the compact identity carrier; when the calculation gathers a
//! drawing it first overlays the record onto the stamp (record wins, invalid
//! choice-like text keeps the old value with a warning) and writes the stamp
//! back so both agree. Results are read-only record rows written after
//! `SPRI_CALC` and removed when results are cleared.
//!
//! German: *Eigenschaften* (properties), *Äquivalentlänge* (equivalent length),
//! *Sonderlänge* (special length), *Arm-over-Anschluss* (arm-over connection).

use std::collections::BTreeMap;

use ocs_plugin_api::host::{
    ExtendedDataRecord, Handle, HostApi, PluginClassDeclaration, PluginClassParameter,
    PluginClassParameterKind, XDataValue, XRecordEntry, XRecordValue,
};
use spri_model::{
    EmitterConnection, EmitterId, FittingCount, FittingKind, Length, PipeId, PipeRole, Pressure,
    Project, SupplyId, SupplyKind, ValveId, ValveKind,
};
use uuid::Uuid;

use super::{EmitterStamp, PersistError, PipeStamp, SupplyStamp, ValveStamp};

/// NOD sub-dictionary holding one design XRecord per element.
///
/// It sits directly under the NOD root, so
/// `find_design_record_entries` (NOD root + one sub-dictionary level) finds it.
pub const ELEMENTS_DICTIONARY: &str = "SPRI_ELEMENTS";

/// Schema version declared by every class and stamped on every instance.
pub const ELEMENT_CLASS_SCHEMA_VERSION: u32 = 1;

/// Class key for pipe entities.
pub const PIPE_CLASS: &str = "SPRI_PIPE";
/// Class key for sprinkler/emitter entities.
pub const SPRINKLER_CLASS: &str = "SPRI_SPRINKLER";
/// Class key for valve entities.
pub const VALVE_CLASS: &str = "SPRI_VALVE";
/// Class key for supply entities.
pub const SUPPLY_CLASS: &str = "SPRI_SUPPLY";

// ── Pipe rows ──────────────────────────────────────────────────────────────
/// Nominal diameter DN (mm), editable integer.
pub const PIPE_DN: &str = "DN (mm)";
/// Catalog series/material id, editable text.
pub const PIPE_SERIES: &str = "Pipe series";
/// Catalog inner diameter (mm), editable real: a user value sets the pipe's
/// element override, `0` clears it (the catalog/table value is used again).
pub const PIPE_INNER_DIAMETER: &str = "Inner diameter (mm)";
/// Where the inner diameter comes from, read-only text (`element` = stored on
/// the pipe / entered by the user, `table` = selected series or project table).
pub const PIPE_INNER_DIAMETER_SOURCE: &str = "Inner diameter source";
/// Stamp `extra` key for the user's inner-diameter override in millimetres
/// (`dovr`; `0` means "explicitly cleared", absent means "import/model value").
pub(crate) const PIPE_INNER_DIAMETER_OVERRIDE_KEY: &str = "dovr";
/// Hazen–Williams C factor, editable real.
///
/// Stamp extra key `c`: a positive value overrides the C on every piece of a
/// split LINE; `"0"` is an **explicit clear** (drop the element and stored-model
/// C), and an absent key keeps the imported/model value.
pub const PIPE_C_FACTOR: &str = "C factor";
/// Pipe row: absolute roughness ε for Darcy–Weisbach, millimetres (stamp
/// extra `eps`; empty = the project default).
pub const PIPE_ROUGHNESS: &str = "Roughness ε, Darcy (mm)";
/// Pipe role, editable text (`branch`, `cross main`, `main`, `riser`, `feed`).
pub const PIPE_ROLE: &str = "Role";
/// Geometric length (m), read-only.
pub const PIPE_LENGTH: &str = "Length (m)";
/// Manual fitting counts, editable text (`B2 T1 W0 S0 K0 V0 O0`).
pub const PIPE_FITTINGS: &str = "Fittings";
/// Element-stored fitting length (m), read-only — the run's `laenge_gesamt`
/// remainder the calculation uses instead of the table-priced counts
/// (`Pipe::fittings_length_override`).
pub const PIPE_FITTINGS_STORED: &str = "Stored fittings length (m)";
/// Automatic fitting counts derived from the drawn geometry, read-only text
/// (`B2 T1`) — AUTO-FIT. Never parsed back into the stamp.
pub const PIPE_FITTINGS_AUTO: &str = "Fittings (auto)";
/// Special equivalent length (m), editable real.
pub const PIPE_EXTRA_EQUIVALENT: &str = "Special equivalent length (m)";
/// Presentation number, editable text.
pub const PIPE_NUMBER: &str = "Pipe number";
/// Sub-number within the branch (Unternummer), editable text.
pub const PIPE_SUB_NUMBER: &str = "Pipe sub-number";
/// Free-text remark (Bemerkungen), editable text; printed in the report.
pub const PIPE_REMARK: &str = "Remark (Bemerkungen)";
/// Node number at the pipe start (Knotennummer Anfang), read-only text.
pub const PIPE_NODE_START: &str = "Node start";
/// Node number at the pipe end (Knotennummer Ende), read-only text.
pub const PIPE_NODE_END: &str = "Node end";
/// Last result: flow (l/min), read-only.
pub const PIPE_FLOW: &str = "Flow (l/min)";
/// Last result: velocity (m/s), read-only.
pub const PIPE_VELOCITY: &str = "Velocity (m/s)";
/// Last result: pressure loss (bar), read-only.
pub const PIPE_PRESSURE_LOSS: &str = "Pressure loss (bar)";

// ── Sprinkler rows ─────────────────────────────────────────────────────────
/// Discharge coefficient K (l/min·bar⁻ⁿ), editable real.
pub const SPRINKLER_K: &str = "K factor (l/min/bar^n)";
/// Discharge exponent n, editable real.
pub const SPRINKLER_EXPONENT: &str = "Exponent n";
/// Minimum operating pressure (bar), editable real.
pub const SPRINKLER_MIN_PRESSURE: &str = "Minimum pressure (bar)";
/// Coverage area (m²), editable real.
pub const SPRINKLER_COVERAGE: &str = "Coverage area (m2)";
/// Discharge density (mm/min), editable real; `0`/blank = inherit the
/// design-area/project density.
pub const SPRINKLER_DENSITY: &str = "Density (mm/min)";
/// Sprinkler type, editable text (`upright`, `pendant`, `sidewall`).
pub const SPRINKLER_TYPE: &str = "Type";
/// Active in the calculation, editable text (`yes`/`no`).
pub const SPRINKLER_ACTIVE: &str = "Active";
/// Arm-over equivalent length (m), editable real.
pub const SPRINKLER_ARM_LENGTH: &str = "Arm-over equivalent length (m)";
/// Arm-over static head (m), editable real; positive = the sprinkler head is
/// above the tee (stamp extra `armh`, `EmitterConnection::height_m`).
pub const SPRINKLER_ARM_HEIGHT: &str = "Arm-over height (m)";
/// Arm-over nominal DN (mm), editable integer.
pub const SPRINKLER_ARM_DN: &str = "Arm-over DN (mm)";
/// Arm-over Hazen–Williams C-factor, editable real; blank = project default.
pub const SPRINKLER_ARM_C: &str = "Arm-over C-factor";
/// Presentation number, read-only text.
pub const SPRINKLER_NUMBER: &str = "Sprinkler number";
/// Sprinkler row: drop / sprig length below (−) or above (+) the branch, m
/// (stamp extra `drop`, set by the sprinkler dialog; read-only because the
/// drop is drawn geometry).
pub const SPRINKLER_DROP: &str = "Drop length (m)";
/// Last result: head pressure (bar), read-only.
pub const SPRINKLER_PRESSURE: &str = "Pressure (bar)";
/// Last result: discharge flow (l/min), read-only.
pub const SPRINKLER_FLOW: &str = "Flow (l/min)";

// ── Valve rows ─────────────────────────────────────────────────────────────
/// Valve kind, editable text (`wet`, `dry`, `deluge`, `check`).
pub const VALVE_KIND: &str = "Kind";
/// Presentation number, read-only text.
pub const VALVE_NUMBER: &str = "Valve number";
/// Manual equivalent length (Äquivalentlänge), metres, editable real.
pub const VALVE_EQUIVALENT_LENGTH: &str = "Equivalent length (m)";
/// Take the equivalent length from the catalog table (`AequiAuto`), editable
/// text (`yes`/`no`).
pub const VALVE_USE_TABLE: &str = "Equivalent length from table";
/// Valve label (Beschriftung), editable text; drawn/printed on the valve.
pub const VALVE_LABEL: &str = "Label";

// ── Supply rows ────────────────────────────────────────────────────────────
/// Supply kind, editable text (`fixed`, `main`, `pump`, `tank`).
pub const SUPPLY_KIND: &str = "Kind";
/// Fixed pressure (bar), editable real.
pub const SUPPLY_FIXED_PRESSURE: &str = "Fixed pressure (bar)";
/// Main-test static pressure ps (bar), editable real.
pub const SUPPLY_STATIC_PRESSURE: &str = "Static pressure ps (bar)";
/// Main-test residual pressure pr (bar), editable real.
pub const SUPPLY_RESIDUAL_PRESSURE: &str = "Residual pressure pr (bar)";
/// Main-test flow Qr (l/min), editable real.
pub const SUPPLY_TEST_FLOW: &str = "Test flow Qr (l/min)";
/// Main-test elevation difference dz (m), editable real.
pub const SUPPLY_TEST_ELEVATION: &str = "Test elevation dz (m)";
/// Catalog pump id, editable text.
pub const SUPPLY_PUMP_ID: &str = "Pump id";
/// Catalog pump name, editable text.
pub const SUPPLY_PUMP_NAME: &str = "Pump name";
/// Suction pressure (bar), editable real.
pub const SUPPLY_SUCTION: &str = "Suction pressure (bar)";
/// Tank water level (m), editable real.
pub const SUPPLY_TANK_LEVEL: &str = "Tank level (m)";
/// Pump curve `Q:p,Q:p,...` (l/min, bar), editable text.
pub const SUPPLY_CURVE: &str = "Pump curve (Q l/min:p bar)";
/// Presentation number, read-only text.
pub const SUPPLY_NUMBER: &str = "Supply number";
/// Whether a usable supply value is stored, read-only text (`not set` /
/// `set`). An imported 2012 feed-in the drawing does not describe shows
/// `not set`; entering a pressure (or another supply kind) sets it.
pub const SUPPLY_STATE: &str = "Supply status";
/// Last result: available pressure at the supply (bar), read-only.
pub const SUPPLY_AVAILABLE_PRESSURE: &str = "Available pressure (bar)";

/// A typed value row of a design record.
#[derive(Debug, Clone, PartialEq)]
pub enum RecordValue {
    /// A finite real (XRecord double).
    Real(f64),
    /// An integer (XRecord Int32).
    Integer(i64),
    /// Free text (XRecord string).
    Text(String),
}

/// One element's design record: the record name (element UUID) and its
/// ordered `(name, value)` pairs.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementRecord {
    /// Record name inside [`ELEMENTS_DICTIONARY`]; the element UUID string.
    pub id: String,
    /// Alternating-pair payload.
    pub pairs: Vec<(String, RecordValue)>,
}

impl ElementRecord {
    /// Empty record named for `id`.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            pairs: Vec::new(),
        }
    }

    /// The value row named `name`, if present.
    pub fn get(&self, name: &str) -> Option<&RecordValue> {
        self.pairs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    /// Set (or replace) a real row.
    pub fn set_real(&mut self, name: &str, value: f64) {
        self.set(name, RecordValue::Real(value));
    }

    /// Set (or replace) an integer row.
    pub fn set_integer(&mut self, name: &str, value: i64) {
        self.set(name, RecordValue::Integer(value));
    }

    /// Set (or replace) a text row.
    pub fn set_text(&mut self, name: &str, value: impl Into<String>) {
        self.set(name, RecordValue::Text(value.into()));
    }

    fn set(&mut self, name: &str, value: RecordValue) {
        if let Some((_, slot)) = self.pairs.iter_mut().find(|(key, _)| key == name) {
            *slot = value;
        } else {
            self.pairs.push((name.to_string(), value));
        }
    }

    /// Remove a row (used to clear read-only results).
    pub fn remove(&mut self, name: &str) {
        self.pairs.retain(|(key, _)| key != name);
    }

    /// Replace/add every row of `other` in this record, keeping rows only this
    /// record carries (read-only geometry/results on an edit write).
    pub fn merge_from(&mut self, other: &ElementRecord) {
        for (name, value) in &other.pairs {
            self.set(name, value.clone());
        }
    }

    /// Read a real row. A wrong variant or non-finite value is a typed error
    /// the caller turns into a warning while keeping the old value.
    pub fn real(&self, name: &str) -> Result<Option<f64>, String> {
        match self.get(name) {
            None => Ok(None),
            Some(RecordValue::Real(value)) if value.is_finite() => Ok(Some(*value)),
            Some(other) => Err(format!("row {name:?} is not a finite real ({other:?})")),
        }
    }

    /// Read an integer row.
    pub fn integer(&self, name: &str) -> Result<Option<i64>, String> {
        match self.get(name) {
            None => Ok(None),
            Some(RecordValue::Integer(value)) => Ok(Some(*value)),
            Some(other) => Err(format!("row {name:?} is not an integer ({other:?})")),
        }
    }

    /// Read a text row.
    pub fn text(&self, name: &str) -> Result<Option<&str>, String> {
        match self.get(name) {
            None => Ok(None),
            Some(RecordValue::Text(value)) => Ok(Some(value.as_str())),
            Some(other) => Err(format!("row {name:?} is not text ({other:?})")),
        }
    }

    /// Encode as the host's alternating XRecord entries.
    pub fn to_entries(&self) -> Vec<XRecordEntry> {
        let mut entries = Vec::with_capacity(self.pairs.len() * 2);
        for (name, value) in &self.pairs {
            entries.push(XRecordEntry::string(1, name.clone()));
            entries.push(match value {
                RecordValue::Real(value) => XRecordEntry::double(40, *value),
                RecordValue::Integer(value) => XRecordEntry::int32(90, *value as i32),
                RecordValue::Text(value) => XRecordEntry::string(1, value.clone()),
            });
        }
        entries
    }

    /// Decode the host's alternating XRecord entries.
    ///
    /// # Errors
    /// [`PersistError::MalformedElementRecord`] for an odd entry count, a
    /// non-string name, an unsupported value kind, or a duplicate name (the
    /// host's pair lookup would otherwise be ambiguous).
    pub fn from_entries(
        id: impl Into<String>,
        entries: &[XRecordEntry],
    ) -> Result<Self, PersistError> {
        if entries.len() % 2 != 0 {
            return Err(PersistError::MalformedElementRecord(format!(
                "element record has {} entries (not alternating name/value pairs)",
                entries.len()
            )));
        }
        let mut record = ElementRecord::new(id);
        for pair in entries.chunks_exact(2) {
            let XRecordValue::String(name) = &pair[0].value else {
                return Err(PersistError::MalformedElementRecord(
                    "element record row name is not a string".to_string(),
                ));
            };
            if record.pairs.iter().any(|(key, _)| key == name) {
                return Err(PersistError::MalformedElementRecord(format!(
                    "element record names {name:?} more than once"
                )));
            }
            let value = match &pair[1].value {
                XRecordValue::Double(value) if value.is_finite() => RecordValue::Real(*value),
                XRecordValue::Int16(value) => RecordValue::Integer(i64::from(*value)),
                XRecordValue::Int32(value) => RecordValue::Integer(i64::from(*value)),
                XRecordValue::Int64(value) => RecordValue::Integer(*value),
                XRecordValue::String(value) => RecordValue::Text(value.clone()),
                other => {
                    return Err(PersistError::MalformedElementRecord(format!(
                        "element record row {name:?} carries unsupported value {other:?}"
                    )))
                }
            };
            record.pairs.push((name.clone(), value));
        }
        Ok(record)
    }
}

/// The class key and design-record id for a stamp, if it is an element with
/// editable properties (areas/result display are not).
pub fn class_for_stamp(stamp: &super::EntityStamp) -> Option<(&'static str, Uuid)> {
    match stamp {
        super::EntityStamp::Pipe(stamp) => Some((PIPE_CLASS, stamp.id.as_uuid())),
        super::EntityStamp::Emitter(stamp) => Some((SPRINKLER_CLASS, stamp.id.as_uuid())),
        super::EntityStamp::Valve(stamp) => Some((VALVE_CLASS, stamp.id.as_uuid())),
        super::EntityStamp::Supply(stamp) => Some((SUPPLY_CLASS, stamp.id.as_uuid())),
        // A pump has no editable Properties record yet (its curve/speed are
        // edited through `SPRI_EDIT`'s pump dialog).
        super::EntityStamp::Pump(_) => None,
        super::EntityStamp::Area(_) | super::EntityStamp::Result(_) => None,
    }
}

/// Register the four classes for this session/tab. Idempotent; errors are
/// ignored because an older host simply cannot show the section (the stamps
/// and records still work).
pub fn register_plugin_classes(host: &mut dyn HostApi) {
    for declaration in [
        pipe_class(),
        sprinkler_class(),
        valve_class(),
        supply_class(),
    ] {
        let _ = host.register_plugin_class(crate::PLUGIN_ID, &declaration);
    }
}

fn parameter(name: &str, kind: PluginClassParameterKind, editable: bool) -> PluginClassParameter {
    PluginClassParameter {
        name: name.to_string(),
        value_kind: kind,
        editable,
    }
}

fn pipe_class() -> PluginClassDeclaration {
    use PluginClassParameterKind::{Integer, Real, Text};
    PluginClassDeclaration {
        class_id: PIPE_CLASS.to_string(),
        schema_version: ELEMENT_CLASS_SCHEMA_VERSION,
        grip_schema: Vec::new(),
        parameters: vec![
            parameter(PIPE_DN, Integer, true),
            parameter(PIPE_SERIES, Text, true),
            parameter(PIPE_INNER_DIAMETER, Real, true),
            parameter(PIPE_INNER_DIAMETER_SOURCE, Text, false),
            parameter(PIPE_C_FACTOR, Real, true),
            parameter(PIPE_ROUGHNESS, Real, true),
            parameter(PIPE_ROLE, Text, true),
            parameter(PIPE_LENGTH, Real, false),
            parameter(PIPE_FITTINGS, Text, true),
            parameter(PIPE_FITTINGS_STORED, Real, false),
            parameter(PIPE_EXTRA_EQUIVALENT, Real, true),
            parameter(PIPE_NUMBER, Text, true),
            parameter(PIPE_SUB_NUMBER, Text, true),
            parameter(PIPE_REMARK, Text, true),
            parameter(PIPE_NODE_START, Text, false),
            parameter(PIPE_NODE_END, Text, false),
            parameter(PIPE_FLOW, Real, false),
            parameter(PIPE_VELOCITY, Real, false),
            parameter(PIPE_PRESSURE_LOSS, Real, false),
        ],
    }
}

fn sprinkler_class() -> PluginClassDeclaration {
    use PluginClassParameterKind::{Integer, Real, Text};
    PluginClassDeclaration {
        class_id: SPRINKLER_CLASS.to_string(),
        schema_version: ELEMENT_CLASS_SCHEMA_VERSION,
        grip_schema: Vec::new(),
        parameters: vec![
            parameter(SPRINKLER_K, Real, true),
            parameter(SPRINKLER_EXPONENT, Real, true),
            parameter(SPRINKLER_MIN_PRESSURE, Real, true),
            parameter(SPRINKLER_COVERAGE, Real, true),
            parameter(SPRINKLER_DENSITY, Real, true),
            parameter(SPRINKLER_TYPE, Text, true),
            parameter(SPRINKLER_ACTIVE, Text, true),
            parameter(SPRINKLER_ARM_LENGTH, Real, true),
            parameter(SPRINKLER_ARM_HEIGHT, Real, true),
            parameter(SPRINKLER_ARM_DN, Integer, true),
            parameter(SPRINKLER_ARM_C, Real, true),
            parameter(SPRINKLER_NUMBER, Text, false),
            parameter(SPRINKLER_DROP, Real, false),
            parameter(SPRINKLER_PRESSURE, Real, false),
            parameter(SPRINKLER_FLOW, Real, false),
        ],
    }
}

fn valve_class() -> PluginClassDeclaration {
    use PluginClassParameterKind::{Real, Text};
    PluginClassDeclaration {
        class_id: VALVE_CLASS.to_string(),
        schema_version: ELEMENT_CLASS_SCHEMA_VERSION,
        grip_schema: Vec::new(),
        parameters: vec![
            parameter(VALVE_KIND, Text, true),
            parameter(VALVE_EQUIVALENT_LENGTH, Real, true),
            parameter(VALVE_USE_TABLE, Text, true),
            parameter(VALVE_LABEL, Text, true),
            parameter(VALVE_NUMBER, Text, false),
        ],
    }
}

fn supply_class() -> PluginClassDeclaration {
    use PluginClassParameterKind::{Real, Text};
    PluginClassDeclaration {
        class_id: SUPPLY_CLASS.to_string(),
        schema_version: ELEMENT_CLASS_SCHEMA_VERSION,
        grip_schema: Vec::new(),
        parameters: vec![
            parameter(SUPPLY_KIND, Text, true),
            parameter(SUPPLY_FIXED_PRESSURE, Real, true),
            parameter(SUPPLY_STATIC_PRESSURE, Real, true),
            parameter(SUPPLY_RESIDUAL_PRESSURE, Real, true),
            parameter(SUPPLY_TEST_FLOW, Real, true),
            parameter(SUPPLY_TEST_ELEVATION, Real, true),
            parameter(SUPPLY_PUMP_ID, Text, true),
            parameter(SUPPLY_PUMP_NAME, Text, true),
            parameter(SUPPLY_SUCTION, Real, true),
            parameter(SUPPLY_TANK_LEVEL, Real, true),
            parameter(SUPPLY_CURVE, Text, true),
            parameter(SUPPLY_STATE, Text, false),
            parameter(SUPPLY_NUMBER, Text, false),
            parameter(SUPPLY_AVAILABLE_PRESSURE, Real, false),
        ],
    }
}

// ---------------------------------------------------------------------------
// Reading / writing records
// ---------------------------------------------------------------------------

/// Read the design record named `id`, or `Ok(None)` when it does not exist.
pub fn read_element_record(
    host: &dyn HostApi,
    id: Uuid,
) -> Result<Option<ElementRecord>, PersistError> {
    let name = id.to_string();
    match host.read_xrecord(&[ELEMENTS_DICTIONARY], &name) {
        Ok(entries) => ElementRecord::from_entries(name, &entries).map(Some),
        Err(_) => Ok(None),
    }
}

/// Read the design records `ids` in batches (API v13 `read_xrecords`); a
/// missing record is `None`. One request per batch instead of one per record:
/// the first sync after opening a 95k-entity drawing read 1750 records
/// one by one. A host without batched reads falls back to single reads.
pub fn read_element_records(
    host: &dyn HostApi,
    ids: &[Uuid],
) -> Result<BTreeMap<Uuid, Option<ElementRecord>>, PersistError> {
    const BATCH: usize = 5000;
    let mut out = BTreeMap::new();
    for chunk in ids.chunks(BATCH) {
        let reads: Vec<ocs_plugin_api::host::XRecordRead> = chunk
            .iter()
            .map(|id| ocs_plugin_api::host::XRecordRead {
                dictionary_path: vec![ELEMENTS_DICTIONARY.to_string()],
                name: id.to_string(),
            })
            .collect();
        match host.read_xrecords(&reads) {
            Ok(results) if results.len() == chunk.len() => {
                for (id, result) in chunk.iter().zip(results) {
                    let record = match result {
                        Ok(entries) => Some(ElementRecord::from_entries(id.to_string(), &entries)?),
                        Err(_) => None,
                    };
                    out.insert(*id, record);
                }
            }
            _ => {
                for id in chunk {
                    out.insert(*id, read_element_record(host, *id)?);
                }
            }
        }
    }
    Ok(out)
}

/// Create or replace the design record `record`.
pub fn write_element_record(
    host: &mut dyn HostApi,
    record: &ElementRecord,
) -> Result<(), PersistError> {
    let entries = record.to_entries();
    if host
        .create_xrecord(&[ELEMENTS_DICTIONARY], &record.id, entries.clone())
        .is_ok()
    {
        return Ok(());
    }
    match host.update_xrecord(&[ELEMENTS_DICTIONARY], &record.id, entries) {
        Ok(_) => Ok(()),
        Err(_) => Err(PersistError::HostRefused {
            operation: "write element record",
        }),
    }
}

/// Replace many existing design records in batches (API v13 `update_xrecords`).
///
/// One host call per batch: the host opens one undo step and republishes the
/// drawing once per batch. Written one at a time, every record cost a full
/// document snapshot (about 34 MB on a 95k-entity drawing) and the first sync
/// after loading such a drawing rewrote 1431 records, exhausting memory
/// (the PC lock-up of 17 Nov). An item the batch refuses (record missing)
/// and a host without batches fall back to [`write_element_record`].
pub fn update_element_records(
    host: &mut dyn HostApi,
    records: &[ElementRecord],
) -> Result<(), PersistError> {
    const BATCH: usize = 2000;
    for chunk in records.chunks(BATCH) {
        let updates: Vec<ocs_plugin_api::host::XRecordUpdate> = chunk
            .iter()
            .map(|record| ocs_plugin_api::host::XRecordUpdate {
                dictionary_path: vec![ELEMENTS_DICTIONARY.to_string()],
                name: record.id.clone(),
                entries: record.to_entries(),
            })
            .collect();
        match host.update_xrecords(&updates) {
            Ok(results) if results.len() == chunk.len() => {
                for (record, result) in chunk.iter().zip(results) {
                    if result.is_err() {
                        write_element_record(host, record)?;
                    }
                }
            }
            _ => {
                for record in chunk {
                    write_element_record(host, record)?;
                }
            }
        }
    }
    Ok(())
}

/// Write the class XDATA key (schema version + record linkage) on `handle`.
pub fn write_class_stamp(
    host: &mut dyn HostApi,
    handle: Handle,
    class_id: &str,
    id: Uuid,
) -> Result<(), PersistError> {
    let mut record = ExtendedDataRecord::new(class_id);
    record.add_value(XDataValue::Integer32(ELEMENT_CLASS_SCHEMA_VERSION as i32));
    record.add_value(XDataValue::String(id.to_string()));
    if host.write_record(handle, record) {
        Ok(())
    } else {
        Err(PersistError::HostRefused {
            operation: "write class stamp",
        })
    }
}

/// Base record for a stamp: all values the stamp itself carries plus the
/// model fallback (`project`) for values the stamp does not store.
pub fn record_from_stamp(stamp: &super::EntityStamp, project: Option<&Project>) -> ElementRecord {
    match stamp {
        super::EntityStamp::Pipe(stamp) => pipe_record_from_stamp(stamp, project),
        super::EntityStamp::Emitter(stamp) => sprinkler_record_from_stamp(stamp, project),
        super::EntityStamp::Valve(stamp) => valve_record_from_stamp(stamp, project),
        super::EntityStamp::Supply(stamp) => supply_record_from_stamp(stamp, project),
        super::EntityStamp::Pump(_) => ElementRecord::new(""),
        super::EntityStamp::Area(_) | super::EntityStamp::Result(_) => ElementRecord::new(""),
    }
}

fn pipe_record_from_stamp(stamp: &PipeStamp, project: Option<&Project>) -> ElementRecord {
    let mut record = ElementRecord::new(stamp.id.as_uuid().to_string());
    let model = project.and_then(|project| project.network.pipes.get(&stamp.id));
    if let Some(dn) = stamp
        .nominal_dn_mm
        .or_else(|| model.map(|pipe| pipe.nominal_dn))
    {
        record.set_integer(PIPE_DN, i64::from(dn));
    }
    if let Some(series) = stamp
        .series
        .clone()
        .or_else(|| model.and_then(|pipe| pipe.material.clone()))
    {
        record.set_text(PIPE_SERIES, series);
    }
    if let Some(role) = stamp.role.or_else(|| model.map(|pipe| pipe.role)) {
        record.set_text(PIPE_ROLE, role_token(role));
    }
    if let Some(c) = stamp
        .extra
        .get("c")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .or_else(|| model.and_then(|pipe| pipe.c_factor))
    {
        record.set_real(PIPE_C_FACTOR, c);
    }
    if let Some(roughness_mm) = stamp
        .extra
        .get("eps")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .or_else(|| {
            model
                .and_then(|pipe| pipe.roughness)
                .map(|value| value.mm())
        })
    {
        record.set_real(PIPE_ROUGHNESS, roughness_mm);
    }
    if project.is_some() {
        // The one calculation resolver (element override → series → table),
        // so the Properties row shows the value the calculation uses.
        match pipe_view_inner_diameter_mm(stamp, project) {
            Some(diameter) => record.set_real(PIPE_INNER_DIAMETER, diameter),
            None => record.remove(PIPE_INNER_DIAMETER),
        }
        record.set_text(
            PIPE_INNER_DIAMETER_SOURCE,
            pipe_inner_diameter_source(stamp, project),
        );
    }
    if let Some(pipe) = model {
        if pipe.length.m() > 0.0 {
            record.set_real(PIPE_LENGTH, pipe.length.m());
        }
        let manual = pipe.manual_fittings();
        if !manual.is_empty() {
            record.set_text(PIPE_FITTINGS, encode_fittings(&manual));
        }
        if !pipe.derived_fittings.is_empty() {
            record.set_text(PIPE_FITTINGS_AUTO, encode_fittings(&pipe.derived_fittings));
        }
        // The stored element value is used read-only; shown so the user can
        // see which fitting length the calculation applies. It is cleared
        // whenever length, DN or the counts change.
        if let Some(stored) = pipe.fittings_length_override {
            record.set_real(PIPE_FITTINGS_STORED, stored.m());
        }
        if pipe.extra_equivalent_length.m() > 0.0 {
            record.set_real(PIPE_EXTRA_EQUIVALENT, pipe.extra_equivalent_length.m());
        }
        if !pipe.sub_number.is_empty() {
            record.set_text(PIPE_SUB_NUMBER, pipe.sub_number.clone());
        }
        if !pipe.remark.is_empty() {
            record.set_text(PIPE_REMARK, pipe.remark.clone());
        }
        if let Some(number) = project
            .and_then(|project| project.network.nodes.get(&pipe.from))
            .map(|node| node.number.as_str())
            .filter(|number| !number.is_empty())
        {
            record.set_text(PIPE_NODE_START, number);
        }
        if let Some(number) = project
            .and_then(|project| project.network.nodes.get(&pipe.to))
            .map(|node| node.number.as_str())
            .filter(|number| !number.is_empty())
        {
            record.set_text(PIPE_NODE_END, number);
        }
    }
    // The block below handles the aggregate fittings text. The
    // editable identity comes from the stamp when no model value was
    // gathered yet, so the Properties panel shows a pending edit.
    if let Some(text) = stamp.extra.get(crate::draw::pipes::EXTRA_NUMBER) {
        record.set_text(PIPE_NUMBER, text.clone());
    }
    if let Some(text) = stamp.extra.get(crate::draw::pipes::EXTRA_SUB_NUMBER) {
        record.set_text(PIPE_SUB_NUMBER, text.clone());
    }
    if let Some(text) = stamp.extra.get(crate::draw::pipes::EXTRA_REMARK) {
        record.set_text(PIPE_REMARK, text.clone());
    }
    // The per-end dialog choices and the Sonderlänge live in
    // the stamp's extra map; the aggregate text row starts from those so an
    // edit in the Properties panel does not begin blank. A generic `fittings`
    // row (written when the Properties panel edited the aggregate) wins.
    if let Some(text) = stamp.extra.get("fittings") {
        record.set_text(PIPE_FITTINGS, text.clone());
    } else if let Some(fittings) = fittings_from_stamp_extras(stamp) {
        record.set_text(PIPE_FITTINGS, encode_fittings(&fittings));
    }
    if let Some(z) = stamp
        .extra
        .get("zlaenge")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
    {
        record.set_real(PIPE_EXTRA_EQUIVALENT, z);
    }
    record
}

/// Aggregate fitting counts from the stamp extras
/// (`fstart`/`fstart_n`/`fend`/`fend_n`).
fn fittings_from_stamp_extras(stamp: &PipeStamp) -> Option<Vec<FittingCount>> {
    let mut totals: BTreeMap<FittingKind, u32> = BTreeMap::new();
    for (kind_key, count_key) in [("fstart", "fstart_n"), ("fend", "fend_n")] {
        let Some(kind) = stamp
            .extra
            .get(kind_key)
            .and_then(|value| value.chars().next())
            .map(FittingKind::from_legacy_letter)
        else {
            continue;
        };
        let count = stamp
            .extra
            .get(count_key)
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(1);
        if count > 0 {
            *totals.entry(kind).or_default() += count;
        }
    }
    if totals.is_empty() {
        None
    } else {
        Some(
            totals
                .into_iter()
                .map(|(kind, count)| FittingCount::new(kind, count))
                .collect(),
        )
    }
}

/// The arm-over connection an emitter stamp carries, or `None` when the stamp
/// has no connection.
///
/// This is the **one** stamp→model reader used by the calculation's gather and
/// by [`record_from_stamp`]. A connection is present when both `arm` and
/// `armdn` parse; its length may be **0** — an undrawn connection is a
/// zero-length pipe in older files (auto-filled by the solver) and a no-loss
/// connection in newer ones. `armc` is the optional Hazen–Williams C-factor and
/// `armh` the optional/old-record-defaulted static head in metres.
pub(crate) fn emitter_connection_from_stamp(stamp: &EmitterStamp) -> Option<EmitterConnection> {
    let length_m = stamp
        .extra
        .get("arm")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)?;
    let nominal_dn = stamp
        .extra
        .get("armdn")
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|value| *value > 0)?;
    let c_factor = stamp
        .extra
        .get("armc")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0);
    let height_m = stamp
        .extra
        .get("armh")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(0.0);
    Some(EmitterConnection {
        equivalent_length_m: length_m,
        nominal_dn,
        c_factor,
        height_m,
        elbow_count: stamp
            .extra
            .get("armelb")
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0),
        series: stamp
            .extra
            .get("armser")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
    })
}

fn sprinkler_record_from_stamp(stamp: &EmitterStamp, project: Option<&Project>) -> ElementRecord {
    let mut record = ElementRecord::new(stamp.id.as_uuid().to_string());
    let model = project.and_then(|project| project.network.emitters.get(&stamp.id));
    if let Some(k) = stamp
        .k_factor_lpm_bar_n
        .or_else(|| model.map(|e| e.k_factor.l_min_bar()))
    {
        record.set_real(SPRINKLER_K, k);
    }
    if let Some(n) = stamp
        .extra
        .get("n")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .or_else(|| model.map(|e| e.k_factor.exponent()))
    {
        record.set_real(SPRINKLER_EXPONENT, n);
    }
    if let Some(pmin) = stamp
        .min_pressure_bar
        .or_else(|| model.and_then(|e| e.min_pressure.map(Pressure::bar)))
    {
        record.set_real(SPRINKLER_MIN_PRESSURE, pmin);
    }
    // The stamp first: it is what the calculation builds from (the dialog
    // writes it). Built from the model only, an older record value won over a
    // dialog edit.
    if let Some(coverage) = super::stamp::stamp_coverage_m2(stamp)
        .filter(|value| value.is_finite() && *value > 0.0)
        .or_else(|| model.and_then(|e| e.coverage_area_m2))
    {
        record.set_real(SPRINKLER_COVERAGE, coverage);
    }
    if let Some(density) = stamp
        .extra
        .get("dens")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .or_else(|| {
            model
                .and_then(|e| e.density_mm_min)
                .filter(|value| value.is_finite() && *value > 0.0)
        })
    {
        record.set_real(SPRINKLER_DENSITY, density);
    }
    if let Some(type_name) = stamp
        .extra
        .get("type")
        .cloned()
        .or_else(|| model.and_then(|e| e.type_name.clone()))
    {
        record.set_text(SPRINKLER_TYPE, type_name);
    }
    let active = stamp.active.unwrap_or(true);
    record.set_text(SPRINKLER_ACTIVE, if active { "yes" } else { "no" });
    let connection =
        emitter_connection_from_stamp(stamp).or_else(|| model.and_then(|e| e.connection.clone()));
    if let Some(connection) = connection {
        record.set_real(SPRINKLER_ARM_LENGTH, connection.equivalent_length_m);
        record.set_real(SPRINKLER_ARM_HEIGHT, connection.height_m);
        record.set_integer(SPRINKLER_ARM_DN, i64::from(connection.nominal_dn));
        if let Some(c_factor) = connection.c_factor {
            record.set_real(SPRINKLER_ARM_C, c_factor);
        }
    }
    if let Some(emitter) = model {
        if !emitter.number.is_empty() {
            record.set_text(SPRINKLER_NUMBER, emitter.number.clone());
        }
    }
    if let Some(drop_m) = stamp
        .extra
        .get("drop")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value != 0.0)
    {
        record.set_real(SPRINKLER_DROP, drop_m);
    }
    record
}

fn valve_record_from_stamp(stamp: &ValveStamp, project: Option<&Project>) -> ElementRecord {
    let mut record = ElementRecord::new(stamp.id.as_uuid().to_string());
    let model = project.and_then(|project| project.network.valves.get(&stamp.id));
    if let Some(kind) = stamp.kind.or_else(|| model.map(|valve| valve.kind)) {
        record.set_text(VALVE_KIND, valve_token(kind));
    }
    // Editable valve data. The stamp wins over
    // the gathered model, like the pipe rows; old stamps lack the keys.
    let equivalent_length = stamp
        .extra
        .get("aequi")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .or_else(|| {
            model
                .and_then(|valve| valve.equivalent_length_m)
                .map(|length| length.m())
        });
    if let Some(length) = equivalent_length {
        record.set_real(VALVE_EQUIVALENT_LENGTH, length);
    }
    let use_table = stamp
        .extra
        .get("aequi_auto")
        .map(|value| value != "0")
        .or_else(|| model.map(|valve| valve.use_table));
    if let Some(use_table) = use_table {
        record.set_text(VALVE_USE_TABLE, if use_table { "yes" } else { "no" });
    }
    if let Some(label) = stamp
        .extra
        .get("label")
        .cloned()
        .or_else(|| model.map(|valve| valve.label.clone()))
        .filter(|label| !label.trim().is_empty())
    {
        record.set_text(VALVE_LABEL, label);
    }
    if let Some(valve) = model {
        if !valve.number.is_empty() {
            record.set_text(VALVE_NUMBER, valve.number.clone());
        }
    }
    record
}

fn supply_record_from_stamp(stamp: &SupplyStamp, project: Option<&Project>) -> ElementRecord {
    let mut record = ElementRecord::new(stamp.id.as_uuid().to_string());
    let model = project.and_then(|project| project.network.supplies.get(&stamp.id));
    let params = crate::draw::supply::SupplyParams::from_stamp(stamp);
    match &params {
        Some(crate::draw::supply::SupplyParams::Fixed { pressure_bar }) => {
            record.set_text(SUPPLY_KIND, "fixed");
            record.set_real(SUPPLY_FIXED_PRESSURE, *pressure_bar);
        }
        Some(crate::draw::supply::SupplyParams::Tank { level_m }) => {
            let level = if stamp.extra.contains_key("level") {
                *level_m
            } else if let Some(SupplyKind::Tank { level_m }) = model.map(|supply| &supply.kind) {
                level_m.m()
            } else {
                *level_m
            };
            record.set_text(SUPPLY_KIND, "tank");
            record.set_real(SUPPLY_TANK_LEVEL, level);
        }
        Some(crate::draw::supply::SupplyParams::MainTest {
            static_bar,
            residual_bar,
            test_flow_lpm,
            elevation_m,
        }) => {
            record.set_text(SUPPLY_KIND, "main");
            record.set_real(SUPPLY_STATIC_PRESSURE, *static_bar);
            record.set_real(SUPPLY_RESIDUAL_PRESSURE, *residual_bar);
            record.set_real(SUPPLY_TEST_FLOW, *test_flow_lpm);
            record.set_real(SUPPLY_TEST_ELEVATION, *elevation_m);
        }
        Some(crate::draw::supply::SupplyParams::Pump {
            pump_id,
            pump_name,
            suction_bar,
            tank_level_m,
            curve_lpm_bar,
        }) => {
            record.set_text(SUPPLY_KIND, "pump");
            record.set_text(SUPPLY_PUMP_ID, pump_id.clone());
            record.set_text(SUPPLY_PUMP_NAME, pump_name.clone());
            record.set_real(SUPPLY_SUCTION, *suction_bar);
            if let Some(level) = tank_level_m {
                record.set_real(SUPPLY_TANK_LEVEL, *level);
            }
            record.set_text(SUPPLY_CURVE, encode_curve(curve_lpm_bar));
        }
        None => match stamp.kind {
            Some(super::SupplyKindToken::Tank) => {
                record.set_text(SUPPLY_KIND, "tank");
                if let Some(level) = stamp
                    .extra
                    .get("level")
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite())
                {
                    record.set_real(SUPPLY_TANK_LEVEL, level);
                }
            }
            Some(super::SupplyKindToken::Fixed) => {
                // An old/incomplete stamp has `skind=fixed` but no usable `p`
                // (`SupplyParams::from_stamp` returns `None`): keep the project
                // record's pressure (it must never silently become 4 bar).
                record.set_text(SUPPLY_KIND, "fixed");
                if let Some(SupplyKind::FixedPressure(pressure)) = model.map(|supply| &supply.kind)
                {
                    record.set_real(SUPPLY_FIXED_PRESSURE, pressure.bar());
                }
            }
            Some(super::SupplyKindToken::Curve) | None => {
                if let Some(supply) = model {
                    record_supply_from_model(&mut record, &supply.kind);
                }
            }
        },
    }
    if let Some(supply) = model {
        if !supply.number.is_empty() {
            record.set_text(SUPPLY_NUMBER, supply.number.clone());
        }
    }
    record.set_text(
        SUPPLY_STATE,
        if crate::draw::supply::supply_defined_from_stamp(stamp) {
            "set"
        } else {
            "not set"
        },
    );
    record
}

fn record_supply_from_model(record: &mut ElementRecord, kind: &SupplyKind) {
    match kind {
        SupplyKind::FixedPressure(pressure) => {
            record.set_text(SUPPLY_KIND, "fixed");
            record.set_real(SUPPLY_FIXED_PRESSURE, pressure.bar());
        }
        SupplyKind::Tank { level_m } => {
            record.set_text(SUPPLY_KIND, "tank");
            record.set_real(SUPPLY_TANK_LEVEL, level_m.m());
        }
        SupplyKind::Curve(points) => {
            if points.is_empty() {
                return;
            }
            record.set_text(SUPPLY_KIND, "pump");
            let curve: Vec<(f64, f64)> = points
                .iter()
                .map(|point| (point.flow.l_min(), point.pressure.bar()))
                .collect();
            record.set_text(SUPPLY_CURVE, encode_curve(&curve));
        }
    }
}

/// `branch`, `cross main`, `main`, `riser`, `feed` for the properties panel.
fn role_token(role: PipeRole) -> String {
    match role {
        PipeRole::Strangrohr => "branch".to_string(),
        PipeRole::Verteilerleitung => "cross main".to_string(),
        PipeRole::Hauptverteilerleitung => "main".to_string(),
        PipeRole::FallSteigrohr => "riser".to_string(),
        PipeRole::Zuleitung => "feed".to_string(),
        PipeRole::Other(letter) => letter.to_string(),
    }
}

fn valve_token(kind: ValveKind) -> &'static str {
    match kind {
        ValveKind::Gate => "gate",
        ValveKind::Globe => "globe",
        ValveKind::Butterfly => "butterfly",
        ValveKind::WetAlarm => "wet",
        ValveKind::DryAlarm => "dry",
        ValveKind::Deluge => "deluge",
        ValveKind::Check => "check",
        ValveKind::NoColumn => "none",
    }
}

fn encode_fittings(fittings: &[FittingCount]) -> String {
    fittings
        .iter()
        .filter(|fitting| fitting.count > 0)
        .map(|fitting| format!("{}{}", fitting.kind.legacy_letter(), fitting.count))
        .collect::<Vec<_>>()
        .join(" ")
}

fn encode_curve(points: &[(f64, f64)]) -> String {
    points
        .iter()
        .map(|(flow, pressure)| format!("{flow:.6}:{pressure:.6}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Parse the `Fittings` text row (`B2 T1`, also accepts commas and `B=2`).
pub fn parse_fittings(text: &str) -> Result<Vec<FittingCount>, String> {
    let mut counts: BTreeMap<char, u32> = BTreeMap::new();
    for token in text
        .split([' ', ',', ';'])
        .filter(|token| !token.is_empty())
    {
        let token = token.trim();
        let (letter, number) = match token.split_once('=') {
            Some((letter, number)) => (letter.trim(), number.trim()),
            None => {
                let mut chars = token.chars();
                let letter = chars
                    .next()
                    .ok_or_else(|| format!("empty fitting token {token:?}"))?;
                (
                    token.get(..letter.len_utf8()).unwrap_or(""),
                    &token[letter.len_utf8()..],
                )
            }
        };
        let letter = letter
            .chars()
            .next()
            .ok_or_else(|| format!("missing fitting letter in {token:?}"))?;
        let count = number
            .parse::<u32>()
            .map_err(|_| format!("invalid fitting count in {token:?}"))?;
        *counts.entry(letter.to_ascii_uppercase()).or_insert(0) += count;
    }
    Ok(counts
        .into_iter()
        .map(|(letter, count)| FittingCount::new(FittingKind::from_legacy_letter(letter), count))
        .collect())
}

/// Parse the role text row (`branch`, `cross main`, `main`, `riser`, `feed`,
/// a legacy letter, or the German name).
pub fn parse_role(text: &str) -> Option<PipeRole> {
    let trimmed = text.trim();
    let upper = trimmed.to_ascii_uppercase();
    if upper.chars().count() == 1 {
        let role = PipeRole::from_legacy_letter(upper.chars().next()?);
        if role != PipeRole::Other(' ') {
            return Some(role);
        }
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "branch" | "branch line" | "strangrohr" | "strang" => Some(PipeRole::Strangrohr),
        "cross main" | "cross-main" | "crossmain" | "distribution" | "verteilerleitung"
        | "verteiler" => Some(PipeRole::Verteilerleitung),
        "main" | "main pipe" | "hauptverteilerleitung" | "hauptleitung" => {
            Some(PipeRole::Hauptverteilerleitung)
        }
        "riser" | "drop" | "fall" | "fallsteigrohr" | "fallrohr" | "steigrohr" => {
            Some(PipeRole::FallSteigrohr)
        }
        "feed" | "supply" | "zuleitung" => Some(PipeRole::Zuleitung),
        _ => None,
    }
}

/// Parse a sprinkler type row into the canonical dialog token.
pub fn parse_sprinkler_type(text: &str) -> Option<&'static str> {
    match text.trim().to_ascii_lowercase().as_str() {
        "upright" | "stehend" => Some("upright"),
        "pendant" | "pendent" | "haengend" | "hängend" => Some("pendant"),
        "sidewall" | "seitenwand" => Some("sidewall"),
        _ => None,
    }
}

/// Parse a boolean-ish text row (`yes/no`, `true/false`, `1/0`, German).
pub fn parse_bool(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "ja" | "active" | "aktiv" | "on" => Some(true),
        "0" | "false" | "no" | "nein" | "inactive" | "inaktiv" | "off" => Some(false),
        _ => None,
    }
}

/// Decode a supply record into the model kind.
///
/// Returns `(kind, stamp_extra)`; the caller writes the extra map into the
/// supply stamp. `Err` carries a warning message and the caller keeps the old
/// values.
pub fn decode_supply(
    record: &ElementRecord,
    current: Option<&SupplyStamp>,
) -> Result<(SupplyKind, BTreeMap<String, String>), String> {
    use crate::draw::supply::SupplyParams;

    let kind = record
        .text(SUPPLY_KIND)?
        .map(|value| value.trim().to_ascii_lowercase())
        .or_else(|| {
            current.and_then(|stamp| {
                stamp.kind.map(|k| match k {
                    super::SupplyKindToken::Fixed => "fixed".to_string(),
                    super::SupplyKindToken::Curve => "pump".to_string(),
                    super::SupplyKindToken::Tank => "tank".to_string(),
                })
            })
        })
        .unwrap_or_else(|| "fixed".to_string());

    let required_real = |name: &str, fallback: Option<f64>| -> Result<f64, String> {
        match record.real(name)? {
            Some(value) => Ok(value),
            None => fallback.ok_or_else(|| format!("row {name:?} is missing")),
        }
    };

    match kind.as_str() {
        "fixed" => {
            // No invented default: a fixed supply without a pressure is an
            // error the user sees, never a silent 4 bar.
            let pressure = required_real(SUPPLY_FIXED_PRESSURE, None)?;
            if !pressure.is_finite() || pressure < 0.0 {
                return Err("fixed pressure must be ≥ 0 bar".to_string());
            }
            let params = SupplyParams::Fixed {
                pressure_bar: pressure,
            };
            Ok((params.to_supply_kind(), params.to_extra()))
        }
        "main" | "curve" => {
            // No invented main test either: a record naming the kind without
            // its values keeps the previous supply and warns (it must not
            // replace a fixed supply with a curve that has no test data).
            let static_bar = required_real(SUPPLY_STATIC_PRESSURE, None)?;
            let residual_bar = required_real(SUPPLY_RESIDUAL_PRESSURE, None)?;
            let test_flow_lpm = required_real(SUPPLY_TEST_FLOW, None)?;
            let elevation_m = record.real(SUPPLY_TEST_ELEVATION)?.unwrap_or(0.0);
            if static_bar <= residual_bar || residual_bar <= 0.0 {
                return Err("main test needs ps > pr > 0 bar".to_string());
            }
            if test_flow_lpm <= 0.0 {
                return Err("main test flow Qr must be > 0 l/min".to_string());
            }
            let params = SupplyParams::MainTest {
                static_bar,
                residual_bar,
                test_flow_lpm,
                elevation_m,
            };
            Ok((params.to_supply_kind(), params.to_extra()))
        }
        "pump" => {
            let pump_id = record.text(SUPPLY_PUMP_ID)?.unwrap_or("").to_string();
            let pump_name = record.text(SUPPLY_PUMP_NAME)?.unwrap_or("").to_string();
            let suction_bar = record.real(SUPPLY_SUCTION)?.unwrap_or(0.0);
            let tank_level_m = record.real(SUPPLY_TANK_LEVEL)?;
            let curve_lpm_bar = parse_curve(record.text(SUPPLY_CURVE)?.unwrap_or(""))?;
            if curve_lpm_bar.len() < 3 {
                return Err("a pump curve needs at least 3 points".to_string());
            }
            let params = SupplyParams::Pump {
                pump_id,
                pump_name,
                suction_bar,
                tank_level_m,
                curve_lpm_bar,
            };
            Ok((params.to_supply_kind(), params.to_extra()))
        }
        "tank" => {
            let level = required_real(SUPPLY_TANK_LEVEL, Some(0.0))?;
            if !level.is_finite() || level < 0.0 {
                return Err("tank level must be ≥ 0 m".to_string());
            }
            let params = SupplyParams::Tank { level_m: level };
            Ok((params.to_supply_kind(), params.to_extra()))
        }
        other => Err(format!(
            "unknown supply kind {other:?} (use fixed, main, pump or tank)"
        )),
    }
}

fn parse_curve(text: &str) -> Result<Vec<(f64, f64)>, String> {
    let mut points = Vec::new();
    for token in text.split(',').filter(|token| !token.trim().is_empty()) {
        let (flow, pressure) = token
            .split_once(':')
            .ok_or_else(|| format!("invalid pump curve point {token:?}"))?;
        let flow = flow
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("invalid pump curve flow in {token:?}"))?;
        let pressure = pressure
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("invalid pump curve pressure in {token:?}"))?;
        points.push((flow, pressure));
    }
    points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if points.windows(2).any(|pair| pair[1].0 <= pair[0].0) {
        return Err("pump curve flows must be strictly increasing".to_string());
    }
    Ok(points)
}

/// Write a read-only result row (or remove it when `value` is `None`).
fn set_result_real(record: &mut ElementRecord, name: &str, value: Option<f64>) {
    match value {
        Some(value) if value.is_finite() => record.set_real(name, value),
        _ => record.remove(name),
    }
}

/// Update the pipe fitting rows from `project` without touching results.
///
/// `SPRI_CHECK` calls this after the automatic fittings were derived, so the
/// Properties panel shows the read-only [`PIPE_FITTINGS_AUTO`] row and the
/// editable [`PIPE_FITTINGS`] row keeps only the manual dialog counts.
pub fn write_fitting_rows(host: &mut dyn HostApi, project: &Project) -> Result<(), PersistError> {
    let mut elements: Vec<ElementRecord> = Vec::new();
    let ids: Vec<Uuid> = project
        .network
        .pipes
        .values()
        .map(|p| p.id.as_uuid())
        .collect();
    let mut stored = read_element_records(host, &ids)?;
    for pipe in project.network.pipes.values() {
        let Some(mut record) = stored.remove(&pipe.id.as_uuid()).flatten() else {
            continue;
        };
        let original = record.clone();
        let manual = pipe.manual_fittings();
        if manual.is_empty() {
            record.remove(PIPE_FITTINGS);
        } else {
            record.set_text(PIPE_FITTINGS, encode_fittings(&manual));
        }
        if pipe.derived_fittings.is_empty() {
            record.remove(PIPE_FITTINGS_AUTO);
        } else {
            record.set_text(PIPE_FITTINGS_AUTO, encode_fittings(&pipe.derived_fittings));
        }
        if record != original {
            elements.push(record);
        }
    }
    update_element_records(host, &elements)
}

/// Update the read-only result rows of every element record from `project`.
///
/// Called after `SPRI_CALC` (with results) and when results are cleared
/// (`project.results == None`): rows with no result are removed so the
/// properties panel shows blanks rather than stale numbers.
pub fn write_result_rows(host: &mut dyn HostApi, project: &Project) -> Result<(), PersistError> {
    write_result_rows_with(host, project, true)
}

/// Remove the result rows only, leaving every input row (length, bore,
/// fittings, arm-over) as it is: `SPRI_CLEAR_RESULTS` works on the stored
/// project without a gather, so rewriting the inputs from it replaced a bore
/// just typed into Properties with the old one.
pub fn clear_result_rows(host: &mut dyn HostApi, project: &Project) -> Result<(), PersistError> {
    write_result_rows_with(host, project, false)
}

fn write_result_rows_with(
    host: &mut dyn HostApi,
    project: &Project,
    inputs: bool,
) -> Result<(), PersistError> {
    let results = project.results.as_ref();
    let mut elements: Vec<ElementRecord> = Vec::new();
    let network = &project.network;
    let ids: Vec<Uuid> = network
        .pipes
        .values()
        .map(|e| e.id.as_uuid())
        .chain(network.emitters.values().map(|e| e.id.as_uuid()))
        .chain(network.valves.values().map(|e| e.id.as_uuid()))
        .chain(network.supplies.values().map(|e| e.id.as_uuid()))
        .collect();
    let mut stored = read_element_records(host, &ids)?;

    for pipe in project.network.pipes.values() {
        let Some(mut record) = stored.remove(&pipe.id.as_uuid()).flatten() else {
            continue;
        };
        let result = results.and_then(|results| results.pipe.get(&pipe.id));
        set_result_real(
            &mut record,
            PIPE_FLOW,
            result.map(|result| result.flow.l_min()),
        );
        set_result_real(
            &mut record,
            PIPE_VELOCITY,
            result.map(|result| result.velocity_m_s),
        );
        set_result_real(
            &mut record,
            PIPE_PRESSURE_LOSS,
            result.map(|result| result.total_loss.bar()),
        );
        if !pipe.sub_number.is_empty() {
            record.set_text(PIPE_SUB_NUMBER, pipe.sub_number.clone());
        }
        if !pipe.remark.is_empty() {
            record.set_text(PIPE_REMARK, pipe.remark.clone());
        }
        if !inputs {
            elements.push(record);
            continue;
        }
        if pipe.length.m() > 0.0 {
            record.set_real(PIPE_LENGTH, pipe.length.m());
        }
        let diameter = pipe
            .inner_diameter_override
            .filter(|diameter| diameter.m() > 0.0)
            .unwrap_or(pipe.inner_diameter);
        if diameter.m() > 0.0 {
            record.set_real(PIPE_INNER_DIAMETER, diameter.mm());
        }
        let manual = pipe.manual_fittings();
        if manual.is_empty() {
            record.remove(PIPE_FITTINGS);
        } else {
            record.set_text(PIPE_FITTINGS, encode_fittings(&manual));
        }
        if pipe.derived_fittings.is_empty() {
            record.remove(PIPE_FITTINGS_AUTO);
        } else {
            record.set_text(PIPE_FITTINGS_AUTO, encode_fittings(&pipe.derived_fittings));
        }
        record.set_real(PIPE_EXTRA_EQUIVALENT, pipe.extra_equivalent_length.m());
        elements.push(record);
    }

    for emitter in project.network.emitters.values() {
        let Some(mut record) = stored.remove(&emitter.id.as_uuid()).flatten() else {
            continue;
        };
        let result = results.and_then(|results| results.emitter.get(&emitter.id));
        set_result_real(
            &mut record,
            SPRINKLER_PRESSURE,
            result.map(|result| result.pressure.bar()),
        );
        set_result_real(
            &mut record,
            SPRINKLER_FLOW,
            result.map(|result| result.flow.l_min()),
        );
        if !emitter.number.is_empty() {
            record.set_text(SPRINKLER_NUMBER, emitter.number.clone());
        }
        // The arm-over rows are inputs (`record_from_stamp` writes them from
        // the stamp). The model connection here is the *resolved* one: it
        // includes the flexible hose added by the gather, and writing it back
        // made the next sync store hose + arm as the arm input — the hose was
        // added again on every calculation.
        elements.push(record);
    }

    for valve in project.network.valves.values() {
        if let Some(mut record) = stored.remove(&valve.id.as_uuid()).flatten() {
            if !valve.number.is_empty() {
                record.set_text(VALVE_NUMBER, valve.number.clone());
            }
            elements.push(record);
        }
    }

    for supply in project.network.supplies.values() {
        if let Some(mut record) = stored.remove(&supply.id.as_uuid()).flatten() {
            // The same available pressure as panel and report: the operating
            // point at the feed (supply + pump heads), not the node pressure.
            let result = results
                .and_then(|results| crate::calc::export::operating_point(project, results))
                .map(|(_, pressure)| pressure);
            set_result_real(&mut record, SUPPLY_AVAILABLE_PRESSURE, result);
            if !supply.number.is_empty() {
                record.set_text(SUPPLY_NUMBER, supply.number.clone());
            }
            elements.push(record);
        }
    }

    update_element_records(host, &elements)
}

/// Write (or replace) an element's stamp, class key and design record.
///
/// `project` supplies model fallbacks for values the stamp does not store.
pub fn write_stamp_and_record(
    host: &mut dyn HostApi,
    handle: Handle,
    stamp: &super::EntityStamp,
    project: Option<&Project>,
) -> Result<(), PersistError> {
    super::write_stamp(host, handle, stamp)?;
    let Some((class_id, id)) = class_for_stamp(stamp) else {
        return Ok(());
    };
    write_class_stamp(host, handle, class_id, id)?;
    write_element_record(host, &record_from_stamp(stamp, project))
}

/// Ensure every stamped element carries its class key and design record
/// (older drawings have only the `SPRINKLER_OCS` stamp).
///
/// # Errors
/// [`PersistError`] when discovery, a stamp write or a record write fails.
pub fn ensure_element_records(host: &mut dyn HostApi) -> Result<(), PersistError> {
    let project = super::load_project(host).ok().flatten();
    let mut found = super::find_stamped_entities(host)?;
    let _ = sync_records(host, &mut found, project.as_ref())?;
    Ok(())
}

/// Overlay the design records onto the identity stamps (record wins) and
/// back-fill missing class keys/records. Returns the records for the gatherer
/// (supplemental fields: fittings, extra length, connections) and warnings for
/// invalid choice-like text.
pub fn sync_records(
    host: &mut dyn HostApi,
    found: &mut [super::StampedEntity],
    project: Option<&Project>,
) -> Result<(BTreeMap<Uuid, ElementRecord>, Vec<String>), PersistError> {
    let mut records = BTreeMap::new();
    let mut warnings = Vec::new();
    // Changed existing records, written in batches at the end.
    let mut updates: Vec<ElementRecord> = Vec::new();
    // Every other write waits for the end of the loop too. Out of process, a
    // write drops the plugin's drawing cache and the next read in the loop
    // fetched the whole drawing again: a pasted network of 1300 elements
    // without records froze the first command for 45 s (Dec 2026).
    let mut class_writes: Vec<(Handle, &'static str, Uuid)> = Vec::new();
    let mut stamp_writes: Vec<(Handle, super::EntityStamp)> = Vec::new();
    let mut creates: Vec<ElementRecord> = Vec::new();
    let ids: Vec<Uuid> = found
        .iter()
        .filter_map(|item| class_for_stamp(&item.stamp).map(|(_, id)| id))
        .collect();
    let mut stored = read_element_records(host, &ids)?;

    for item in found.iter_mut() {
        let Some((class_id, id)) = class_for_stamp(&item.stamp) else {
            continue;
        };
        // 1. Class key (identity stamp) — always present after this pass.
        if host.read_record(item.handle, class_id).is_none() {
            class_writes.push((item.handle, class_id, id));
        }

        // 2. Record: keep any existing edited values, fill only missing rows.
        // Prefetched; a duplicate id (copied entity) sees the record the
        // earlier item wrote.
        let existing = stored.get(&id).cloned().flatten();
        let mut record = match &existing {
            Some(record) => record.clone(),
            None => record_from_stamp(&item.stamp, project),
        };
        let base = record_from_stamp(&item.stamp, project);
        for (name, value) in base.pairs {
            if record.get(&name).is_none() {
                record.pairs.push((name, value));
            }
        }

        // 3. Record → stamp (record wins). Invalid choice-like text keeps the
        //    old stamp value and reports a warning.
        let before = item.stamp.clone();
        apply_record_to_stamp(&record, &mut item.stamp, project, &mut warnings);

        // 4. Read-only view rows that the geometry/model can fill.
        match &item.stamp {
            super::EntityStamp::Pipe(pipe_stamp) => {
                fill_pipe_view(host, item.handle, pipe_stamp, project, &mut record);
            }
            super::EntityStamp::Supply(supply_stamp) => {
                record.set_text(
                    SUPPLY_STATE,
                    if crate::draw::supply::supply_defined_from_stamp(supply_stamp) {
                        "set"
                    } else {
                        "not set"
                    },
                );
            }
            _ => {}
        }

        // 5. Persist the merged record and the synced stamp. Write the stamp
        //    first (stamp-only, so it cannot replace the merged record) and
        //    only when the record actually changed a value.
        if item.stamp != before {
            stamp_writes.push((item.handle, item.stamp.clone()));
        }
        match &existing {
            None => creates.push(record.clone()),
            Some(existing) if *existing != record => {
                // A duplicate id (copied entity) updates the record an earlier
                // item of this pass creates or changes.
                if let Some(pending) = creates.iter_mut().find(|pending| pending.id == record.id) {
                    *pending = record.clone();
                } else {
                    updates.retain(|pending| pending.id != record.id);
                    updates.push(record.clone());
                }
            }
            Some(_) => {}
        }
        stored.insert(id, Some(record.clone()));
        records.insert(id, record);
    }
    for (handle, class_id, id) in class_writes {
        if let Err(error) = write_class_stamp(host, handle, class_id, id) {
            warnings.push(format!("class stamp: {error}"));
        }
    }
    for (handle, stamp) in &stamp_writes {
        super::stamp::write_stamp_only(host, *handle, stamp)?;
    }
    for record in &creates {
        write_element_record(host, record)?;
    }
    update_element_records(host, &updates)?;

    Ok((records, warnings))
}

fn fill_pipe_view(
    host: &dyn HostApi,
    handle: Handle,
    stamp: &PipeStamp,
    project: Option<&Project>,
    record: &mut ElementRecord,
) {
    if let Some(ocs_plugin_api::host::EntityType::Line(line)) = host.document().get_entity(handle) {
        let dx = line.end.x - line.start.x;
        let dy = line.end.y - line.start.y;
        let dz = line.end.z - line.start.z;
        let length =
            (dx * dx + dy * dy + dz * dz).sqrt() * crate::drawing_units::metres_per_unit(host);
        // An imported stored length is the calculation's length while the
        // line keeps its drawn length (`calc::apply_stored_lengths`): show
        // that one, not the drawn one.
        let stamp_value = |key: &str| {
            stamp
                .extra
                .get(key)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
        };
        let stored = match (
            stamp_value(crate::calc::STORED_LENGTH_KEY),
            stamp_value(crate::calc::STORED_LENGTH_DRAWN_KEY),
        ) {
            (Some(stored), Some(drawn_then)) if (length - drawn_then).abs() <= 1e-3 => Some(stored),
            _ => None,
        };
        let length = stored.unwrap_or(length);
        if length.is_finite() && length > 0.0 {
            record.set_real(PIPE_LENGTH, length);
        }
    }
    // The one inner-diameter resolution of the calculation (model value →
    // selected series row → catalog). A selected series without a
    // row shows no value — never the built-in table.
    if project.is_some() {
        match pipe_view_inner_diameter_mm(stamp, project) {
            Some(diameter) => record.set_real(PIPE_INNER_DIAMETER, diameter),
            None => record.remove(PIPE_INNER_DIAMETER),
        }
        record.set_text(
            PIPE_INNER_DIAMETER_SOURCE,
            pipe_inner_diameter_source(stamp, project),
        );
    }
    if let Some(pipe) = project.and_then(|project| project.network.pipes.get(&stamp.id)) {
        if !pipe.sub_number.is_empty() {
            record.set_text(PIPE_SUB_NUMBER, pipe.sub_number.clone());
        }
        if !pipe.remark.is_empty() {
            record.set_text(PIPE_REMARK, pipe.remark.clone());
        }
    }
}

/// The Properties "Inner diameter (mm)" of `stamp`'s pipe from the one
/// resolver in `spri-calc`, with the standard and catalog the calculation uses.
/// A pending user entry in the stamp (`dovr`) wins until the
/// next gather stores it in the model. `None` when the pipe is not in the model
/// or its selected series has no row for the DN.
fn pipe_view_inner_diameter_mm(stamp: &PipeStamp, project: Option<&Project>) -> Option<f64> {
    // An explicit stamp key is the pending edit: `> 0` is an override, `0`
    // means the user cleared it and the table value applies again.
    if let Some(text) = stamp.extra.get(PIPE_INNER_DIAMETER_OVERRIDE_KEY) {
        if let Some(millimetres) = text
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && *value > 0.0)
        {
            return Some(millimetres);
        }
        // A `0` (or a malformed key) means the override is cleared and the
        // table value applies again.
        let project = project?;
        let mut pipe = sized_like_stamp(project.network.pipes.get(&stamp.id)?, stamp);
        pipe.inner_diameter_override = None;
        let standard = crate::setup::command::settings_of(project).standard.label();
        return spri_calc::pipe_inner_diameter_mm(standard, &project.tables, &pipe);
    }
    let project = project?;
    let model = project.network.pipes.get(&stamp.id)?;
    let mut pipe = sized_like_stamp(model, stamp);
    // A bore stored in the model belongs to the model's size; after a DN or
    // series change on the stamp it no longer applies.
    if pipe.nominal_dn != model.nominal_dn || pipe.material != model.material {
        pipe.inner_diameter_override = None;
    }
    let standard = crate::setup::command::settings_of(project).standard.label();
    spri_calc::pipe_inner_diameter_mm(standard, &project.tables, &pipe)
}

/// The model pipe with the stamp's DN and series: the stamp is the drawing's
/// current size, the model the last gather. Resolving the bore from the
/// model's size showed the old size's bore right after a DN change, and the
/// next sync stored it as a user entry (DN100's 107.9 mm on DN150, Nov 2026).
fn sized_like_stamp(model: &spri_model::Pipe, stamp: &PipeStamp) -> spri_model::Pipe {
    let mut pipe = model.clone();
    if let Some(dn) = stamp.nominal_dn_mm {
        pipe.nominal_dn = dn;
    }
    if let Some(series) = &stamp.series {
        pipe.material = Some(series.clone());
    }
    pipe
}

/// `element` when the displayed inner diameter is stored on the pipe (user
/// override or an imported element value), `table` when it comes from the
/// selected series or the project table.
fn pipe_inner_diameter_source(stamp: &PipeStamp, project: Option<&Project>) -> &'static str {
    let stamp_override = stamp
        .extra
        .get(PIPE_INNER_DIAMETER_OVERRIDE_KEY)
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|value| value.is_finite());
    match stamp_override {
        Some(millimetres) if millimetres > 0.0 => return "element",
        Some(_) => return "table",
        None => {}
    }
    let has_model_override = project
        .and_then(|project| project.network.pipes.get(&stamp.id))
        .and_then(|pipe| pipe.inner_diameter_override)
        .is_some_and(|diameter| diameter.m() > 0.0);
    if has_model_override {
        "element"
    } else {
        "table"
    }
}

fn apply_record_to_stamp(
    record: &ElementRecord,
    stamp: &mut super::EntityStamp,
    project: Option<&Project>,
    warnings: &mut Vec<String>,
) {
    match stamp {
        super::EntityStamp::Pipe(pipe) => apply_pipe_record(record, pipe, project, warnings),
        super::EntityStamp::Emitter(emitter) => apply_sprinkler_record(record, emitter, warnings),
        super::EntityStamp::Valve(valve) => apply_valve_record(record, valve, warnings),
        super::EntityStamp::Supply(supply) => apply_supply_record(record, supply, warnings),
        super::EntityStamp::Pump(_) => {}
        super::EntityStamp::Area(_) | super::EntityStamp::Result(_) => {}
    }
}

fn apply_pipe_record(
    record: &ElementRecord,
    stamp: &mut PipeStamp,
    project: Option<&Project>,
    warnings: &mut Vec<String>,
) {
    // Inner diameter: the row is the resolved value until the user edits it.
    // An edit (the value differs from what the row showed) becomes the element
    // override; `0` clears it. An unchanged row never invents an override.
    let displayed_before = pipe_view_inner_diameter_mm(stamp, project);
    // The row shows the bore resolved for the DN/series it was written with.
    // When the DN or series changes (in this record or on the stamp), the row
    // still holds the old size's bore: that is not a user entry. Taking it as
    // one stored DN100's 107.9 mm on pipes changed to DN150 (18 Nov).
    // Compared with what the rows show for the stamp (stamp value, else the
    // model's), as `record_from_stamp` writes them.
    let model = project.and_then(|project| project.network.pipes.get(&stamp.id));
    let own_dn = stamp
        .nominal_dn_mm
        .or_else(|| model.map(|pipe| pipe.nominal_dn));
    let own_series = stamp
        .series
        .clone()
        .or_else(|| model.and_then(|pipe| pipe.material.clone()));
    let record_dn = record.integer(PIPE_DN).ok().flatten();
    let record_series = record.text(PIPE_SERIES).ok().flatten().map(str::to_string);
    let size_changed = record_dn.is_some_and(|dn| Some(dn as i32) != own_dn)
        || record_series.is_some_and(|row| Some(row) != own_series);
    match record.real(PIPE_INNER_DIAMETER) {
        // A new DN or series: the row is the old size's bore, and a bore
        // stored for the old size no longer applies either (cleared, `0`).
        _ if size_changed => {
            stamp.extra.insert(
                PIPE_INNER_DIAMETER_OVERRIDE_KEY.to_string(),
                "0".to_string(),
            );
        }
        Ok(Some(millimetres)) if !millimetres.is_finite() || millimetres < 0.0 => {
            warnings.push(format!(
                "pipe inner diameter {millimetres} must be a non-negative number of millimetres"
            ));
        }
        Ok(Some(0.0)) => {
            // Clearing the row removes the override; the table value applies.
            stamp.extra.insert(
                PIPE_INNER_DIAMETER_OVERRIDE_KEY.to_string(),
                "0".to_string(),
            );
        }
        Ok(Some(millimetres)) => {
            // A stale row shows the bore of the current size or of the size
            // the model still holds (a write that updated the DN/series rows
            // but not this one); only a third value is a user entry.
            let same = |displayed: Option<f64>| {
                displayed.is_some_and(|displayed| (displayed - millimetres).abs() <= 1e-6)
            };
            let previous_size = project.and_then(|project| {
                let pipe = project.network.pipes.get(&stamp.id)?;
                let standard = crate::setup::command::settings_of(project).standard.label();
                spri_calc::pipe_inner_diameter_mm(standard, &project.tables, pipe)
            });
            let unchanged = same(displayed_before) || same(previous_size);
            if !unchanged {
                stamp.extra.insert(
                    PIPE_INNER_DIAMETER_OVERRIDE_KEY.to_string(),
                    format!("{millimetres:.6}"),
                );
            }
        }
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.integer(PIPE_DN) {
        Ok(Some(dn)) => match i32::try_from(dn) {
            Ok(dn) if dn > 0 => stamp.nominal_dn_mm = Some(dn),
            _ => warnings.push(format!("pipe DN {dn} is not a positive nominal diameter")),
        },
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.text(PIPE_ROLE) {
        Ok(Some(text)) => match parse_role(text) {
            Some(role) => stamp.role = Some(role),
            None => warnings.push(format!(
                "pipe role {text:?} is not a known role; keeping the old role"
            )),
        },
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.text(PIPE_SERIES) {
        Ok(Some(series)) => {
            // The Properties field is text; accept only the catalog variants
            // (or the older `DIN` default) and reject typos instead of
            // silently storing an unresolvable series.
            let mut known: Vec<String> = ["NFPA 13", "VdS CEA 4001", "FM DS 3-0"]
                .into_iter()
                .flat_map(spri_catalog::pipe_standards)
                .flat_map(|standard| standard.variants)
                .map(|variant| variant.id.to_string())
                .collect();
            known.push("DIN".to_string());
            if known
                .iter()
                .any(|id| id.eq_ignore_ascii_case(series.trim()))
            {
                stamp.series = Some(series.trim().to_string());
            } else {
                warnings.push(format!(
                    "pipe series {series:?} is not a catalog variant; keeping the old series"
                ));
            }
        }
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.real(PIPE_C_FACTOR) {
        Ok(Some(c)) if c > 0.0 => {
            stamp.extra.insert("c".to_string(), format!("{c:.6}"));
        }
        // 0 / an empty row is an **explicit clear**: keep
        // the key with `"0"` so `apply_stored_c_factors` can also drop the
        // stored-model fallback on every piece of a split LINE instead of
        // reading "absent" as "keep the imported C".
        Ok(Some(0.0)) => {
            stamp.extra.insert("c".to_string(), "0".to_string());
        }
        Ok(Some(c)) => warnings.push(format!("pipe C factor {c} must be positive")),
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.real(PIPE_ROUGHNESS) {
        Ok(Some(roughness_mm)) if roughness_mm.is_finite() && roughness_mm > 0.0 => {
            stamp
                .extra
                .insert("eps".to_string(), format!("{roughness_mm:.6}"));
        }
        Ok(Some(0.0)) => {
            stamp.extra.remove("eps");
        }
        Ok(Some(roughness_mm)) => {
            warnings.push(format!("pipe roughness {roughness_mm} mm must be positive"))
        }
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.real(PIPE_EXTRA_EQUIVALENT) {
        Ok(Some(length)) if length.is_finite() && length >= 0.0 => {
            stamp
                .extra
                .insert("zlaenge".to_string(), format!("{length:.6}"));
        }
        Ok(Some(length)) => {
            warnings.push(format!("special equivalent length {length} must be ≥ 0 m"))
        }
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.text(PIPE_FITTINGS) {
        Ok(Some(text)) => match parse_fittings(text) {
            Ok(fittings) => {
                // Keep one generic row so the record stays authoritative even
                // though the dialog's per-end keys cannot express every split.
                stamp
                    .extra
                    .insert("fittings".to_string(), encode_fittings(&fittings));
                crate::draw::pipes::sync_end_keys_with_aggregate(&mut stamp.extra, &fittings);
            }
            Err(message) => warnings.push(format!("pipe fittings: {message}")),
        },
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    // Editable identity. An empty text clears the stored value.
    let mut identity_touched = false;
    for (row, key) in [
        (PIPE_NUMBER, crate::draw::pipes::EXTRA_NUMBER),
        (PIPE_SUB_NUMBER, crate::draw::pipes::EXTRA_SUB_NUMBER),
        (PIPE_REMARK, crate::draw::pipes::EXTRA_REMARK),
    ] {
        match record.text(row) {
            Ok(Some(text)) => {
                let value = if key == crate::draw::pipes::EXTRA_SUB_NUMBER {
                    spri_model::network::normalise_sub_number(text)
                } else {
                    text.to_string()
                };
                stamp.extra.insert(key.to_string(), value);
                identity_touched = true;
            }
            Ok(None) => {}
            Err(message) => warnings.push(message),
        }
    }
    if identity_touched {
        stamp.extra.insert(
            crate::draw::pipes::EXTRA_IDENTITY_SET.to_string(),
            "1".to_string(),
        );
    }
}

fn apply_sprinkler_record(
    record: &ElementRecord,
    stamp: &mut super::EmitterStamp,
    warnings: &mut Vec<String>,
) {
    match record.real(SPRINKLER_K) {
        Ok(Some(k)) if k > 0.0 => stamp.k_factor_lpm_bar_n = Some(k),
        Ok(Some(k)) => warnings.push(format!("sprinkler K factor {k} must be positive")),
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.real(SPRINKLER_EXPONENT) {
        Ok(Some(n)) if n > 0.0 && n <= 1.0 => {
            stamp.extra.insert("n".to_string(), format!("{n}"));
        }
        Ok(Some(n)) => warnings.push(format!("sprinkler exponent {n} is outside (0, 1]")),
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.real(SPRINKLER_MIN_PRESSURE) {
        Ok(Some(pmin)) if pmin >= 0.0 => stamp.min_pressure_bar = Some(pmin),
        Ok(Some(pmin)) => warnings.push(format!("minimum pressure {pmin} must be ≥ 0 bar")),
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    // Coverage: a Properties edit reaches the stamp like the density;
    // 0 removes it (the type/project value applies).
    match record.real(SPRINKLER_COVERAGE) {
        Ok(Some(coverage)) if coverage.is_finite() && coverage > 0.0 => {
            stamp.extra.remove("area");
            stamp.extra.insert(
                super::stamp::EXTRA_COVERAGE.to_string(),
                format!("{coverage}"),
            );
        }
        Ok(Some(0.0)) => {
            stamp.extra.remove(super::stamp::EXTRA_COVERAGE);
            stamp.extra.remove("area");
        }
        Ok(Some(coverage)) => warnings.push(format!(
            "sprinkler coverage {coverage} must be > 0 m² (0 = none)"
        )),
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.real(SPRINKLER_DENSITY) {
        Ok(Some(density)) if density.is_finite() && density > 0.0 => {
            stamp.extra.insert("dens".to_string(), format!("{density}"));
        }
        Ok(Some(0.0)) => {
            // 0 = inherit the design-area/project density.
            stamp.extra.remove("dens");
        }
        Ok(Some(density)) => warnings.push(format!(
            "sprinkler density {density} must be > 0 mm/min (0 = inherit)"
        )),
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.text(SPRINKLER_TYPE) {
        Ok(Some(type_name)) => match parse_sprinkler_type(type_name) {
            Some(canonical) => {
                stamp
                    .extra
                    .insert("type".to_string(), canonical.to_string());
            }
            None => warnings.push(format!(
                "sprinkler type {type_name:?} is not upright/pendant/sidewall; keeping the old type"
            )),
        },
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.text(SPRINKLER_ACTIVE) {
        Ok(Some(active)) => match parse_bool(active) {
            Some(active) => stamp.active = Some(active),
            None => warnings.push(format!(
                "active value {active:?} is not yes/no; keeping the old value"
            )),
        },
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    let length = record.real(SPRINKLER_ARM_LENGTH);
    let height = record.real(SPRINKLER_ARM_HEIGHT);
    let dn = record.integer(SPRINKLER_ARM_DN);
    let c_factor = record.real(SPRINKLER_ARM_C);
    match (length, dn) {
        (Err(message), _) | (_, Err(message)) => warnings.push(message),
        (Ok(Some(length)), Ok(Some(_))) if !length.is_finite() || length < 0.0 => {
            warnings.push(format!("arm-over length {length} must be ≥ 0 m"));
        }
        (Ok(Some(_)), Ok(Some(dn))) if dn <= 0 || dn > i64::from(u32::MAX) => {
            warnings.push(format!("arm-over DN {dn} is not a valid nominal diameter"));
        }
        (Ok(Some(length)), Ok(Some(dn))) => {
            // Length 0 is a real zero-length connection, not "none": older
            // files store the undrawn connection as a zero-length pipe and the
            // solver auto-fills it; newer ones keep it on the emitter without loss.
            stamp
                .extra
                .insert("arm".to_string(), format!("{length:.6}"));
            stamp.extra.insert("armdn".to_string(), dn.to_string());
            match height {
                Ok(Some(value)) if value.is_finite() => {
                    // Positive = head above the tee; a negative value is a
                    // sprinkler below the branch and must survive.
                    stamp
                        .extra
                        .insert("armh".to_string(), format!("{value:.6}"));
                }
                Ok(Some(value)) => {
                    warnings.push(format!("arm-over height {value} must be finite"));
                }
                Ok(None) => {
                    // Blank = no static offset (old records default to 0 too).
                    stamp.extra.remove("armh");
                }
                Err(message) => warnings.push(message),
            }
            match c_factor {
                Ok(Some(c)) if c.is_finite() && c > 0.0 => {
                    stamp.extra.insert("armc".to_string(), format!("{c}"));
                }
                Ok(Some(c)) => warnings.push(format!(
                    "arm-over C-factor {c} must be > 0; keeping the old value"
                )),
                Ok(None) => {
                    stamp.extra.remove("armc");
                }
                Err(message) => warnings.push(message),
            }
        }
        (Ok(None), _) | (_, Ok(None)) => {
            // No length or no DN entered: no arm-over connection. A stale
            // value from the Properties template is not an error.
            stamp.extra.remove("arm");
            stamp.extra.remove("armdn");
            stamp.extra.remove("armc");
            stamp.extra.remove("armh");
        }
    }
}

fn apply_valve_record(record: &ElementRecord, stamp: &mut ValveStamp, warnings: &mut Vec<String>) {
    match record.text(VALVE_KIND) {
        Ok(Some(kind)) => match crate::draw::symbols::parse_valve_kind(kind) {
            Some(kind) => stamp.kind = Some(kind),
            None => warnings.push(format!(
                "valve kind {kind:?} is not gate/globe/butterfly/check/wet/dry/deluge; \
                 keeping the old kind"
            )),
        },
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    let stored_length = stamp
        .extra
        .get("aequi")
        .and_then(|value| value.parse::<f64>().ok());
    match record.real(VALVE_EQUIVALENT_LENGTH) {
        Ok(Some(length)) if length.is_finite() && length >= 0.0 => {
            // While "from table" is set the calculation prices the table
            // value: a changed manual length has no effect, so say so instead
            // of showing it as an input in use.
            let table_on = record
                .text(VALVE_USE_TABLE)
                .ok()
                .flatten()
                .and_then(parse_bool)
                .unwrap_or_else(|| stamp.extra.get("aequi_auto").is_some_and(|v| v == "1"));
            let changed = !stored_length.is_some_and(|old| (old - length).abs() <= 1e-6);
            if table_on && changed {
                warnings.push(format!(
                    "valve equivalent length {length} m is stored but not used while \
                     \"{VALVE_USE_TABLE}\" is yes; set it to no to use it"
                ));
            }
            stamp
                .extra
                .insert("aequi".to_string(), format!("{length:.6}"));
        }
        Ok(Some(length)) => {
            warnings.push(format!("valve equivalent length {length} must be ≥ 0 m"))
        }
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.text(VALVE_USE_TABLE) {
        Ok(Some(value)) => match parse_bool(value) {
            Some(use_table) => {
                stamp.extra.insert(
                    "aequi_auto".to_string(),
                    if use_table { "1" } else { "0" }.to_string(),
                );
            }
            None => warnings.push(format!(
                "valve from-table value {value:?} is not yes/no; keeping the old value"
            )),
        },
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
    match record.text(VALVE_LABEL) {
        Ok(Some(label)) => {
            if label.trim().is_empty() {
                stamp.extra.remove("label");
            } else {
                stamp.extra.insert("label".to_string(), label.to_string());
            }
        }
        Ok(None) => {}
        Err(message) => warnings.push(message),
    }
}

fn apply_supply_record(
    record: &ElementRecord,
    stamp: &mut SupplyStamp,
    warnings: &mut Vec<String>,
) {
    match decode_supply(record, Some(stamp)) {
        Ok((kind, extra)) => {
            let entered = match &kind {
                SupplyKind::FixedPressure(pressure) => pressure.bar() > 0.0,
                // A main-test or pump curve always describes an entered supply.
                SupplyKind::Curve(_) | SupplyKind::Tank { .. } => true,
            };
            if entered {
                // `unset=1` marks a feed-in the drawing does
                // not describe. Entering a supply value in Properties is the
                // same statement as `SPRI_SUPPLY_APPLY`: the supply is defined.
                stamp.extra.remove(crate::draw::supply::SUPPLY_UNSET_KEY);
            }
            stamp.kind = Some(match kind {
                SupplyKind::FixedPressure(_) => super::SupplyKindToken::Fixed,
                SupplyKind::Curve(_) => super::SupplyKindToken::Curve,
                SupplyKind::Tank { .. } => super::SupplyKindToken::Tank,
            });
            // Remove stale supply keys before installing the decoded set.
            for key in [
                "smode", "p", "ps", "pr", "qr", "dz", "pump", "pname", "suction", "level", "cq",
                "cp", "slabel",
            ] {
                stamp.extra.remove(key);
            }
            stamp.extra.extend(extra);
        }
        Err(message) => warnings.push(format!("supply values: {message}; keeping the old values")),
    }
}

/// Which valve the solver prices on each pipe, as a value comparable between
/// the stored and the freshly gathered network.
///
/// Uses the one placement rule (`inline_valve_loss_pipe`); an own-link valve is
/// its own solver link and never enters a pipe's stored fitting length.
fn inline_valve_signatures(
    network: &spri_model::Network,
) -> BTreeMap<PipeId, Vec<(String, bool, Option<i64>)>> {
    let mut out: BTreeMap<PipeId, Vec<(String, bool, Option<i64>)>> = BTreeMap::new();
    for valve in network.valves.values() {
        let Some(pipe) = spri_model::network::inline_valve_loss_pipe(network, valve) else {
            continue;
        };
        let equivalent = valve
            .equivalent_length_m
            .map(|length| (length.m() * 1e9).round() as i64);
        out.entry(pipe).or_default().push((
            format!("{:?}", valve.kind),
            valve.use_table,
            equivalent,
        ));
    }
    for values in out.values_mut() {
        values.sort();
    }
    out
}

/// Apply record supplemental fields (fittings, special length, arm-over
/// connection, coverage, numbers) to a freshly gathered network.
///
/// Values not present in a record fall back to the stored project model so
/// imported drawings keep their data.
pub fn apply_records_to_network(
    network: &mut spri_model::Network,
    stored: &spri_model::Network,
    records: &BTreeMap<Uuid, ElementRecord>,
    warnings: &mut Vec<String>,
) {
    // A model `Valve` is not a pipe field, so the per-pipe stale check below
    // cannot see it in `pipe.fittings`. Snapshot which valve the solver would
    // price on each pipe (same rule as `inline_valve_loss_pipe`) for the old
    // and the new network; a change clears that pipe's stored fitting length.
    let old_valves = inline_valve_signatures(stored);
    let new_valves = inline_valve_signatures(network);
    for (id, record) in records {
        if let Some(pipe) = network.pipes.get_mut(&PipeId::from_uuid(*id)) {
            let old = stored.pipes.get(&PipeId::from_uuid(*id));
            // The user's per-pipe "automatic fittings from geometry" choice
            // lives in the stored network; a rebuilt pipe defaults to `true`,
            // so without this a manual-only pipe got derived fittings again.
            if let Some(old) = old {
                pipe.automatic_fittings = old.automatic_fittings;
            }
            // C-factor: the Properties row reflects the element value. A
            // cleared row (0/absent) must also clear the stored-model fallback
            // that `apply_stored_c_factors` applied, otherwise a cleared
            // override would come back on the next gather.
            match record.real(PIPE_C_FACTOR) {
                Ok(Some(c)) if c.is_finite() && c > 0.0 => pipe.c_factor = Some(c),
                Ok(Some(_)) | Ok(None) => pipe.c_factor = None,
                Err(message) => warnings.push(message),
            }
            match record.text(PIPE_FITTINGS) {
                Ok(Some(text)) => match parse_fittings(text) {
                    Ok(fittings) => pipe.fittings = fittings,
                    Err(message) => warnings.push(format!("pipe fittings: {message}")),
                },
                Ok(None) => {
                    if let Some(old) = old {
                        // Never re-import the previous run's automatic share
                        // as manual counts.
                        pipe.fittings = old.manual_fittings();
                    }
                }
                Err(message) => warnings.push(message),
            }
            match record.real(PIPE_EXTRA_EQUIVALENT) {
                Ok(Some(length)) if length >= 0.0 => {
                    pipe.extra_equivalent_length = Length::from_m(length);
                }
                Ok(Some(length)) => {
                    warnings.push(format!("special equivalent length {length} must be ≥ 0 m"))
                }
                Ok(None) => {
                    if let Some(old) = old {
                        pipe.extra_equivalent_length = old.extra_equivalent_length;
                    }
                }
                Err(message) => warnings.push(message),
            }
            // Stored-length hygiene: an element-stored
            // fitting length is
            // the final value of one combination of length, DN and fitting
            // counts. Once the user changes any of them the stored value is
            // stale and must not keep deciding the hydraulic length, so the
            // pipe falls back to the table-priced fittings.
            if let Some(old) = old {
                // Manual counts only: at this point
                // `pipe.fittings` holds the record/manual share, while
                // `old.fittings` is manual + automatic after the previous
                // gather. Comparing the merged vectors would see the automatic
                // share as an edit on every gather.
                let changed = (pipe.length.m() - old.length.m()).abs() > 1e-9
                    || pipe.nominal_dn != old.nominal_dn
                    // Every fitting's equivalent length and the bore are
                    // tabulated per series: a series or bore change prices
                    // the fittings anew.
                    || pipe.material != old.material
                    || pipe.inner_diameter_override != old.inner_diameter_override
                    || pipe.fittings != old.manual_fittings()
                    // A reducer length is not part of `pipe.fittings` either.
                    || (pipe.reducer_equivalent_length.m()
                        - old.reducer_equivalent_length.m())
                    .abs()
                        > 1e-9
                    || old_valves.get(&PipeId::from_uuid(*id))
                        != new_valves.get(&PipeId::from_uuid(*id));
                // The element-stored value is not a stamp field: carry it into
                // the gathered pipe while it is current, and drop it once the
                // inputs it was computed from changed.
                pipe.fittings_length_override = if changed {
                    None
                } else {
                    old.fittings_length_override
                };
            }
            if let Ok(Some(number)) = record.text(PIPE_NUMBER) {
                if !number.is_empty() {
                    pipe.number = number.to_string();
                }
            }
            if let Ok(Some(sub_number)) = record.text(PIPE_SUB_NUMBER) {
                pipe.sub_number = spri_model::network::normalise_sub_number(sub_number);
            }
            if let Ok(Some(remark)) = record.text(PIPE_REMARK) {
                pipe.remark = remark.to_string();
            }
        }

        if let Some(emitter) = network.emitters.get_mut(&EmitterId::from_uuid(*id)) {
            if let Ok(Some(coverage)) = record.real(SPRINKLER_COVERAGE) {
                if coverage.is_finite() && coverage >= 0.0 {
                    emitter.coverage_area_m2 = Some(coverage);
                }
            }
            match record.real(SPRINKLER_DENSITY) {
                Ok(Some(density)) if density.is_finite() && density > 0.0 => {
                    emitter.density_mm_min = Some(density);
                }
                Ok(Some(_)) => emitter.density_mm_min = None,
                Ok(None) => {
                    if let Some(old) = stored.emitters.get(&EmitterId::from_uuid(*id)) {
                        emitter.density_mm_min = old.density_mm_min;
                    }
                }
                Err(message) => warnings.push(message),
            }
            // The arm-over connection is read from the synced stamp into
            // `SprinklerData` by `calc::gather` (one stamp→model reader:
            // `emitter_connection_from_stamp`), not applied a second time here.
            if let Ok(Some(number)) = record.text(SPRINKLER_NUMBER) {
                if !number.is_empty() {
                    emitter.number = number.to_string();
                }
            }
        }

        if let Some(valve) = network.valves.get_mut(&ValveId::from_uuid(*id)) {
            if let Ok(Some(number)) = record.text(VALVE_NUMBER) {
                if !number.is_empty() {
                    valve.number = number.to_string();
                }
            }
        }

        if let Some(supply) = network.supplies.get_mut(&SupplyId::from_uuid(*id)) {
            if let Ok(Some(number)) = record.text(SUPPLY_NUMBER) {
                if !number.is_empty() {
                    supply.number = number.to_string();
                }
            }
        }
    }
}

/// The stamp class application names this plugin writes (for manifests and
/// tests).
pub const CLASS_KEYS: [&str; 4] = [PIPE_CLASS, SPRINKLER_CLASS, VALVE_CLASS, SUPPLY_CLASS];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::{AreaStamp, EntityStamp, ResultStamp, ValveStamp};

    #[test]
    fn record_round_trips_through_alternating_entries() {
        let mut record = ElementRecord::new("id");
        record.set_integer(PIPE_DN, 50);
        record.set_real(PIPE_C_FACTOR, 120.0);
        record.set_text(PIPE_ROLE, "branch");
        let entries = record.to_entries();
        let back = ElementRecord::from_entries("id", &entries).expect("decode");
        assert_eq!(back, record);
        assert_eq!(back.integer(PIPE_DN).expect("int"), Some(50));
        assert_eq!(back.real(PIPE_C_FACTOR).expect("real"), Some(120.0));
        assert_eq!(back.text(PIPE_ROLE).expect("text"), Some("branch"));
    }

    #[test]
    fn malformed_entries_are_typed_errors() {
        assert!(ElementRecord::from_entries("id", &[XRecordEntry::string(1, "odd")]).is_err());
    }

    #[test]
    fn fitting_text_parses_letters_and_separators() {
        let fittings = parse_fittings("B2, T1 W0 K=3").expect("parse");
        let by_kind = |kind| {
            fittings
                .iter()
                .find(|fitting| fitting.kind == kind)
                .map(|fitting| fitting.count)
        };
        assert_eq!(by_kind(FittingKind::Bogen), Some(2));
        assert_eq!(by_kind(FittingKind::TStueck), Some(1));
        assert_eq!(by_kind(FittingKind::Winkel), Some(0));
        assert_eq!(by_kind(FittingKind::Klappe), Some(3));
    }

    #[test]
    fn roles_and_bools_parse_dialog_tokens() {
        assert_eq!(parse_role("cross main"), Some(PipeRole::Verteilerleitung));
        assert_eq!(parse_role("main"), Some(PipeRole::Hauptverteilerleitung));
        assert_eq!(parse_role("R"), Some(PipeRole::Strangrohr));
        assert_eq!(parse_bool("yes"), Some(true));
        assert_eq!(parse_bool("0"), Some(false));
        assert_eq!(parse_sprinkler_type("Pendant"), Some("pendant"));
    }

    #[test]
    fn class_for_stamp_skips_areas_and_results() {
        let area = EntityStamp::Area(AreaStamp {
            id: spri_model::DesignAreaId::new(),
            number: None,
            extra: BTreeMap::new(),
        });
        assert!(class_for_stamp(&area).is_none());
        let result = EntityStamp::Result(ResultStamp {
            id: None,
            extra: BTreeMap::new(),
        });
        assert!(class_for_stamp(&result).is_none());
    }

    #[test]
    fn pipe_record_uses_stamp_and_model_values() {
        let mut project = Project::new();
        let node = spri_model::NodeId::new();
        let node2 = spri_model::NodeId::new();
        project
            .network
            .insert_node(spri_model::Node::new(node, "1"));
        project
            .network
            .insert_node(spri_model::Node::new(node2, "2"));
        let pipe_id = PipeId::new();
        let mut pipe = spri_model::Pipe::new(pipe_id, "R1", node, node2, PipeRole::Strangrohr);
        pipe.nominal_dn = 50;
        pipe.inner_diameter = Length::from_mm(53.0);
        pipe.length = Length::from_m(10.0);
        pipe.c_factor = Some(120.0);
        pipe.fittings = vec![FittingCount::new(FittingKind::Bogen, 2)];
        pipe.extra_equivalent_length = Length::from_m(0.5);
        project.network.insert_pipe(pipe);
        let stamp = EntityStamp::Pipe(PipeStamp {
            id: pipe_id,
            role: Some(PipeRole::Strangrohr),
            nominal_dn_mm: Some(50),
            series: Some("DIN".to_string()),
            geometry: None,
            run: None,
            extra: BTreeMap::new(),
        });
        let record = record_from_stamp(&stamp, Some(&project));
        assert_eq!(record.integer(PIPE_DN).expect("dn"), Some(50));
        assert_eq!(record.real(PIPE_C_FACTOR).expect("c"), Some(120.0));
        assert_eq!(record.text(PIPE_ROLE).expect("role"), Some("branch"));
        assert_eq!(record.text(PIPE_NODE_START).expect("node start"), Some("1"));
        assert_eq!(record.text(PIPE_NODE_END).expect("node end"), Some("2"));
        assert_eq!(record.text(PIPE_FITTINGS).expect("fittings"), Some("B2"));
        assert_eq!(
            record.real(PIPE_EXTRA_EQUIVALENT).expect("extra"),
            Some(0.5)
        );
    }

    #[test]
    fn clearing_the_c_factor_writes_an_explicit_zero_to_the_stamp() {
        // `c = 0` must mean "explicit clear", not "key
        // absent" (which the gather reads as "keep the imported C").
        let pipe_id = PipeId::new();
        let mut target = EntityStamp::Pipe(PipeStamp {
            id: pipe_id,
            role: Some(PipeRole::Strangrohr),
            nominal_dn_mm: Some(50),
            series: Some("DIN".to_string()),
            geometry: None,
            run: None,
            extra: BTreeMap::from([("c".to_string(), "100.000000".to_string())]),
        });
        let mut edited = ElementRecord::new(pipe_id.as_uuid().to_string());
        edited.set_real(PIPE_C_FACTOR, 0.0);
        let mut warnings = Vec::new();
        apply_record_to_stamp(&edited, &mut target, None, &mut warnings);
        let EntityStamp::Pipe(target) = target else {
            panic!("pipe stamp");
        };
        assert_eq!(target.extra.get("c").map(String::as_str), Some("0"));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn stored_fittings_length_shows_and_clears_on_an_edited_pipe() {
        // The element-stored fitting length is the
        // run's final value for one length/DN/count combination. It must be
        // visible as a read-only Properties row and must disappear as soon as
        // the user changes the length, the DN or the fitting counts.
        let node = spri_model::NodeId::new();
        let node2 = spri_model::NodeId::new();
        let pipe_id = PipeId::new();
        let make_pipe = || {
            let mut pipe = spri_model::Pipe::new(pipe_id, "R1", node, node2, PipeRole::Strangrohr);
            pipe.nominal_dn = 50;
            pipe.length = Length::from_m(10.0);
            pipe.fittings = vec![FittingCount::new(FittingKind::Bogen, 2)];
            pipe.fittings_length_override = Some(Length::from_m(3.5));
            pipe
        };
        let mut stored = spri_model::Network::new();
        stored.insert_node(spri_model::Node::new(node, "1"));
        stored.insert_node(spri_model::Node::new(node2, "2"));
        stored.insert_pipe(make_pipe());

        let mut project = Project::new();
        project.network = stored.clone();
        let stamp = PipeStamp {
            id: pipe_id,
            role: Some(PipeRole::Strangrohr),
            nominal_dn_mm: Some(50),
            series: None,
            geometry: None,
            run: None,
            extra: BTreeMap::new(),
        };
        let record = record_from_stamp(&EntityStamp::Pipe(stamp), Some(&project));
        assert_eq!(
            record.real(PIPE_FITTINGS_STORED).expect("stored row"),
            Some(3.5),
            "the Properties row shows the stored fitting length"
        );

        // Unchanged gather: the value survives.
        let mut network = stored.clone();
        let mut records = BTreeMap::new();
        records.insert(
            pipe_id.as_uuid(),
            ElementRecord::new(pipe_id.as_uuid().to_string()),
        );
        let mut warnings = Vec::new();
        apply_records_to_network(&mut network, &stored, &records, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            network.pipes[&pipe_id].fittings_length_override,
            Some(Length::from_m(3.5))
        );

        // Changing the DN clears it.
        let mut network = stored.clone();
        network.pipes.get_mut(&pipe_id).expect("pipe").nominal_dn = 65;
        apply_records_to_network(&mut network, &stored, &records, &mut warnings);
        assert_eq!(network.pipes[&pipe_id].fittings_length_override, None);

        // Changing the length clears it.
        let mut network = stored.clone();
        network.pipes.get_mut(&pipe_id).expect("pipe").length = Length::from_m(12.0);
        apply_records_to_network(&mut network, &stored, &records, &mut warnings);
        assert_eq!(network.pipes[&pipe_id].fittings_length_override, None);

        // Changing the fitting counts clears it (the Properties row).
        let mut network = stored.clone();
        let mut edited = ElementRecord::new(pipe_id.as_uuid().to_string());
        edited.set_text(PIPE_FITTINGS, "B3");
        let mut edited_records = BTreeMap::new();
        edited_records.insert(pipe_id.as_uuid(), edited);
        apply_records_to_network(&mut network, &stored, &edited_records, &mut warnings);
        assert_eq!(network.pipes[&pipe_id].fittings_length_override, None);
    }

    #[test]
    fn a_valve_or_reducer_change_clears_the_stored_fitting_length() {
        // An element-stored fitting length also becomes
        // stale when a `Valve` object (not a pipe field) or the reducer length
        // changes, because the solver discards the valve's/reducer's extra
        // length while the override is set.
        use spri_model::network::ValveKind;

        let node = spri_model::NodeId::new();
        let middle = spri_model::NodeId::new();
        let node2 = spri_model::NodeId::new();
        let pipe_id = PipeId::new();
        let make_pipe = |dn: i32| {
            let mut pipe = spri_model::Pipe::new(pipe_id, "R1", node, middle, PipeRole::Strangrohr);
            pipe.nominal_dn = dn;
            pipe.length = Length::from_m(10.0);
            pipe.fittings = vec![FittingCount::new(FittingKind::Bogen, 2)];
            pipe.fittings_length_override = Some(Length::from_m(3.5));
            pipe
        };
        let mut stored = spri_model::Network::new();
        stored.insert_node(spri_model::Node::new(node, "1"));
        stored.insert_node(spri_model::Node::new(middle, "2"));
        stored.insert_node(spri_model::Node::new(node2, "3"));
        stored.insert_pipe(make_pipe(50));
        // The second pipe has the larger DN, so an inline valve on `middle`
        // is priced on the DN 50 pipe (`inline_valve_loss_pipe`).
        let mut second =
            spri_model::Pipe::new(PipeId::new(), "R2", middle, node2, PipeRole::Strangrohr);
        second.nominal_dn = 65;
        second.length = Length::from_m(10.0);
        stored.insert_pipe(second);

        let records = BTreeMap::from([(
            pipe_id.as_uuid(),
            ElementRecord::new(pipe_id.as_uuid().to_string()),
        )]);
        let mut warnings = Vec::new();

        // Adding the valve clears the override on its priced pipe.
        let mut with_valve = stored.clone();
        with_valve.insert_valve(spri_model::network::Valve::new(
            spri_model::ValveId::new(),
            "V1",
            ValveKind::Globe,
        ));
        {
            let valve = with_valve.valves.values_mut().next().expect("valve");
            valve.from = Some(middle);
            valve.to = Some(middle);
        }
        apply_records_to_network(&mut with_valve, &stored, &records, &mut warnings);
        assert_eq!(with_valve.pipes[&pipe_id].fittings_length_override, None);

        // The same valve in both networks keeps the value.
        let mut unchanged = stored.clone();
        unchanged.insert_valve(spri_model::network::Valve::new(
            spri_model::ValveId::new(),
            "V1",
            ValveKind::Globe,
        ));
        {
            let valve = unchanged.valves.values_mut().next().expect("valve");
            valve.from = Some(middle);
            valve.to = Some(middle);
        }
        let mut same = unchanged.clone();
        apply_records_to_network(&mut same, &unchanged, &records, &mut warnings);
        assert_eq!(
            same.pipes[&pipe_id].fittings_length_override,
            Some(Length::from_m(3.5))
        );

        // Changing only the reducer length clears it.
        let mut reducer = stored.clone();
        reducer
            .pipes
            .get_mut(&pipe_id)
            .expect("pipe")
            .reducer_equivalent_length = Length::from_m(0.8);
        apply_records_to_network(&mut reducer, &stored, &records, &mut warnings);
        assert_eq!(reducer.pipes[&pipe_id].fittings_length_override, None);
    }

    #[test]
    fn pipe_view_diameter_uses_the_selected_series_row() {
        // DN 50 Schedule 10 = 54.8 mm, not the built-in
        // table's 53.0 mm; a series without a DN 50 row shows no value.
        let mut project = Project::new();
        let pipe_id = PipeId::new();
        let mut pipe = spri_model::Pipe::new(
            pipe_id,
            "R1",
            spri_model::NodeId::new(),
            spri_model::NodeId::new(),
            PipeRole::Strangrohr,
        );
        pipe.nominal_dn = 50;
        pipe.material = Some("sch10".to_string());
        pipe.inner_diameter = Length::zero();
        project.network.insert_pipe(pipe);
        project.tables = spri_calc::project_tables_for_standard(
            &spri_catalog::default_equivalent_table(),
            "NFPA 13",
        );
        let settings = crate::setup::PluginSettings {
            standard: crate::setup::Standard::Nfpa,
            ..Default::default()
        };
        project.legacy.insert(
            crate::setup::command::SETTINGS_KEY.to_string(),
            serde_json::to_value(settings).expect("settings"),
        );
        let stamp = PipeStamp {
            id: pipe_id,
            role: Some(PipeRole::Strangrohr),
            nominal_dn_mm: Some(50),
            series: Some("sch10".to_string()),
            geometry: None,
            run: None,
            extra: BTreeMap::new(),
        };
        let diameter = pipe_view_inner_diameter_mm(&stamp, Some(&project)).expect("Sch10 DN 50");
        assert!((diameter - 54.8).abs() < 1e-9, "{diameter} mm");
        let built_in = spri_catalog::seamless_inner_diameter_mm(50).expect("built-in DN 50");
        assert!((diameter - built_in).abs() > 1e-6);

        project
            .network
            .pipes
            .get_mut(&pipe_id)
            .expect("pipe")
            .material = Some("sch30".to_string());
        // The stamp is the drawing's current size: it names the series too.
        let stamp = PipeStamp {
            series: Some("sch30".to_string()),
            ..stamp
        };
        assert_eq!(
            pipe_view_inner_diameter_mm(&stamp, Some(&project)),
            None,
            "Sch 30 has no DN 50 row"
        );
    }

    #[test]
    fn pipe_number_sub_number_and_remark_are_editable_rows() {
        let pipe_id = PipeId::new();
        let node = spri_model::NodeId::new();
        let mut project = Project::new();
        let mut pipe =
            spri_model::Pipe::new(pipe_id, "R4", node, node, spri_model::PipeRole::Strangrohr);
        pipe.sub_number = "S2".to_string();
        pipe.remark = "Druckleitung".to_string();
        project.network.insert_pipe(pipe);
        let stamp = EntityStamp::Pipe(PipeStamp {
            id: pipe_id,
            role: Some(PipeRole::Strangrohr),
            nominal_dn_mm: Some(50),
            series: Some("DIN".to_string()),
            geometry: None,
            run: None,
            extra: BTreeMap::from([("pnum".to_string(), "R4".to_string())]),
        });
        let record = record_from_stamp(&stamp, Some(&project));
        assert_eq!(record.text(PIPE_NUMBER).expect("number"), Some("R4"));
        assert_eq!(
            record.text(PIPE_SUB_NUMBER).expect("sub-number"),
            Some("S2")
        );
        assert_eq!(
            record.text(PIPE_REMARK).expect("remark"),
            Some("Druckleitung")
        );

        // Editing the rows writes the stamp extras that the gather hook reads.
        let mut edited = ElementRecord::new(pipe_id.as_uuid().to_string());
        edited.set_text(PIPE_NUMBER, "R9");
        edited.set_text(PIPE_SUB_NUMBER, "S5");
        edited.set_text(PIPE_REMARK, "Neu");
        let mut target = stamp;
        let mut warnings = Vec::new();
        apply_record_to_stamp(&edited, &mut target, Some(&project), &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        let EntityStamp::Pipe(target) = target else {
            panic!("pipe stamp");
        };
        assert_eq!(target.extra.get("pnum").map(String::as_str), Some("R9"));
        assert_eq!(target.extra.get("psub").map(String::as_str), Some("S5"));
        assert_eq!(target.extra.get("premark").map(String::as_str), Some("Neu"));

        // The class declaration exposes all three as editable.
        let class = pipe_class();
        for row in [PIPE_NUMBER, PIPE_SUB_NUMBER, PIPE_REMARK] {
            let parameter = class
                .parameters
                .iter()
                .find(|parameter| parameter.name == row)
                .expect("row declared");
            assert!(parameter.editable, "{row} must be editable");
        }
    }

    #[test]
    fn valve_equivalent_length_table_toggle_and_label_are_editable_rows() {
        let valve_id = spri_model::ValveId::new();
        let mut project = Project::new();
        let mut valve = spri_model::Valve::new(valve_id, "V1", spri_model::ValveKind::WetAlarm);
        valve.equivalent_length_m = Some(Length::from_m(2.5));
        valve.use_table = false;
        valve.label = "Riser valve".to_string();
        project.network.insert_valve(valve);
        let stamp = EntityStamp::Valve(ValveStamp {
            id: valve_id,
            kind: Some(spri_model::ValveKind::WetAlarm),
            extra: BTreeMap::new(),
        });
        let record = record_from_stamp(&stamp, Some(&project));
        assert_eq!(record.text(VALVE_KIND).expect("kind"), Some("wet"));
        assert_eq!(
            record.real(VALVE_EQUIVALENT_LENGTH).expect("aequi"),
            Some(2.5)
        );
        assert_eq!(record.text(VALVE_USE_TABLE).expect("use table"), Some("no"));
        assert_eq!(
            record.text(VALVE_LABEL).expect("label"),
            Some("Riser valve")
        );

        // The record round-trips into the stamp extras the gather hook reads.
        let mut edited = ElementRecord::new(valve_id.as_uuid().to_string());
        edited.set_text(VALVE_KIND, "gate");
        edited.set_real(VALVE_EQUIVALENT_LENGTH, 1.25);
        edited.set_text(VALVE_USE_TABLE, "yes");
        edited.set_text(VALVE_LABEL, "Main gate");
        edited.set_text(VALVE_NUMBER, "V1");
        let mut target = stamp;
        let mut warnings = Vec::new();
        apply_record_to_stamp(&edited, &mut target, None, &mut warnings);
        // A manual length entered together with "from table = yes" is kept
        // but not priced: the user is told.
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("not used"), "{warnings:?}");
        let EntityStamp::Valve(target) = target else {
            panic!("valve stamp");
        };
        assert_eq!(target.kind, Some(spri_model::ValveKind::Gate));
        assert_eq!(
            target.extra.get("aequi").map(String::as_str),
            Some("1.250000")
        );
        assert_eq!(
            target.extra.get("aequi_auto").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            target.extra.get("label").map(String::as_str),
            Some("Main gate")
        );

        // An empty label clears the stored text.
        let mut cleared = ElementRecord::new(valve_id.as_uuid().to_string());
        cleared.set_text(VALVE_LABEL, "");
        let mut target = EntityStamp::Valve(target);
        apply_record_to_stamp(&cleared, &mut target, None, &mut warnings);
        let EntityStamp::Valve(target) = target else {
            panic!("valve stamp");
        };
        assert!(!target.extra.contains_key("label"));

        let class = valve_class();
        for row in [VALVE_EQUIVALENT_LENGTH, VALVE_USE_TABLE, VALVE_LABEL] {
            let parameter = class
                .parameters
                .iter()
                .find(|parameter| parameter.name == row)
                .expect("row declared");
            assert!(parameter.editable, "{row} must be editable");
        }
    }

    #[test]
    fn arm_over_stamp_becomes_an_emitter_connection() {
        use spri_model::EmitterId;

        let emitter_id = EmitterId::new();
        let mut extra = BTreeMap::new();
        extra.insert("arm".to_string(), "1.5".to_string());
        extra.insert("armdn".to_string(), "25".to_string());
        extra.insert("armc".to_string(), "130".to_string());
        extra.insert("armh".to_string(), "-0.35".to_string());
        let stamp = EntityStamp::Emitter(super::super::EmitterStamp {
            id: emitter_id,
            k_factor_lpm_bar_n: Some(80.0),
            min_pressure_bar: Some(0.5),
            active: Some(true),
            design_area_number: None,
            extra,
        });
        let record = record_from_stamp(&stamp, None);
        assert_eq!(record.real(SPRINKLER_ARM_LENGTH).expect("arm"), Some(1.5));
        assert_eq!(
            record.real(SPRINKLER_ARM_HEIGHT).expect("height"),
            Some(-0.35),
            "a sprinkler below the branch keeps its negative height"
        );
        assert_eq!(record.integer(SPRINKLER_ARM_DN).expect("dn"), Some(25));
        assert_eq!(
            record.real(SPRINKLER_ARM_C).expect("c"),
            Some(130.0),
            "the one stamp→record reader must carry the C-factor"
        );

        // `calc::gather` reads the same stamps back into the model.
        let EntityStamp::Emitter(stamp) = &stamp else {
            panic!("emitter stamp");
        };
        let connection = emitter_connection_from_stamp(stamp).expect("connection");
        assert!((connection.equivalent_length_m - 1.5).abs() < 1e-12);
        assert_eq!(connection.nominal_dn, 25);
        assert_eq!(connection.c_factor, Some(130.0));
        assert!((connection.height_m + 0.35).abs() < 1e-12);
    }

    #[test]
    fn arm_over_height_round_trips_and_old_records_default_to_zero() {
        use spri_model::EmitterId;
        // Old drawings have no `armh` key: the connection still loads with a
        // 0 m head (the tee's elevation), never "no connection".
        let emitter_id = EmitterId::new();
        let mut extra = BTreeMap::new();
        extra.insert("arm".to_string(), "0.5".to_string());
        extra.insert("armdn".to_string(), "25".to_string());
        let stamp = EntityStamp::Emitter(super::super::EmitterStamp {
            id: emitter_id,
            k_factor_lpm_bar_n: Some(80.0),
            min_pressure_bar: None,
            active: Some(true),
            design_area_number: None,
            extra,
        });
        let EntityStamp::Emitter(ref stamp) = stamp else {
            panic!("emitter stamp");
        };
        let connection = emitter_connection_from_stamp(stamp).expect("connection");
        assert_eq!(connection.height_m, 0.0);

        // The Properties row writes the value back into the stamp.
        let mut record = ElementRecord::new("emitter");
        record.set_real(SPRINKLER_ARM_LENGTH, 0.5);
        record.set_real(SPRINKLER_ARM_HEIGHT, 0.3);
        record.set_integer(SPRINKLER_ARM_DN, 25);
        let mut edited = stamp.clone();
        let mut warnings = Vec::new();
        apply_sprinkler_record(&record, &mut edited, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            edited.extra.get("armh").map(String::as_str),
            Some("0.300000")
        );
        let connection = emitter_connection_from_stamp(&edited).expect("connection");
        assert!((connection.height_m - 0.3).abs() < 1e-12);
    }

    #[test]
    fn density_stamp_becomes_an_emitter_density_and_zero_inherits() {
        use spri_model::network::{Emitter, Node};
        use spri_model::{EmitterKind, Network, NodeId};

        let emitter_id = EmitterId::new();
        let node_id = NodeId::new();
        let mut extra = BTreeMap::new();
        extra.insert("dens".to_string(), "7.5".to_string());
        let stamp = EntityStamp::Emitter(super::super::EmitterStamp {
            id: emitter_id,
            k_factor_lpm_bar_n: Some(80.0),
            min_pressure_bar: None,
            active: Some(true),
            design_area_number: None,
            extra,
        });
        let record = record_from_stamp(&stamp, None);
        assert_eq!(record.real(SPRINKLER_DENSITY).expect("density"), Some(7.5));

        let mut network = Network::new();
        network.insert_node(Node::new(node_id, "1"));
        network.insert_emitter(Emitter::new(
            emitter_id,
            "S1",
            EmitterKind::Sprinkler,
            node_id,
        ));
        let mut records = BTreeMap::new();
        records.insert(emitter_id.as_uuid(), record);
        let mut warnings = Vec::new();
        apply_records_to_network(&mut network, &Network::new(), &records, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(network.emitters[&emitter_id].density_mm_min, Some(7.5));

        // Editing the Properties row to 0 clears the stamp key = inherit.
        let mut edited = ElementRecord::new(emitter_id.as_uuid().to_string());
        edited.set_real(SPRINKLER_DENSITY, 0.0);
        let mut target = stamp;
        apply_record_to_stamp(&edited, &mut target, None, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        let EntityStamp::Emitter(target) = target else {
            panic!("emitter stamp");
        };
        assert!(!target.extra.contains_key("dens"));
    }

    #[test]
    fn zero_length_arm_over_is_a_connection_and_blank_removes_it() {
        let mut record = ElementRecord::new("emitter");
        record.set_real(SPRINKLER_ARM_LENGTH, 0.0);
        record.set_integer(SPRINKLER_ARM_DN, 20);
        let mut stamp = super::super::EmitterStamp {
            id: spri_model::EmitterId::new(),
            k_factor_lpm_bar_n: Some(80.0),
            min_pressure_bar: None,
            active: None,
            design_area_number: None,
            extra: BTreeMap::new(),
        };
        let mut warnings = Vec::new();
        apply_sprinkler_record(&record, &mut stamp, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        // 0 m + a DN is an undrawn connection (zero-length pipe in
        // older files, no loss in newer ones), not "no connection".
        assert_eq!(stamp.extra.get("arm").map(String::as_str), Some("0.000000"));
        assert_eq!(stamp.extra.get("armdn").map(String::as_str), Some("20"));

        // A blank length (the user cleared the row) removes the connection.
        let mut record = ElementRecord::new("emitter");
        record.set_integer(SPRINKLER_ARM_DN, 25);
        let mut warnings = Vec::new();
        apply_sprinkler_record(&record, &mut stamp, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(!stamp.extra.contains_key("arm"));
        assert!(!stamp.extra.contains_key("armdn"));
    }

    #[test]
    fn supply_unset_shows_not_set_and_entering_a_pressure_clears_it() {
        use crate::draw::supply::{supply_defined_from_stamp, SUPPLY_UNSET_KEY};

        let mut extra = BTreeMap::from([
            ("smode".to_string(), "fixed".to_string()),
            ("p".to_string(), "0.000000".to_string()),
            (SUPPLY_UNSET_KEY.to_string(), "1".to_string()),
        ]);
        let stamp = EntityStamp::Supply(super::super::SupplyStamp {
            id: SupplyId::new(),
            kind: Some(super::super::SupplyKindToken::Fixed),
            extra: extra.clone(),
        });
        let record = record_from_stamp(&stamp, None);
        assert_eq!(record.text(SUPPLY_STATE).expect("state"), Some("not set"));
        let EntityStamp::Supply(supply) = &stamp else {
            panic!("supply stamp");
        };
        assert!(!supply_defined_from_stamp(supply));

        // The existing supply value is still shown so the user can correct it;
        // entering a pressure is the same statement as SPRI_SUPPLY_APPLY.
        assert_eq!(
            record.real(SUPPLY_FIXED_PRESSURE).expect("pressure"),
            Some(0.0)
        );
        let mut edited = record.clone();
        edited.set_real(SUPPLY_FIXED_PRESSURE, 10.0);
        let mut target = stamp;
        let mut warnings = Vec::new();
        apply_record_to_stamp(&edited, &mut target, None, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        let EntityStamp::Supply(target) = target else {
            panic!("supply stamp");
        };
        assert!(supply_defined_from_stamp(&target));
        assert!(!target.extra.contains_key(SUPPLY_UNSET_KEY));
        assert_eq!(target.extra.get("p").map(String::as_str), Some("10.000000"));

        // A zero pressure is not an entered supply: the not-set marker stays.
        extra.insert(SUPPLY_UNSET_KEY.to_string(), "1".to_string());
        let mut still_unset = EntityStamp::Supply(super::super::SupplyStamp {
            id: SupplyId::new(),
            kind: Some(super::super::SupplyKindToken::Fixed),
            extra,
        });
        let zero = ElementRecord::new("supply");
        apply_record_to_stamp(&zero, &mut still_unset, None, &mut warnings);
        let EntityStamp::Supply(still_unset) = still_unset else {
            panic!("supply stamp");
        };
        assert!(!supply_defined_from_stamp(&still_unset));

        let class = supply_class();
        let state = class
            .parameters
            .iter()
            .find(|parameter| parameter.name == SUPPLY_STATE)
            .expect("state row declared");
        assert!(!state.editable, "the status row explains, it does not edit");
    }

    /// A DN change in the Properties panel leaves the old size's bore in the
    /// diameter row; that stale row must not become an override (a DN150
    /// pipe kept a DN100 bore before the fix).
    #[test]
    fn a_dn_change_does_not_turn_the_old_bore_into_an_override() {
        let mut project = Project::new();
        let pipe_id = PipeId::new();
        let mut pipe = spri_model::Pipe::new(
            pipe_id,
            "V1",
            spri_model::NodeId::new(),
            spri_model::NodeId::new(),
            PipeRole::Verteilerleitung,
        );
        pipe.nominal_dn = 100;
        project.network.insert_pipe(pipe);
        project.tables = spri_calc::project_tables_for_standard(
            &spri_catalog::default_equivalent_table(),
            "VdS CEA 4001",
        );
        let stamp = PipeStamp {
            id: pipe_id,
            role: Some(PipeRole::Verteilerleitung),
            nominal_dn_mm: Some(100),
            series: None,
            geometry: None,
            run: None,
            extra: BTreeMap::new(),
        };
        let mut record = record_from_stamp(&EntityStamp::Pipe(stamp.clone()), Some(&project));
        let dn100_bore = record
            .real(PIPE_INNER_DIAMETER)
            .expect("row")
            .expect("bore");
        // The user changes only the DN; the diameter row still shows DN100's bore.
        record.set_integer(PIPE_DN, 150);
        let mut target = EntityStamp::Pipe(stamp);
        let mut warnings = Vec::new();
        apply_record_to_stamp(&record, &mut target, Some(&project), &mut warnings);
        let EntityStamp::Pipe(target_pipe) = &target else {
            panic!("pipe stamp");
        };
        assert_eq!(target_pipe.nominal_dn_mm, Some(150));
        assert_eq!(
            target_pipe
                .extra
                .get(PIPE_INNER_DIAMETER_OVERRIDE_KEY)
                .map(String::as_str),
            Some("0"),
            "the stale {dn100_bore} mm row must not become an override; the size change clears it"
        );

        // A bore stored for the old size (an imported element value) is
        // cleared by the size change too, and the DN150 table bore applies.
        let EntityStamp::Pipe(mut old_size) = target.clone() else {
            panic!("pipe stamp");
        };
        old_size.nominal_dn_mm = Some(100);
        old_size.extra.insert(
            PIPE_INNER_DIAMETER_OVERRIDE_KEY.to_string(),
            "107.9".to_string(),
        );
        let mut target = EntityStamp::Pipe(old_size);
        apply_record_to_stamp(&record, &mut target, Some(&project), &mut warnings);
        let EntityStamp::Pipe(target_pipe) = &target else {
            panic!("pipe stamp");
        };
        assert_eq!(
            target_pipe
                .extra
                .get(PIPE_INNER_DIAMETER_OVERRIDE_KEY)
                .map(String::as_str),
            Some("0")
        );
        let mut dn150 = project.network.pipes[&pipe_id].clone();
        dn150.nominal_dn = 150;
        assert_eq!(
            pipe_view_inner_diameter_mm(target_pipe, Some(&project)),
            spri_calc::pipe_inner_diameter_mm("VdS CEA 4001", &project.tables, &dn150),
            "the DN150 table bore applies"
        );
    }

    #[test]
    fn pipe_inner_diameter_override_round_trips_and_clears() {
        let mut project = Project::new();
        let pipe_id = PipeId::new();
        let mut pipe = spri_model::Pipe::new(
            pipe_id,
            "R1",
            spri_model::NodeId::new(),
            spri_model::NodeId::new(),
            PipeRole::Strangrohr,
        );
        pipe.nominal_dn = 50;
        project.network.insert_pipe(pipe);
        project.tables = spri_calc::project_tables_for_standard(
            &spri_catalog::default_equivalent_table(),
            "VdS CEA 4001",
        );
        let stamp = PipeStamp {
            id: pipe_id,
            role: Some(PipeRole::Strangrohr),
            nominal_dn_mm: Some(50),
            series: None,
            geometry: None,
            run: None,
            extra: BTreeMap::new(),
        };
        let record = record_from_stamp(&EntityStamp::Pipe(stamp.clone()), Some(&project));
        assert_eq!(
            record.text(PIPE_INNER_DIAMETER_SOURCE).expect("source"),
            Some("table")
        );
        let table_diameter = record
            .real(PIPE_INNER_DIAMETER)
            .expect("diameter")
            .expect("value");

        // Syncing the unchanged row never invents an element override.
        let mut target = EntityStamp::Pipe(stamp.clone());
        let mut warnings = Vec::new();
        apply_record_to_stamp(&record, &mut target, Some(&project), &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        let EntityStamp::Pipe(target_pipe) = &target else {
            panic!("pipe stamp");
        };
        assert!(!target_pipe
            .extra
            .contains_key(PIPE_INNER_DIAMETER_OVERRIDE_KEY));

        // A user-entered value becomes the override the gather hook reads.
        let mut edited = record.clone();
        edited.set_real(PIPE_INNER_DIAMETER, 60.0);
        apply_record_to_stamp(&edited, &mut target, Some(&project), &mut warnings);
        let EntityStamp::Pipe(target_pipe) = &target else {
            panic!("pipe stamp");
        };
        assert_eq!(
            target_pipe
                .extra
                .get(PIPE_INNER_DIAMETER_OVERRIDE_KEY)
                .map(String::as_str),
            Some("60.000000")
        );
        assert_eq!(
            pipe_inner_diameter_source(target_pipe, Some(&project)),
            "element"
        );
        assert_eq!(
            pipe_view_inner_diameter_mm(target_pipe, Some(&project)),
            Some(60.0)
        );

        // Clearing the row (`0`) removes the override again.
        let mut cleared = record_from_stamp(&target, Some(&project));
        cleared.set_real(PIPE_INNER_DIAMETER, 0.0);
        apply_record_to_stamp(&cleared, &mut target, Some(&project), &mut warnings);
        let EntityStamp::Pipe(target_pipe) = &target else {
            panic!("pipe stamp");
        };
        assert_eq!(
            target_pipe
                .extra
                .get(PIPE_INNER_DIAMETER_OVERRIDE_KEY)
                .map(String::as_str),
            Some("0")
        );
        assert_eq!(
            pipe_inner_diameter_source(target_pipe, Some(&project)),
            "table"
        );
        assert!(
            (pipe_view_inner_diameter_mm(target_pipe, Some(&project)).expect("table")
                - table_diameter)
                .abs()
                < 1e-9
        );

        // The class declaration makes the diameter editable and the source
        // row read-only.
        let class = pipe_class();
        for (row, editable) in [
            (PIPE_INNER_DIAMETER, true),
            (PIPE_INNER_DIAMETER_SOURCE, false),
        ] {
            let parameter = class
                .parameters
                .iter()
                .find(|parameter| parameter.name == row)
                .expect("row declared");
            assert_eq!(parameter.editable, editable, "{row}");
        }
    }
}
