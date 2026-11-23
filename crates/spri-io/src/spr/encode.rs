//! Encoders for every `.SPR` stream: the counterpart of
//! [`decode.rs`](super::decode).
//!
//! One function per stream kind, field for field in the order
//! [`decode.rs`](super::decode) reads them, honouring every version gate and
//! every `Option` of the typed model: a gated field that the model does not
//! carry is an error ([`SprError::FieldGate`]), a count that disagrees with
//! the number of records it frames is an error
//! ([`SprError::CountMismatch`]), and a string CP1252 cannot represent is an
//! error ([`SprError::StringNotEncodable`]). Round-tripping a decoded file
//! therefore cannot silently change bytes: the stream test in
//! `encode_tests.rs` asserts byte equality for every stream of every file.
//!
//! The functions below write in the *read* order of the decoder (including
//! the `CSubRohr` double order design value, length, total length, height,
//! spare double, which is not address-sorted) — the model field names are the
//! read-side names, the write order is the wire order.
//!
//! A model whose shape cannot be written as read (variable-length block with
//! the wrong length, header word count for the header tag) is rejected with
//! [`SprError::ModelShape`] instead of producing a stream that would not
//! decode.

use super::error::SprError;
use super::model::{
    BerechnungGroup, BerechnungRow, CAnlageDat, CExtElObj, CGittMax, COutFlagsArray, CProjDat,
    CRohrObj, CSchutzObj, CSpriObj, CSprinkCalc, CSubRohr, DruckseitenStream, ExtElemStream,
    IntOrDouble, ObjHeader, PipeListStream, ProjTailRow, ProjektdatenStream, ProjektdatenTail,
    SchutzRow, SprRef, SprinklerStream, StreamKind, VersionStream,
};
use super::writer::Writer;

/// Encodes one stream payload (`path` is the full OLE path, used in errors;
/// `file_version` is the project's `VERSION/Version` value, i.e. the same
/// value the decoder gated on).
pub(super) fn encode_stream(
    kind: &StreamKind,
    file_version: i32,
    path: &str,
) -> Result<Vec<u8>, SprError> {
    let mut w = Writer::new(path);
    let v = file_version;
    match kind {
        // Root/project `Contents` and 0-byte streams carry no payload.
        StreamKind::Contents(_) | StreamKind::Empty => {}
        StreamKind::Version(s) => encode_version(&mut w, s, v)?,
        StreamKind::Projektdaten(s) => encode_projektdaten(&mut w, s, v)?,
        StreamKind::Stempelfeld(s) => encode_canlage_dat(&mut w, s, v)?,
        StreamKind::Schutz(s) => encode_cschutz_obj(&mut w, s)?,
        StreamKind::Sprinkler(s) => encode_sprinkler(&mut w, s, v)?,
        StreamKind::ExtElem(s) => encode_extelem(&mut w, s, v)?,
        StreamKind::PipeList(s) => encode_pipe_list(&mut w, s, v)?,
        StreamKind::Kennungen(s) => encode_kennungen(&mut w, s)?,
        StreamKind::Druckseiten(s) => encode_druckseiten(&mut w, s)?,
        StreamKind::Berechnung(s) => encode_berechnung(&mut w, s, v)?,
    }
    Ok(w.finish())
}

// ==========================================================================
// gate helpers
// ==========================================================================

/// Unwraps a version-gated optional model field, failing with the stream path
/// and field name when the gate says "written" but the model has `None`.
fn gate<T>(
    w: &Writer<'_>,
    field: &'static str,
    version: i32,
    value: Option<T>,
    detail: &'static str,
) -> Result<T, SprError> {
    value.ok_or_else(|| SprError::FieldGate {
        stream: w.stream().to_string(),
        field,
        version,
        detail,
    })
}

/// Fails when a stored count does not frame exactly `actual` records.
fn check_count(
    w: &Writer<'_>,
    what: &'static str,
    field: u32,
    actual: usize,
) -> Result<(), SprError> {
    if usize::try_from(field).unwrap_or(usize::MAX) != actual {
        return Err(SprError::CountMismatch {
            stream: w.stream().to_string(),
            what,
            field,
            actual,
        });
    }
    Ok(())
}

