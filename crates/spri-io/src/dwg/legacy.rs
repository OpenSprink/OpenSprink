//! Legacy XDATA container (`IDAT0792`, `POLYDATA`).
//!
//! The older 2012 drawings (AC1015) contain **no** `ItDb*` classes. Their
//! hydraulic model is stored as XDATA under the registered application
//! `IDAT0792` on plain `LINE`/`CIRCLE`/`MTEXT` entities:
//!
//! ```text
//! value[0] int16  type code (51 sprinkler, 52 branch pipe, 53 pipe,
//!                 55 project data, 57 water, 58 valve, 61 pump)
//! value[1] int16  object id
//! value[2] int16  flag / node number
//! value[3] binary "POLYDATA-VERSION\x01" (17 bytes)
//! value[4] int16  payload length (only when a payload follows)
//! value[5..] binary payload chunks (≤127 bytes each)
//! ```
//!
//! The payload is the concatenation of all binary chunks. Its own first
//! 17 bytes are the same `POLYDATA-VERSION` header. The struct layout is only
//! partially mapped; the fields below are the ones validated on every known
//! drawing.

use crate::dwg::error::DwgError;
use crate::dwg::model::*;

/// Registered application name of the legacy data.
pub const LEGACY_XDATA_APP: &str = "IDAT0792";

/// One XDATA value as the plugin adapter sees it.
#[derive(Debug, Clone, PartialEq)]
pub enum LegacyValue {
    /// Group code 1070.
    Int16(i16),
    /// Group code 1004.
    Binary(Vec<u8>),
    /// Any other group code; ignored for `POLYDATA`.
    Other,
}

/// A reassembled `IDAT0792` record.
#[derive(Debug, Clone, PartialEq)]
pub struct LegacyRecord {
    /// Type code (`51`, `52`, `53`, `55`, `57`, `58`, `61`).
    pub type_code: i16,
    /// Per-drawing object id.
    pub object_id: i16,
    /// Type-specific flag / node number.
    pub flag: i16,
    /// Concatenated payload (empty for a header-only record).
    pub payload: Vec<u8>,
}

/// Geometry of the entity that carries a legacy record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LegacyGeometry {
    /// Line start for a pipe; the symbol anchor otherwise.
    pub start: Point3,
    /// Line end for a pipe; same as `start` for a symbol.
    pub end: Point3,
    /// Symbol anchor (circle centre / insert point / line midpoint).
    pub point: Point3,
}

const HEADER: &[u8; 16] = b"POLYDATA-VERSION";
const HEADER_LEN: usize = 17;

/// Reassemble an XDATA record, validating the length field.
///
/// # Errors
/// A string error when the record framing is inconsistent (the caller turns
/// it into an import report line, never a panic).
pub fn reassemble(values: &[LegacyValue]) -> Result<LegacyRecord, String> {
    let mut ints = Vec::new();
    let mut chunks: Vec<&[u8]> = Vec::new();
    for value in values {
        match value {
            LegacyValue::Int16(value) => ints.push(*value),
            LegacyValue::Binary(bytes) => chunks.push(bytes),
            LegacyValue::Other => {}
        }
    }
    if ints.len() < 3 {
        return Err(format!(
            "IDAT0792 record has only {} integer value(s); expected at least 3",
            ints.len()
        ));
    }
    let type_code = ints[0];
    let object_id = ints[1];
    let flag = ints[2];
    if chunks.is_empty() {
        // Empty element (symbol/placeholder without a payload).
        return Ok(LegacyRecord {
            type_code,
            object_id,
            flag,
            payload: Vec::new(),
        });
    }
    // `value[3]` is the outer header (17 bytes). The payload itself starts
    // with the same header; `value[4]` counts the payload *including* that
    // inner header. Strip the outer header binary from the chunk list.
    let payload_chunks: &[&[u8]] =
        if chunks.len() > 1 && chunks[0].len() == HEADER_LEN && &chunks[0][..16] == HEADER {
            &chunks[1..]
        } else {
            &chunks[..]
        };
    let payload: Vec<u8> = payload_chunks
        .iter()
        .flat_map(|chunk| chunk.iter().copied())
        .collect();
    if payload.len() < HEADER_LEN || &payload[..16] != HEADER || payload[16] != 1 {
        return Err(format!(
            "IDAT0792 type {type_code} id {object_id}: missing POLYDATA-VERSION 1 header"
        ));
    }
    if let Some(declared) = ints.get(3).copied() {
        let declared = declared.max(0) as usize;
        if declared != payload.len() {
            return Err(format!(
                "IDAT0792 type {type_code} id {object_id}: declared payload length {declared} \
                 but {} byte(s) follow",
                payload.len()
            ));
        }
    }
    Ok(LegacyRecord {
        type_code,
        object_id,
        flag,
        payload,
    })
}

