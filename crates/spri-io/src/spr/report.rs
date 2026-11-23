//! JSON decode report.
//!
//! [`decode_report_json`] serialises the typed [`SprFile`]
//! into one JSON document: every stream with its keys, value types
//! (integer vs float) and per-stream field log. The env-gated differential
//! test compares this document against a freshly generated decode field by
//! field.
//!
//! The document shape is fixed by the report schema used by the stream
//! parsers and the network summary.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::error::SprError;
use super::model::{
    COutFlagsArray, CRohrObj, CSchutzObj, CSpriObj, CSprinkCalc, CSubRohr, DruckseitenStream,
    ObjHeader, SchutzRow, SprFile, StreamKind,
};

/// Builds the JSON decode report for a decoded file.
///
/// `path` is copied verbatim into the `path` key (`file` is its basename).
///
/// Requires a log-enabled decode: the file must have been read with
/// `ReadOptions { field_log: true }`, otherwise every non-empty,
/// non-`Contents` stream yields [`SprError::MissingFieldLog`] (the
/// production decode carries no field log).
pub fn decode_report_json(file: &SprFile, path: &str) -> Result<Value, SprError> {
    let mut doc = Map::new();
    doc.insert("file".into(), Value::String(basename(path)));
    doc.insert("path".into(), Value::String(path.to_string()));

    // doc["streams"] holds the root Contents entry only.
    let mut root_streams = Map::new();
    if file.root_contents.is_some() {
        root_streams.insert("Contents".into(), contents_dict("Contents", 0));
    }
    doc.insert("streams".into(), Value::Object(root_streams));

    // Projects are sorted by storage name (the order used by the report).
    let mut projects = Vec::with_capacity(file.projects.len());
    for proj in &file.projects {
        let mut pentry = Map::new();
        pentry.insert("project".into(), Value::String(proj.name.clone()));
        pentry.insert("fileVersion".into(), Value::from(proj.file_version));
        let mut streams = Map::new();
        for ps in &proj.streams {
            let dict = match &ps.kind {
                // Empty streams are recorded without dispatch and without
                // fileVersion.
                StreamKind::Empty => {
                    let mut m = Map::new();
                    m.insert("stream".into(), Value::String(ps.path.clone()));
                    m.insert("size".into(), Value::from(0u64));
                    m.insert("empty".into(), Value::Bool(true));
                    Value::Object(m)
                }
                kind => stream_dict(&ps.path, proj.file_version, kind)?,
            };
            streams.insert(ps.path.clone(), dict);
        }
        pentry.insert("streams".into(), Value::Object(streams));
        projects.push(Value::Object(pentry));
    }
    doc.insert("projects".into(), Value::Array(projects));

    // Exact consumption always holds here, because the decoder refuses to
    // build a SprFile otherwise.
    doc.insert("allStreamsConsumedExactly".into(), Value::Bool(true));
    doc.insert("network".into(), network_summary(file));
    Ok(Value::Object(doc))
}