/// Fails when a variable-length block (the `v>503` 7-entry blocks) does not
/// have the length this file version implies.
fn check_len(
    w: &Writer<'_>,
    what: &'static str,
    len: usize,
    expected: usize,
) -> Result<(), SprError> {
    if len != expected {
        return Err(SprError::ModelShape {
            stream: w.stream().to_string(),
            what,
            detail: "block has the wrong length for this fileVersion/header tag",
        });
    }
    Ok(())
}

// ==========================================================================
// shared records: object header, element reference
// ==========================================================================

/// `CBaseTreeObj`: `u16 hdr`, `string title`, `u16 w1`,
/// `[hdr > 6] u16 w2`, `[hdr > 7] u16 w3` —
/// [`parse_header`](super::decode) in reverse.
fn put_header(w: &mut Writer<'_>, h: &ObjHeader) -> Result<(), SprError> {
    let want = 1 + usize::from(h.hdr > 6) + usize::from(h.hdr > 7);
    check_len(w, "object header words", h.words.len(), want)?;
    w.u16(h.hdr);
    w.st(&h.title)?;
    for &word in &h.words {
        w.u16(word);
    }
    Ok(())
}

/// `string name, int32 i1, int32 i2` — [`parse_ref`](super::decode) in
/// reverse.
fn put_ref(w: &mut Writer<'_>, r: &SprRef) -> Result<(), SprError> {
    w.st(&r.element_name)?;
    w.i32(r.element_index);
    w.i32(r.role_code);
    Ok(())
}

// ==========================================================================
// VERSION/Version
// ==========================================================================

/// `CSprinkProj` version stream: `int32`, `string`.
fn encode_version(w: &mut Writer<'_>, s: &VersionStream, version: i32) -> Result<(), SprError> {
    if s.data_version != version {
        return Err(SprError::FieldGate {
            stream: w.stream().to_string(),
            field: "Version dataVersion",
            version,
            detail: "differs from the project's file_version",
        });
    }
    w.i32(s.data_version);
    w.st(&s.version_text)?;
    Ok(())
}

// ==========================================================================
// Projektdaten: CSprinkProj + CProjDat + CGittMax + tail
// ==========================================================================

fn encode_projektdaten(w: &mut Writer<'_>, s: &ProjektdatenStream, v: i32) -> Result<(), SprError> {
    put_header(w, &s.header)?;
    encode_cproj_dat(w, &s.proj, v)?;

    if v > 413 {
        let g = gate(w, "Projektdaten CGittMax", v, s.gittmax.as_ref(), "absent")?;
        encode_gittmax(w, g)?;
    }
    if v > 105 {
        let t = gate(w, "Projektdaten tail", v, s.tail.as_ref(), "absent")?;
        encode_projektdaten_tail(w, t, v)?;
    }
    Ok(())
}

/// `CProjDat`.
fn encode_cproj_dat(w: &mut Writer<'_>, p: &CProjDat, v: i32) -> Result<(), SprError> {
    put_header(w, &p.header)?;
    for s in [
        &p.project_number,
        &p.operator,
        &p.operator_street,
        &p.operator_city,
        &p.object,
        &p.building,
        &p.date,
        &p.clerk,
        &p.unknown_s09,
        &p.unknown_s10,
        &p.c_wert_text,
        &p.pipe_din,
        &p.hydrant_water,
    ] {
        w.st(s)?;
    }
    w.i32(p.unknown_obj_0x98);
    w.i32(p.unknown_obj_0x9c);
    w.i32(p.unknown_obj_0xb0);
    w.st(&p.unknown_s14)?;
    w.st(&p.unknown_s15)?;

    if v > 101 {
        let x = gate(w, "CProjDat +0xa8", v, p.unknown_obj_0xa8, "absent")?;
        w.i32(x);
    }
    if v > 102 {
        let a = gate(w, "CProjDat +0xa0", v, p.unknown_obj_0xa0, "absent")?;
        let b = gate(w, "CProjDat +0xa4", v, p.unknown_obj_0xa4, "absent")?;
        w.i32(a);
        w.i32(b);
    }
    if v > 103 {
        let d = gate(w, "CProjDat +0xb8", v, p.unknown_double_0xb8, "absent")?;
        w.f64(d);
    }
    if v > 104 {
        let x = gate(w, "CProjDat +0xb4", v, p.unknown_obj_0xb4, "absent")?;
        w.i32(x);
    }
    if v > 205 {
        let name = gate(
            w,
            "CProjDat +0x48 (s16)",
            v,
            p.operator_name_dup.as_ref(),
            "absent",
        )?;
        let street = gate(
            w,
            "CProjDat +0x4c (s17)",
            v,
            p.operator_street_dup.as_ref(),
            "absent",
        )?;
        let city = gate(
            w,
            "CProjDat +0x50 (s18)",
            v,
            p.operator_city_dup.as_ref(),
            "absent",
        )?;
        w.st(name)?;
        w.st(street)?;
        w.st(city)?;
    }
    // Version gate: v ≥ 412 → both fields; 300 ≤ v < 412 → only the second;
    // else none.
    if v >= 412 {
        let a = gate(w, "CProjDat +0x54", v, p.unknown_obj_0x54, "absent")?;
        let b = gate(w, "CProjDat +0xac", v, p.unknown_obj_0xac, "absent")?;
        w.i32(a);
        w.i32(b);
    } else if v >= 300 {
        let b = gate(w, "CProjDat +0xac", v, p.unknown_obj_0xac, "absent")?;
        w.i32(b);
    }
    Ok(())
}