/// Decode a reassembled legacy record into the shared typed model.
///
/// Returns `Ok(None)` for record types without a model mapping (`57` WASSER,
/// `_ZUS` twins).
///
/// # Errors
/// [`DwgError::Decode`] when a field the mapping needs is out of bounds.
pub fn decode_legacy(
    record: &LegacyRecord,
    geometry: LegacyGeometry,
    handle: u64,
) -> Result<Option<SpricadObject>, DwgError> {
    let payload = &record.payload;
    // A header-only record is an empty element/placeholder (the drawings use
    // them for the extra pump/valve group records); it carries no fields.
    if payload.len() <= HEADER_LEN {
        return Ok(None);
    }
    let object = match record.type_code {
        51 => {
            // `SPRINKLER`: three doubles (K, density, coverage), one byte,
            // then the undrawn connection's DN and C as doubles (unaligned:
            // the byte ends the 0x30 slot), an i16 and the name. The
            // pressure-loss table prints the connection DN/C on the sprinkler
            // row (`R 32-S2 … 20 | 120`), so those two values are the
            // sprinkler's connection, not a pipe. The count is the i16 at
            // 0x41 and the inline name starts at 0x43; scan for the printable
            // run there.
            let k_factor = read_f64(payload, 0x18).unwrap_or(0.0);
            let density = read_f64(payload, 0x20).unwrap_or(0.0);
            let coverage = read_f64(payload, 0x28).unwrap_or(0.0);
            let connection_dn = read_f64(payload, 0x31).unwrap_or(0.0);
            let connection_c = read_f64(payload, 0x39).unwrap_or(0.0);
            // Count is the `i16` at 0x41; the inline name starts at 0x43.
            // (Scanning from 0x40 read the high byte of the C-value `120.0`
            // as `'@'` and returned `"@\x02"` on every real sprinkler.)
            let name = find_label(payload, 0x43).unwrap_or_default();
            // The type's minimum pressure (Mindestdruck) is the last double of
            // the 162-byte record: 0.5 bar on the rack/ceiling heads, 4.0 bar
            // on the large-orifice outlet and 2.0 bar on the in-rack heads of
            // the known drawings; one report prints that 4.000 bar as the
            // governing outlet's minimum pressure.
            let min_pressure = payload
                .len()
                .checked_sub(8)
                .filter(|start| *start >= 0x43)
                .and_then(|start| read_f64(payload, start))
                .filter(|bar| bar.is_finite() && *bar > 0.0 && *bar <= 50.0)
                .unwrap_or(0.0);
            SpricadObject::Sprinkler(SpricadSprinkler {
                curve: SpricadCurve {
                    p1: geometry.point,
                    p3: [0.0, 0.0, 1.0],
                    name,
                    ..SpricadCurve::default()
                },
                base: SpricadSprinklerBase {
                    k_factor_l_min_bar_n: k_factor,
                    water_application_mm_min: density,
                    coverage_area_m2: coverage,
                    min_pressure_bar: min_pressure,
                    number: record.object_id as i32,
                    active: true,
                    connection_nominal_dn: if connection_dn.is_finite()
                        && connection_dn > 0.0
                        && connection_dn <= 600.0
                    {
                        connection_dn.round() as i32
                    } else {
                        0
                    },
                    connection_c_value: if connection_c.is_finite() && connection_c > 0.0 {
                        connection_c
                    } else {
                        0.0
                    },
                    ..SpricadSprinklerBase::default()
                },
                ..SpricadSprinkler::default()
            })
        }
        52 | 53 => {
            // `ROHR` / `STRANGROHR`: after the inner 17-byte header + 7
            // padding bytes the legacy object stores three doubles (length,
            // DN, C), then the number block and the three stored result
            // doubles. They are copied onto `ItDbPipeBase`.
            let length = read_f64(payload, 0x18).unwrap_or(0.0);
            let dn_mm = read_f64(payload, 0x20).unwrap_or(0.0);
            let c_value = read_f64(payload, 0x28).unwrap_or(0.0);
            let number = read_i16(payload, 0x30).unwrap_or(record.object_id);
            let sub_number = read_i16(payload, 0x32).unwrap_or(0);
            let kind_code = read_i16(payload, 0x34).unwrap_or(-1) as i32;
            let completion_number = read_i16(payload, 0x37).unwrap_or(0);
            let result_flow = read_f64(payload, 0x39).unwrap_or(0.0);
            let result_loss = read_f64(payload, 0x41).unwrap_or(0.0);
            let result_velocity = read_f64(payload, 0x49).unwrap_or(0.0);
            let dx = geometry.end[0] - geometry.start[0];
            let dy = geometry.end[1] - geometry.start[1];
            let dz = geometry.end[2] - geometry.start[2];
            let distance = (dx * dx + dy * dy + dz * dz).sqrt();
            let direction = if distance > 1e-12 {
                [dx / distance, dy / distance, dz / distance]
            } else {
                [0.0, 0.0, 0.0]
            };
            let pipe = SpricadPipe {
                curve: SpricadCurve {
                    p1: geometry.start,
                    p2: direction,
                    p3: [0.0, 0.0, 1.0],
                    ..SpricadCurve::default()
                },
                base: SpricadPipeBase {
                    length_m: distance,
                    legacy_stored_length_m: Some(length),
                    dn_mm,
                    c_value,
                    number: number as i32,
                    sub_number: sub_number as i32,
                    completion_number: completion_number as i32,
                    kind_code,
                    result_flow_l_min: result_flow,
                    result_pressure_loss_bar: result_loss,
                    result_velocity_m_s: result_velocity,
                    node_start: -1,
                    node_end: -1,
                    ..SpricadPipeBase::default()
                },
                is_branch: record.type_code == 52,
            };
            if pipe.is_branch {
                SpricadObject::BranchPipe(pipe)
            } else {
                SpricadObject::Pipe(pipe)
            }
        }
        55 => SpricadObject::ProjectData(Box::new(decode_project(payload, record.object_id))),
        58 => {
            // `VENTIL`: the first three doubles are the valve insertion
            // point, not the geometry midpoint of the XDATA carrier line.
            // After the point, `AequiAuto` (u16), `Win` (f64), the type/symbol
            // id `Typ` (u16, 4/5 swapped), `AequiLen` (f64) and `Symbol` (u8)
            // follow; `Typ` is payload `+0x3a` and is passed to
            // `ItDbFitting::typ(int)`.
            let point = [
                read_f64(payload, 0x18).unwrap_or(geometry.point[0]),
                read_f64(payload, 0x20).unwrap_or(geometry.point[1]),
                read_f64(payload, 0x28).unwrap_or(geometry.point[2]),
            ];
            let valve_type = read_i16(payload, 0x3a).map(|code| match code {
                4 => 5,
                5 => 4,
                other => other as i32,
            });
            SpricadObject::Fitting(SpricadFitting {
                curve: SpricadCurve {
                    p1: point,
                    p3: [0.0, 0.0, 1.0],
                    ..SpricadCurve::default()
                },
                valve_type,
                ..SpricadFitting::default()
            })
        }
        61 => {
            // `PUMPE`: the payload starts with the insertion point.
            let point = [
                read_f64(payload, 0x18).unwrap_or(geometry.point[0]),
                read_f64(payload, 0x20).unwrap_or(geometry.point[1]),
                read_f64(payload, 0x28).unwrap_or(geometry.point[2]),
            ];
            SpricadObject::Pump(SpricadPump {
                curve: SpricadCurve {
                    p1: point,
                    p3: [0.0, 0.0, 1.0],
                    ..SpricadCurve::default()
                },
                name: read_c_string(payload, 0x32).unwrap_or_default(),
                ..SpricadPump::default()
            })
        }
        _ => return Ok(None),
    };
    let _ = handle;
    Ok(Some(object))
}

