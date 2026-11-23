//! Typed per-entity identity stamps in XDATA (`SPRINKLER_OCS`).
//!
//! Record format, one string value per
//! `key=value` field:
//!
//! ```text
//! v=1
//! kind=pipe | emitter | valve | supply | area | result
//! id=<uuid>
//! …kind-specific fields…
//! …unknown fields, preserved verbatim…
//! ```
//!
//! Parsing is versioned and tolerant: unknown keys are kept in each stamp's
//! `extra` map and re-emitted on save. A malformed record is a
//! [`PersistError`], never a panic (and never an `unwrap`).
//!
//! XDATA string values are DXF group code 1000 short strings; every value here
//! stays well below 255 bytes. The NOD project record ([`super::project`])
//! carries the large JSON payload.

use std::collections::BTreeMap;

use ocs_plugin_api::host::{ExtendedDataRecord, Handle, HostApi, XDataValue};
use spri_model::{
    DesignAreaId, EmitterId, GeometrySource, PipeId, PipeRole, PumpId, SupplyId, ValveId, ValveKind,
};

use super::{PersistError, XDATA_APP};

/// Version of the per-entity XDATA stamp written by this build.
pub const STAMP_VERSION: u32 = 1;

/// A pipe segment entity stamp (Rohr).
///
/// The authoritative hydraulic data lives in the project record; this stamp
/// duplicates just enough for display and re-linking.
#[derive(Debug, Clone, PartialEq)]
pub struct PipeStamp {
    /// Stable pipe id (Rohr-ID).
    pub id: PipeId,
    /// Pipe role (Rohrtyp), legacy letter `R`/`V`/`H`/`F`/`Z`.
    pub role: Option<PipeRole>,
    /// Nominal diameter DN in millimetres (`dn=50`).
    pub nominal_dn_mm: Option<i32>,
    /// Catalog pipe series/material id (`series=…`).
    pub series: Option<String>,
    /// Geometry provenance (`g=Stored` / `Rule:<name>` / `Synth`).
    pub geometry: Option<GeometrySource>,
    /// Optional run id for display grouping (`run=<uuid>`).
    pub run: Option<PipeId>,
    /// Unknown keys, preserved verbatim.
    pub extra: BTreeMap<String, String>,
}

/// A sprinkler / emitter entity stamp (Sprinkler/Düse).
#[derive(Debug, Clone, PartialEq)]
pub struct EmitterStamp {
    /// Stable emitter id (Sprinkler-ID).
    pub id: EmitterId,
    /// Discharge coefficient K **in l/min·bar⁻ⁿ** as stored by older files
    /// (`k=80`; the exponent is part of the model's [`spri_model::KFactor`]).
    pub k_factor_lpm_bar_n: Option<f64>,
    /// Minimum operating pressure in bar (`pmin=1.0`).
    pub min_pressure_bar: Option<f64>,
    /// Whether the sprinkler is active in the current calculation (`active=0/1`).
    pub active: Option<bool>,
    /// Design-area presentation number (`area=1`), not the area UUID.
    pub design_area_number: Option<String>,
    /// Unknown keys, preserved verbatim.
    pub extra: BTreeMap<String, String>,
}

/// A valve / fitting entity stamp (Ventil).
#[derive(Debug, Clone, PartialEq)]
pub struct ValveStamp {
    /// Stable valve id (Ventil-ID).
    pub id: ValveId,
    /// Valve kind (`vkind=wet|dry|deluge|check`).
    pub kind: Option<ValveKind>,
    /// Unknown keys, preserved verbatim.
    pub extra: BTreeMap<String, String>,
}

/// Compact supply-kind token stored in the stamp.
///
/// The values (pressure, curve points, tank level) live in the project record;
/// the stamp only tells the plugin which symbol/dialog to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupplyKindToken {
    /// Fixed pressure (feste Einspeisung).
    Fixed,
    /// Supply curve (Kennlinie).
    Curve,
    /// Tank (Behälter).
    Tank,
}

impl SupplyKindToken {
    fn as_str(self) -> &'static str {
        match self {
            SupplyKindToken::Fixed => "fixed",
            SupplyKindToken::Curve => "curve",
            SupplyKindToken::Tank => "tank",
        }
    }

    fn parse(value: &str) -> Result<Self, PersistError> {
        match value.to_ascii_lowercase().as_str() {
            "fixed" => Ok(Self::Fixed),
            "curve" => Ok(Self::Curve),
            "tank" => Ok(Self::Tank),
            _ => Err(PersistError::InvalidValue {
                key: "skind",
                value: value.to_string(),
            }),
        }
    }
}

