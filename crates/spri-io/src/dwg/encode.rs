//! Encoder for the legacy `POLYDATA` container (`IDAT0792`).
//!
//! The counterpart of [`crate::dwg::decode_legacy`]: a [`Project`] becomes
//! `LINE`/`CIRCLE` entities with an `IDAT0792` XDATA record, exactly the
//! layout of the known legacy drawings. The newer format migrates this AC1015
//! format on load, so a plain DXF R2000 written here opens as live objects.
//!
//! ## Why DXF and not DWG
//!
//! The plugin host (`ocs_plugin_api` v28) exposes entity creation and XDATA
//! writes but **no save/DXF-write call**. The writer therefore emits a
//! minimal DXF R2000 (AC1015) file directly: `HEADER`, `TABLES` (`LTYPE`,
//! `LAYER`, `APPID`) and `ENTITIES`. AutoCAD and other CAD applications read it;
//! the host codec's `DxfReader` reads it back in the round-trip tests.
//!
//! ## Unknown bytes
//!
//! [`crate::import::dwg`] stores every source payload verbatim in
//! `Project::legacy["dwg.legacy.records"]`. The encoder starts from that byte
//! image and patches only the fields the model owns, so every byte the
//! decoder does not map is written back unchanged. [`EncodedEntity`] records
//! whether a payload is byte-identical to its source.
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use spri_model::{EmitterKind, PipeRole, Project, ValveKind};

use crate::dwg::legacy::LEGACY_XDATA_APP;
use crate::dwg::model::Point3;

/// The 16-byte ASCII tag at the start of every payload.
const PAYLOAD_TAG: &[u8; 16] = b"POLYDATA-VERSION";

/// Payload length that holds the validated pipe fields. Some branch records
/// stop after `typ` (53 bytes); the encoder keeps a source record's length
/// instead of padding it.
const PIPE_PAYLOAD_LEN: usize = 0x51;

/// Payload length of the known sprinkler records (name buffer included).
const SPRINKLER_PAYLOAD_LEN: usize = 0xA2;

/// Payload length of a known valve record.
const VALVE_PAYLOAD_LEN: usize = 0x45;

/// Payload length of a known pump record.
const PUMP_PAYLOAD_LEN: usize = 0x3A;

/// Payload length of the known project-data record.
const PROJECT_PAYLOAD_LEN: usize = 1126;

/// Geometry of one encoded entity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EncodedGeometry {
    /// Pipe: drawn `LINE` from `start` to `end` (drawing metres).
    Line {
        /// Start point.
        start: Point3,
        /// End point.
        end: Point3,
    },
    /// Symbol: `CIRCLE` at `center` (drawing metres).
    Circle {
        /// Circle centre.
        center: Point3,
        /// Radius in drawing metres.
        radius: f64,
    },
}

/// One legacy record ready for the DXF writer.
#[derive(Debug, Clone, PartialEq)]
pub struct EncodedEntity {
    /// Type code (`51`…`61`).
    pub type_code: i16,
    /// Per-drawing object id.
    pub object_id: i16,
    /// Flag / node number.
    pub flag: i16,
    /// Layer of the carrier entity.
    pub layer: String,
    /// Carrier geometry.
    pub geometry: EncodedGeometry,
    /// `POLYDATA` payload (inner header included).
    pub payload: Vec<u8>,
    /// `true` when the payload equals the retained source bytes exactly.
    pub matches_source: bool,
    /// Model element id this record belongs to (`"project"` for PROJDATEN).
    pub element: String,
}

/// Everything the writer needs, plus diagnostics.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EncodedDrawing {
    /// Records in deterministic order: project, pipes, emitters, valves, pumps.
    pub entities: Vec<EncodedEntity>,
    /// Inputs that could not be written (missing node geometry, unknown role).
    pub warnings: Vec<String>,
}

impl EncodedDrawing {
    /// Number of records whose payload is byte-identical to the imported one.
    pub fn exact_payloads(&self) -> usize {
        self.entities
            .iter()
            .filter(|entity| entity.matches_source)
            .count()
    }
}