/// `CGittMax` (66 bytes) — written in the byte order the decoder reads (the
/// address order of the three trailing WORDs is a naming detail only).
fn encode_gittmax(w: &mut Writer<'_>, g: &CGittMax) -> Result<(), SprError> {
    w.u16(g.unknown_u16_0x4);
    for d in [
        g.unknown_grid_0x10,
        g.min_water_density_mm_per_min,
        g.unknown_grid_0x20,
        g.unknown_grid_0x28,
        g.unknown_grid_0x30,
        g.unknown_grid_0x38,
    ] {
        w.f64(d);
    }
    w.i32(g.unknown_obj_0x40);
    w.i32(g.floors);
    w.u16(g.unknown_u16_0x48);
    w.u16(g.unknown_u16_0x4c);
    w.u16(g.unknown_u16_0x50);
    w.u8(g.unknown_u8_0x54);
    w.u8(g.unknown_u8_0x58);
    Ok(())
}

/// `CSprinkProj` tail.
fn encode_projektdaten_tail(
    w: &mut Writer<'_>,
    t: &ProjektdatenTail,
    v: i32,
) -> Result<(), SprError> {
    w.i32(t.unknown_obj_0x179c);
    let count = u32::try_from(t.rows.len()).map_err(|_| SprError::ModelShape {
        stream: w.stream().to_string(),
        what: "Projektdaten tail count",
        detail: "more than i32::MAX rows",
    })?;
    w.i32(i32::try_from(count).unwrap_or(i32::MAX));
    for row in &t.rows {
        encode_proj_tail_row(w, row, v)?;
    }
    if v > 299 {
        let x = gate(w, "Projektdaten +0x17a0", v, t.unknown_obj_0x17a0, "absent")?;
        w.i32(x);
    }
    Ok(())
}

fn encode_proj_tail_row(w: &mut Writer<'_>, row: &ProjTailRow, v: i32) -> Result<(), SprError> {
    w.i32(row.unknown_dn_like);
    w.f64(row.unknown_d1);
    if v > 207 {
        let d = gate(w, "Projektdaten tail row d2", v, row.unknown_d2, "absent")?;
        w.f64(d);
    }
    if v > 214 {
        let d3 = gate(w, "Projektdaten tail row d3", v, row.unknown_d3, "absent")?;
        let d4 = gate(w, "Projektdaten tail row d4", v, row.unknown_d4, "absent")?;
        w.f64(d3);
        w.f64(d4);
    }
    Ok(())
}

// ==========================================================================
// ANLAGE/Stempelfeld: CAnlageDat
// ==========================================================================