/// A water-supply entity stamp (Einspeisung).
#[derive(Debug, Clone, PartialEq)]
pub struct SupplyStamp {
    /// Stable supply id (Einspeisungs-ID).
    pub id: SupplyId,
    /// Supply characterization (`skind=fixed|curve|tank`).
    pub kind: Option<SupplyKindToken>,
    /// Unknown keys, preserved verbatim.
    pub extra: BTreeMap<String, String>,
}

/// A pump object stamp (Pumpe) placed inline on a pipe.
///
/// The editable pump data (catalog id/name, curve, relative speed, label) lives
/// in `extra`; the project record holds the authoritative [`spri_model::Pump`].
/// An old drawing that stored the pump on a [`SupplyStamp`] with
/// `element=pump` is read as this variant (backward compatible).
#[derive(Debug, Clone, PartialEq)]
pub struct PumpStamp {
    /// Stable pump id (Pumpen-ID).
    pub id: PumpId,
    /// Unknown keys, preserved verbatim (includes `pump`, `pname`, `speed`,
    /// `plabel`, the curve keys and an optional `element=pump` marker).
    pub extra: BTreeMap<String, String>,
}

/// A design-area boundary entity stamp (Wirkfläche).
#[derive(Debug, Clone, PartialEq)]
pub struct AreaStamp {
    /// Stable design-area id (Wirkflächen-ID).
    pub id: DesignAreaId,
    /// Presentation number (`number=1`).
    pub number: Option<String>,
    /// Unknown keys, preserved verbatim.
    pub extra: BTreeMap<String, String>,
}

/// A result/display entity stamp (Ergebnis/Beschriftung).
///
/// Result entities are regenerated display geometry (§7 decision 5), so the id
/// is optional: a label may not correspond to exactly one model element.
#[derive(Debug, Clone, PartialEq)]
pub struct ResultStamp {
    /// Optional stable id linking the display entity to a model element.
    pub id: Option<uuid::Uuid>,
    /// Unknown keys, preserved verbatim.
    pub extra: BTreeMap<String, String>,
}

/// Typed identity stamp of one drawing entity.
#[derive(Debug, Clone, PartialEq)]
pub enum EntityStamp {
    /// A pipe segment (`LINE`).
    Pipe(PipeStamp),
    /// A sprinkler or other emitter (`INSERT`).
    Emitter(EmitterStamp),
    /// A valve/fitting symbol (`INSERT`).
    Valve(ValveStamp),
    /// A supply symbol (`INSERT`).
    Supply(SupplyStamp),
    /// A pump object on a pipe (`INSERT`).
    Pump(PumpStamp),
    /// A design-area boundary (`LWPOLYLINE`).
    Area(AreaStamp),
    /// Regenerated result/display geometry (`TEXT`/`MTEXT`/`LINE`).
    Result(ResultStamp),
}