/// A write failure.
#[derive(Debug, thiserror::Error)]
pub enum EncodeError {
    /// The output file could not be written.
    #[error("cannot write SpriCAD DXF {path}: {source}")]
    Io {
        /// Target path.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
}

/// Result of a successful file write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodeReport {
    /// Output path.
    pub path: PathBuf,
    /// Number of written entities.
    pub entities: usize,
    /// Number of payloads that are byte-identical to the source record.
    pub exact_payloads: usize,
    /// Non-fatal encoding warnings.
    pub warnings: Vec<String>,
}

/// One retained source record from `Project::legacy["dwg.legacy.records"]`.
#[derive(Debug, Clone)]
struct SourceRecord {
    type_code: i16,
    object_id: i16,
    flag: i16,
    layer: String,
    payload: Vec<u8>,
    elements: Vec<String>,
}

/// Build the legacy records for `project`.
pub fn encode(project: &Project) -> EncodedDrawing {
    let sources = source_records(project);
    let mut drawing = EncodedDrawing::default();
    let mut next_object_id: i16 = 1;

    // PROJDATEN first (the importer applies it before the elements).
    let project_payload = project_payload(project, &sources);
    drawing.entities.push(EncodedEntity {
        type_code: 55,
        object_id: source_field(&sources, "project", &[55], |record| record.object_id).unwrap_or(1),
        flag: source_field(&sources, "project", &[55], |record| record.flag).unwrap_or(0),
        layer: source_field(&sources, "project", &[55], |record| record.layer.clone())
            .filter(|layer| !layer.is_empty())
            .unwrap_or_else(|| "PROJDATEN".to_string()),
        geometry: EncodedGeometry::Circle {
            center: [0.0, 0.0, 0.0],
            radius: 0.05,
        },
        matches_source: matches_source(&sources, "project", &[55], &project_payload),
        payload: project_payload,
        element: "project".to_string(),
    });

    // Pipes (Rohr 53 / Strangrohr 52).
    for pipe in project.network.pipes.values() {
        let (Some(from), Some(to)) = (
            node_position(project, pipe.from),
            node_position(project, pipe.to),
        ) else {
            drawing.warnings.push(format!(
                "pipe {} skipped: a node has no 3-D position",
                pipe.number
            ));
            continue;
        };
        let branch = pipe.role == PipeRole::Strangrohr;
        let type_codes: &[i16] = if branch { &[52] } else { &[53] };
        let element = pipe.id.to_string();
        let payload = pipe_payload(project, &sources, &element, type_codes, pipe, branch);
        let object_id = source_field(&sources, &element, type_codes, |record| record.object_id)
            .unwrap_or_else(|| {
                next_object_id = next_object_id.wrapping_add(1);
                next_object_id
            });
        drawing.entities.push(EncodedEntity {
            type_code: type_codes[0],
            object_id,
            flag: source_field(&sources, &element, type_codes, |record| record.flag).unwrap_or(0),
            layer: source_field(&sources, &element, type_codes, |record| {
                record.layer.clone()
            })
            .filter(|layer| !layer.is_empty())
            .unwrap_or_else(|| "ROHRE".to_string()),
            geometry: EncodedGeometry::Line {
                start: from,
                end: to,
            },
            matches_source: matches_source(&sources, &element, type_codes, &payload),
            payload,
            element,
        });
    }

    // Emitters (SPRINKLER 51; a hydrant is a large-K sprinkler in this format).
    for emitter in project.network.emitters.values() {
        if emitter.kind == EmitterKind::External {
            continue;
        }
        let Some(point) = node_position(project, emitter.node) else {
            drawing.warnings.push(format!(
                "sprinkler {} skipped: its node has no 3-D position",
                emitter.number
            ));
            continue;
        };
        let element = emitter.id.to_string();
        let payload = sprinkler_payload(project, &sources, &element, emitter);
        let object_id = source_field(&sources, &element, &[51], |record| record.object_id)
            .or_else(|| parse_prefixed_number(&emitter.number, 'S'))
            .unwrap_or_else(|| {
                next_object_id = next_object_id.wrapping_add(1);
                next_object_id
            });
        drawing.entities.push(EncodedEntity {
            type_code: 51,
            object_id,
            flag: source_field(&sources, &element, &[51], |record| record.flag).unwrap_or(0),
            layer: source_field(&sources, &element, &[51], |record| record.layer.clone())
                .filter(|layer| !layer.is_empty())
                .unwrap_or_else(|| "SPRINKLER".to_string()),
            geometry: EncodedGeometry::Circle {
                center: point,
                radius: 0.1,
            },
            matches_source: matches_source(&sources, &element, &[51], &payload),
            payload,
            element,
        });
    }

    // Valves (VENTILE 58).
    for valve in project.network.valves.values() {
        let node = valve.from.or(valve.to);
        let Some(point) = node.and_then(|node| node_position(project, node)) else {
            drawing.warnings.push(format!(
                "valve {} skipped: it has no node with a 3-D position",
                valve.number
            ));
            continue;
        };
        let element = valve.id.to_string();
        let payload = valve_payload(&sources, &element, valve, point);
        drawing.entities.push(EncodedEntity {
            type_code: 58,
            object_id: source_field(&sources, &element, &[58], |record| record.object_id)
                .unwrap_or_else(|| {
                    next_object_id = next_object_id.wrapping_add(1);
                    next_object_id
                }),
            flag: source_field(&sources, &element, &[58], |record| record.flag).unwrap_or(0),
            layer: source_field(&sources, &element, &[58], |record| record.layer.clone())
                .filter(|layer| !layer.is_empty())
                .unwrap_or_else(|| "VENTILE".to_string()),
            geometry: EncodedGeometry::Circle {
                center: point,
                radius: 0.1,
            },
            matches_source: matches_source(&sources, &element, &[58], &payload),
            payload,
            element,
        });
    }

    // Pumps (PUMPE 61), plus one placeholder at every supply node that has no
    // pump. The legacy format has no separate supply record; the importer
    // recreates the feed-in at the pump node.
    let mut pump_nodes: Vec<spri_model::NodeId> = Vec::new();
    for pump in project.network.pumps.values() {
        let Some(node) = pump.node else {
            continue;
        };
        let Some(point) = node_position(project, node) else {
            drawing.warnings.push(format!(
                "pump {} skipped: its node has no 3-D position",
                pump.number
            ));
            continue;
        };
        let element = pump.id.to_string();
        let payload = pump_payload(&sources, &element, pump.label.as_str());
        pump_nodes.push(node);
        drawing.entities.push(EncodedEntity {
            type_code: 61,
            object_id: source_field(&sources, &element, &[61], |record| record.object_id)
                .unwrap_or_else(|| {
                    next_object_id = next_object_id.wrapping_add(1);
                    next_object_id
                }),
            flag: source_field(&sources, &element, &[61], |record| record.flag).unwrap_or(0),
            layer: source_field(&sources, &element, &[61], |record| record.layer.clone())
                .filter(|layer| !layer.is_empty())
                .unwrap_or_else(|| "PUMPE".to_string()),
            geometry: EncodedGeometry::Circle {
                center: point,
                radius: 0.1,
            },
            matches_source: matches_source(&sources, &element, &[61], &payload),
            payload,
            element,
        });
    }
    for supply in project.network.supplies.values() {
        if pump_nodes.contains(&supply.node) {
            continue;
        }
        let Some(point) = node_position(project, supply.node) else {
            drawing.warnings.push(format!(
                "supply {} skipped: its node has no 3-D position",
                supply.number
            ));
            continue;
        };
        next_object_id = next_object_id.wrapping_add(1);
        let payload = pump_payload(&sources, "supply-placeholder", "PERT");
        drawing.entities.push(EncodedEntity {
            type_code: 61,
            object_id: next_object_id,
            flag: 0,
            layer: "PUMPE".to_string(),
            geometry: EncodedGeometry::Circle {
                center: point,
                radius: 0.1,
            },
            matches_source: false,
            payload,
            element: format!("supply:{}", supply.id),
        });
        pump_nodes.push(supply.node);
    }

    drawing
}