/// `CAnlageDat` for file version ≥ 200 (the decoder refuses < 200, so the
/// encoder does too).
fn encode_canlage_dat(w: &mut Writer<'_>, a: &CAnlageDat, v: i32) -> Result<(), SprError> {
    if v < 200 {
        return Err(SprError::LegacyPathUnsupported {
            stream: w.stream().to_string(),
            version: v,
            what: "Stempelfeld",
        });
    }
    put_header(w, &a.header)?;
    w.i32(a.unknown_obj_0x48);
    if v < 202 {
        let x = gate(
            w,
            "CAnlageDat legacy dummy",
            v,
            a.unknown_legacy_dummy,
            "absent",
        )?;
        w.i32(x);
    }
    w.i32(a.unknown_obj_0x50);
    w.i32(a.unknown_obj_0xc0);
    w.f64(a.unknown_double_0x58);
    w.i32(a.unknown_obj_0xc4);
    w.i32(a.unknown_obj_0xc8);
    w.i32(a.unknown_obj_0xcc);
    w.f64(a.unknown_double_0xd0);
    w.f64(a.unknown_double_0xd8);
    w.i32(a.unknown_obj_0xe0);
    let nblk = if v > 503 { 7 } else { 4 };
    check_len(w, "CAnlageDat blk1", a.unknown_blk1.len(), nblk)?;
    check_len(w, "CAnlageDat blk2", a.unknown_blk2.len(), nblk)?;
    for &x in &a.unknown_blk1 {
        w.i32(x);
    }
    for &x in &a.unknown_blk2 {
        w.i32(x);
    }
    Ok(())
}

// ==========================================================================
// REGALSCHUTZ/Schutz: CSchutzObj
// ==========================================================================

/// `CSchutzObj`: `i32 count` (the store branch writes the constant 5; the
/// model's `rows` hold what was read) + rows.
fn encode_cschutz_obj(w: &mut Writer<'_>, s: &CSchutzObj) -> Result<(), SprError> {
    put_header(w, &s.header)?;
    let count = i32::try_from(s.rows.len()).map_err(|_| SprError::ModelShape {
        stream: w.stream().to_string(),
        what: "Schutz count",
        detail: "more than i32::MAX rows",
    })?;
    w.i32(count);
    for row in &s.rows {
        encode_schutz_row(w, row)?;
    }
    Ok(())
}

fn encode_schutz_row(w: &mut Writer<'_>, r: &SchutzRow) -> Result<(), SprError> {
    w.f64(r.storage_height_m);
    w.f64(r.min_water_density_mm_per_min);
    w.f64(r.design_area_m2);
    w.f64(r.max_protection_area_m2);
    w.i32(r.sprinklers_in_design_area);
    w.i32(r.additional_sprinklers);
    w.i32(r.hydrants_count);
    w.i32(r.floors);
    w.f64(r.max_sprinkler_spacing_m);
    Ok(())
}

// ==========================================================================
// SPRINKLER/Sprinkler: CSpriList + CSpriObj
// ==========================================================================

fn encode_sprinkler(w: &mut Writer<'_>, s: &SprinklerStream, v: i32) -> Result<(), SprError> {
    put_header(w, &s.header)?;
    w.i32(s.list_field1);
    check_count(w, "Sprinkler count", s.count, s.records.len())?;
    w.count16(s.count);
    for rec in &s.records {
        encode_cspri_obj(w, rec, v)?;
    }
    Ok(())
}