impl EntityStamp {
    /// Stable `kind=` token for this stamp.
    pub fn kind(&self) -> &'static str {
        match self {
            EntityStamp::Pipe(_) => "pipe",
            EntityStamp::Emitter(_) => "emitter",
            EntityStamp::Valve(_) => "valve",
            EntityStamp::Supply(_) => "supply",
            EntityStamp::Pump(_) => "pump",
            EntityStamp::Area(_) => "area",
            EntityStamp::Result(_) => "result",
        }
    }

    /// The stamp's stable id, if it has one.
    pub fn id(&self) -> Option<uuid::Uuid> {
        match self {
            EntityStamp::Pipe(stamp) => Some(stamp.id.as_uuid()),
            EntityStamp::Emitter(stamp) => Some(stamp.id.as_uuid()),
            EntityStamp::Valve(stamp) => Some(stamp.id.as_uuid()),
            EntityStamp::Supply(stamp) => Some(stamp.id.as_uuid()),
            EntityStamp::Pump(stamp) => Some(stamp.id.as_uuid()),
            EntityStamp::Area(stamp) => Some(stamp.id.as_uuid()),
            EntityStamp::Result(stamp) => stamp.id,
        }
    }

    /// Encode as the `SPRINKLER_OCS` XDATA record.
    pub fn to_record(&self) -> ExtendedDataRecord {
        let mut tokens = vec![
            format!("v={STAMP_VERSION}"),
            format!("kind={}", self.kind()),
        ];

        match self {
            EntityStamp::Pipe(stamp) => {
                push_extra(&mut tokens, &stamp.extra);
                push_uuid(&mut tokens, "id", stamp.id.as_uuid());
                if let Some(role) = stamp.role {
                    tokens.push(format!("role={}", role.legacy_letter()));
                }
                if let Some(dn) = stamp.nominal_dn_mm {
                    tokens.push(format!("dn={dn}"));
                }
                if let Some(series) = &stamp.series {
                    tokens.push(format!("series={series}"));
                }
                if let Some(geometry) = &stamp.geometry {
                    tokens.push(format!("g={}", geometry_token(geometry)));
                }
                if let Some(run) = stamp.run {
                    push_uuid(&mut tokens, "run", run.as_uuid());
                }
            }
            EntityStamp::Emitter(stamp) => {
                // A legacy coverage under `area` would collide with the design-area number.
                let mut extra = stamp.extra.clone();
                if let Some(coverage) = extra.remove("area") {
                    extra.entry(EXTRA_COVERAGE.to_string()).or_insert(coverage);
                }
                push_extra(&mut tokens, &extra);
                push_uuid(&mut tokens, "id", stamp.id.as_uuid());
                if let Some(k) = stamp.k_factor_lpm_bar_n {
                    tokens.push(format!("k={k}"));
                }
                if let Some(pmin) = stamp.min_pressure_bar {
                    tokens.push(format!("pmin={pmin}"));
                }
                if let Some(active) = stamp.active {
                    tokens.push(format!("active={}", u8::from(active)));
                }
                if let Some(area) = &stamp.design_area_number {
                    tokens.push(format!("area={area}"));
                }
            }
            EntityStamp::Valve(stamp) => {
                push_extra(&mut tokens, &stamp.extra);
                push_uuid(&mut tokens, "id", stamp.id.as_uuid());
                if let Some(kind) = stamp.kind {
                    tokens.push(format!("vkind={}", valve_token(kind)));
                }
            }
            EntityStamp::Supply(stamp) => {
                push_extra(&mut tokens, &stamp.extra);
                push_uuid(&mut tokens, "id", stamp.id.as_uuid());
                if let Some(kind) = stamp.kind {
                    tokens.push(format!("skind={}", kind.as_str()));
                }
            }
            EntityStamp::Pump(stamp) => {
                push_extra(&mut tokens, &stamp.extra);
                push_uuid(&mut tokens, "id", stamp.id.as_uuid());
            }
            EntityStamp::Area(stamp) => {
                push_extra(&mut tokens, &stamp.extra);
                push_uuid(&mut tokens, "id", stamp.id.as_uuid());
                if let Some(number) = &stamp.number {
                    tokens.push(format!("number={number}"));
                }
            }
            EntityStamp::Result(stamp) => {
                push_extra(&mut tokens, &stamp.extra);
                if let Some(id) = stamp.id {
                    push_uuid(&mut tokens, "id", id);
                }
            }
        }

        let mut record = ExtendedDataRecord::new(XDATA_APP);
        for token in tokens {
            record.add_value(XDataValue::String(token));
        }
        record
    }

    /// Decode a `SPRINKLER_OCS` XDATA record.
    ///
    /// # Errors
    /// [`PersistError`] for a wrong application name, a non-string value, a
    /// missing/unknown version or kind, a missing required field, or a value
    /// that does not parse for its type. Unknown keys are not errors; they are
    /// kept in the stamp's `extra` map.
    pub fn from_record(record: &ExtendedDataRecord) -> Result<Self, PersistError> {
        if record.application_name != XDATA_APP {
            return Err(PersistError::WrongApplication {
                found: record.application_name.clone(),
                expected: XDATA_APP,
            });
        }

        let mut fields = BTreeMap::new();
        let mut version = None;

        for (index, value) in record.values.iter().enumerate() {
            let XDataValue::String(token) = value else {
                return Err(PersistError::NonStringValue);
            };
            if index == 0 && !token.contains('=') {
                version = Some(parse_bare_version(token)?);
                continue;
            }
            let Some((key, value)) = token.split_once('=') else {
                return Err(PersistError::MalformedField {
                    token: token.clone(),
                });
            };
            if key.is_empty() {
                return Err(PersistError::MalformedField {
                    token: token.clone(),
                });
            }
            if key == "v" {
                version = Some(parse_version(value)?);
            } else {
                fields.insert(key.to_string(), value.to_string());
            }
        }

        let version = version.ok_or(PersistError::MissingVersion)?;
        if version != STAMP_VERSION {
            return Err(PersistError::UnsupportedStampVersion {
                found: version,
                supported: STAMP_VERSION,
            });
        }

        let kind = take_required(&mut fields, "stamp", "kind")?;
        match kind.as_str() {
            "pipe" => parse_pipe(fields),
            "emitter" => parse_emitter(fields),
            "valve" => parse_valve(fields),
            "supply" => parse_supply(fields),
            "pump" => parse_pump(fields),
            "area" => parse_area(fields),
            "result" => parse_result(fields),
            other => Err(PersistError::UnknownKind(other.to_string())),
        }
    }
}