/// Project strings and numbers that are readable in the fixed-layout payload.
fn decode_project(payload: &[u8], id: i16) -> SpricadProjectData {
    let mut project = SpricadProjectData {
        project_number: id.to_string(),
        building: read_c_string(payload, 0x40).unwrap_or_default(),
        object: read_c_string(payload, 0x5C).unwrap_or_default(),
        storage_type: read_c_string(payload, 0x66).unwrap_or_default(),
        // The date string is at 0xD4 in every known payload (0xD2 holds a
        // two-byte prefix `08 B0`); 0xD2 is the chunk-relative start, not the
        // first character.
        date: read_c_string(payload, 0xD4).unwrap_or_default(),
        units: 6,
        ..SpricadProjectData::default()
    };
    // The three active (Deckenschutz) design-area figures are the only
    // non-zero doubles in the 0x300..0x466 tail; validated against the
    // printed design-area grid.
    project.protection_columns[0].water_application_mm_min =
        read_f64(payload, 0x3ED).unwrap_or(0.0);
    project.protection_columns[0].design_area_m2 = read_f64(payload, 0x415).unwrap_or(0.0);
    project.protection_columns[0].max_spacing_m = read_f64(payload, 0x43D).unwrap_or(0.0);
    project
}

fn read_i16(payload: &[u8], offset: usize) -> Option<i16> {
    let bytes = payload.get(offset..offset + 2)?;
    Some(i16::from_le_bytes([bytes[0], bytes[1]]))
}