/// Render `project` as DXF R2000 (AC1015).
///
/// # Errors
/// Only a formatting failure (none in practice) or an I/O failure in
/// [`write_dxf`].
pub fn to_dxf(project: &Project) -> String {
    let drawing = encode(project);
    render_dxf(&drawing)
}

/// Write `project` as a DXF R2000 (AC1015) file.
///
/// # Errors
/// [`EncodeError::Io`] when the file or its parent directory cannot be written.
pub fn write_dxf(project: &Project, path: &Path) -> Result<EncodeReport, EncodeError> {
    let drawing = encode(project);
    let text = render_dxf(&drawing);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|source| EncodeError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        }
    }
    std::fs::write(path, text.as_bytes()).map_err(|source| EncodeError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(EncodeReport {
        path: path.to_path_buf(),
        entities: drawing.entities.len(),
        exact_payloads: drawing.exact_payloads(),
        warnings: drawing.warnings,
    })
}

// ---------------------------------------------------------------------------
// Record sources
// ---------------------------------------------------------------------------

/// Parse the retained source table written by the importer.
fn source_records(project: &Project) -> Vec<SourceRecord> {
    let Some(array) = project
        .legacy
        .get("dwg.legacy.records")
        .and_then(|value| value.as_array())
    else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|value| {
            let type_code = value.get("type")?.as_i64()? as i16;
            let object_id = value.get("objectId")?.as_i64()? as i16;
            let flag = value.get("flag")?.as_i64()? as i16;
            let payload = decode_hex(value.get("payload")?.as_str()?)?;
            let elements = value
                .get("elements")?
                .as_array()?
                .iter()
                .filter_map(|element| element.as_str().map(str::to_string))
                .collect();
            Some(SourceRecord {
                type_code,
                object_id,
                flag,
                layer: value
                    .get("layer")
                    .and_then(|layer| layer.as_str())
                    .unwrap_or_default()
                    .to_string(),
                payload,
                elements,
            })
        })
        .collect()
}