/// `CSpriObj`.
fn encode_cspri_obj(w: &mut Writer<'_>, s: &CSpriObj, v: i32) -> Result<(), SprError> {
    w.record_frame("CSpriObj")?;
    put_header(w, &s.header)?;
    if v < 223 {
        let x = gate(w, "CSpriObj legacy i32", v, s.unknown_legacy_i32, "absent")?;
        w.i32(x);
    }
    w.st(&s.name)?;
    w.f64(s.unknown_d1);
    if v > 213 {
        let d = gate(w, "CSpriObj d2", v, s.unknown_d2, "absent")?;
        w.f64(d);
    }
    w.f64(s.unknown_d3);
    w.f64(s.unknown_d4);
    w.i32(s.unknown_obj_0x88);
    w.i32(s.unknown_obj_0x8c);
    w.i32(s.unknown_obj_0x90);
    w.i32(s.unknown_obj_0x98);
    w.i32(s.unknown_obj_0x9c);
    w.i32(s.unknown_obj_0xa0);
    // Density before area (see the decoder).
    w.f64(s.water_density_mm_per_min);
    w.f64(s.design_area_m2);
    w.f64(s.negative_water_outflow_rate);
    match (&s.k_factor, v < 103) {
        (IntOrDouble::Int(k), true) => w.i32(*k),
        (IntOrDouble::Double(k), false) => w.f64(*k),
        _ => {
            return Err(SprError::FieldGate {
                stream: w.stream().to_string(),
                field: "CSpriObj K-factor",
                version: v,
                detail: "stored as int32 below 103 and as double from 103 on",
            })
        }
    }
    w.i32(s.unknown_obj_0xd8);
    if v > 102 {
        let label = gate(w, "CSpriObj +0xdc label", v, s.label.as_ref(), "absent")?;
        let p = gate(
            w,
            "CSpriObj +0xe0 min pressure",
            v,
            s.min_pressure_bar,
            "absent",
        )?;
        w.st(label)?;
        w.f64(p);
    }
    if v > 221 {
        let d1 = gate(w, "CSpriObj +0xe8", v, s.unknown_extra_d1, "absent")?;
        let d2 = gate(w, "CSpriObj +0xf0", v, s.unknown_extra_d2, "absent")?;
        w.f64(d1);
        w.f64(d2);
    }
    Ok(())
}

// ==========================================================================
// EXTELEM/ExtElem: CExtElList + CExtElObj
// ==========================================================================

fn encode_extelem(w: &mut Writer<'_>, s: &ExtElemStream, v: i32) -> Result<(), SprError> {
    put_header(w, &s.header)?;
    w.i32(s.list_field1);
    check_count(w, "ExtElem count", s.count, s.elements.len())?;
    w.count16(s.count);
    for rec in &s.elements {
        encode_cext_el_obj(w, rec, v)?;
    }
    Ok(())
}

/// `CExtElObj`.
fn encode_cext_el_obj(w: &mut Writer<'_>, e: &CExtElObj, v: i32) -> Result<(), SprError> {
    w.record_frame("CExtElObj")?;
    put_header(w, &e.header)?;
    if v < 223 {
        let x = gate(w, "CExtElObj legacy i32", v, e.unknown_legacy_i32, "absent")?;
        w.i32(x);
    }
    w.st(&e.id)?;
    w.f64(e.unknown_d1);
    w.f64(e.unknown_d2);
    w.f64(e.unknown_d3);
    w.f64(e.unknown_d4);
    w.i32(e.unknown_obj_0xa4);
    w.i32(e.unknown_obj_0xa0);
    w.f64(e.unknown_d5);
    w.f64(e.unknown_d6);
    w.f64(e.unknown_d7);
    if v < 103 {
        match e.unknown_0x60 {
            IntOrDouble::Int(x) => w.i32(x),
            IntOrDouble::Double(_) => {
                return Err(SprError::FieldGate {
                    stream: w.stream().to_string(),
                    field: "CExtElObj +0x60",
                    version: v,
                    detail: "stored as int32 below 103",
                })
            }
        }
    } else {
        match e.unknown_0x60 {
            IntOrDouble::Double(x) => w.f64(x),
            IntOrDouble::Int(_) => {
                return Err(SprError::FieldGate {
                    stream: w.stream().to_string(),
                    field: "CExtElObj +0x60",
                    version: v,
                    detail: "stored as double from 103 on",
                })
            }
        }
        let label = gate(w, "CExtElObj +0xb0 label", v, e.label.as_ref(), "absent")?;
        w.st(label)?;
    }
    Ok(())
}

// ==========================================================================
// the five pipe lists: CRohrList + CRohrObj + CSubRohr
// ==========================================================================

fn encode_pipe_list(w: &mut Writer<'_>, s: &PipeListStream, v: i32) -> Result<(), SprError> {
    put_header(w, &s.header)?;
    w.i32(s.list_field1);
    w.i32(s.list_field2);
    check_count(w, "pipe list count", s.count, s.pipes.len())?;
    w.count16(s.count);
    for p in &s.pipes {
        encode_crohr_obj(w, p, v)?;
    }
    Ok(())
}