/// First printable, NUL-terminated ASCII run after `offset` (the legacy
/// `CString` fields are inline and not length-prefixed).
fn find_label(payload: &[u8], offset: usize) -> Option<String> {
    let rest = payload.get(offset..)?;
    let start = rest
        .iter()
        .position(|byte| byte.is_ascii_graphic() || *byte == b' ')?;
    let tail = &rest[start..];
    let end = tail.iter().position(|byte| *byte == 0)?;
    if end == 0 {
        return None;
    }
    let text = String::from_utf8_lossy(&tail[..end]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn read_f64(payload: &[u8], offset: usize) -> Option<f64> {
    let bytes = payload.get(offset..offset + 8)?;
    let mut array = [0u8; 8];
    array.copy_from_slice(bytes);
    Some(f64::from_le_bytes(array))
}

fn read_c_string(payload: &[u8], offset: usize) -> Option<String> {
    let rest = payload.get(offset..)?;
    let end = rest.iter().position(|byte| *byte == 0)?;
    if end == 0 {
        return Some(String::new());
    }
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

/// Turn a decoding failure into the common typed error.
pub fn legacy_error(message: impl Into<String>, handle: u64, type_code: i16) -> DwgError {
    DwgError::Decode {
        class: format!("IDAT0792:{type_code}"),
        handle,
        bit_offset: 0,
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload_with_header(body: &[u8]) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(HEADER);
        payload.push(1);
        payload.extend_from_slice(body);
        payload
    }

    #[test]
    fn reassembles_chunks_and_checks_declared_length() {
        let body = vec![0xAA; 200];
        let payload = payload_with_header(&body);
        let values = vec![
            LegacyValue::Int16(53),
            LegacyValue::Int16(7),
            LegacyValue::Int16(0),
            LegacyValue::Binary(payload[..17].to_vec()),
            LegacyValue::Int16(payload.len() as i16),
            LegacyValue::Binary(payload[..127].to_vec()),
            LegacyValue::Binary(payload[127..].to_vec()),
        ];
        let record = reassemble(&values).expect("record");
        assert_eq!(record.type_code, 53);
        assert_eq!(record.payload, payload);
    }

    #[test]
    fn rejects_a_missing_header() {
        let values = vec![
            LegacyValue::Int16(51),
            LegacyValue::Int16(1),
            LegacyValue::Int16(0),
            LegacyValue::Binary(vec![0; 17]),
        ];
        assert!(reassemble(&values).is_err());
    }

    #[test]
    fn decodes_a_pipe_from_geometry_and_payload() {
        let mut body = vec![0u8; 0x30];
        body[0x18..0x20].copy_from_slice(&3.5f64.to_le_bytes());
        body[0x28..0x30].copy_from_slice(&120.0f64.to_le_bytes());
        let record = LegacyRecord {
            type_code: 53,
            object_id: 1,
            flag: 0,
            payload: body,
        };
        let geometry = LegacyGeometry {
            start: [1.0, 2.0, 0.0],
            end: [4.5, 2.0, 0.0],
            point: [2.75, 2.0, 0.0],
        };
        let object = decode_legacy(&record, geometry, 0x10)
            .expect("decode")
            .expect("pipe");
        let SpricadObject::Pipe(pipe) = object else {
            panic!("expected pipe");
        };
        assert_eq!(pipe.base.length_m, 3.5);
        assert_eq!(pipe.base.c_value, 120.0);
        assert_eq!(pipe.curve.p2, [1.0, 0.0, 0.0]);
    }

    #[test]
    fn decodes_the_project_strings() {
        let mut body = vec![0u8; 0x100];
        body[0x40..0x53].copy_from_slice(b"Example Building\0\0\0");
        body[0x5C..0x66].copy_from_slice(b"Example 1\0");
        let record = LegacyRecord {
            type_code: 55,
            object_id: 1,
            flag: 0,
            payload: body,
        };
        let object = decode_legacy(
            &record,
            LegacyGeometry {
                start: [0.0; 3],
                end: [0.0; 3],
                point: [0.0; 3],
            },
            1,
        )
        .expect("decode")
        .expect("project");
        let SpricadObject::ProjectData(project) = object else {
            panic!("expected project data");
        };
        assert_eq!(project.building, "Example Building");
        assert_eq!(project.object, "Example 1");
    }
}