/// First source record that became `element` and has one of `type_codes`.
fn source_for<'a>(
    sources: &'a [SourceRecord],
    element: &str,
    type_codes: &[i16],
) -> Option<&'a SourceRecord> {
    sources.iter().find(|record| {
        type_codes.contains(&record.type_code) && record.elements.iter().any(|id| id == element)
    })
}

/// One field from the matching source record.
fn source_field<T>(
    sources: &[SourceRecord],
    element: &str,
    type_codes: &[i16],
    field: impl FnOnce(&SourceRecord) -> T,
) -> Option<T> {
    source_for(sources, element, type_codes).map(field)
}

/// Base byte image: the retained payload, padded to `minimum`.
fn base_payload(
    sources: &[SourceRecord],
    element: &str,
    type_codes: &[i16],
    minimum: usize,
) -> Vec<u8> {
    let mut payload = source_for(sources, element, type_codes)
        .map(|record| record.payload.clone())
        .unwrap_or_default();
    if payload.len() < minimum {
        payload.resize(minimum, 0);
    }
    if payload.len() < 0x18 {
        payload.resize(0x18, 0);
    }
    payload[..16].copy_from_slice(PAYLOAD_TAG);
    payload[0x10] = 1;
    for byte in &mut payload[0x11..0x18] {
        *byte = 0;
    }
    payload
}

/// Whether `payload` still equals the matching source image.
fn matches_source(
    sources: &[SourceRecord],
    element: &str,
    type_codes: &[i16],
    payload: &[u8],
) -> bool {
    source_for(sources, element, type_codes).is_some_and(|record| record.payload == payload)
}

// ---------------------------------------------------------------------------
// Payload builders
// ---------------------------------------------------------------------------