/// Read and decode the stamp attached to `handle`.
///
/// Returns `Ok(None)` when the entity has no `SPRINKLER_OCS` record.
///
/// # Errors
/// [`PersistError`] when the record exists but is malformed.
pub fn read_stamp(host: &dyn HostApi, handle: Handle) -> Result<Option<EntityStamp>, PersistError> {
    match host.read_record(handle, XDATA_APP) {
        Some(record) => EntityStamp::from_record(record).map(Some),
        None => Ok(None),
    }
}

/// Write (replace) the stamp attached to `handle`.
///
/// Also best-effort-creates the element's Properties-panel class key and
/// design record; a host without XRecord support keeps the stamp
/// behaviour. Use [`write_stamp_and_record`](super::write_stamp_and_record)
/// when the record write must be reported.
///
/// # Errors
/// [`PersistError::HostRefused`] when the host does not know `handle`.
pub fn write_stamp(
    host: &mut dyn HostApi,
    handle: Handle,
    stamp: &EntityStamp,
) -> Result<(), PersistError> {
    // A new element goes on the current floor (Etagenverwaltung, floor management).
    let on_floor;
    let stamp = match crate::features::floors::with_current_floor(stamp) {
        Some(with_floor) if matches!(read_stamp(host, handle), Ok(None)) => {
            on_floor = with_floor;
            &on_floor
        }
        _ => stamp,
    };
    crate::profile::timed("stamp_xdata", || write_stamp_only(host, handle, stamp))?;
    if let Some((class_id, id)) = super::record::class_for_stamp(stamp) {
        let _ = crate::profile::timed("class_xdata", || {
            super::record::write_class_stamp(host, handle, class_id, id)
        });
        let base = super::record::record_from_stamp(stamp, None);
        // On an edit write, keep the existing record's read-only rows
        // (geometric length, inner diameter, number, results).
        let merged = match crate::profile::timed("read_xrecord", || {
            super::record::read_element_record(host, id)
        }) {
            Ok(Some(mut existing)) => {
                existing.merge_from(&base);
                existing
            }
            _ => base,
        };
        let _ = crate::profile::timed("write_xrecord", || {
            super::record::write_element_record(host, &merged)
        });
    }
    Ok(())
}

/// Write only the `SPRINKLER_OCS` identity stamp (no class key/record).
///
/// The record synchronisation path uses this so it can write the *merged*
/// record after the stamp without the plain write replacing it.
pub(crate) fn write_stamp_only(
    host: &mut dyn HostApi,
    handle: Handle,
    stamp: &EntityStamp,
) -> Result<(), PersistError> {
    if host.write_record(handle, stamp.to_record()) {
        Ok(())
    } else {
        Err(PersistError::HostRefused {
            operation: "write_record",
        })
    }
}

/// Remove the stamp attached to `handle`.
///
/// # Errors
/// Never for a missing record; the host returns `false` in that case.
pub fn remove_stamp(host: &mut dyn HostApi, handle: Handle) -> Result<bool, PersistError> {
    Ok(host.remove_record(handle, XDATA_APP))
}

// ---------------------------------------------------------------------------
// Encoding helpers
// ---------------------------------------------------------------------------

fn push_extra(tokens: &mut Vec<String>, extra: &BTreeMap<String, String>) {
    for (key, value) in extra {
        // A key is a token prefix, so it may not be empty or contain `=`.
        // Parsed extras always satisfy this; this guard keeps a hand-filled
        // public struct from producing an unreadable record.
        if !key.is_empty() && !key.contains('=') {
            tokens.push(format!("{key}={value}"));
        }
    }
}

fn push_uuid(tokens: &mut Vec<String>, key: &str, id: uuid::Uuid) {
    tokens.push(format!("{key}={id}"));
}