/// `CRohrObj` + nested `CSubRohr` list.
fn encode_crohr_obj(w: &mut Writer<'_>, p: &CRohrObj, v: i32) -> Result<(), SprError> {
    w.record_frame("CRohrObj")?;
    put_header(w, &p.header)?;
    w.i32(p.unknown_obj_0x78);
    w.i32(p.number_zero_based);
    w.i32(p.role_code);
    w.f64(p.c_wert);
    w.st(&p.element_name)?;
    w.st(&p.role_letter)?;
    w.st(&p.element_name_copy)?;
    if v > 101 {
        let x = gate(w, "CRohrObj +0x58", v, p.unknown_obj_0x58, "absent")?;
        w.i32(x);
    }
    put_ref(w, &p.ref_from)?;
    put_ref(w, &p.ref_to)?;
    check_count(w, "CRohrObj subList.count", p.sub_count, p.sub_pipes.len())?;
    w.count16(p.sub_count);
    for seg in &p.sub_pipes {
        encode_csub_rohr(w, seg, v)?;
    }
    Ok(())
}

/// `CSubRohr` — no object header. Five doubles are written in the reader's
/// order: design value, length, total length, height, spare double.
fn encode_csub_rohr(w: &mut Writer<'_>, s: &CSubRohr, v: i32) -> Result<(), SprError> {
    w.record_frame("CSubRohr")?;
    w.i32(s.segment_index);
    w.f64(s.c_wert);
    w.i32(s.unknown_obj_0x18);
    w.i32(s.dn);
    w.i32(s.section_group_id);
    w.f64(s.unknown_design_value_0x28);
    w.f64(s.length_m);
    w.f64(s.total_length_m);
    w.f64(s.height_m);
    w.f64(s.unknown_double_0x48);
    w.i32(s.unknown_obj_0x50);
    w.i32(s.elbow_count);
    w.i32(s.tee_count);
    w.i32(s.unknown_fitting_0x5c);
    w.i32(s.gate_valve_count);
    w.i32(s.check_valve_count);
    w.i32(s.valve_count);
    w.i32(s.unknown_flag_0x8c);
    if v > 102 {
        let label = gate(
            w,
            "CSubRohr +0x90",
            v,
            s.unknown_label_0x90.as_ref(),
            "absent",
        )?;
        w.st(label)?;
    }
    put_ref(w, &s.ref_from)?;
    put_ref(w, &s.ref_to)?;
    Ok(())
}

// ==========================================================================
// DRUCKSEITEN/Kennungen: COutFlagsArray
// ==========================================================================

/// `COutFlagsArray` — no object header: `count` strings, then `count` WORD
/// flags (the model holds no separate count fields, so both come from the
/// vectors).
fn encode_kennungen(w: &mut Writer<'_>, s: &COutFlagsArray) -> Result<(), SprError> {
    let n = u32::try_from(s.strings.len()).map_err(|_| SprError::ModelShape {
        stream: w.stream().to_string(),
        what: "Kennungen string count",
        detail: "more than u32::MAX strings",
    })?;
    w.count16(n);
    for string in &s.strings {
        w.st(string)?;
    }
    let m = u32::try_from(s.flags.len()).map_err(|_| SprError::ModelShape {
        stream: w.stream().to_string(),
        what: "Kennungen flag count",
        detail: "more than u32::MAX flags",
    })?;
    w.count16(m);
    for &flag in &s.flags {
        w.u16(flag);
    }
    Ok(())
}

// ==========================================================================
// DRUCKSEITEN/Druckseiten
// ==========================================================================

fn encode_druckseiten(w: &mut Writer<'_>, s: &DruckseitenStream) -> Result<(), SprError> {
    put_header(w, &s.header)?;
    check_count(w, "Druckseiten count", s.count, s.pages.len())?;
    w.count16(s.count);
    for page in &s.pages {
        put_header(w, page)?;
    }
    Ok(())
}

// ==========================================================================
// ERGEBNISSE/Berechnung: CSprinkCalc
// ==========================================================================