fn project_payload(project: &Project, sources: &[SourceRecord]) -> Vec<u8> {
    let mut payload = base_payload(sources, "project", &[55], PROJECT_PAYLOAD_LEN);
    let header = &project.header;
    write_c_string(&mut payload, 0x40, &header.building_name);
    write_c_string(&mut payload, 0x5C, &header.object_name);
    write_c_string(&mut payload, 0x66, &header.storage_type);
    // Date starts at 0xD4 (0xD2+2); see `decode_project`.
    write_c_string(&mut payload, 0xD4, &header.date);
    put_f64(&mut payload, 0x3ED, header.design_density_mm_min);
    put_f64(&mut payload, 0x415, header.design_area_m2);
    let spacing = project
        .design_areas
        .iter()
        .find(|area| area.column == spri_model::ProtectionColumn::Ceiling)
        .map(|area| area.max_spacing_m)
        .or_else(|| project.design_areas.first().map(|area| area.max_spacing_m))
        .or_else(|| {
            project
                .legacy
                .get("dwg.project.protectionColumns")
                .and_then(|value| value.as_array())
                .and_then(|columns| columns.first())
                .and_then(|column| column.get("maxSpacingM"))
                .and_then(|value| value.as_f64())
        })
        .unwrap_or(0.0);
    put_f64(&mut payload, 0x43D, spacing);
    payload
}

fn pipe_payload(
    project: &Project,
    sources: &[SourceRecord],
    element: &str,
    type_codes: &[i16],
    pipe: &spri_model::Pipe,
    branch: bool,
) -> Vec<u8> {
    let raw = source_for(sources, element, type_codes);
    // Some branch records are only 53 bytes (fields through `typ`); keep the
    // source length instead of padding to the 81-byte pipe image.
    let minimum = raw
        .map(|record| record.payload.len())
        .unwrap_or(PIPE_PAYLOAD_LEN);
    let mut payload = base_payload(sources, element, type_codes, minimum);
    let c_value = pipe
        .c_factor
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(if project.header.c_value_default > 0.0 {
            project.header.c_value_default
        } else {
            120.0
        });
    put_f64(&mut payload, 0x18, pipe.length.m());
    put_f64(&mut payload, 0x20, pipe.nominal_dn as f64);
    put_f64(&mut payload, 0x28, c_value);
    put_i16(
        &mut payload,
        0x30,
        parse_prefixed_number(&pipe.number, 'R').unwrap_or(0),
    );
    put_i16(
        &mut payload,
        0x32,
        pipe.sub_number.trim().parse::<i16>().unwrap_or(0),
    );
    if branch {
        // `STRANGROHR` has a fixed type; keep whatever the source wrote.
        if raw.is_none() {
            put_i16(&mut payload, 0x34, 0);
        }
    }
    // Short branch records have no result slots; only grow them when the
    // model actually carries a stored result.
    if raw.is_none() || payload.len() >= 0x41 || pipe.stored_flow_l_min != 0.0 {
        put_f64(&mut payload, 0x39, pipe.stored_flow_l_min);
    }
    // 0x41/0x49 (stored pressure loss / velocity) stay from the source image.
    payload
}

fn sprinkler_payload(
    project: &Project,
    sources: &[SourceRecord],
    element: &str,
    emitter: &spri_model::Emitter,
) -> Vec<u8> {
    let mut payload = base_payload(sources, element, &[51], SPRINKLER_PAYLOAD_LEN);
    let density = emitter
        .density_mm_min
        .unwrap_or(project.header.design_density_mm_min);
    // `KFactor` stores SI, so `l_min_bar()` may differ from the source decimal
    // in the last bit (e.g. 1250 → 1250.0000000000002). Keep the source bytes
    // when they decode to the same model value, so a round trip is byte-exact.
    let source_k =
        source_for(sources, element, &[51]).and_then(|record| read_f64(&record.payload, 0x18));
    let k_factor = emitter.k_factor.l_min_bar();
    let keep_source_k = source_k
        .is_some_and(|k| spri_model::KFactor::from_l_min_bar(k, 0.5).l_min_bar() == k_factor);
    if !keep_source_k {
        put_f64(&mut payload, 0x18, k_factor);
    }
    put_f64(&mut payload, 0x20, density);
    put_f64(&mut payload, 0x28, emitter.coverage_area_m2.unwrap_or(0.0));
    match &emitter.connection {
        Some(connection) => {
            put_f64(&mut payload, 0x31, connection.nominal_dn as f64);
            put_f64(
                &mut payload,
                0x39,
                connection
                    .c_factor
                    .unwrap_or(project.header.c_value_default),
            );
        }
        None => {
            put_f64(&mut payload, 0x31, 0.0);
            put_f64(&mut payload, 0x39, 0.0);
        }
    }
    // Count (0x41) stays from the source image; the name follows at 0x43.
    let label = emitter.label.trim();
    let source_name = source_for(sources, element, &[51])
        .and_then(|record| read_c_string(&record.payload, 0x43))
        .map(|name| name.trim().to_string());
    if source_name.as_deref() != Some(label) {
        write_c_string(&mut payload, 0x43, label);
    }
    payload
}