fn geometry_token(source: &GeometrySource) -> String {
    match source {
        GeometrySource::Stored => "Stored".to_string(),
        GeometrySource::RuleGenerated(name) => format!("Rule:{name}"),
        GeometrySource::Synthesized => "Synth".to_string(),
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

// ---------------------------------------------------------------------------
// Parsing helpers
// ---------------------------------------------------------------------------

fn parse_bare_version(token: &str) -> Result<u32, PersistError> {
    let rest = token
        .strip_prefix('v')
        .or_else(|| token.strip_prefix('V'))
        .ok_or_else(|| PersistError::MalformedField {
            token: token.to_string(),
        })?;
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    parse_version(rest)
}

fn parse_version(value: &str) -> Result<u32, PersistError> {
    value
        .parse::<u32>()
        .map_err(|_| PersistError::InvalidValue {
            key: "v",
            value: value.to_string(),
        })
}

fn take_required(
    fields: &mut BTreeMap<String, String>,
    kind: &'static str,
    key: &'static str,
) -> Result<String, PersistError> {
    fields
        .remove(key)
        .ok_or(PersistError::MissingField { kind, key })
}

fn take_uuid(
    fields: &mut BTreeMap<String, String>,
    kind: &'static str,
    key: &'static str,
) -> Result<uuid::Uuid, PersistError> {
    let value = take_required(fields, kind, key)?;
    uuid::Uuid::parse_str(&value).map_err(|_| PersistError::InvalidValue {
        key,
        value: value.clone(),
    })
}

fn take_optional<T>(
    fields: &mut BTreeMap<String, String>,
    key: &'static str,
    parse: impl Fn(&str) -> Result<T, PersistError>,
) -> Result<Option<T>, PersistError> {
    match fields.remove(key) {
        Some(value) => parse(&value).map(Some),
        None => Ok(None),
    }
}

fn parse_role(value: &str) -> Result<PipeRole, PersistError> {
    let mut chars = value.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), None) => Ok(PipeRole::from_legacy_letter(letter)),
        _ => Err(PersistError::InvalidValue {
            key: "role",
            value: value.to_string(),
        }),
    }
}

fn parse_dn(value: &str) -> Result<i32, PersistError> {
    value
        .parse::<i32>()
        .map_err(|_| PersistError::InvalidValue {
            key: "dn",
            value: value.to_string(),
        })
}

fn parse_f64(key: &'static str, value: &str) -> Result<f64, PersistError> {
    let parsed = value
        .parse::<f64>()
        .map_err(|_| PersistError::InvalidValue {
            key,
            value: value.to_string(),
        })?;
    if parsed.is_finite() {
        Ok(parsed)
    } else {
        Err(PersistError::InvalidValue {
            key,
            value: value.to_string(),
        })
    }
}

fn parse_bool(key: &'static str, value: &str) -> Result<bool, PersistError> {
    match value.to_ascii_lowercase().as_str() {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        _ => Err(PersistError::InvalidValue {
            key,
            value: value.to_string(),
        }),
    }
}

fn parse_geometry(value: &str) -> Result<GeometrySource, PersistError> {
    if value.eq_ignore_ascii_case("stored") {
        return Ok(GeometrySource::Stored);
    }
    if value.eq_ignore_ascii_case("synth") || value.eq_ignore_ascii_case("synthesized") {
        return Ok(GeometrySource::Synthesized);
    }
    for prefix in ["Rule:", "rule:"] {
        if let Some(name) = value.strip_prefix(prefix) {
            return Ok(GeometrySource::RuleGenerated(name.to_string()));
        }
    }
    Err(PersistError::InvalidValue {
        key: "g",
        value: value.to_string(),
    })
}

fn parse_valve_kind(value: &str) -> Result<ValveKind, PersistError> {
    match value.to_ascii_lowercase().as_str() {
        "gate" => Ok(ValveKind::Gate),
        "globe" => Ok(ValveKind::Globe),
        "butterfly" => Ok(ValveKind::Butterfly),
        "wet" => Ok(ValveKind::WetAlarm),
        "dry" => Ok(ValveKind::DryAlarm),
        "deluge" => Ok(ValveKind::Deluge),
        "check" => Ok(ValveKind::Check),
        "none" => Ok(ValveKind::NoColumn),
        _ => Err(PersistError::InvalidValue {
            key: "vkind",
            value: value.to_string(),
        }),
    }
}