/// Basename of a `/`-joined path.
fn basename(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

/// The root/project `Contents` entry: no `fields`/`endOffset` (early
/// return), a stray `ctx` key that only the early return keeps, and an
/// empty `_ctx`.
fn contents_dict(path: &str, file_version: i32) -> Value {
    let mut m = Map::new();
    m.insert("stream".into(), Value::String(path.to_string()));
    m.insert("size".into(), Value::from(0u64));
    m.insert("fileVersion".into(), Value::from(file_version));
    m.insert("ctx".into(), base_ctx());
    m.insert("empty".into(), Value::Bool(true));
    m.insert("consumedExact".into(), Value::Bool(true));
    m.insert("_ctx".into(), Value::Object(Map::new()));
    Value::Object(m)
}

/// The three context lists every non-`Contents` stream starts with
/// (`ctx = {pipes, sprinklerTypes, extElems}`).
fn base_ctx() -> Value {
    let mut m = Map::new();
    m.insert("pipes".into(), Value::Array(Vec::new()));
    m.insert("sprinklerTypes".into(), Value::Array(Vec::new()));
    m.insert("extElems".into(), Value::Array(Vec::new()));
    Value::Object(m)
}

fn header_json(h: &ObjHeader) -> Value {
    let mut m = Map::new();
    m.insert("hdr".into(), Value::from(h.hdr));
    m.insert("title".into(), Value::String(h.title.clone()));
    m.insert(
        "words".into(),
        Value::Array(h.words.iter().map(|w| Value::from(*w)).collect()),
    );
    Value::Object(m)
}

/// One decoded stream (non-empty, non-`Contents`) with all report keys.
///
/// Fails with [`SprError::MissingFieldLog`] when the file was decoded
/// without `ReadOptions { field_log: true }`.
fn stream_dict(path: &str, file_version: i32, kind: &StreamKind) -> Result<Value, SprError> {
    // The caller — `decode_report_json` — dispatches `Empty` (short
    // `{stream,size,empty}` dict) and `Contents` (`contents_dict`) before
    // reaching this fn, so `log()` can only be `None` here when logging was
    // disabled.
    let log = kind.log().ok_or_else(|| SprError::MissingFieldLog {
        stream: path.to_string(),
    })?;
    let mut m = Map::new();
    m.insert("stream".into(), Value::String(path.to_string()));
    // Stream length is a plain field on the wrapper, independent of the log.
    m.insert("size".into(), Value::from(kind.size() as u64));
    m.insert("fileVersion".into(), Value::from(file_version));

    // Stream-level keys of the report schema.
    match kind {
        StreamKind::Version(s) => {
            m.insert("dataVersion".into(), Value::from(s.data_version));
            m.insert("versionText".into(), Value::String(s.version_text.clone()));
        }
        StreamKind::Projektdaten(s) => {
            m.insert("header".into(), header_json(&s.header));
        }
        StreamKind::Sprinkler(s) => {
            m.insert("header".into(), header_json(&s.header));
            m.insert("listField1".into(), Value::from(s.list_field1));
            m.insert("count".into(), Value::from(s.count));
        }
        StreamKind::ExtElem(s) => {
            m.insert("header".into(), header_json(&s.header));
            m.insert("listField1".into(), Value::from(s.list_field1));
            m.insert("count".into(), Value::from(s.count));
        }
        StreamKind::PipeList(s) => {
            m.insert("header".into(), header_json(&s.header));
            m.insert("listField1".into(), Value::from(s.list_field1));
            m.insert("listField2".into(), Value::from(s.list_field2));
            m.insert("count".into(), Value::from(s.count));
        }
        // `Druckseiten` logs its header into the field log and
        // `_ctx.druckseiten` only — there is NO stream-level `header` key.
        StreamKind::Druckseiten(_)
        | StreamKind::Stempelfeld(_)
        | StreamKind::Schutz(_)
        | StreamKind::Kennungen(_)
        | StreamKind::Berechnung(_) => {}
        StreamKind::Contents(_) | StreamKind::Empty => {
            // Handled by contents_dict / the Empty branch of decode_report_json.
            unreachable!("Contents and Empty streams do not reach stream_dict")
        }
    }

    m.insert("consumedExact".into(), Value::Bool(true));
    let fields = log
        .fields
        .iter()
        .map(|field| field_json(path, field))
        .collect::<Result<Vec<_>, SprError>>()?;
    m.insert("fields".into(), Value::Array(fields));
    m.insert("endOffset".into(), Value::from(log.end_offset as u64));
    m.insert("_ctx".into(), stream_ctx(kind));
    Ok(Value::Object(m))
}

/// One entry of the `fields` array (the
/// [`FieldLog`](super::reader::FieldLog) name/type/value).
///
/// A serialization failure is an error, not JSON `null`.
fn field_json(stream: &str, f: &super::reader::FieldLog) -> Result<Value, SprError> {
    serde_json::to_value(f).map_err(|err| SprError::JsonSerialization {
        stream: stream.to_string(),
        message: err.to_string(),
    })
}

/// The `_ctx` of one stream: the three base lists plus the section-specific
/// key.
fn stream_ctx(kind: &StreamKind) -> Value {
    let Value::Object(mut ctx) = base_ctx() else {
        return Value::Null;
    };
    match kind {
        StreamKind::Version(_)
        | StreamKind::Projektdaten(_)
        | StreamKind::Contents(_)
        | StreamKind::Empty => {}
        StreamKind::Stempelfeld(s) => {
            ctx.insert("stempelfeld".into(), title_only(&s.header));
        }
        StreamKind::Schutz(s) => {
            ctx.insert("schutz".into(), schutz_ctx(s));
        }
        StreamKind::Sprinkler(s) => {
            ctx.insert(
                "sprinklerTypes".into(),
                Value::Array(s.records.iter().map(sprinkler_type_ctx).collect()),
            );
        }
        StreamKind::ExtElem(s) => {
            ctx.insert(
                "extElems".into(),
                Value::Array(s.elements.iter().map(ext_elem_ctx).collect()),
            );
        }
        StreamKind::PipeList(s) => {
            ctx.insert(
                "pipes".into(),
                Value::Array(s.pipes.iter().map(pipe_ctx).collect()),
            );
        }
        StreamKind::Kennungen(s) => {
            ctx.insert("kennungen".into(), kennungen_ctx(s));
        }
        StreamKind::Druckseiten(s) => {
            ctx.insert("druckseiten".into(), druckseiten_ctx(s));
        }
        StreamKind::Berechnung(s) => {
            ctx.insert("berechnung".into(), berechnung_ctx(s));
        }
    }
    Value::Object(ctx)
}

fn title_only(h: &ObjHeader) -> Value {
    let mut m = Map::new();
    m.insert("title".into(), Value::String(h.title.clone()));
    Value::Object(m)
}

/// `CSchutzObj` ctx: `{title, count, rows}` with the positional row keys
/// `d0x48…d0x138`.
fn schutz_ctx(s: &CSchutzObj) -> Value {
    let mut m = Map::new();
    m.insert("title".into(), Value::String(s.header.title.clone()));
    m.insert("count".into(), Value::from(s.rows.len() as u64));
    m.insert(
        "rows".into(),
        Value::Array(s.rows.iter().map(schutz_row_json).collect()),
    );
    Value::Object(m)
}

fn schutz_row_json(r: &SchutzRow) -> Value {
    let mut m = Map::new();
    m.insert("d0x48".into(), Value::from(r.storage_height_m));
    m.insert("d0x70".into(), Value::from(r.min_water_density_mm_per_min));
    m.insert("d0x98".into(), Value::from(r.design_area_m2));
    m.insert("d0xc0".into(), Value::from(r.max_protection_area_m2));
    m.insert("i0xe8".into(), Value::from(r.sprinklers_in_design_area));
    m.insert("i0xfc".into(), Value::from(r.additional_sprinklers));
    m.insert("i0x110".into(), Value::from(r.hydrants_count));
    m.insert("i0x124".into(), Value::from(r.floors));
    m.insert("d0x138".into(), Value::from(r.max_sprinkler_spacing_m));
    Value::Object(m)
}

/// `Kennungen` ctx: `{strings, flags}`.
fn kennungen_ctx(s: &COutFlagsArray) -> Value {
    let mut m = Map::new();
    m.insert(
        "strings".into(),
        Value::Array(s.strings.iter().cloned().map(Value::String).collect()),
    );
    m.insert(
        "flags".into(),
        Value::Array(s.flags.iter().map(|f| Value::from(*f)).collect()),
    );
    Value::Object(m)
}

/// `Druckseiten` ctx: `{title, count, pages}` — pages are full header
/// records.
fn druckseiten_ctx(s: &DruckseitenStream) -> Value {
    let mut m = Map::new();
    m.insert("title".into(), Value::String(s.header.title.clone()));
    m.insert("count".into(), Value::from(s.count));
    m.insert(
        "pages".into(),
        Value::Array(s.pages.iter().map(header_json).collect()),
    );
    Value::Object(m)
}

/// `CSpriObj` ctx entry: `{title, name, d1..d4, ints, dbls, d0xd0, label}` —
/// `d2` and `label` become `null` when their version gate is off.
fn sprinkler_type_ctx(t: &CSpriObj) -> Value {
    let mut m = Map::new();
    m.insert("title".into(), Value::String(t.header.title.clone()));
    m.insert("name".into(), Value::String(t.name.clone()));
    m.insert("d1".into(), Value::from(t.unknown_d1));
    m.insert(
        "d2".into(),
        t.unknown_d2.map(Value::from).unwrap_or(Value::Null),
    );
    m.insert("d3".into(), Value::from(t.unknown_d3));
    m.insert("d4".into(), Value::from(t.unknown_d4));
    m.insert(
        "ints".into(),
        Value::Array(vec![
            Value::from(t.unknown_obj_0x88),
            Value::from(t.unknown_obj_0x8c),
            Value::from(t.unknown_obj_0x90),
            Value::from(t.unknown_obj_0x98),
            Value::from(t.unknown_obj_0x9c),
            Value::from(t.unknown_obj_0xa0),
        ]),
    );
    m.insert(
        "dbls".into(),
        Value::Array(vec![
            Value::from(t.design_area_m2),
            Value::from(t.water_density_mm_per_min),
            Value::from(t.negative_water_outflow_rate),
        ]),
    );
    m.insert(
        "d0xd0".into(),
        match t.k_factor {
            super::model::IntOrDouble::Int(i) => Value::from(i),
            super::model::IntOrDouble::Double(d) => Value::from(d),
        },
    );
    m.insert(
        "label".into(),
        t.label.clone().map(Value::String).unwrap_or(Value::Null),
    );
    Value::Object(m)
}

/// `CExtElObj` ctx entry: `{title, id}` only.
fn ext_elem_ctx(e: &super::model::CExtElObj) -> Value {
    let mut m = Map::new();
    m.insert("title".into(), Value::String(e.header.title.clone()));
    m.insert("id".into(), Value::String(e.id.clone()));
    Value::Object(m)
}

/// `CRohrObj` ctx entry (referenced from the `pipes` list).
fn pipe_ctx(p: &CRohrObj) -> Value {
    let mut m = Map::new();
    m.insert("title".into(), Value::String(p.header.title.clone()));
    m.insert("i78".into(), Value::from(p.unknown_obj_0x78));
    m.insert("index".into(), Value::from(p.number_zero_based));
    m.insert("i68".into(), Value::from(p.role_code));
    m.insert("d60".into(), Value::from(p.c_wert));
    m.insert("s50".into(), Value::String(p.element_name.clone()));
    m.insert("role".into(), Value::String(p.role_letter.clone()));
    m.insert("s74".into(), Value::String(p.element_name_copy.clone()));
    m.insert("refFrom".into(), ref_json(&p.ref_from));
    m.insert("refTo".into(), ref_json(&p.ref_to));
    m.insert("subCount".into(), Value::from(p.sub_count));
    m.insert(
        "subPipes".into(),
        Value::Array(p.sub_pipes.iter().map(sub_pipe_ctx).collect()),
    );
    Value::Object(m)
}

fn ref_json(r: &super::model::SprRef) -> Value {
    let mut m = Map::new();
    m.insert("name".into(), Value::String(r.element_name.clone()));
    m.insert("i1".into(), Value::from(r.element_index));
    m.insert("i2".into(), Value::from(r.role_code));
    Value::Object(m)
}

/// `CSubRohr` ctx entry: positional keys incl. the `ints` sub-object keyed
/// `0x54 … 0x8c`.
fn sub_pipe_ctx(s: &CSubRohr) -> Value {
    let mut m = Map::new();
    m.insert("i0xc".into(), Value::from(s.segment_index));
    m.insert("cw".into(), Value::from(s.c_wert));
    m.insert("i18".into(), Value::from(s.unknown_obj_0x18));
    m.insert("dn".into(), Value::from(s.dn));
    m.insert("i20".into(), Value::from(s.section_group_id));
    m.insert("d0x28".into(), Value::from(s.unknown_design_value_0x28));
    m.insert("len".into(), Value::from(s.length_m));
    m.insert("lenTotal".into(), Value::from(s.total_length_m));
    m.insert("height".into(), Value::from(s.height_m));
    m.insert("d0x48".into(), Value::from(s.unknown_double_0x48));
    let mut ints = Map::new();
    ints.insert("0x54".into(), Value::from(s.elbow_count));
    ints.insert("0x58".into(), Value::from(s.tee_count));
    ints.insert("0x5c".into(), Value::from(s.unknown_fitting_0x5c));
    ints.insert("0x60".into(), Value::from(s.gate_valve_count));
    ints.insert("0x64".into(), Value::from(s.check_valve_count));
    ints.insert("0x68".into(), Value::from(s.valve_count));
    ints.insert("0x8c".into(), Value::from(s.unknown_flag_0x8c));
    m.insert("ints".into(), Value::Object(ints));
    m.insert(
        "s90".into(),
        s.unknown_label_0x90
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    m.insert("refFrom".into(), ref_json(&s.ref_from));
    m.insert("refTo".into(), ref_json(&s.ref_to));
    Value::Object(m)
}

/// `Berechnung` ctx: `{count1, records, rows}`. Note the row keys: `d3` is
/// the pipe-length value (the other read is overwritten in the calculated
/// context — reproduced here), and `s3`/`d11` keys are omitted when their
/// version gate is off.
fn berechnung_ctx(s: &CSprinkCalc) -> Value {
    let mut m = Map::new();
    m.insert("count1".into(), Value::from(s.unknown_count1_0x41c));
    m.insert("records".into(), Value::from(s.rows.len() as u64));
    m.insert(
        "rows".into(),
        Value::Array(s.rows.iter().map(berechnung_row_json).collect()),
    );
    Value::Object(m)
}

fn berechnung_row_json(r: &super::model::BerechnungRow) -> Value {
    let mut m = Map::new();
    m.insert("s1".into(), Value::String(r.s1.clone()));
    m.insert("s2".into(), Value::String(r.s2.clone()));
    if let Some(s3) = &r.s3 {
        m.insert("s3".into(), Value::String(s3.clone()));
    }
    m.insert("i1".into(), Value::from(r.unknown_obj_0x268));
    m.insert("d1".into(), Value::from(r.design_value));
    m.insert("i2".into(), Value::from(r.node_i2));
    m.insert("i3".into(), Value::from(r.node_i3));
    m.insert("i4".into(), Value::from(r.node_i4));
    m.insert("i5".into(), Value::from(r.node_i5));
    m.insert("d2".into(), Value::from(r.unknown_result_d2));
    m.insert("d3".into(), Value::from(r.length_m));
    m.insert("d4".into(), Value::from(r.total_length_m));
    m.insert("d5".into(), Value::from(r.unknown_result_d5));
    m.insert("d6".into(), Value::from(r.unknown_result_d6));
    m.insert("d7".into(), Value::from(r.unknown_result_d7));
    m.insert("d8".into(), Value::from(r.unknown_result_d8));
    m.insert("d9".into(), Value::from(r.unknown_result_d9));
    m.insert("d10".into(), Value::from(r.unknown_result_d10));
    m.insert("i6".into(), Value::from(r.dn));
    if let Some(cw) = r.c_wert {
        m.insert("d11".into(), Value::from(cw));
    }
    Value::Object(m)
}

/// Network summary — counts that matter for the import model, aggregated
/// across all streams.
fn network_summary(file: &SprFile) -> Value {
    let mut pipes = 0u64;
    let mut segs = 0u64;
    let mut per_role: Map<String, Value> = Map::new();
    let mut stypes = 0u64;
    let mut ext = 0u64;
    let mut nodes: BTreeSet<String> = BTreeSet::new();
    let mut srefs: BTreeSet<String> = BTreeSet::new();

    for (path, _file_version, kind) in file.all_streams() {
        let name = path.rsplit('/').next().unwrap_or(path);
        match kind {
            StreamKind::PipeList(list) => {
                for pipe in &list.pipes {
                    pipes += 1;
                    segs += u64::from(pipe.sub_count);
                    let entry = per_role
                        .entry(name.to_string())
                        .or_insert(Value::from(0u64));
                    if let Some(n) = entry.as_u64() {
                        *entry = Value::from(n + 1);
                    }
                    nodes.insert(pipe.ref_from.element_name.clone());
                    nodes.insert(pipe.ref_to.element_name.clone());
                    for sp in &pipe.sub_pipes {
                        nodes.insert(sp.ref_from.element_name.clone());
                        nodes.insert(sp.ref_to.element_name.clone());
                        for r in [&sp.ref_from, &sp.ref_to] {
                            // A sprinkler or external element name starts
                            // with `S` or `X`.
                            if matches!(r.element_name.chars().next(), Some('S') | Some('X')) {
                                srefs.insert(r.element_name.clone());
                            }
                        }
                    }
                }
            }
            StreamKind::Sprinkler(s) => stypes += s.records.len() as u64,
            StreamKind::ExtElem(s) => ext += s.elements.len() as u64,
            _ => {}
        }
    }

    let mut m = Map::new();
    m.insert("pipes".into(), Value::from(pipes));
    m.insert("subPipes".into(), Value::from(segs));
    m.insert("pipesByRole".into(), Value::Object(per_role));
    m.insert("sprinklerTypes".into(), Value::from(stypes));
    m.insert("nodeNames".into(), Value::from(nodes.len() as u64));
    m.insert("sprinklerRefs".into(), Value::from(srefs.len() as u64));
    m.insert("extElems".into(), Value::from(ext));
    Value::Object(m)
}