/// `CSprinkCalc` — no object header, then the record-group header and
/// `last_index + 1` rows.
fn encode_berechnung(w: &mut Writer<'_>, s: &CSprinkCalc, v: i32) -> Result<(), SprError> {
    if v < 200 {
        return Err(SprError::LegacyPathUnsupported {
            stream: w.stream().to_string(),
            version: v,
            what: "Berechnung",
        });
    }
    w.i32(s.unknown_obj_0x1e0);
    w.f64(s.unknown_double_0x1e8);
    w.f64(s.unknown_double_0x1f0);
    let nblk = if v > 503 { 7 } else { 4 };
    check_len(w, "Berechnung blkA", s.unknown_blk_a.len(), nblk)?;
    check_len(w, "Berechnung blkB", s.unknown_blk_b.len(), nblk)?;
    for &x in &s.unknown_blk_a {
        w.i32(x);
    }
    for &x in &s.unknown_blk_b {
        w.i32(x);
    }
    w.i32(s.unknown_obj_0x4d8);
    if v >= 418 {
        let a = gate(
            w,
            "Berechnung +0x4b4",
            v,
            s.unknown_label_0x4b4.as_ref(),
            "absent",
        )?;
        let b = gate(
            w,
            "Berechnung +0x4d4",
            v,
            s.unknown_label_0x4d4.as_ref(),
            "absent",
        )?;
        w.st(a)?;
        w.st(b)?;
    }
    w.f64(s.unknown_double_0x8c0);
    w.i32(s.unknown_count1_0x41c);

    encode_berechnung_group(w, &s.group, v)?;

    // The row count is the stored 0-based last index + 1 (0 rows for a
    // stored -1 — the decoder itself refuses negative values, so a decoded
    // model always matches).
    let expected_rows = usize::try_from(s.group.last_index)
        .ok()
        .and_then(|n| n.checked_add(1))
        .unwrap_or(0);
    if s.rows.len() != expected_rows {
        return Err(SprError::CountMismatch {
            stream: w.stream().to_string(),
            what: "Berechnung rows (last_index + 1)",
            field: u32::try_from(expected_rows).unwrap_or(u32::MAX),
            actual: s.rows.len(),
        });
    }
    for row in &s.rows {
        encode_berechnung_row(w, row, v)?;
    }
    Ok(())
}

fn encode_berechnung_group(
    w: &mut Writer<'_>,
    g: &BerechnungGroup,
    v: i32,
) -> Result<(), SprError> {
    w.f64(g.unknown_d_0x1a8);
    w.f64(g.unknown_d_0x1b0);
    w.f64(g.unknown_d_0x1b8);
    if v > 215 {
        let a = gate(w, "Berechnung group +0x1c0", v, g.unknown_d_0x1c0, "absent")?;
        let b = gate(w, "Berechnung group +0x1c8", v, g.unknown_d_0x1c8, "absent")?;
        w.f64(a);
        w.f64(b);
    }
    w.f64(g.unknown_d_0x890);
    w.f64(g.unknown_d_0x898);
    w.f64(g.unknown_d_0x8a0);
    w.f64(g.unknown_d_0x8a8);
    w.i32(g.unknown_i_0x1d0);
    w.i32(g.last_index);
    Ok(())
}

fn encode_berechnung_row(w: &mut Writer<'_>, row: &BerechnungRow, v: i32) -> Result<(), SprError> {
    w.st(&row.s1)?;
    w.st(&row.s2)?;
    if v > 102 {
        let s3 = gate(w, "Berechnung row s3", v, row.s3.as_ref(), "absent")?;
        w.st(s3)?;
    }
    w.i32(row.unknown_obj_0x268);
    w.f64(row.design_value);
    w.i32(row.node_i2);
    w.i32(row.node_i3);
    w.i32(row.node_i4);
    w.i32(row.node_i5);
    w.f64(row.unknown_result_d2);
    w.f64(row.unknown_obj_0x58c);
    w.i32(row.dn);
    w.f64(row.length_m);
    w.f64(row.total_length_m);
    w.f64(row.unknown_result_d5);
    w.f64(row.unknown_result_d6);
    w.f64(row.unknown_result_d7);
    w.f64(row.unknown_result_d8);
    w.f64(row.unknown_result_d9);
    w.f64(row.unknown_result_d10);
    if v > 214 {
        let c = gate(w, "Berechnung row c_wert", v, row.c_wert, "absent")?;
        w.f64(c);
    }
    Ok(())
}