fn parse_pipe(mut fields: BTreeMap<String, String>) -> Result<EntityStamp, PersistError> {
    let id = PipeId::from_uuid(take_uuid(&mut fields, "pipe", "id")?);
    let role = take_optional(&mut fields, "role", parse_role)?;
    let nominal_dn_mm = take_optional(&mut fields, "dn", parse_dn)?;
    let series = fields.remove("series");
    let geometry = take_optional(&mut fields, "g", parse_geometry)?;
    let run = take_optional(&mut fields, "run", |value| {
        uuid::Uuid::parse_str(value)
            .map(PipeId::from_uuid)
            .map_err(|_| PersistError::InvalidValue {
                key: "run",
                value: value.to_string(),
            })
    })?;
    Ok(EntityStamp::Pipe(PipeStamp {
        id,
        role,
        nominal_dn_mm,
        series,
        geometry,
        run,
        extra: fields,
    }))
}

/// Stamp key of a sprinkler's coverage area (m²). It used to be written as `area`, the key of
/// the design-area number too: both ended up in one field and the coverage became a
/// design-area number.
pub const EXTRA_COVERAGE: &str = "cov";

/// Coverage area of a sprinkler stamp: `cov`, or a legacy `area` still in the extra map.
pub fn stamp_coverage_m2(stamp: &EmitterStamp) -> Option<f64> {
    stamp
        .extra
        .get(EXTRA_COVERAGE)
        .or_else(|| stamp.extra.get("area"))
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
}

fn parse_emitter(mut fields: BTreeMap<String, String>) -> Result<EntityStamp, PersistError> {
    let id = EmitterId::from_uuid(take_uuid(&mut fields, "emitter", "id")?);
    let k_factor_lpm_bar_n = take_optional(&mut fields, "k", |value| parse_f64("k", value))?;
    let min_pressure_bar = take_optional(&mut fields, "pmin", |value| parse_f64("pmin", value))?;
    let active = take_optional(&mut fields, "active", |value| parse_bool("active", value))?;
    let design_area_number = fields.remove("area");
    Ok(EntityStamp::Emitter(EmitterStamp {
        id,
        k_factor_lpm_bar_n,
        min_pressure_bar,
        active,
        design_area_number,
        extra: fields,
    }))
}

fn parse_valve(mut fields: BTreeMap<String, String>) -> Result<EntityStamp, PersistError> {
    let id = ValveId::from_uuid(take_uuid(&mut fields, "valve", "id")?);
    let kind = take_optional(&mut fields, "vkind", parse_valve_kind)?;
    Ok(EntityStamp::Valve(ValveStamp {
        id,
        kind,
        extra: fields,
    }))
}

fn parse_supply(mut fields: BTreeMap<String, String>) -> Result<EntityStamp, PersistError> {
    let id = SupplyId::from_uuid(take_uuid(&mut fields, "supply", "id")?);
    let kind = take_optional(&mut fields, "skind", SupplyKindToken::parse)?;
    // Backward compatibility: a pump object was stored as a
    // supply stamp with `element=pump`. Read it as a first-class pump stamp.
    if fields.get("element").map(String::as_str) == Some("pump") {
        return Ok(EntityStamp::Pump(PumpStamp {
            id: PumpId::from_uuid(id.as_uuid()),
            extra: fields,
        }));
    }
    Ok(EntityStamp::Supply(SupplyStamp {
        id,
        kind,
        extra: fields,
    }))
}

fn parse_pump(mut fields: BTreeMap<String, String>) -> Result<EntityStamp, PersistError> {
    let id = PumpId::from_uuid(take_uuid(&mut fields, "pump", "id")?);
    Ok(EntityStamp::Pump(PumpStamp { id, extra: fields }))
}

fn parse_area(mut fields: BTreeMap<String, String>) -> Result<EntityStamp, PersistError> {
    let id = DesignAreaId::from_uuid(take_uuid(&mut fields, "area", "id")?);
    let number = fields.remove("number");
    Ok(EntityStamp::Area(AreaStamp {
        id,
        number,
        extra: fields,
    }))
}

fn parse_result(mut fields: BTreeMap<String, String>) -> Result<EntityStamp, PersistError> {
    let id = take_optional(&mut fields, "id", |value| {
        uuid::Uuid::parse_str(value).map_err(|_| PersistError::InvalidValue {
            key: "id",
            value: value.to_string(),
        })
    })?;
    Ok(EntityStamp::Result(ResultStamp { id, extra: fields }))
}