fn valve_payload(
    sources: &[SourceRecord],
    element: &str,
    valve: &spri_model::Valve,
    point: Point3,
) -> Vec<u8> {
    let mut payload = base_payload(sources, element, &[58], VALVE_PAYLOAD_LEN);
    // An imported valve's insertion point is the decoded payload point; the
    // model snaps it to a node. Keep the source bytes so the round trip is
    // exact. A new/moved valve has no source and gets the node position.
    let source = source_for(sources, element, &[58]);
    if source.is_none() {
        put_f64(&mut payload, 0x18, point[0]);
        put_f64(&mut payload, 0x20, point[1]);
        put_f64(&mut payload, 0x28, point[2]);
    }
    // `Read` swaps 4/5; unmapped symbols became a gate placeholder in the
    // importer. Keep the stored symbol when it still means the model's kind.
    let keep_symbol = source
        .and_then(|record| read_i16(&record.payload, 0x3A))
        .map(|code| match code {
            4 => 5,
            5 => 4,
            other => other,
        })
        .map(|code| {
            crate::import::dwg::valve_kind_from_symbol(code as i32).unwrap_or(ValveKind::Gate)
        })
        .is_some_and(|kind| kind == valve.kind);
    if !keep_symbol {
        put_i16(&mut payload, 0x3A, valve_symbol(valve.kind));
    }
    payload
}

fn pump_payload(sources: &[SourceRecord], element: &str, _label: &str) -> Vec<u8> {
    let mut payload = base_payload(sources, element, &[61], PUMP_PAYLOAD_LEN);
    if payload[0x32..0x36] != *b"PERT" {
        payload[0x32..0x36].copy_from_slice(b"PERT");
    }
    if payload[0x36..0x3A].iter().all(|byte| *byte == 0) {
        payload[0x36..0x3A].copy_from_slice(&1.9469f32.to_le_bytes());
    }
    payload
}

