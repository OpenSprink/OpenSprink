//! Tests for the `.SPR` decoder: unit tests on synthetic byte buffers built
//! here (MFC archive framing, `FFFF`/`0x8000|idx` class tags, version gates
//! 213/224/418/425/523, error paths).
//!
//! Input files are only ever *read*, never copied into the repo.

use std::io::Cursor;
use std::path::PathBuf;

use serde_json::Value;

use super::decode::decode_stream;
use super::model::{IntOrDouble, StreamKind};
use super::reader::{Reader, StreamLog};
use super::{decode_report_json, SprFile};

// ==========================================================================
// synthetic byte builders
// ==========================================================================

fn put_u16(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn put_i32(b: &mut Vec<u8>, v: i32) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn put_u32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn put_f64(b: &mut Vec<u8>, v: f64) {
    b.extend_from_slice(&v.to_le_bytes());
}
/// MFC archive string `[BYTE len][cp1252 chars]`.
fn put_str(b: &mut Vec<u8>, s: &str) {
    let (cow, _, _) = encoding_rs::WINDOWS_1252.encode(s);
    assert!(cow.len() <= 255, "synthetic string too long");
    b.push(cow.len() as u8);
    b.extend_from_slice(&cow);
}
/// Object header. `words` must have exactly `1 + (hdr>6) + (hdr>7)`
/// entries — the reader gates on `hdr`.
fn obj_header(b: &mut Vec<u8>, hdr: u16, title: &str, words: &[u16]) {
    let expected = 1 + usize::from(hdr > 6) + usize::from(hdr > 7);
    assert_eq!(
        words.len(),
        expected,
        "hdr/words mismatch in synthetic header"
    );
    put_u16(b, hdr);
    put_str(b, title);
    for w in words {
        put_u16(b, *w);
    }
}
/// `FFFF 0000 nameLen className` record frame.
fn frame_new(b: &mut Vec<u8>, class: &str) {
    put_u16(b, 0xFFFF);
    put_u16(b, 0);
    put_u16(b, class.len() as u16);
    b.extend_from_slice(class.as_bytes());
}
/// `0x8000|idx` record frame.
fn frame_idx(b: &mut Vec<u8>, idx: u16) {
    put_u16(b, 0x8000 | idx);
}

/// `CSpriObj` payload for file version `v`.
fn spri_obj_payload(v: i32) -> Vec<u8> {
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Typ", &[0, 0, 0]);
    if v < 223 {
        put_i32(&mut b, 42);
    }
    put_str(&mut b, "S1");
    put_f64(&mut b, 1.0);
    if v > 213 {
        put_f64(&mut b, 2.0);
    }
    put_f64(&mut b, 3.0);
    put_f64(&mut b, 4.0);
    for i in 0..6 {
        put_i32(&mut b, i); // +0x88..+0xa0
    }
    put_f64(&mut b, 10.0); // +0xa8 design area m²
    put_f64(&mut b, 9.0); // +0xac density mm/min
    put_f64(&mut b, -90.0); // +0xb0 −(area·density)
    if v < 103 {
        put_i32(&mut b, 80);
    } else {
        put_f64(&mut b, 80.0);
    }
    put_i32(&mut b, 7); // +0xd8
    if v > 102 {
        put_str(&mut b, "label");
        put_f64(&mut b, 0.5);
    }
    if v > 221 {
        put_f64(&mut b, 16.0);
        put_f64(&mut b, 120.0);
    }
    b
}

/// Whole `Sprinkler` stream: header + i32 f1 + u16 count + `records` framed
/// as given. Repeats use the index of the most recent `FFFF` intro (first
/// class → idx 1 + idx 2 back-fill, next new class → idx 3).
fn build_sprinkler(frames: &[(bool, Vec<u8>)]) -> Vec<u8> {
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Sprinkler-Liste", &[0, 0, 0]);
    put_i32(&mut b, frames.len() as i32);
    put_u16(&mut b, frames.len() as u16);
    let mut classmap_len = 0usize;
    let mut last_idx = 0u16;
    for (is_new, payload) in frames {
        if *is_new {
            frame_new(&mut b, "CSpriObj");
            // idx = len(classmap) + 1; the first class additionally
            // back-fills idx 2.
            let idx = classmap_len + 1;
            classmap_len = if idx == 1 { 2 } else { idx };
            last_idx = idx as u16;
        } else {
            assert!(last_idx != 0, "idx frame before any FFFF frame");
            frame_idx(&mut b, last_idx);
        }
        b.extend_from_slice(payload);
    }
    b
}

/// `CSubRohr` payload for file version `v`.
fn csub_payload(v: i32, seg_index: i32, dn: i32, len_m: f64) -> Vec<u8> {
    let mut b = Vec::new();
    put_i32(&mut b, seg_index); // +0xc
    put_f64(&mut b, 120.0); // +0x10 C-Wert
    put_i32(&mut b, 2); // +0x18
    put_i32(&mut b, dn); // +0x1c
    put_i32(&mut b, 0); // +0x20
    put_f64(&mut b, 43.7); // +0x28 design value
    put_f64(&mut b, len_m); // +0x30 length m
    put_f64(&mut b, len_m * 1.1); // +0x40 total length m
    put_f64(&mut b, 0.5); // +0x38 height m
    put_f64(&mut b, 0.0); // +0x48
    put_i32(&mut b, 0); // +0x50
    put_i32(&mut b, 1); // +0x54 elbows
    put_i32(&mut b, 0); // +0x58 tees
    put_i32(&mut b, 0); // +0x5c
    put_i32(&mut b, 0); // +0x60
    put_i32(&mut b, 0); // +0x64
    put_i32(&mut b, 0); // +0x68
    put_i32(&mut b, 1); // +0x8c flag
    if v > 102 {
        put_str(&mut b, " ");
    }
    put_str(&mut b, "V1");
    put_i32(&mut b, 0);
    put_i32(&mut b, 4); // segFrom {name,i1,i2}
    put_str(&mut b, "S1");
    put_i32(&mut b, 0);
    put_i32(&mut b, 1); // segTo
    b
}

/// `CRohrObj` payload whose nested sub-pipes are framed as given
/// (`(is_new, payload)`; `is_new == false` → `0x8003`).
fn crohr_payload(v: i32, name: &str, index: i32, subs: &[(bool, Vec<u8>)]) -> Vec<u8> {
    let mut b = Vec::new();
    obj_header(&mut b, 8, name, &[0, 0, 0]);
    put_i32(&mut b, 0); // +0x78
    put_i32(&mut b, index); // +0x54
    put_i32(&mut b, 2); // +0x68 role code R
    put_f64(&mut b, 120.0); // +0x60 C-Wert
    put_str(&mut b, name); // +0x50
    put_str(&mut b, "R"); // +0x4c
    put_str(&mut b, name); // +0x74
    if v > 101 {
        put_i32(&mut b, 1); // +0x58
    }
    put_str(&mut b, "E0");
    put_i32(&mut b, -1);
    put_i32(&mut b, 7); // refFrom
    put_str(&mut b, "Z1");
    put_i32(&mut b, 0);
    put_i32(&mut b, 6); // refTo
    put_u16(&mut b, subs.len() as u16);
    for (is_new, payload) in subs {
        if *is_new {
            frame_new(&mut b, "CSubRohr");
        } else {
            frame_idx(&mut b, 3);
        }
        b.extend_from_slice(payload);
    }
    b
}

/// Whole `Strangrohre` pipe-list stream: 2 pipes, 4 segments, exercising
/// `FFFF` + `0x8001` + `0x8003` frames (idx 2 back-fill).
fn build_strangrohre(v: i32) -> Vec<u8> {
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Strangrohre", &[0, 0, 0]);
    put_i32(&mut b, 4); // f1
    put_i32(&mut b, 2); // f2
    put_u16(&mut b, 2); // count
    frame_new(&mut b, "CRohrObj");
    b.extend(crohr_payload(
        v,
        "R1",
        0,
        &[
            (true, csub_payload(v, 0, 50, 1.5)),
            (false, csub_payload(v, 1, 50, 2.5)),
        ],
    ));
    frame_idx(&mut b, 1);
    b.extend(crohr_payload(
        v,
        "R2",
        1,
        &[(false, csub_payload(v, 0, 65, 3.5))],
    ));
    b
}

/// Whole `Schutz` stream with `count` and `rows` records.
fn build_schutz(count: i32, rows: i32) -> Vec<u8> {
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Decken-/Regalschutz", &[0, 0, 0]);
    put_i32(&mut b, count);
    for i in 0..rows {
        put_f64(&mut b, f64::from(i)); // +0x48 storage height m
        put_f64(&mut b, 10.0); // +0x70 density mm/min
        put_f64(&mut b, 260.0); // +0x98 design area m²
        put_f64(&mut b, 9.0); // +0xc0 max. protection m²
        put_i32(&mut b, 36); // +0xe8 sprinklers
        put_i32(&mut b, 0); // +0xfc additional
        put_i32(&mut b, 0); // +0x110 hydrants
        put_i32(&mut b, 1); // +0x124 floors
        put_f64(&mut b, 3.0); // +0x138 spacing m
    }
    b
}

/// Whole `Kennungen` stream (2 names + 2 flags).
fn build_kennungen() -> Vec<u8> {
    let mut b = Vec::new();
    put_u16(&mut b, 2);
    put_str(&mut b, "Ausgabe-Protokolle:");
    put_str(&mut b, "Pumpenkennlinie Grafik");
    put_u16(&mut b, 2);
    put_u16(&mut b, 2);
    put_u16(&mut b, 0);
    b
}

/// Whole `Berechnung` stream for file version `v` (1 record).
fn build_berechnung(v: i32) -> Vec<u8> {
    let mut b = Vec::new();
    put_i32(&mut b, 356); // +0x1e0
    put_f64(&mut b, 0.5); // +0x1e8
    put_f64(&mut b, 20.45); // +0x1f0
    let nblk = if v > 503 { 7 } else { 4 };
    for i in 0..nblk {
        put_i32(&mut b, i); // blkA @+0x498
    }
    for i in 0..nblk {
        put_i32(&mut b, i * 10); // blkB @+0x4b8
    }
    put_i32(&mut b, 356); // +0x4d8
    if v >= 418 {
        put_str(&mut b, "");
        put_str(&mut b, " R 61- S6"); // +0x4b4, +0x4d4
    }
    put_f64(&mut b, 0.5); // +0x8c0
    put_i32(&mut b, 395); // +0x41c
    put_f64(&mut b, 1.0); // grp +0x1a8
    put_f64(&mut b, 2.0); // +0x1b0
    put_f64(&mut b, 3.0); // +0x1b8
    if v > 215 {
        put_f64(&mut b, 4.0); // grp +0x1c0
        put_f64(&mut b, 5.0); // +0x1c8
    }
    put_f64(&mut b, 6.0); // +0x890
    put_f64(&mut b, 7.0); // +0x898
    put_f64(&mut b, 8.0); // +0x8a0
    put_f64(&mut b, 9.0); // +0x8a8
    put_i32(&mut b, 0); // grp +0x1d0
    put_i32(&mut b, 0); // +0x4e0 = last index → 1 row
                        // one record
    put_str(&mut b, "R 1- 1");
    put_str(&mut b, "");
    if v > 102 {
        put_str(&mut b, " ");
    }
    put_i32(&mut b, 1); // +0x268
    put_f64(&mut b, 43.7); // +0x2b8 design value
    put_i32(&mut b, 10); // +0x53c
    put_i32(&mut b, 11); // +0x550
    put_i32(&mut b, 12); // +0x22c
    put_i32(&mut b, 13); // +0x240
    put_f64(&mut b, 1.5); // +0x578
    put_f64(&mut b, 2.5); // +0x58c
    put_i32(&mut b, 50); // +0x36c DN
    put_f64(&mut b, 1.5); // +0x2cc length m
    put_f64(&mut b, 1.6); // +0x2e0 total length m
    put_f64(&mut b, 3.1); // +0x564
    put_f64(&mut b, 3.2); // +0x5c8
    put_f64(&mut b, 3.3); // +0x5b4
    put_f64(&mut b, 3.4); // +0x5dc
    put_f64(&mut b, 3.5); // +0x654
    put_f64(&mut b, 3.6); // +0x668
    if v > 214 {
        put_f64(&mut b, 120.0); // +0x344 C-Wert
    }
    b
}

/// Whole `Stempelfeld` stream for file version `v`.
fn build_stempelfeld(v: i32) -> Vec<u8> {
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Arbeitsweise", &[0, 0, 0]);
    put_i32(&mut b, 0); // +0x48
    if v < 202 {
        put_i32(&mut b, 99); // legacy dummy
    }
    put_i32(&mut b, 1); // +0x50
    put_i32(&mut b, 2); // +0xc0
    put_f64(&mut b, 10.0); // +0x58 print scale?
    put_i32(&mut b, 0); // +0xc4
    put_i32(&mut b, 0); // +0xc8
    put_i32(&mut b, 0); // +0xcc
    put_f64(&mut b, 0.0); // +0xd0
    put_f64(&mut b, 0.0); // +0xd8
    put_i32(&mut b, 0); // +0xe0
    let nblk = if v > 503 { 7 } else { 4 };
    for i in 0..nblk {
        put_i32(&mut b, i); // blk1 @+0x60
    }
    for i in 0..nblk {
        put_i32(&mut b, i); // blk2 @+0xa0
    }
    b
}

/// Whole `Projektdaten` stream for file version `v` (all gates taken
/// according to `v`).
fn build_projektdaten(v: i32) -> Vec<u8> {
    let mut b = Vec::new();
    obj_header(&mut b, 8, "---", &[0, 0, 0]); // stream header
    obj_header(&mut b, 8, "Projektdaten", &[0, 0, 0]); // CProjDat header
    put_str(&mut b, "P-2401"); // s01 project no.
    for _ in 0..9 {
        put_str(&mut b, ""); // s02..s10
    }
    put_str(&mut b, "120"); // s11 C-Wert
    put_str(&mut b, "2448/2458"); // s12 pipe DIN
    put_str(&mut b, ""); // s13 hydrant water
    put_i32(&mut b, 0); // +0x98
    put_i32(&mut b, 0); // +0x9c
    put_i32(&mut b, 32); // +0xb0
    put_str(&mut b, ""); // s14
    put_str(&mut b, ""); // s15
    if v > 101 {
        put_i32(&mut b, 40);
    }
    if v > 102 {
        put_i32(&mut b, 1);
        put_i32(&mut b, 1);
    }
    if v > 103 {
        put_f64(&mut b, 0.0);
    }
    if v > 104 {
        put_i32(&mut b, 1);
    }
    if v > 205 {
        put_str(&mut b, "Example GmbH");
        put_str(&mut b, "Example Street 12");
        put_str(&mut b, "00000 Example");
    }
    if v >= 412 {
        put_i32(&mut b, 0);
        put_i32(&mut b, 0);
    } else if v >= 300 {
        put_i32(&mut b, 0);
    }
    if v > 413 {
        // CGittMax block, 66 B
        put_u16(&mut b, 1);
        for d in [12000.0, 10.0, 0.0, 0.0, 500.0, 1.0] {
            put_f64(&mut b, d);
        }
        put_i32(&mut b, 0);
        put_i32(&mut b, 1); // floors
        put_u16(&mut b, 1);
        put_u16(&mut b, 0);
        put_u16(&mut b, 0);
        b.push(0);
        b.push(0);
    }
    if v > 105 {
        put_i32(&mut b, 1);
        put_i32(&mut b, 2); // 2 rows
        for i in 0..2 {
            put_i32(&mut b, 40 + i);
            put_f64(&mut b, 1408.12);
            if v > 207 {
                put_f64(&mut b, 3.0);
            }
            if v > 214 {
                put_f64(&mut b, 4.0);
                put_f64(&mut b, 5.0);
            }
        }
    }
    if v > 299 {
        put_i32(&mut b, 0);
    }
    b
}

fn has_field(log: &StreamLog, name: &str) -> bool {
    log.fields.iter().any(|f| f.name == name)
}

/// Test helper: every `decode()` run captures the field log, so unwrap it
/// (tests are exempt from the no-unwrap rule).
fn lg(log: &Option<StreamLog>) -> &StreamLog {
    log.as_ref().expect("test decodes with field_log: true")
}

fn decode_opts(
    name: &str,
    data: &[u8],
    v: i32,
    options: super::ReadOptions,
) -> Result<StreamKind, super::SprError> {
    // Dispatch is on the LAST path component.
    let stream_name = name.rsplit('/').next().unwrap_or(name);
    decode_stream(
        &format!("PROJEKTE/PROJEKT 1/{name}"),
        data,
        v,
        stream_name,
        options,
    )
}

/// Decodes a synthetic stream **with** the field log (most unit tests
/// assert on it).
fn decode(name: &str, data: &[u8], v: i32) -> Result<StreamKind, super::SprError> {
    decode_opts(name, data, v, super::ReadOptions::with_field_log())
}

// ==========================================================================
// 1. synthetic unit tests
// ==========================================================================

/// Version gates of `CSpriObj`: 213 (legacy i32, no d2, no v>221 doubles),
/// 224 (no i32, d2 + v>221 present), 418/425/523 (modern layout).
#[test]
fn cspriobj_version_gates() {
    for (v, legacy, d2, extra221) in [
        (213, true, false, false),
        (224, false, true, true),
        (418, false, true, true),
        (425, false, true, true),
        (523, false, true, true),
    ] {
        let frames = vec![(true, spri_obj_payload(v))];
        let buf = build_sprinkler(&frames);
        let kind = decode("SPRINKLER/Sprinkler", &buf, v).unwrap_or_else(|e| panic!("v={v}: {e}"));
        let StreamKind::Sprinkler(s) = &kind else {
            panic!("v={v}: wrong kind");
        };
        assert_eq!(s.count, 1);
        let t = &s.records[0];
        assert_eq!(t.unknown_legacy_i32.is_some(), legacy, "v={v} legacy i32");
        assert_eq!(t.unknown_d2.is_some(), d2, "v={v} d2 gate v>213");
        assert_eq!(
            t.unknown_extra_d1.is_some(),
            extra221,
            "v={v} v>221 doubles"
        );
        assert_eq!(t.label.is_some(), v > 102, "v={v} label gate v>102");
        assert!(
            matches!(t.k_factor, IntOrDouble::Double(x) if x == 80.0),
            "v={v}: K-Faktor should be the v>=103 double"
        );
        assert_eq!(has_field(lg(&s.log), "i(v<223)"), legacy);
        assert_eq!(has_field(lg(&s.log), "d2(v>213)"), d2);
        assert_eq!(has_field(lg(&s.log), "d1(v>221)"), extra221);
        assert_eq!(has_field(lg(&s.log), "i(v<103,obj+0xd0)"), v < 103);
        // exact consumption
        assert_eq!(lg(&s.log).end_offset, buf.len(), "v={v} endOffset");
    }
}

/// Record framing: `FFFF` intro, `0x8001` repeat, a second `FFFF` intro of
/// the same class (registering idx 3) and `0x8003` — the class-map rules
/// (idx 1+2 back-fill, +2 per class).
#[test]
fn record_framing_and_class_map() {
    let buf = build_sprinkler(&[
        (true, spri_obj_payload(425)),
        (false, spri_obj_payload(425)),
        (true, spri_obj_payload(425)),
        (false, spri_obj_payload(425)),
    ]);
    let StreamKind::Sprinkler(s) = decode("SPRINKLER/Sprinkler", &buf, 425).expect("decode") else {
        panic!("wrong kind");
    };
    assert_eq!(s.records.len(), 4);
    let idx_entries = lg(&s.log)
        .fields
        .iter()
        .filter(|f| f.name == "rec.classIdx")
        .count();
    assert_eq!(idx_entries, 2, "two 0x8000|idx frames");
    // resolve check: classIdx value is the class name, type carries the idx
    let class_idx: Vec<_> = lg(&s.log)
        .fields
        .iter()
        .filter(|f| f.name == "rec.classIdx")
        .collect();
    assert_eq!(class_idx[0].typ, "uint16(idx=1)");
    assert_eq!(class_idx[1].typ, "uint16(idx=3)");
    assert_eq!(class_idx[0].value, Value::String("CSpriObj".into()));
}

/// Object header word gating: `hdr=7` reads 2 WORDs, `hdr=8` reads 3.
#[test]
fn object_header_word_gating() {
    let build = |hdr: u16, words: &[u16]| {
        let mut b = Vec::new();
        obj_header(&mut b, hdr, "Sprinkler-Liste", words);
        put_i32(&mut b, 0);
        put_u16(&mut b, 0);
        b
    };
    let StreamKind::Sprinkler(s7) =
        decode("SPRINKLER/Sprinkler", &build(7, &[0, 0]), 425).expect("hdr7")
    else {
        panic!();
    };
    assert_eq!(s7.header.words.len(), 2);
    let StreamKind::Sprinkler(s8) =
        decode("SPRINKLER/Sprinkler", &build(8, &[0, 0, 0]), 425).expect("hdr8")
    else {
        panic!();
    };
    assert_eq!(s8.header.words.len(), 3);
    assert_eq!(s8.header.hdr, 8);
    assert_eq!(s8.header.title, "Sprinkler-Liste");
}

/// Pipe list end-to-end: 2 pipes / 3 segments, nested `CSubRohr` frames
/// (`0x8003`), refs, C-Wert, and the `_ctx` reconstruction of the report.
#[test]
fn pipe_list_and_nested_subpipes() {
    let v = 425;
    let buf = build_strangrohre(v);
    let kind = decode("STRANGROHRE/Strangrohre", &buf, v).expect("decode");
    let StreamKind::PipeList(list) = &kind else {
        panic!("wrong kind");
    };
    assert_eq!(list.count, 2);
    assert_eq!(list.list_field1, 4);
    assert_eq!(list.list_field2, 2);
    assert_eq!(list.pipes.len(), 2);
    let p0 = &list.pipes[0];
    assert_eq!(p0.element_name, "R1");
    assert_eq!(p0.role_letter, "R");
    assert_eq!(p0.role_code, 2);
    assert_eq!(p0.c_wert, 120.0);
    assert_eq!(p0.sub_count, 2);
    assert_eq!(p0.sub_pipes.len(), 2);
    assert_eq!(p0.sub_pipes[0].segment_index, 0);
    assert_eq!(p0.sub_pipes[1].segment_index, 1);
    assert_eq!(p0.sub_pipes[0].dn, 50);
    assert_eq!(p0.sub_pipes[0].length_m, 1.5);
    assert_eq!(p0.sub_pipes[0].total_length_m, 1.5f64 * 1.1);
    assert_eq!(p0.sub_pipes[0].elbow_count, 1);
    assert_eq!(p0.sub_pipes[0].unknown_label_0x90.as_deref(), Some(" "));
    assert_eq!(p0.ref_from.element_name, "E0");
    assert_eq!(p0.ref_from.role_code, 7);
    assert_eq!(list.pipes[1].sub_pipes.len(), 1);
    assert_eq!(list.pipes[1].sub_pipes[0].dn, 65);
    assert_eq!(lg(&list.log).end_offset, buf.len());

    // report `_ctx.pipes` reconstruction
    let doc = {
        let file = SprFile {
            root_contents: None,
            projects: vec![super::model::SprProject {
                name: "PROJEKT 1".into(),
                file_version: v,
                streams: vec![super::model::ProjectStream {
                    path: "PROJEKTE/PROJEKT 1/STRANGROHRE/Strangrohre".into(),
                    kind,
                }],
            }],
        };
        decode_report_json(&file, "/synthetic/test.SPR").expect("report")
    };
    let pipes = &doc["projects"][0]["streams"]["PROJEKTE/PROJEKT 1/STRANGROHRE/Strangrohre"]
        ["_ctx"]["pipes"];
    assert_eq!(pipes.as_array().expect("pipes array").len(), 2);
    assert_eq!(pipes[0]["title"], Value::String("R1".into()));
    assert_eq!(pipes[0]["i78"], Value::from(0));
    assert_eq!(pipes[0]["index"], Value::from(0));
    assert_eq!(pipes[0]["subCount"], Value::from(2));
    assert_eq!(pipes[0]["subPipes"][1]["dn"], Value::from(50));
    assert_eq!(pipes[0]["subPipes"][1]["ints"]["0x54"], Value::from(1));
    assert_eq!(
        pipes[0]["subPipes"][0]["refTo"]["name"],
        Value::String("S1".into())
    );
    assert_eq!(doc["network"]["pipes"], Value::from(2));
    assert_eq!(doc["network"]["subPipes"], Value::from(3));
    assert_eq!(doc["network"]["pipesByRole"]["Strangrohre"], Value::from(2));
    assert_eq!(doc["network"]["sprinklerRefs"], Value::from(1));
}

/// `Projektdaten` version gates 213/224/418/425/523: CGittMax (v>413),
/// tail row doubles (v>207/v>214), trailing i32 (v>299), the ≥412 pair,
/// the >205 address strings — asserted on both typed fields and the field
/// log.
#[test]
fn projektdaten_version_gates() {
    for (v, gittmax, d34, tail_i32, i54, iac) in [
        (213, false, false, false, false, false),
        (224, false, true, false, false, false),
        (418, true, true, true, true, true),
        (425, true, true, true, true, true),
        (523, true, true, true, true, true),
    ] {
        let buf = build_projektdaten(v);
        let kind = decode("Projektdaten", &buf, v).unwrap_or_else(|e| panic!("v={v}: {e}"));
        let StreamKind::Projektdaten(s) = &kind else {
            panic!("wrong kind");
        };
        assert_eq!(s.proj.project_number, "P-2401", "v={v}");
        assert_eq!(s.proj.c_wert_text, "120", "v={v}");
        assert_eq!(
            s.proj.operator_street_dup.as_deref(),
            Some("Example Street 12"),
            "v={v}: cp1252 roundtrip"
        );
        assert_eq!(s.gittmax.is_some(), gittmax, "v={v} CGittMax v>413");
        if let Some(g) = &s.gittmax {
            assert_eq!(g.min_water_density_mm_per_min, 10.0, "v={v}");
            assert_eq!(g.floors, 1, "v={v}");
        }
        let tail = s.tail.as_ref().expect("tail present for all test versions");
        assert_eq!(tail.rows.len(), 2, "v={v}");
        assert_eq!(
            tail.rows[0].unknown_d2.is_some(),
            v > 207,
            "v={v} row d2 v>207"
        );
        assert_eq!(
            tail.rows[0].unknown_d3.is_some(),
            d34,
            "v={v} row d3/d4 v>214"
        );
        assert_eq!(tail.unknown_obj_0x17a0.is_some(), tail_i32, "v={v} v>299");
        assert_eq!(s.proj.unknown_obj_0x54.is_some(), i54, "v={v} ≥412");
        assert_eq!(s.proj.unknown_obj_0xac.is_some(), iac, "v={v} ≥300");
        assert_eq!(has_field(lg(&s.log), "gittmax.u16(obj+0x4)"), gittmax);
        assert_eq!(has_field(lg(&s.log), "i(obj+0xa8)"), v > 101);
        assert_eq!(has_field(lg(&s.log), "s16(obj+0x48)"), v > 205);
        assert_eq!(lg(&s.log).end_offset, buf.len(), "v={v} exact consumption");
    }
}

/// `Berechnung` version gates: 213 (7 group doubles, no d11, no header
/// strings), 224 (+d11), 418 (+header strings), 523 (7-int blocks).
#[test]
fn berechnung_version_gates() {
    for (v, grp15, d11, hdr418, blk7) in [
        (213, false, false, false, false),
        (224, true, true, false, false),
        (418, true, true, true, false),
        (425, true, true, true, false),
        (523, true, true, true, true),
    ] {
        let buf = build_berechnung(v);
        let kind =
            decode("ERGEBNISSE/Berechnung", &buf, v).unwrap_or_else(|e| panic!("v={v}: {e}"));
        let StreamKind::Berechnung(s) = &kind else {
            panic!("wrong kind");
        };
        assert_eq!(s.rows.len(), 1, "v={v}: +0x4e0 last index 0 → 1 row");
        assert_eq!(s.rows[0].dn, 50, "v={v}");
        assert_eq!(s.rows[0].length_m, 1.5, "v={v}");
        assert_eq!(s.rows[0].s1, "R 1- 1", "v={v}");
        assert_eq!(s.rows[0].c_wert.is_some(), d11, "v={v} d11 v>214");
        assert_eq!(s.rows[0].s3.is_some(), v > 102, "v={v} s3 v>102");
        assert_eq!(s.group.unknown_d_0x1c0.is_some(), grp15, "v={v} v>215");
        assert_eq!(s.unknown_label_0x4b4.is_some(), hdr418, "v={v} ≥418");
        assert_eq!(s.unknown_blk_a.len(), if blk7 { 7 } else { 4 }, "v={v}");
        assert_eq!(s.unknown_blk_b.len(), if blk7 { 7 } else { 4 }, "v={v}");
        assert_eq!(has_field(lg(&s.log), "grp.d(v>215,obj+0x1c0)"), grp15);
        assert_eq!(has_field(lg(&s.log), "s(obj+0x4b4)"), hdr418);
        assert_eq!(has_field(lg(&s.log), "blkA[6](obj+0x4b0)"), blk7);
        assert_eq!(lg(&s.log).end_offset, buf.len(), "v={v} exact consumption");
    }
}

/// `Stempelfeld` gates: legacy dummy (v<202), 7-int blocks (v>503) and the
/// v<200 refusal.
#[test]
fn stempelfeld_gates() {
    for (v, dummy, blk7) in [
        (200, true, false),
        (201, true, false),
        (425, false, false),
        (523, false, true),
    ] {
        let buf = build_stempelfeld(v);
        let kind = decode("ANLAGE/Stempelfeld", &buf, v).unwrap_or_else(|e| panic!("v={v}: {e}"));
        let StreamKind::Stempelfeld(s) = &kind else {
            panic!("wrong kind");
        };
        assert_eq!(s.unknown_legacy_dummy.is_some(), dummy, "v={v} dummy");
        assert_eq!(s.unknown_blk1.len(), if blk7 { 7 } else { 4 }, "v={v}");
        assert_eq!(s.unknown_double_0x58, 10.0, "v={v}");
        assert_eq!(lg(&s.log).end_offset, buf.len(), "v={v} exact");
    }
    // v < 200 refuses (no legacy path implemented).
    let err = decode("ANLAGE/Stempelfeld", &[0u8; 4], 101).expect_err("v=101 must refuse");
    assert!(
        matches!(
            err,
            super::SprError::LegacyPathUnsupported { version: 101, .. }
        ),
        "unexpected error: {err}"
    );
    let err = decode("ERGEBNISSE/Berechnung", &[0u8; 4], 101).expect_err("berechnung v=101");
    assert!(
        matches!(
            err,
            super::SprError::LegacyPathUnsupported {
                what: "Berechnung",
                ..
            }
        ),
        "unexpected error: {err}"
    );
}

/// `Schutz` rows + out-of-range count guard; `Kennungen`; empty `ExtElem`
/// and `Druckseiten` lists; `Version` stream.
#[test]
fn misc_streams() {
    // Schutz, 2 rows
    let buf = build_schutz(2, 2);
    let StreamKind::Schutz(s) = decode("REGALSCHUTZ/Schutz", &buf, 425).expect("schutz") else {
        panic!();
    };
    assert_eq!(s.rows.len(), 2);
    assert_eq!(s.rows[0].design_area_m2, 260.0);
    assert_eq!(s.rows[0].sprinklers_in_design_area, 36);
    assert_eq!(s.rows[1].storage_height_m, 1.0);

    // count out of range
    let err = decode("REGALSCHUTZ/Schutz", &build_schutz(20_000, 0), 425).expect_err("count 20000");
    assert!(
        matches!(err, super::SprError::CountOutOfRange { .. }),
        "{err}"
    );

    // Kennungen: 2 names + 2 flags, no object header
    let buf = build_kennungen();
    let StreamKind::Kennungen(s) = decode("DRUCKSEITEN/Kennungen", &buf, 425).expect("kennungen")
    else {
        panic!();
    };
    assert_eq!(
        s.strings,
        vec!["Ausgabe-Protokolle:", "Pumpenkennlinie Grafik"]
    );
    assert_eq!(s.flags, vec![2, 0]);

    // ExtElem empty list: header + i32 + u16 0
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Externe Elemente", &[0, 0, 0]);
    put_i32(&mut b, 0);
    put_u16(&mut b, 0);
    let StreamKind::ExtElem(s) = decode("EXTELEM/ExtElem", &b, 425).expect("extelem") else {
        panic!();
    };
    assert_eq!(s.count, 0);
    assert!(s.elements.is_empty());

    // Druckseiten: header + count 0
    let mut b = Vec::new();
    obj_header(&mut b, 7, "Druckseiten", &[0, 0]);
    put_u16(&mut b, 0);
    let StreamKind::Druckseiten(s) =
        decode("DRUCKSEITEN/Druckseiten", &b, 213).expect("druckseiten")
    else {
        panic!();
    };
    assert_eq!(s.count, 0);
    assert_eq!(s.header.hdr, 7);

    // Version: i32 + string
    let mut b = Vec::new();
    put_i32(&mut b, 425);
    put_str(&mut b, "425");
    let StreamKind::Version(s) = decode("VERSION/Version", &b, 425).expect("version") else {
        panic!();
    };
    assert_eq!(s.data_version, 425);
    assert_eq!(s.version_text, "425");
}

/// Error paths: short read, unconsumed bytes, unknown stream, bad frames,
/// unknown class index, unknown record class, unexpected record position —
/// all carrying stream name + byte offset.
#[test]
fn error_paths() {
    // Unknown section name
    let err = decode("BOGUS/Bogus", &[0u8; 4], 425).expect_err("unknown");
    assert!(
        matches!(&err, super::SprError::UnknownStream { name, .. } if name == "Bogus"),
        "{err}"
    );
    assert!(err.to_string().contains("PROJEKTE/PROJEKT 1/BOGUS/Bogus"));

    // Short read: payload truncated mid-double
    let mut buf = build_sprinkler(&[(true, spri_obj_payload(425))]);
    buf.truncate(buf.len() - 3);
    let err = decode("SPRINKLER/Sprinkler", &buf, 425).expect_err("short");
    match &err {
        super::SprError::ShortRead { stream, offset, .. } => {
            assert!(stream.contains("SPRINKLER/Sprinkler"), "{err}");
            assert!(*offset < buf.len(), "offset must point into the stream");
        }
        other => panic!("expected ShortRead, got {other}"),
    }

    // Unconsumed bytes: one extra byte at the end
    let mut buf = build_sprinkler(&[(true, spri_obj_payload(425))]);
    let exact_len = buf.len();
    buf.push(0xAB);
    let err = decode("SPRINKLER/Sprinkler", &buf, 425).expect_err("unconsumed");
    match &err {
        super::SprError::UnconsumedBytes {
            offset,
            remaining,
            next,
            ..
        } => {
            assert_eq!(*offset, exact_len, "offset of first leftover byte");
            assert_eq!(*remaining, 1);
            assert_eq!(next, "ab", "lowercase hex head");
        }
        other => panic!("expected UnconsumedBytes, got {other}"),
    }
    assert!(err.to_string().contains("SPRINKLER/Sprinkler"));

    // The exact-consumption gate runs WITHOUT the field log too
    // (`finish` is unconditional).
    let err = decode_opts(
        "SPRINKLER/Sprinkler",
        &buf,
        425,
        super::ReadOptions::default(),
    )
    .expect_err("unconsumed without log");
    assert!(
        matches!(err, super::SprError::UnconsumedBytes { .. }),
        "unexpected error: {err}"
    );
    // …and a clean no-log decode produces `log: None` + a plain size.
    let clean = build_sprinkler(&[(true, spri_obj_payload(425))]);
    let kind = decode_opts(
        "SPRINKLER/Sprinkler",
        &clean,
        425,
        super::ReadOptions::default(),
    )
    .expect("clean no-log decode");
    let StreamKind::Sprinkler(s) = &kind else {
        panic!();
    };
    assert!(s.log.is_none(), "no field log without field_log: true");
    assert_eq!(s.size, clean.len(), "size is a plain field");

    // Not a record frame
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Sprinkler-Liste", &[0, 0, 0]);
    put_i32(&mut b, 1);
    put_u16(&mut b, 1);
    let frame_off = b.len();
    put_u16(&mut b, 0x1234);
    let err = decode("SPRINKLER/Sprinkler", &b, 425).expect_err("frame");
    assert!(
        matches!(&err, super::SprError::NotRecordFrame { word: 0x1234, offset, .. } if *offset == frame_off),
        "{err} (expected offset {frame_off})"
    );

    // Unknown class index 0x8005
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Sprinkler-Liste", &[0, 0, 0]);
    put_i32(&mut b, 1);
    put_u16(&mut b, 1);
    let frame_off = b.len();
    frame_idx(&mut b, 5);
    let err = decode("SPRINKLER/Sprinkler", &b, 425).expect_err("idx");
    assert!(
        matches!(&err, super::SprError::UnknownClassIndex { index: 5, offset, .. } if *offset == frame_off),
        "{err} (expected offset {frame_off})"
    );

    // Schema != 0
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Sprinkler-Liste", &[0, 0, 0]);
    put_i32(&mut b, 1);
    put_u16(&mut b, 1);
    put_u16(&mut b, 0xFFFF);
    put_u16(&mut b, 7);
    put_u16(&mut b, 8);
    b.extend_from_slice(b"CSpriObj");
    let err = decode("SPRINKLER/Sprinkler", &b, 425).expect_err("schema");
    assert!(
        matches!(err, super::SprError::SchemaNotZero { schema: 7, .. }),
        "{err}"
    );

    // nameLen == 0
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Sprinkler-Liste", &[0, 0, 0]);
    put_i32(&mut b, 1);
    put_u16(&mut b, 1);
    put_u16(&mut b, 0xFFFF);
    put_u16(&mut b, 0);
    put_u16(&mut b, 0);
    let err = decode("SPRINKLER/Sprinkler", &b, 425).expect_err("nameLen");
    assert!(
        matches!(err, super::SprError::BadClassNameLength { len: 0, .. }),
        "{err}"
    );

    // Unknown record class (frame OK, class not implemented)
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Sprinkler-Liste", &[0, 0, 0]);
    put_i32(&mut b, 1);
    put_u16(&mut b, 1);
    frame_new(&mut b, "CXyz");
    let err = decode("SPRINKLER/Sprinkler", &b, 425).expect_err("class");
    assert!(
        matches!(&err, super::SprError::UnknownRecordClass { class, .. } if class == "CXyz"),
        "{err}"
    );

    // CRohrObj where CSubRohr belongs (the typed decoder refuses; a generic
    // parser would accept it — no known file does).
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Strangrohre", &[0, 0, 0]);
    put_i32(&mut b, 0);
    put_i32(&mut b, 0);
    put_u16(&mut b, 1);
    frame_new(&mut b, "CRohrObj");
    // sub-pipe list: subCount=1, then an idx-1 frame (CRohrObj) with a
    // *valid* payload — the class-position check must fire after it parses.
    let mut pipe = crohr_payload(425, "R1", 0, &[]);
    let sub_count_at = pipe.len() - 2;
    pipe[sub_count_at] = 1;
    pipe[sub_count_at + 1] = 0;
    frame_idx(&mut pipe, 1);
    pipe.extend(crohr_payload(425, "R2", 1, &[]));
    b.extend(pipe);
    let err = decode("STRANGROHRE/Strangrohre", &b, 425).expect_err("nested");
    assert!(
        matches!(
            &err,
            super::SprError::UnexpectedRecordClass { expected: "CSubRohr", class, .. }
                if class == "CRohrObj"
        ),
        "{err}"
    );
}

/// Legacy gates below file version 103/104: `CSpriObj` K-factor is an
/// `int32` below 103 and a `double` from 103 on; `CExtElObj +0x60` likewise
/// (its label string only exists from 103); `CRohrObj +0x58` appears from
/// 101 on; the `CSubRohr` label from 103 on.
#[test]
fn legacy_gates_below_103() {
    // CSpriObj at v=102: int K-factor, no label/d2/v>221.
    let buf = build_sprinkler(&[(true, spri_obj_payload(102))]);
    let StreamKind::Sprinkler(s) = decode("SPRINKLER/Sprinkler", &buf, 102).expect("v=102") else {
        panic!();
    };
    let t = &s.records[0];
    assert!(t.unknown_legacy_i32.is_some(), "v=102 < 223 → legacy i32");
    assert!(
        matches!(t.k_factor, IntOrDouble::Int(80)),
        "v=102 < 103 → int32 K-Faktor"
    );
    assert!(t.label.is_none(), "v=102: no label (needs > 102)");
    assert!(t.unknown_d2.is_none());

    // CSpriObj at v=103: double K-factor, label + minimum pressure appear.
    let buf = build_sprinkler(&[(true, spri_obj_payload(103))]);
    let StreamKind::Sprinkler(s) = decode("SPRINKLER/Sprinkler", &buf, 103).expect("v=103") else {
        panic!();
    };
    let t = &s.records[0];
    assert!(
        matches!(t.k_factor, IntOrDouble::Double(d) if d == 80.0),
        "v=103 ≥ 103 → double K-Faktor"
    );
    assert_eq!(t.label.as_deref(), Some("label"));
    assert_eq!(t.min_pressure_bar, Some(0.5));

    // CExtElObj: `+0x60` int + no label below 103, double + label from 103.
    for (v, expect_label) in [(102, false), (103, true)] {
        let mut payload = Vec::new();
        obj_header(&mut payload, 8, "Externes Element", &[0, 0, 0]);
        if v < 223 {
            put_i32(&mut payload, 0);
        }
        put_str(&mut payload, "X1");
        for _ in 0..4 {
            put_f64(&mut payload, 0.0);
        }
        put_i32(&mut payload, 25); // +0xa4
        put_i32(&mut payload, 1); // +0xa0
        for _ in 0..3 {
            put_f64(&mut payload, 0.0);
        }
        if v < 103 {
            put_i32(&mut payload, 150);
        } else {
            put_f64(&mut payload, 150.0);
            put_str(&mut payload, " ");
        }
        let mut stream = Vec::new();
        obj_header(&mut stream, 8, "Externe Elemente", &[0, 0, 0]);
        put_i32(&mut stream, 1);
        put_u16(&mut stream, 1);
        frame_new(&mut stream, "CExtElObj");
        stream.extend(payload);
        let kind = decode("EXTELEM/ExtElem", &stream, v).unwrap_or_else(|e| panic!("v={v}: {e}"));
        let StreamKind::ExtElem(s) = &kind else {
            panic!("wrong kind");
        };
        assert_eq!(
            matches!(s.elements[0].unknown_0x60, IntOrDouble::Int(_)),
            v < 103,
            "v={v}: +0x60 is int32 only below 103"
        );
        match s.elements[0].unknown_0x60 {
            IntOrDouble::Int(x) => assert_eq!(x, 150, "v={v}"),
            IntOrDouble::Double(d) => assert_eq!(d, 150.0, "v={v}"),
        }
        assert_eq!(s.elements[0].label.is_some(), expect_label, "v={v} label");
        assert_eq!(lg(&s.log).end_offset, stream.len(), "v={v} exact");
    }

    // The `CRohrObj` version-gated field (v>101) and the `CSubRohr` label
    // (v>102) in a pipe list.
    for (v, i58, s90) in [(101, false, false), (102, true, false), (103, true, true)] {
        let buf = build_strangrohre(v);
        let kind =
            decode("STRANGROHRE/Strangrohre", &buf, v).unwrap_or_else(|e| panic!("v={v}: {e}"));
        let StreamKind::PipeList(list) = &kind else {
            panic!("wrong kind");
        };
        assert_eq!(
            list.pipes[0].unknown_obj_0x58.is_some(),
            i58,
            "v={v} i+0x58"
        );
        assert_eq!(
            list.pipes[0].sub_pipes[0].unknown_label_0x90.is_some(),
            s90,
            "v={v} sub label"
        );
        assert_eq!(lg(&list.log).end_offset, buf.len(), "v={v} exact");
    }
}

// ==========================================================================
// 1b. MFC length/count escapes
// ==========================================================================

/// Writes an MFC length prefix: BYTE `<0xFF`; `0xFF` + WORD `<0xFFFE`;
/// `0xFF` + WORD `0xFFFF` + DWORD (the scheme `Reader::st` implements —
/// the `0xFFFF` WORD carries the shared `0xFF` prefix of the extended
/// forms, which is what makes the encoding self-delimiting: after `0xFF`
/// the WORD selects FFFE marker / FFFF escape / plain length).
fn put_mfc_len(buf: &mut Vec<u8>, len: u32) {
    if len < 0xFF {
        buf.push(len as u8);
    } else if len < 0xFFFE {
        buf.push(0xFF);
        buf.extend_from_slice(&(len as u16).to_le_bytes());
    } else {
        buf.push(0xFF);
        buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
        buf.extend_from_slice(&len.to_le_bytes());
    }
}

/// Round-trips one `st` payload of `len` ANSI chars through the reader and
/// asserts decoding, exact consumption and the `name.len` log entry.
fn roundtrip_ansi_string(len: u32, expected_len_typ: &str) {
    let mut buf = Vec::new();
    put_mfc_len(&mut buf, len);
    for i in 0..len {
        // printable ASCII cycling — one byte per char in CP1252
        buf.push(b'a' + (i % 26) as u8);
    }
    let mut r = Reader::new("test", &buf, true);
    let s = r.st("s").unwrap_or_else(|e| panic!("len={len}: {e}"));
    assert_eq!(s.len() as u32, len, "decoded length (len={len})");
    assert!(r.is_eof(), "len={len}: exact consumption");
    let end = r.pos();
    let log = r.into_log(end);
    assert_eq!(log.fields.len(), 2, "len={len}: .len + value entries");
    assert_eq!(log.fields[0].name, "s.len");
    assert_eq!(log.fields[0].typ, expected_len_typ, "len={len} wire type");
    assert_eq!(
        log.fields[0].value,
        Value::from(len),
        "len={len} logged length"
    );
    assert_eq!(log.fields[1].name, "s");
    assert_eq!(log.fields[1].typ, format!("string[{len}]"));
}

/// MFC `AfxWriteStringLength` length escapes — lengths 0, 254 (plain BYTE),
/// 255/300 (`0xFF` + WORD), 70000 (`0xFFFF` + DWORD) and a UTF-16 string
/// behind the `0xFF 0xFFFE` marker.
///
/// Documented on [`Reader::st`](super::reader::Reader): a decoder that
/// handles only the plain `[BYTE len]` form would mis-decode a ≥255-char
/// string into garbage.
#[test]
fn mfc_string_length_escapes() {
    roundtrip_ansi_string(0, "uint8");
    roundtrip_ansi_string(254, "uint8");
    roundtrip_ansi_string(255, "uint16");
    roundtrip_ansi_string(300, "uint16");
    roundtrip_ansi_string(70_000, "uint32");

    // Unicode string: `0xFF` + `WORD 0xFFFE` marker, then the length with
    // the same scheme (plain BYTE here), then UTF-16LE code units.
    let text = "Grüße 🚀"; // 6 BMP chars + 1 astral = 8 UTF-16 units
    let units: Vec<u16> = text.encode_utf16().collect();
    assert_eq!(units.len(), 8);
    let mut buf = vec![0xFF, 0xFE, 0xFF];
    put_mfc_len(&mut buf, units.len() as u32);
    for u in units {
        buf.extend_from_slice(&u.to_le_bytes());
    }
    let mut r = Reader::new("test", &buf, true);
    let s = r.st("note").expect("unicode string decodes");
    assert_eq!(s, text, "UTF-16LE roundtrip (incl. surrogate pair)");
    assert!(r.is_eof(), "exact consumption");
    let end = r.pos();
    let log = r.into_log(end);
    assert_eq!(log.fields[0].name, "note.len");
    assert_eq!(log.fields[0].typ, "uint8", "inner length is a plain BYTE");
    assert_eq!(log.fields[0].value, Value::from(8u32));
    assert_eq!(log.fields[1].typ, "u16string[8]");

    // A truncated escape must fail loudly, not read garbage.
    let buf = vec![0xFF, 0x2C]; // 0xFF + truncated WORD (300 would follow)
    let mut r = Reader::new("test", &buf, true);
    let err = r.st("s").expect_err("truncated escape");
    assert!(
        matches!(err, super::SprError::ShortRead { need: 2, .. }),
        "{err}"
    );
}

/// MFC `CArchive::ReadCount` escapes: `0xFFFF` + DWORD for the list count,
/// `subList.count` and Kennungen `n`/`m`; the plain path keeps logging
/// `uint16`.
#[test]
fn mfc_count_escape() {
    // (a) pipe-list stream count escaped: 0xFFFF + DWORD 1
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Strangrohre", &[0, 0, 0]);
    put_i32(&mut b, 0);
    put_i32(&mut b, 0);
    put_u16(&mut b, 0xFFFF);
    put_u32(&mut b, 1);
    frame_new(&mut b, "CRohrObj");
    b.extend(crohr_payload(
        425,
        "R1",
        0,
        &[(true, csub_payload(425, 0, 50, 1.0))],
    ));
    let kind = decode("STRANGROHRE/Strangrohre", &b, 425)
        .unwrap_or_else(|e| panic!("escaped list count: {e}"));
    let StreamKind::PipeList(list) = &kind else {
        panic!("wrong kind");
    };
    assert_eq!(list.count, 1, "DWORD count decoded");
    assert_eq!(list.pipes.len(), 1);
    assert_eq!(lg(&list.log).end_offset, b.len(), "exact consumption");

    // (b) subList.count escaped
    let mut pipe = Vec::new();
    obj_header(&mut pipe, 8, "R1", &[0, 0, 0]);
    put_i32(&mut pipe, 0); // +0x78
    put_i32(&mut pipe, 0); // +0x54
    put_i32(&mut pipe, 2); // +0x68
    put_f64(&mut pipe, 120.0); // +0x60
    put_str(&mut pipe, "R1"); // +0x50
    put_str(&mut pipe, "R"); // +0x4c
    put_str(&mut pipe, "R1"); // +0x74
    put_i32(&mut pipe, 1); // +0x58 (v>101)
    put_str(&mut pipe, "E0");
    put_i32(&mut pipe, -1);
    put_i32(&mut pipe, 7); // refFrom
    put_str(&mut pipe, "Z1");
    put_i32(&mut pipe, 0);
    put_i32(&mut pipe, 6); // refTo
    put_u16(&mut pipe, 0xFFFF);
    put_u32(&mut pipe, 1); // escaped subCount
    frame_new(&mut pipe, "CSubRohr");
    pipe.extend(csub_payload(425, 0, 50, 1.0));
    let mut b = Vec::new();
    obj_header(&mut b, 8, "Strangrohre", &[0, 0, 0]);
    put_i32(&mut b, 0);
    put_i32(&mut b, 0);
    put_u16(&mut b, 1); // plain top-level count (WORD path)
    frame_new(&mut b, "CRohrObj");
    b.extend(pipe);
    let kind = decode("STRANGROHRE/Strangrohre", &b, 425)
        .unwrap_or_else(|e| panic!("escaped subCount: {e}"));
    let StreamKind::PipeList(list) = &kind else {
        panic!("wrong kind");
    };
    assert_eq!(list.pipes[0].sub_count, 1, "DWORD subCount decoded");
    assert_eq!(list.pipes[0].sub_pipes.len(), 1);
    assert_eq!(lg(&list.log).end_offset, b.len(), "exact consumption");

    // (c) Kennungen strings.count + flags.count escaped
    let mut b = Vec::new();
    put_u16(&mut b, 0xFFFF);
    put_u32(&mut b, 2);
    put_str(&mut b, "Ausgabe-Protokolle:");
    put_str(&mut b, "Pumpenkennlinie Grafik");
    put_u16(&mut b, 0xFFFF);
    put_u32(&mut b, 2);
    put_u16(&mut b, 1);
    put_u16(&mut b, 0);
    let kind = decode("DRUCKSEITEN/Kennungen", &b, 425)
        .unwrap_or_else(|e| panic!("escaped Kennungen counts: {e}"));
    let StreamKind::Kennungen(k) = &kind else {
        panic!("wrong kind");
    };
    assert_eq!(k.strings.len(), 2);
    assert_eq!(k.flags, vec![1, 0]);
    assert_eq!(lg(&k.log).end_offset, b.len(), "exact consumption");

    // (d) the plain WORD path is untouched: `count` logs type uint16 with
    // the word value.
    let buf = build_sprinkler(&[(true, spri_obj_payload(425))]);
    let StreamKind::Sprinkler(s) = decode("SPRINKLER/Sprinkler", &buf, 425).expect("plain count")
    else {
        panic!();
    };
    let f = lg(&s.log)
        .fields
        .iter()
        .find(|f| f.name == "count")
        .expect("count entry");
    assert_eq!(f.typ, "uint16");
    assert_eq!(f.value, Value::from(1u16));
}

// ==========================================================================
// OLE container end-to-end (synthetic file)
// ==========================================================================

/// Builds a minimal but structurally valid `.SPR` OLE file in memory:
/// root `Contents` (empty) + `PROJEKTE/PROJEKT 1` with `VERSION/Version`,
/// `Projektdaten` and an empty `ANLAGE/Stempelfeld` stream.
///
/// Every `cfb::Stream` buffers writes — each one is flushed (or dropped)
/// *before* `into_inner()`, otherwise buffered bytes would be lost.
fn synthetic_spr_bytes() -> Vec<u8> {
    use std::io::Write;
    let mut cfb = cfb::CompoundFile::create(Cursor::new(Vec::new())).expect("create cfb");
    {
        let mut contents = cfb.create_stream("Contents").expect("Contents");
        contents.flush().expect("flush contents");
    }
    cfb.create_storage_all("PROJEKTE/PROJEKT 1")
        .expect("PROJEKT storage");
    cfb.create_storage_all("PROJEKTE/PROJEKT 1/VERSION")
        .expect("VERSION storage");
    cfb.create_storage_all("PROJEKTE/PROJEKT 1/ANLAGE")
        .expect("ANLAGE storage");
    {
        let mut version = cfb
            .create_stream("PROJEKTE/PROJEKT 1/VERSION/Version")
            .expect("Version stream");
        version.write_all(&425i32.to_le_bytes()).expect("write ver");
        version.write_all(&[3]).expect("write len");
        version.write_all(b"425").expect("write text");
        version.flush().expect("flush version");
    }
    {
        let mut proj = cfb
            .create_stream("PROJEKTE/PROJEKT 1/Projektdaten")
            .expect("Projektdaten stream");
        proj.write_all(&build_projektdaten(425))
            .expect("write proj");
        proj.flush().expect("flush proj");
    }
    {
        let mut stempel = cfb
            .create_stream("PROJEKTE/PROJEKT 1/ANLAGE/Stempelfeld")
            .expect("empty stream");
        stempel.flush().expect("flush empty stream");
    }
    cfb.flush().expect("flush cfb");
    cfb.into_inner().into_inner()
}

#[test]
fn ole_end_to_end_read_and_report() {
    let bytes = synthetic_spr_bytes();

    // --- production default: NO field log --------------------------------
    let file = super::read_bytes(&bytes).expect("decode synthetic .SPR");

    // typed results
    assert_eq!(file.projects.len(), 1);
    let proj = &file.projects[0];
    assert_eq!(proj.name, "PROJEKT 1");
    assert_eq!(proj.file_version, 425, "from VERSION/Version");
    assert!(file.root_contents.is_some());
    let names: Vec<&str> = proj
        .streams
        .iter()
        .map(|s| s.path.rsplit('/').next().unwrap_or(s.path.as_str()))
        .collect();
    assert!(names.contains(&"Version"));
    assert!(names.contains(&"Projektdaten"));
    assert!(names.contains(&"Stempelfeld"));
    // empty stream stays un-dispatched
    let stempel = proj.stream_by_name("Stempelfeld").expect("stempel path");
    assert!(matches!(stempel.kind, StreamKind::Empty));

    // no log anywhere; `size` is a plain field on the wrapper
    for (_path, _v, kind) in file.all_streams() {
        assert!(
            kind.log().is_none(),
            "production decode carries no field log"
        );
    }
    let pd = proj
        .stream_by_name("Projektdaten")
        .expect("Projektdaten path");
    assert_eq!(
        pd.kind.size(),
        build_projektdaten(425).len(),
        "plain size field"
    );

    // summary mentions the streams with counts (works without a log)
    let sum = super::summary(&file);
    assert!(sum.contains("PROJEKT 1 (fileVersion 425)"), "{sum}");
    assert!(sum.contains("Projektdaten"), "{sum}");
    assert!(sum.contains("2 DN-table rows"), "{sum}");
    assert!(sum.contains("Stempelfeld"), "{sum}");

    // the decode report refuses a log-less decode
    let err =
        decode_report_json(&file, "/synthetic/logless.SPR").expect_err("report without field log");
    assert!(
        matches!(err, super::SprError::MissingFieldLog { .. }),
        "unexpected error: {err}"
    );

    // --- log-enabled decode: the decode report --------------------------
    let file = super::read_bytes_with_options(&bytes, super::ReadOptions::with_field_log())
        .expect("decode with field log");
    let path = "/synthetic/ole_end_to_end.SPR";
    let doc = decode_report_json(&file, path).expect("report");
    assert_eq!(doc["file"], Value::String("ole_end_to_end.SPR".into()));
    assert_eq!(doc["path"], Value::String(path.into()));
    assert_eq!(doc["allStreamsConsumedExactly"], Value::Bool(true));
    // root Contents entry (stray `ctx` key + `_ctx`)
    let contents = &doc["streams"]["Contents"];
    assert_eq!(contents["size"], Value::from(0u64));
    assert_eq!(contents["fileVersion"], Value::from(0));
    assert_eq!(contents["empty"], Value::Bool(true));
    assert!(contents["_ctx"].as_object().expect("empty _ctx").is_empty());
    assert!(contents["ctx"]["pipes"].is_array());
    // Projektdaten stream entry
    let p = &doc["projects"][0]["streams"]["PROJEKTE/PROJEKT 1/Projektdaten"];
    assert_eq!(p["fileVersion"], Value::from(425));
    assert_eq!(p["consumedExact"], Value::Bool(true));
    assert!(p["fields"].as_array().expect("field log").len() > 50);
    assert_eq!(p["endOffset"], p["size"]);
    assert_eq!(p["header"]["title"], Value::String("---".into()));
    // empty stream entry: no fileVersion (report behaviour)
    let st = &doc["projects"][0]["streams"]["PROJEKTE/PROJEKT 1/ANLAGE/Stempelfeld"];
    assert_eq!(st["size"], Value::from(0u64));
    assert_eq!(st["empty"], Value::Bool(true));
    assert!(st.get("fileVersion").is_none());
    // SprFile itself serializes
    let own = serde_json::to_value(&file).expect("SprFile serializes");
    assert_eq!(own["projects"][0]["file_version"], Value::from(425));

    // read() from a real path
    let tmp = temp_path("ole_read");
    std::fs::write(&tmp, &bytes).expect("write temp .SPR");
    let file2 = super::read(&tmp).expect("read from path");
    assert_eq!(file2.projects[0].file_version, 425);
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn container_error_paths() {
    // Not an OLE file at all
    let err = super::read_bytes(b"not an ole file, just text").expect_err("junk");
    assert!(matches!(err, super::SprError::Ole { .. }), "{err}");

    // Root Contents with data → refused
    let bytes = {
        use std::io::Write;
        let mut cfb = cfb::CompoundFile::create(Cursor::new(Vec::new())).expect("create");
        {
            let mut contents = cfb.create_stream("Contents").expect("stream");
            contents.write_all(&[1, 2, 3, 4]).expect("write");
            contents.flush().expect("flush stream");
        }
        cfb.flush().expect("flush");
        cfb.into_inner().into_inner()
    };
    let err = super::read_bytes(&bytes).expect_err("contents non-empty");
    assert!(
        matches!(&err, super::SprError::ContentsNotEmpty { size: 4 }),
        "{err}"
    );

    // Unexpected stream path at the root
    let bytes = {
        use std::io::Write;
        let mut cfb = cfb::CompoundFile::create(Cursor::new(Vec::new())).expect("create");
        {
            let mut junk = cfb.create_stream("Junk").expect("stream");
            junk.write_all(&[0]).expect("write");
            junk.flush().expect("flush stream");
        }
        cfb.flush().expect("flush");
        cfb.into_inner().into_inner()
    };
    let err = super::read_bytes(&bytes).expect_err("junk stream");
    assert!(
        matches!(&err, super::SprError::UnexpectedStreamPath { path } if path == "Junk"),
        "{err}"
    );
}

fn temp_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("spri-io-spr-{tag}-{}", std::process::id()))
}