/// Valve symbol ids: 7/8 wet alarm, 9/10 dry alarm, 11/12 gate,
/// 13 butterfly, 14 non-return (see the importer's
/// `valve_kind_from_symbol`).
fn valve_symbol(kind: ValveKind) -> i16 {
    match kind {
        ValveKind::WetAlarm => 7,
        ValveKind::DryAlarm => 9,
        ValveKind::Gate => 11,
        ValveKind::Butterfly => 13,
        ValveKind::Check => 14,
        // The legacy format has no globe/deluge symbol; keep the closest
        // priced kind (the importer reports the symbol it reads).
        ValveKind::Globe => 11,
        ValveKind::Deluge => 7,
        ValveKind::NoColumn => 11,
    }
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn node_position(project: &Project, node: spri_model::NodeId) -> Option<Point3> {
    project
        .network
        .nodes
        .get(&node)
        .and_then(|node| node.position)
}

/// `"R12"` → `12`, `"S3"` → `3`; the prefix letter is optional.
fn parse_prefixed_number(text: &str, prefix: char) -> Option<i16> {
    let text = text.trim();
    let digits = text
        .strip_prefix(prefix)
        .or_else(|| text.strip_prefix(prefix.to_ascii_lowercase()))
        .unwrap_or(text)
        .trim();
    digits.parse::<i16>().ok()
}

fn put_f64(payload: &mut Vec<u8>, offset: usize, value: f64) {
    if payload.len() < offset + 8 {
        payload.resize(offset + 8, 0);
    }
    payload[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn put_i16(payload: &mut Vec<u8>, offset: usize, value: i16) {
    if payload.len() < offset + 2 {
        payload.resize(offset + 2, 0);
    }
    payload[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

/// Write a NUL-terminated string, zeroing a longer previous value.
fn write_c_string(payload: &mut Vec<u8>, offset: usize, text: &str) {
    if payload.len() < offset + text.len() + 1 {
        payload.resize(offset + text.len() + 1, 0);
    }
    let old_end = payload[offset..]
        .iter()
        .position(|byte| *byte == 0)
        .map(|length| offset + length);
    payload[offset..offset + text.len()].copy_from_slice(text.as_bytes());
    payload[offset + text.len()] = 0;
    if let Some(old_end) = old_end {
        let new_end = offset + text.len() + 1;
        if old_end > new_end {
            for byte in &mut payload[new_end..old_end] {
                *byte = 0;
            }
        }
    }
}

fn read_c_string(payload: &[u8], offset: usize) -> Option<String> {
    let rest = payload.get(offset..)?;
    let end = rest.iter().position(|byte| *byte == 0)?;
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

fn read_f64(payload: &[u8], offset: usize) -> Option<f64> {
    let bytes = payload.get(offset..offset + 8)?;
    let mut array = [0u8; 8];
    array.copy_from_slice(bytes);
    Some(f64::from_le_bytes(array))
}

fn read_i16(payload: &[u8], offset: usize) -> Option<i16> {
    let bytes = payload.get(offset..offset + 2)?;
    Some(i16::from_le_bytes([bytes[0], bytes[1]]))
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).ok())
        .collect()
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02X}");
    }
    text
}

// ---------------------------------------------------------------------------
// DXF R2000 writer
// ---------------------------------------------------------------------------

/// DXF `LINE`/`CIRCLE` plus one `IDAT0792` XDATA record.
fn render_dxf(drawing: &EncodedDrawing) -> String {
    let mut out = String::new();
    let layers = ["0", "ROHRE", "SPRINKLER", "VENTILE", "PUMPE", "PROJDATEN"];
    let first_entity_handle = 0x100u64;
    let next_handle = first_entity_handle + drawing.entities.len() as u64;

    pair(&mut out, 0, "SECTION");
    pair(&mut out, 2, "HEADER");
    header_var(&mut out, "$ACADVER", 1, "AC1015");
    header_var(&mut out, "$INSUNITS", 70, "6");
    header_var(&mut out, "$MEASUREMENT", 70, "1");
    pair(&mut out, 9, "$HANDSEED");
    pair(&mut out, 5, &format!("{next_handle:X}"));
    pair(&mut out, 0, "ENDSEC");

    pair(&mut out, 0, "SECTION");
    pair(&mut out, 2, "TABLES");
    write_linetype_table(&mut out);
    write_layer_table(&mut out, &layers);
    write_appid_table(&mut out);
    pair(&mut out, 0, "ENDSEC");

    pair(&mut out, 0, "SECTION");
    pair(&mut out, 2, "ENTITIES");
    for (index, entity) in drawing.entities.iter().enumerate() {
        let handle = first_entity_handle + index as u64;
        match entity.geometry {
            EncodedGeometry::Line { start, end } => {
                pair(&mut out, 0, "LINE");
                pair(&mut out, 5, &format!("{handle:X}"));
                pair(&mut out, 100, "AcDbEntity");
                pair(&mut out, 8, &entity.layer);
                pair(&mut out, 100, "AcDbLine");
                pair(&mut out, 10, &number(start[0]));
                pair(&mut out, 20, &number(start[1]));
                pair(&mut out, 30, &number(start[2]));
                pair(&mut out, 11, &number(end[0]));
                pair(&mut out, 21, &number(end[1]));
                pair(&mut out, 31, &number(end[2]));
            }
            EncodedGeometry::Circle { center, radius } => {
                pair(&mut out, 0, "CIRCLE");
                pair(&mut out, 5, &format!("{handle:X}"));
                pair(&mut out, 100, "AcDbEntity");
                pair(&mut out, 8, &entity.layer);
                pair(&mut out, 100, "AcDbCircle");
                pair(&mut out, 10, &number(center[0]));
                pair(&mut out, 20, &number(center[1]));
                pair(&mut out, 30, &number(center[2]));
                pair(&mut out, 40, &number(radius));
            }
        }
        write_xdata(&mut out, entity);
    }
    pair(&mut out, 0, "ENDSEC");
    pair(&mut out, 0, "EOF");
    out
}

fn pair(out: &mut String, code: i32, value: &str) {
    let _ = write!(out, "{code}\r\n{value}\r\n");
}

fn header_var(out: &mut String, name: &str, code: i32, value: &str) {
    pair(out, 9, name);
    pair(out, code, value);
}

/// Shortest round-trip decimal form; DXF accepts `e` notation.
fn number(value: f64) -> String {
    if value == 0.0 {
        "0.0".to_string()
    } else {
        format!("{value:?}")
    }
}

fn write_linetype_table(out: &mut String) {
    pair(out, 0, "TABLE");
    pair(out, 2, "LTYPE");
    pair(out, 5, "1");
    pair(out, 100, "AcDbSymbolTable");
    pair(out, 70, "1");
    pair(out, 0, "LTYPE");
    pair(out, 5, "2");
    pair(out, 100, "AcDbSymbolTableRecord");
    pair(out, 100, "AcDbLinetypeTableRecord");
    pair(out, 2, "CONTINUOUS");
    pair(out, 70, "0");
    pair(out, 3, "Solid line");
    pair(out, 72, "65");
    pair(out, 73, "0");
    pair(out, 40, "0.0");
    pair(out, 0, "ENDTAB");
}

fn write_layer_table(out: &mut String, layers: &[&str]) {
    pair(out, 0, "TABLE");
    pair(out, 2, "LAYER");
    pair(out, 5, "3");
    pair(out, 100, "AcDbSymbolTable");
    pair(out, 70, &layers.len().to_string());
    for (index, layer) in layers.iter().enumerate() {
        pair(out, 0, "LAYER");
        pair(out, 5, &format!("{:X}", 0x10 + index));
        pair(out, 100, "AcDbSymbolTableRecord");
        pair(out, 100, "AcDbLayerTableRecord");
        pair(out, 2, layer);
        pair(out, 70, "0");
        pair(out, 62, "7");
        pair(out, 6, "CONTINUOUS");
    }
    pair(out, 0, "ENDTAB");
}

fn write_appid_table(out: &mut String) {
    pair(out, 0, "TABLE");
    pair(out, 2, "APPID");
    pair(out, 5, "4");
    pair(out, 100, "AcDbSymbolTable");
    pair(out, 70, "2");
    for (index, name) in ["ACAD", LEGACY_XDATA_APP].iter().enumerate() {
        pair(out, 0, "APPID");
        pair(out, 5, &format!("{:X}", 0x20 + index));
        pair(out, 100, "AcDbSymbolTableRecord");
        pair(out, 100, "AcDbRegAppTableRecord");
        pair(out, 2, name);
        pair(out, 70, "0");
    }
    pair(out, 0, "ENDTAB");
}

fn write_xdata(out: &mut String, entity: &EncodedEntity) {
    pair(out, 1001, LEGACY_XDATA_APP);
    pair(out, 1070, &entity.type_code.to_string());
    pair(out, 1070, &entity.object_id.to_string());
    pair(out, 1070, &entity.flag.to_string());
    // `value[3]`: the 17-byte outer header.
    let mut outer = Vec::with_capacity(17);
    outer.extend_from_slice(PAYLOAD_TAG);
    outer.push(1);
    pair(out, 1004, &encode_hex(&outer));
    if entity.payload.is_empty() {
        return;
    }
    // `value[4]`: payload length including the inner header.
    pair(out, 1070, &entity.payload.len().to_string());
    for chunk in entity.payload.chunks(127) {
        pair(out, 1004, &encode_hex(chunk));
    }
}

#[cfg(test)]
mod tests;
