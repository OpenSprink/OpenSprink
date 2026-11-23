//! File-level OLE walk and per-stream/per-class payload parsers.
//!
//! The decoder walks the container, applies the version gates, reads the
//! field lists of all 14 streams and fails loudly on unconsumed bytes.
//!
//! Every `r.*` call site below records a field (name, type, order), so a
//! field log can be compared entry by entry between decode runs.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek};
use std::path::{Component, Path};

use cfb::CompoundFile;

use super::error::SprError;
use super::model::{
    BerechnungGroup, BerechnungRow, CAnlageDat, CExtElObj, CGittMax, COutFlagsArray, CProjDat,
    CRohrObj, CSchutzObj, CSpriObj, CSprinkCalc, CSubRohr, ContentsStream, DruckseitenStream,
    ExtElemStream, IntOrDouble, ObjHeader, PipeListStream, ProjTailRow, ProjectStream,
    ProjektdatenStream, ProjektdatenTail, SchutzRow, SprFile, SprProject, SprRef, SprinklerStream,
    StreamKind, VersionStream,
};
use super::reader::{Reader, StreamLog};
use super::ReadOptions;

/// Baseline file version when `VERSION/Version` is missing or shorter than
/// 4 bytes: `iVar4 = 0x65` = 101.
const BASELINE_FILE_VERSION: i32 = 101;

// ==========================================================================
// public entry points
// ==========================================================================

/// Opens and fully decodes a `.SPR` file from disk with the given options
/// (`ReadOptions::field_log` controls the debug field log).
pub(super) fn read_file(path: &Path, options: ReadOptions) -> Result<SprFile, SprError> {
    let display = path.display().to_string();
    let file = std::fs::File::open(path).map_err(|source| SprError::Io {
        path: display.clone(),
        source,
    })?;
    let mut cfb = CompoundFile::open(file).map_err(|source| SprError::Ole {
        path: display,
        source,
    })?;
    decode_cfb(&mut cfb, options)
}

/// Fully decodes a `.SPR` file held in memory (the `&[u8]` variant of
/// `spr::read`).
pub(super) fn read_bytes(bytes: &[u8], options: ReadOptions) -> Result<SprFile, SprError> {
    let mut cfb = CompoundFile::open(Cursor::new(bytes)).map_err(|source| SprError::Ole {
        path: "<in-memory .SPR bytes>".to_string(),
        source,
    })?;
    decode_cfb(&mut cfb, options)
}

// ==========================================================================
// container walk
// ==========================================================================

/// Converts a `cfb` entry path into the `/`-joined key used throughout the
/// decoder (e.g. `PROJEKTE/PROJEKT 1/ANLAGE/Stempelfeld`). `None` for the
/// root entry itself.
fn path_key(path: &Path) -> Option<String> {
    let parts: Vec<&str> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Reads one stream's bytes out of an opened container.
fn read_stream<F: Read + Seek>(cfb: &mut CompoundFile<F>, path: &str) -> Result<Vec<u8>, SprError> {
    let mut stream = cfb.open_stream(path).map_err(|source| SprError::StreamIo {
        stream: path.to_string(),
        source,
    })?;
    let mut buf = Vec::new();
    stream
        .read_to_end(&mut buf)
        .map_err(|source| SprError::StreamIo {
            stream: path.to_string(),
            source,
        })?;
    Ok(buf)
}

/// Walks the OLE tree and decodes every stream:
/// * only root `Contents` and `PROJEKTE/PROJEKT *` streams are allowed
///   (anything else → `UnexpectedStreamPath`);
/// * the project's file version comes from `VERSION/Version` (baseline 101);
/// * 0-byte project streams are recorded as `Empty` without dispatch;
/// * every other stream must be one of the known section names.
fn decode_cfb<F: Read + Seek>(
    cfb: &mut CompoundFile<F>,
    options: ReadOptions,
) -> Result<SprFile, SprError> {
    let mut has_contents = false;
    let mut project_streams: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for entry in cfb.walk() {
        if !entry.is_stream() {
            continue;
        }
        let Some(key) = path_key(entry.path()) else {
            continue;
        };
        let parts: Vec<&str> = key.split('/').collect();
        if parts.as_slice() == ["Contents"] {
            has_contents = true;
        } else if parts.len() >= 3 && parts[0] == "PROJEKTE" && parts[1].starts_with("PROJEKT") {
            project_streams
                .entry(parts[1].to_string())
                .or_default()
                .push(key);
        } else {
            return Err(SprError::UnexpectedStreamPath { path: key });
        }
    }

    // Root Contents: optional; if present it must be 0 bytes.
    let root_contents = if has_contents {
        let data = read_stream(cfb, "Contents")?;
        if !data.is_empty() {
            return Err(SprError::ContentsNotEmpty { size: data.len() });
        }
        Some(ContentsStream::default())
    } else {
        None
    };

    let mut projects = Vec::with_capacity(project_streams.len());
    for (name, paths) in project_streams {
        // File version: raw first 4 bytes of VERSION/Version.
        let mut file_version = BASELINE_FILE_VERSION;
        if let Some(vp) = paths
            .iter()
            .find(|p| p.rsplit('/').next() == Some("Version"))
        {
            let data = read_stream(cfb, vp)?;
            if data.len() >= 4 {
                file_version = i32::from_le_bytes([data[0], data[1], data[2], data[3]]);
            }
        }

        let mut streams = Vec::with_capacity(paths.len());
        for path in paths {
            let data = read_stream(cfb, &path)?;
            let stream_name = path.rsplit('/').next().unwrap_or(path.as_str());
            let kind = if data.is_empty() {
                StreamKind::Empty
            } else {
                decode_stream(&path, &data, file_version, stream_name, options)?
            };
            streams.push(ProjectStream { path, kind });
        }

        projects.push(SprProject {
            name,
            file_version,
            streams,
        });
    }

    Ok(SprFile {
        root_contents,
        projects,
    })
}

// ==========================================================================
// stream dispatch
// ==========================================================================

/// The five pipe-list stream names.
const PIPE_LISTS: [&str; 5] = [
    "Strangrohre",
    "Zuleitung",
    "Verteilerleitungen",
    "Fall- und Steigrohre",
    "Hauptverteilerleitungen",
];

/// Consumes the reader, failing loudly if any byte is left over.
///
/// The eof check runs **unconditionally** — it is the decoder's correctness
/// gate, independent of `ReadOptions::field_log`; only the log capture is
/// conditional.
fn finish(r: Reader<'_>, options: ReadOptions) -> Result<Option<StreamLog>, SprError> {
    if !r.is_eof() {
        return Err(SprError::UnconsumedBytes {
            stream: r.stream().to_string(),
            offset: r.pos(),
            remaining: r.remaining(),
            next: r.head_hex(),
        });
    }
    let end_offset = r.pos();
    Ok(if options.field_log {
        Some(r.into_log(end_offset))
    } else {
        None
    })
}

/// Decodes one non-empty stream payload into its typed representation.
///
/// `stream_name` is the last path component — the name the decoder
/// dispatches on. Unknown names are an error.
///
/// `pub(super)` only so the unit tests can drive single synthetic stream
/// buffers without an OLE container.
pub(super) fn decode_stream(
    path: &str,
    data: &[u8],
    file_version: i32,
    stream_name: &str,
    options: ReadOptions,
) -> Result<StreamKind, SprError> {
    let mut r = Reader::new(path, data, options.field_log);
    let v = file_version;
    let size = data.len();

    let kind = match stream_name {
        // A non-empty project-level Contents never occurs; it is rejected
        // here as well.
        "Contents" => return Err(SprError::ContentsNotEmpty { size: data.len() }),

        // `VERSION/Version` — the CSprinkProj version stream.
        "Version" => {
            let data_version = r.i32("dataVersion")?;
            let version_text = r.st("versionText")?;
            StreamKind::Version(VersionStream {
                data_version,
                version_text,
                size,
                log: finish(r, options)?,
            })
        }

        // `Projektdaten` — CSprinkProj + CProjDat + tail.
        "Projektdaten" => {
            let header = parse_header(&mut r, "")?;
            let proj = p_cproj_dat(&mut r, v)?;
            let (gittmax, tail) = p_projektdaten_tail(&mut r, v)?;
            StreamKind::Projektdaten(Box::new(ProjektdatenStream {
                header,
                proj,
                gittmax,
                tail,
                size,
                log: finish(r, options)?,
            }))
        }

        // `ANLAGE/Stempelfeld` — CAnlageDat.
        "Stempelfeld" => {
            let anlage = p_canlage_dat(&mut r, v)?;
            let log = finish(r, options)?;
            StreamKind::Stempelfeld(CAnlageDat {
                size,
                log,
                ..anlage
            })
        }

        // `REGALSCHUTZ/Schutz` — CSchutzObj.
        "Schutz" => {
            let schutz = p_cschutz_obj(&mut r)?;
            let log = finish(r, options)?;
            StreamKind::Schutz(CSchutzObj {
                size,
                log,
                ..schutz
            })
        }

        // `SPRINKLER/Sprinkler` — CSpriList: header + i32 f1 + MFC count
        // (`count16`: WORD, 0xFFFF → DWORD) + records.
        "Sprinkler" => {
            let header = parse_header(&mut r, "")?;
            let list_field1 = r.i32("listField1")?;
            let count = r.count16("count")?;
            let mut records = Vec::with_capacity(cap(count));
            for _ in 0..count {
                let offset = r.pos();
                match parse_record(&mut r, v)? {
                    Record::Sprinkler(rec) => records.push(rec),
                    other => return Err(unexpected_class(&r, offset, "CSpriObj", other)),
                }
            }
            StreamKind::Sprinkler(SprinklerStream {
                header,
                list_field1,
                count,
                records,
                size,
                log: finish(r, options)?,
            })
        }

        // `EXTELEM/ExtElem` — CExtElList: header + i32 f1 + MFC count +
        // records.
        "ExtElem" => {
            let header = parse_header(&mut r, "")?;
            let list_field1 = r.i32("listField1")?;
            let count = r.count16("count")?;
            let mut elements = Vec::with_capacity(cap(count));
            for _ in 0..count {
                let offset = r.pos();
                match parse_record(&mut r, v)? {
                    Record::ExtElem(rec) => elements.push(rec),
                    other => return Err(unexpected_class(&r, offset, "CExtElObj", other)),
                }
            }
            StreamKind::ExtElem(ExtElemStream {
                header,
                list_field1,
                count,
                elements,
                size,
                log: finish(r, options)?,
            })
        }

        // The five pipe lists — CRohrList: header + i32 f1 + i32 f2 +
        // MFC count + CRohrObj records.
        name if PIPE_LISTS.contains(&name) => {
            let header = parse_header(&mut r, "")?;
            let list_field1 = r.i32("listField1")?;
            let list_field2 = r.i32("listField2")?;
            let count = r.count16("count")?;
            let mut pipes = Vec::with_capacity(cap(count));
            for _ in 0..count {
                let offset = r.pos();
                match parse_record(&mut r, v)? {
                    Record::Pipe(rec) => pipes.push(rec),
                    other => return Err(unexpected_class(&r, offset, "CRohrObj", other)),
                }
            }
            StreamKind::PipeList(PipeListStream {
                header,
                list_field1,
                list_field2,
                count,
                pipes,
                size,
                log: finish(r, options)?,
            })
        }

        // `DRUCKSEITEN/Kennungen` — COutFlagsArray, no object header.
        "Kennungen" => {
            let flags = p_kennungen(&mut r)?;
            let log = finish(r, options)?;
            StreamKind::Kennungen(COutFlagsArray { size, log, ..flags })
        }

        // `DRUCKSEITEN/Druckseiten`: header with prefix `hdr.` (NOT the
        // stream-level "" prefix) + MFC count + page headers. No stream-level
        // `header` key in the field log.
        "Druckseiten" => {
            let header = parse_header(&mut r, "hdr.")?;
            let count = r.count16("count")?;
            let mut pages = Vec::with_capacity(cap(count));
            for _ in 0..count {
                pages.push(parse_header(&mut r, "page.")?);
            }
            StreamKind::Druckseiten(DruckseitenStream {
                header,
                count,
                pages,
                size,
                log: finish(r, options)?,
            })
        }

        // `ERGEBNISSE/Berechnung` — CSprinkCalc, no object header.
        "Berechnung" => {
            let calc = p_berechnung(&mut r, v)?;
            let log = finish(r, options)?;
            StreamKind::Berechnung(CSprinkCalc { size, log, ..calc })
        }

        other => {
            return Err(SprError::UnknownStream {
                path: path.to_string(),
                name: other.to_string(),
            })
        }
    };
    Ok(kind)
}

/// Bounded `Vec::with_capacity` for record counts: an escaped MFC count
/// (DWORD) can be huge on a corrupt file — cap the pre-allocation, the
/// short-read check inside the loop still fails fast.
fn cap(count: u32) -> usize {
    usize::try_from(count).unwrap_or(usize::MAX).min(1 << 16)
}

fn unexpected_class(
    r: &Reader<'_>,
    offset: usize,
    expected: &'static str,
    rec: Record,
) -> SprError {
    SprError::UnexpectedRecordClass {
        stream: r.stream().to_string(),
        offset,
        expected,
        class: rec.class_name().to_string(),
    }
}

// ==========================================================================
// shared records: object header, element reference, record framing
// ==========================================================================

/// `CBaseTreeObj` — the object header record: `u16 hdr`, `string title`,
/// `u16 w1`, `[hdr > 6] u16 w2`, `[hdr > 7] u16 w3`.
fn parse_header(r: &mut Reader<'_>, prefix: &str) -> Result<ObjHeader, SprError> {
    // `hdr`/`w1..w3` are plain WORDs of the object-header record — NOT MFC
    // `ReadCount` fields, no escape.
    let hdr = r.u16(format_args!("{prefix}hdr"))?;
    let title = r.st(format_args!("{prefix}title"))?;
    let mut words = vec![r.u16(format_args!("{prefix}w1"))?];
    if hdr > 6 {
        words.push(r.u16(format_args!("{prefix}w2"))?);
    }
    if hdr > 7 {
        words.push(r.u16(format_args!("{prefix}w3"))?);
    }
    Ok(ObjHeader { hdr, title, words })
}

/// Node/element reference member (the `ref` structures of `CRohrObj` and
/// `CSubRohr`): `string + int32 + int32`.
fn parse_ref(r: &mut Reader<'_>, name: &str) -> Result<SprRef, SprError> {
    let element_name = r.st(format_args!("{name}.name"))?;
    let element_index = r.i32(format_args!("{name}.i1"))?;
    let role_code = r.i32(format_args!("{name}.i2"))?;
    Ok(SprRef {
        element_name,
        element_index,
        role_code,
    })
}

/// A record frame as returned by [`read_frame`].
enum Frame {
    /// `FFFF 0000 nameLen className` — first occurrence of this class in
    /// the stream.
    New(String),
    /// `0x8000|idx` — repeat of a class already introduced.
    Known(String),
}

/// Reads an MFC `CArchive::ReadObject` frame and logs its fields.
fn read_frame(r: &mut Reader<'_>) -> Result<Frame, SprError> {
    let frame_off = r.pos();
    // `rec.frame`/`rec.schema`/`rec.nameLen` are plain WORDs of the MFC
    // `CArchive::ReadObject` framing — NOT counts, no `0xFFFF` escape here.
    let w = r.u16("rec.frame")?;
    if w == 0xFFFF {
        let schema = r.u16("rec.schema")?;
        if schema != 0 {
            return Err(SprError::SchemaNotZero {
                stream: r.stream().to_string(),
                offset: r.pos(),
                schema,
            });
        }
        let len = r.u16("rec.nameLen")?;
        if !(1..=64).contains(&len) {
            return Err(SprError::BadClassNameLength {
                stream: r.stream().to_string(),
                offset: r.pos(),
                len,
            });
        }
        let class = r.class_name(len)?;
        Ok(Frame::New(class))
    } else if w & 0x8000 != 0 {
        let index = w & 0x7FFF;
        let class = r.class_by_index(index).map(str::to_string);
        match class {
            Some(class) => {
                r.push_class_idx(frame_off, index, &class);
                Ok(Frame::Known(class))
            }
            None => Err(SprError::UnknownClassIndex {
                stream: r.stream().to_string(),
                offset: frame_off,
                word: w,
                index,
            }),
        }
    } else {
        Err(SprError::NotRecordFrame {
            stream: r.stream().to_string(),
            offset: frame_off,
            word: w,
        })
    }
}

/// One decoded record class (the four classes that occur in `.SPR`
/// streams).
enum Record {
    /// `CRohrObj` — pipe.
    Pipe(CRohrObj),
    /// `CSubRohr` — pipe segment.
    Sub(CSubRohr),
    /// `CSpriObj` — sprinkler type.
    Sprinkler(CSpriObj),
    /// `CExtElObj` — external element.
    ExtElem(CExtElObj),
}

impl Record {
    /// The MFC class name this record was framed with.
    fn class_name(&self) -> &'static str {
        match self {
            Record::Pipe(_) => "CRohrObj",
            Record::Sub(_) => "CSubRohr",
            Record::Sprinkler(_) => "CSpriObj",
            Record::ExtElem(_) => "CExtElObj",
        }
    }
}

/// Reads one record frame + payload, maintaining the per-stream class map.
fn parse_record(r: &mut Reader<'_>, v: i32) -> Result<Record, SprError> {
    let class = match read_frame(r)? {
        Frame::New(name) => {
            r.register_class(&name);
            name
        }
        Frame::Known(name) => name,
    };
    match class.as_str() {
        "CRohrObj" => Ok(Record::Pipe(p_crohr_obj(r, v)?)),
        "CSubRohr" => Ok(Record::Sub(p_csub_rohr(r, v)?)),
        "CSpriObj" => Ok(Record::Sprinkler(p_cspri_obj(r, v)?)),
        "CExtElObj" => Ok(Record::ExtElem(p_cext_el_obj(r, v)?)),
        other => Err(SprError::UnknownRecordClass {
            stream: r.stream().to_string(),
            offset: r.pos(),
            class: other.to_string(),
        }),
    }
}

// ==========================================================================
// payload parsers
// ==========================================================================

/// `CProjDat`: its own header (`hdr2.`) + 13 base strings + 3 int32 +
/// 2 strings, then the file-version-gated fields.
fn p_cproj_dat(r: &mut Reader<'_>, v: i32) -> Result<CProjDat, SprError> {
    let header = parse_header(r, "hdr2.")?;
    let project_number = r.st("s01(obj+0x58)")?;
    let operator = r.st("s02(obj+0x5c)")?;
    let operator_street = r.st("s03(obj+0x60)")?;
    let operator_city = r.st("s04(obj+0x64)")?;
    let object = r.st("s05(obj+0x68)")?;
    let building = r.st("s06(obj+0x6c)")?;
    let date = r.st("s07(obj+0x70)")?;
    let clerk = r.st("s08(obj+0x74)")?;
    let unknown_s09 = r.st("s09(obj+0x80)")?;
    let unknown_s10 = r.st("s10(obj+0x84)")?;
    let c_wert_text = r.st("s11(obj+0x88)")?;
    let pipe_din = r.st("s12(obj+0x8c)")?;
    let hydrant_water = r.st("s13(obj+0x90)")?;
    let unknown_obj_0x98 = r.i32("i(obj+0x98)")?;
    let unknown_obj_0x9c = r.i32("i(obj+0x9c)")?;
    let unknown_obj_0xb0 = r.i32("i(obj+0xb0)")?;
    let unknown_s14 = r.st("s14(obj+0x78)")?;
    let unknown_s15 = r.st("s15(obj+0x7c)")?;
    let unknown_obj_0xa8 = if v > 101 {
        Some(r.i32("i(obj+0xa8)")?)
    } else {
        None
    };
    let (unknown_obj_0xa0, unknown_obj_0xa4) = if v > 102 {
        (Some(r.i32("i(obj+0xa0)")?), Some(r.i32("i(obj+0xa4)")?))
    } else {
        (None, None)
    };
    let unknown_double_0xb8 = if v > 103 {
        Some(r.f64("d(obj+0xb8)")?)
    } else {
        None
    };
    let unknown_obj_0xb4 = if v > 104 {
        Some(r.i32("i(obj+0xb4)")?)
    } else {
        None
    };
    let (operator_name_dup, operator_street_dup, operator_city_dup) = if v > 205 {
        (
            Some(r.st("s16(obj+0x48)")?),
            Some(r.st("s17(obj+0x4c)")?),
            Some(r.st("s18(obj+0x50)")?),
        )
    } else {
        (None, None, None)
    };
    // Version gate: v ≥ 412 → both fields; 300 ≤ v < 412 → only the second;
    // else none.
    let (unknown_obj_0x54, unknown_obj_0xac) = if v >= 412 {
        (Some(r.i32("i(obj+0x54)")?), Some(r.i32("i(obj+0xac)")?))
    } else if v >= 300 {
        (None, Some(r.i32("i(obj+0xac)")?))
    } else {
        (None, None)
    };

    Ok(CProjDat {
        header,
        project_number,
        operator,
        operator_street,
        operator_city,
        object,
        building,
        date,
        clerk,
        unknown_s09,
        unknown_s10,
        c_wert_text,
        pipe_din,
        hydrant_water,
        unknown_obj_0x98,
        unknown_obj_0x9c,
        unknown_obj_0xb0,
        unknown_s14,
        unknown_s15,
        unknown_obj_0xa8,
        unknown_obj_0xa0,
        unknown_obj_0xa4,
        unknown_double_0xb8,
        unknown_obj_0xb4,
        operator_name_dup,
        operator_street_dup,
        operator_city_dup,
        unknown_obj_0x54,
        unknown_obj_0xac,
    })
}

/// The tail of the `Projektdaten` stream: `CGittMax` (v > 413, 66 B) then
/// the `CSprinkProj` tail (v > 105).
fn p_projektdaten_tail(
    r: &mut Reader<'_>,
    v: i32,
) -> Result<(Option<CGittMax>, Option<ProjektdatenTail>), SprError> {
    let gittmax = if v > 413 {
        // CGittMax words: plain `uint16` field values — not counts, no
        // escape.
        let unknown_u16_0x4 = r.u16("gittmax.u16(obj+0x4)")?;
        let mut doubles = [0.0f64; 6];
        for (i, d) in doubles.iter_mut().enumerate() {
            *d = r.f64(format_args!("gittmax.d{}(obj+0x{:x})", i + 1, 0x10 + 8 * i))?;
        }
        let unknown_obj_0x40 = r.i32("gittmax.i1(obj+0x40)")?;
        let floors = r.i32("gittmax.i2(obj+0x44)")?;
        let unknown_u16_0x48 = r.u16("gittmax.u16a(obj+0x48)")?;
        let unknown_u16_0x4c = r.u16("gittmax.u16b(obj+0x4c)")?;
        let unknown_u16_0x50 = r.u16("gittmax.u16c(obj+0x50)")?;
        let unknown_u8_0x54 = r.u8("gittmax.u8a(obj+0x54)")?;
        let unknown_u8_0x58 = r.u8("gittmax.u8b(obj+0x58)")?;
        Some(CGittMax {
            unknown_u16_0x4,
            unknown_grid_0x10: doubles[0],
            min_water_density_mm_per_min: doubles[1],
            unknown_grid_0x20: doubles[2],
            unknown_grid_0x28: doubles[3],
            unknown_grid_0x30: doubles[4],
            unknown_grid_0x38: doubles[5],
            unknown_obj_0x40,
            floors,
            unknown_u16_0x48,
            unknown_u16_0x4c,
            unknown_u16_0x50,
            unknown_u8_0x54,
            unknown_u8_0x58,
        })
    } else {
        None
    };

    let tail = if v > 105 {
        let unknown_obj_0x179c = r.i32("proj.i(obj+0x179c)")?;
        let count = r.i32("proj.count(obj+0x1b1c)")?;
        if !(0..=100_000).contains(&count) {
            return Err(SprError::CountOutOfRange {
                stream: r.stream().to_string(),
                offset: r.pos(),
                what: "Projektdaten tail count".to_string(),
                value: i64::from(count),
            });
        }
        let mut rows = Vec::with_capacity(usize::try_from(count).unwrap_or(0).min(1 << 16));
        for i in 0..count {
            let unknown_dn_like = r.i32(format_args!("proj[{i}].i"))?;
            let unknown_d1 = r.f64(format_args!("proj[{i}].d1"))?;
            let unknown_d2 = if v > 207 {
                Some(r.f64(format_args!("proj[{i}].d2(v>207)"))?)
            } else {
                None
            };
            let (unknown_d3, unknown_d4) = if v > 214 {
                (
                    Some(r.f64(format_args!("proj[{i}].d3(v>214)"))?),
                    Some(r.f64(format_args!("proj[{i}].d4(v>214)"))?),
                )
            } else {
                (None, None)
            };
            rows.push(ProjTailRow {
                unknown_dn_like,
                unknown_d1,
                unknown_d2,
                unknown_d3,
                unknown_d4,
            });
        }
        let unknown_obj_0x17a0 = if v > 299 {
            Some(r.i32("proj.tail_i32(obj+0x17a0,v>299)")?)
        } else {
            None
        };
        Some(ProjektdatenTail {
            unknown_obj_0x179c,
            rows,
            unknown_obj_0x17a0,
        })
    } else {
        None
    };

    Ok((gittmax, tail))
}

/// `CRohrObj` + nested sub-pipe list: header, scalar fields, both element
/// refs, then `u16 subList.count` × `CSubRohr` records.
fn p_crohr_obj(r: &mut Reader<'_>, v: i32) -> Result<CRohrObj, SprError> {
    let header = parse_header(r, "hdr.")?;
    let unknown_obj_0x78 = r.i32("i(obj+0x78)")?;
    let number_zero_based = r.i32("i(obj+0x54)")?;
    let role_code = r.i32("i(obj+0x68)")?;
    let c_wert = r.f64("d(obj+0x60)")?;
    let element_name = r.st("s(obj+0x50)")?;
    let role_letter = r.st("s(obj+0x4c)")?;
    let element_name_copy = r.st("s(obj+0x74)")?;
    let unknown_obj_0x58 = if v > 101 {
        Some(r.i32("i(obj+0x58)")?)
    } else {
        None
    };
    let ref_from = parse_ref(r, "refFrom")?;
    let ref_to = parse_ref(r, "refTo")?;
    // MFC count: WORD, `0xFFFF` → DWORD follows.
    let sub_count = r.count16("subList.count")?;
    let mut sub_pipes = Vec::with_capacity(cap(sub_count));
    for _ in 0..sub_count {
        let offset = r.pos();
        match parse_record(r, v)? {
            Record::Sub(seg) => sub_pipes.push(seg),
            other => return Err(unexpected_class(r, offset, "CSubRohr", other)),
        }
    }
    Ok(CRohrObj {
        header,
        unknown_obj_0x78,
        number_zero_based,
        role_code,
        c_wert,
        element_name,
        role_letter,
        element_name_copy,
        unknown_obj_0x58,
        ref_from,
        ref_to,
        sub_count,
        sub_pipes,
    })
}

/// `CSubRohr` — no object header.
fn p_csub_rohr(r: &mut Reader<'_>, v: i32) -> Result<CSubRohr, SprError> {
    let segment_index = r.i32("i(obj+0xc)")?;
    let c_wert = r.f64("d(obj+0x10)")?;
    let unknown_obj_0x18 = r.i32("i(obj+0x18)")?;
    let dn = r.i32("i(obj+0x1c)")?;
    let section_group_id = r.i32("i(obj+0x20)")?;
    // Read order of the five doubles is the field layout order, not sorted:
    // design value, length, total length, height, spare double.
    let unknown_design_value_0x28 = r.f64("d(obj+0x28)")?;
    let length_m = r.f64("d(obj+0x30)")?;
    let total_length_m = r.f64("d(obj+0x40)")?;
    let height_m = r.f64("d(obj+0x38)")?;
    let unknown_double_0x48 = r.f64("d(obj+0x48)")?;
    let unknown_obj_0x50 = r.i32("i(obj+0x50)")?;
    let elbow_count = r.i32("i(obj+0x54)")?;
    let tee_count = r.i32("i(obj+0x58)")?;
    let unknown_fitting_0x5c = r.i32("i(obj+0x5c)")?;
    let gate_valve_count = r.i32("i(obj+0x60)")?;
    let check_valve_count = r.i32("i(obj+0x64)")?;
    let valve_count = r.i32("i(obj+0x68)")?;
    let unknown_flag_0x8c = r.i32("i(obj+0x8c)")?;
    let unknown_label_0x90 = if v > 102 {
        Some(r.st("s(obj+0x90)")?)
    } else {
        None
    };
    let ref_from = parse_ref(r, "segFrom")?;
    let ref_to = parse_ref(r, "segTo")?;
    Ok(CSubRohr {
        segment_index,
        c_wert,
        unknown_obj_0x18,
        dn,
        section_group_id,
        unknown_design_value_0x28,
        length_m,
        total_length_m,
        height_m,
        unknown_double_0x48,
        unknown_obj_0x50,
        elbow_count,
        tee_count,
        unknown_fitting_0x5c,
        gate_valve_count,
        check_valve_count,
        valve_count,
        unknown_flag_0x8c,
        unknown_label_0x90,
        ref_from,
        ref_to,
    })
}

/// `CSpriObj`.
fn p_cspri_obj(r: &mut Reader<'_>, v: i32) -> Result<CSpriObj, SprError> {
    let header = parse_header(r, "hdr.")?;
    let unknown_legacy_i32 = if v < 223 {
        Some(r.i32("i(v<223)")?)
    } else {
        None
    };
    let name = r.st("s(obj+0x54)")?;
    let unknown_d1 = r.f64("d1")?;
    let unknown_d2 = if v > 213 {
        Some(r.f64("d2(v>213)")?)
    } else {
        None
    };
    let unknown_d3 = r.f64("d3")?;
    let unknown_d4 = r.f64("d4")?;
    let unknown_obj_0x88 = r.i32("i(obj+0x88)")?;
    let unknown_obj_0x8c = r.i32("i(obj+0x8c)")?;
    let unknown_obj_0x90 = r.i32("i(obj+0x90)")?;
    let unknown_obj_0x98 = r.i32("i(obj+0x98)")?;
    let unknown_obj_0x9c = r.i32("i(obj+0x9c)")?;
    let unknown_obj_0xa0 = r.i32("i(obj+0xa0)")?;
    // The density field comes before the area field: an exported 9 m² /
    // 12.5 mm/min sprinkler otherwise reads as Schutzfläche 12.5 and
    // Wasserbeaufschlagung 9.
    let water_density_mm_per_min = r.f64("d(obj+0xa8)")?;
    let design_area_m2 = r.f64("d(obj+0xac)")?;
    let negative_water_outflow_rate = r.f64("d(obj+0xb0)")?;
    let k_factor = if v < 103 {
        IntOrDouble::Int(r.i32("i(v<103,obj+0xd0)")?)
    } else {
        IntOrDouble::Double(r.f64("d(obj+0xd0)")?)
    };
    let unknown_obj_0xd8 = r.i32("i(obj+0xd8)")?;
    let (label, min_pressure_bar) = if v > 102 {
        (Some(r.st("s(obj+0xdc)")?), Some(r.f64("d(obj+0xe0)")?))
    } else {
        (None, None)
    };
    let (unknown_extra_d1, unknown_extra_d2) = if v > 221 {
        (Some(r.f64("d1(v>221)")?), Some(r.f64("d2(v>221)")?))
    } else {
        (None, None)
    };
    Ok(CSpriObj {
        header,
        unknown_legacy_i32,
        name,
        unknown_d1,
        unknown_d2,
        unknown_d3,
        unknown_d4,
        unknown_obj_0x88,
        unknown_obj_0x8c,
        unknown_obj_0x90,
        unknown_obj_0x98,
        unknown_obj_0x9c,
        unknown_obj_0xa0,
        design_area_m2,
        water_density_mm_per_min,
        negative_water_outflow_rate,
        k_factor,
        unknown_obj_0xd8,
        label,
        min_pressure_bar,
        unknown_extra_d1,
        unknown_extra_d2,
    })
}

/// `CExtElObj`.
fn p_cext_el_obj(r: &mut Reader<'_>, v: i32) -> Result<CExtElObj, SprError> {
    let header = parse_header(r, "hdr.")?;
    let unknown_legacy_i32 = if v < 223 {
        Some(r.i32("i(v<223)")?)
    } else {
        None
    };
    let id = r.st("s(obj+0x54)")?;
    let unknown_d1 = r.f64("d1")?;
    let unknown_d2 = r.f64("d2")?;
    let unknown_d3 = r.f64("d3")?;
    let unknown_d4 = r.f64("d4")?;
    let unknown_obj_0xa4 = r.i32("i(obj+0xa4)")?;
    let unknown_obj_0xa0 = r.i32("i(obj+0xa0)")?;
    let unknown_d5 = r.f64("d5")?;
    let unknown_d6 = r.f64("d6")?;
    let unknown_d7 = r.f64("d7")?;
    let (unknown_0x60, label) = if v < 103 {
        (IntOrDouble::Int(r.i32("i(v<103,obj+0x60)")?), None)
    } else {
        (
            IntOrDouble::Double(r.f64("d(obj+0x60)")?),
            Some(r.st("s(obj+0xb0)")?),
        )
    };
    Ok(CExtElObj {
        header,
        unknown_legacy_i32,
        id,
        unknown_d1,
        unknown_d2,
        unknown_d3,
        unknown_d4,
        unknown_obj_0xa4,
        unknown_obj_0xa0,
        unknown_d5,
        unknown_d6,
        unknown_d7,
        unknown_0x60,
        label,
    })
}

/// `CAnlageDat` for file version ≥ 200; < 200 is refused.
fn p_canlage_dat(r: &mut Reader<'_>, v: i32) -> Result<CAnlageDat, SprError> {
    if v < 200 {
        return Err(SprError::LegacyPathUnsupported {
            stream: r.stream().to_string(),
            version: v,
            what: "Stempelfeld",
        });
    }
    let header = parse_header(r, "hdr.")?;
    let unknown_obj_0x48 = r.i32("i(obj+0x48)")?;
    let unknown_legacy_dummy = if v < 202 {
        Some(r.i32("i(v<202,dummy)")?)
    } else {
        None
    };
    let unknown_obj_0x50 = r.i32("i(obj+0x50)")?;
    let unknown_obj_0xc0 = r.i32("i(obj+0xc0)")?;
    let unknown_double_0x58 = r.f64("d(obj+0x58)")?;
    let unknown_obj_0xc4 = r.i32("i(obj+0xc4)")?;
    let unknown_obj_0xc8 = r.i32("i(obj+0xc8)")?;
    let unknown_obj_0xcc = r.i32("i(obj+0xcc)")?;
    let unknown_double_0xd0 = r.f64("d(obj+0xd0)")?;
    let unknown_double_0xd8 = r.f64("d(obj+0xd8)")?;
    let unknown_obj_0xe0 = r.i32("i(obj+0xe0)")?;
    let nblk = if v > 503 { 7 } else { 4 };
    let mut unknown_blk1 = Vec::with_capacity(nblk);
    for i in 0..nblk {
        unknown_blk1.push(r.i32(format_args!("blk1[{i}](obj+0x{:x})", 0x60 + 4 * i))?);
    }
    let mut unknown_blk2 = Vec::with_capacity(nblk);
    for i in 0..nblk {
        unknown_blk2.push(r.i32(format_args!("blk2[{i}](obj+0x{:x})", 0xa0 + 4 * i))?);
    }
    Ok(CAnlageDat {
        header,
        unknown_obj_0x48,
        unknown_legacy_dummy,
        unknown_obj_0x50,
        unknown_obj_0xc0,
        unknown_double_0x58,
        unknown_obj_0xc4,
        unknown_obj_0xc8,
        unknown_obj_0xcc,
        unknown_double_0xd0,
        unknown_double_0xd8,
        unknown_obj_0xe0,
        unknown_blk1,
        unknown_blk2,
        // Placeholders — the stream dispatcher overwrites both with the
        // real `size` and `finish(r, options)` log (`..struct` update).
        size: 0,
        log: None,
    })
}

/// `CSchutzObj`: header + `i32 count` + count rows of
/// `{4 × double, 4 × int32, 1 × double}`.
fn p_cschutz_obj(r: &mut Reader<'_>) -> Result<CSchutzObj, SprError> {
    let header = parse_header(r, "hdr.")?;
    let count = r.i32("count")?;
    if !(0..=10_000).contains(&count) {
        return Err(SprError::CountOutOfRange {
            stream: r.stream().to_string(),
            offset: r.pos(),
            what: "Schutz count".to_string(),
            value: i64::from(count),
        });
    }
    let mut rows = Vec::with_capacity(usize::try_from(count).unwrap_or(0).min(1 << 16));
    for i in 0..count {
        let storage_height_m = r.f64(format_args!("row[{i}].d(obj+0x48)"))?;
        let min_water_density_mm_per_min = r.f64(format_args!("row[{i}].d(obj+0x70)"))?;
        let design_area_m2 = r.f64(format_args!("row[{i}].d(obj+0x98)"))?;
        let max_protection_area_m2 = r.f64(format_args!("row[{i}].d(obj+0xc0)"))?;
        let sprinklers_in_design_area = r.i32(format_args!("row[{i}].i(obj+0xe8)"))?;
        let additional_sprinklers = r.i32(format_args!("row[{i}].i(obj+0xfc)"))?;
        let hydrants_count = r.i32(format_args!("row[{i}].i(obj+0x110)"))?;
        let floors = r.i32(format_args!("row[{i}].i(obj+0x124)"))?;
        let max_sprinkler_spacing_m = r.f64(format_args!("row[{i}].d(obj+0x138)"))?;
        rows.push(SchutzRow {
            storage_height_m,
            min_water_density_mm_per_min,
            design_area_m2,
            max_protection_area_m2,
            sprinklers_in_design_area,
            additional_sprinklers,
            hydrants_count,
            floors,
            max_sprinkler_spacing_m,
        });
    }
    Ok(CSchutzObj {
        header,
        rows,
        // Placeholders — the stream dispatcher overwrites both with the
        // real `size` and `finish(r, options)` log (`..struct` update).
        size: 0,
        log: None,
    })
}

/// `COutFlagsArray` — no object header: `u16 count` + count strings,
/// `u16 count` + count `u16` flags.
fn p_kennungen(r: &mut Reader<'_>) -> Result<COutFlagsArray, SprError> {
    // MFC counts (`COutFlagsArray` = `CStringArray` + `CWordArray`; the
    // `0xFFFF` escape is inferred from the format and inert below 0xFFFF).
    let n = r.count16("strings.count")?;
    if n > 100_000 {
        return Err(SprError::CountOutOfRange {
            stream: r.stream().to_string(),
            offset: r.pos(),
            what: "Kennungen string count".to_string(),
            value: i64::from(n),
        });
    }
    let mut strings = Vec::with_capacity(cap(n));
    for i in 0..n {
        strings.push(r.st(format_args!("strings[{i}]"))?);
    }
    let m = r.count16("flags.count")?;
    if m > 100_000 {
        return Err(SprError::CountOutOfRange {
            stream: r.stream().to_string(),
            offset: r.pos(),
            what: "Kennungen flag count".to_string(),
            value: i64::from(m),
        });
    }
    let mut flags = Vec::with_capacity(cap(m));
    for i in 0..m {
        // Flag *elements* are plain `uint16` values of the `CWordArray`
        // (not counts) — no escape.
        flags.push(r.u16(format_args!("flags[{i}]"))?);
    }
    Ok(COutFlagsArray {
        strings,
        flags,
        // Placeholder — the stream dispatcher overwrites both (`..struct`
        // update) with the real `size` and `finish(r, options)` log.
        size: 0,
        log: None,
    })
}

/// `CSprinkCalc` — no object header; header fields, record-group header,
/// then **last-index + 1** rows.
fn p_berechnung(r: &mut Reader<'_>, v: i32) -> Result<CSprinkCalc, SprError> {
    if v < 200 {
        return Err(SprError::LegacyPathUnsupported {
            stream: r.stream().to_string(),
            version: v,
            what: "Berechnung",
        });
    }
    let unknown_obj_0x1e0 = r.i32("i(obj+0x1e0)")?;
    let unknown_double_0x1e8 = r.f64("d(obj+0x1e8)")?;
    let unknown_double_0x1f0 = r.f64("d(obj+0x1f0)")?;
    let nblk = if v > 503 { 7 } else { 4 };
    let mut unknown_blk_a = Vec::with_capacity(nblk);
    for i in 0..nblk {
        unknown_blk_a.push(r.i32(format_args!("blkA[{i}](obj+0x{:x})", 0x498 + 4 * i))?);
    }
    let mut unknown_blk_b = Vec::with_capacity(nblk);
    for i in 0..nblk {
        unknown_blk_b.push(r.i32(format_args!("blkB[{i}](obj+0x{:x})", 0x4b8 + 4 * i))?);
    }
    let unknown_obj_0x4d8 = r.i32("i(obj+0x4d8)")?;
    let (unknown_label_0x4b4, unknown_label_0x4d4) = if v >= 418 {
        (Some(r.st("s(obj+0x4b4)")?), Some(r.st("s(obj+0x4d4)")?))
    } else {
        (None, None)
    };
    let unknown_double_0x8c0 = r.f64("d(obj+0x8c0)")?;
    let unknown_count1_0x41c = r.i32("i(obj+0x41c)")?;

    // record group header
    let unknown_d_0x1a8 = r.f64("grp.d(obj+0x1a8)")?;
    let unknown_d_0x1b0 = r.f64("grp.d(obj+0x1b0)")?;
    let unknown_d_0x1b8 = r.f64("grp.d(obj+0x1b8)")?;
    let (unknown_d_0x1c0, unknown_d_0x1c8) = if v > 215 {
        (
            Some(r.f64("grp.d(v>215,obj+0x1c0)")?),
            Some(r.f64("grp.d(v>215,obj+0x1c8)")?),
        )
    } else {
        (None, None)
    };
    let unknown_d_0x890 = r.f64("grp.d(obj+0x890)")?;
    let unknown_d_0x898 = r.f64("grp.d(obj+0x898)")?;
    let unknown_d_0x8a0 = r.f64("grp.d(obj+0x8a0)")?;
    let unknown_d_0x8a8 = r.f64("grp.d(obj+0x8a8)")?;
    let unknown_i_0x1d0 = r.i32("grp.i(obj+0x1d0)")?;
    let last_index = r.i32("grp.count(obj+0x4e0)")?;
    if !(0..=5_000_000).contains(&last_index) {
        return Err(SprError::CountOutOfRange {
            stream: r.stream().to_string(),
            offset: r.pos(),
            what: "Berechnung record count".to_string(),
            value: i64::from(last_index),
        });
    }
    // The loop runs i = 0..=last_index → last_index + 1 rows are written
    // (the stored value is a 0-based last index).
    let nrec = last_index + 1;
    let mut rows = Vec::with_capacity(usize::try_from(nrec).unwrap_or(0).min(1 << 16));
    for i in 0..nrec {
        let s1 = r.st(format_args!("rec[{i}].s1"))?;
        let s2 = r.st(format_args!("rec[{i}].s2"))?;
        let s3 = if v > 102 {
            Some(r.st(format_args!("rec[{i}].s3"))?)
        } else {
            None
        };
        let unknown_obj_0x268 = r.i32(format_args!("rec[{i}].i(obj+0x268)"))?;
        let design_value = r.f64(format_args!("rec[{i}].d(obj+0x2b8)"))?;
        let node_i2 = r.i32(format_args!("rec[{i}].i(obj+0x53c)"))?;
        let node_i3 = r.i32(format_args!("rec[{i}].i(obj+0x550)"))?;
        let node_i4 = r.i32(format_args!("rec[{i}].i(obj+0x22c)"))?;
        let node_i5 = r.i32(format_args!("rec[{i}].i(obj+0x240)"))?;
        let unknown_result_d2 = r.f64(format_args!("rec[{i}].d(obj+0x578)"))?;
        let unknown_obj_0x58c = r.f64(format_args!("rec[{i}].d(obj+0x58c)"))?;
        let dn = r.i32(format_args!("rec[{i}].i(obj+0x36c)"))?;
        let length_m = r.f64(format_args!("rec[{i}].d(obj+0x2cc)"))?;
        let total_length_m = r.f64(format_args!("rec[{i}].d(obj+0x2e0)"))?;
        let unknown_result_d5 = r.f64(format_args!("rec[{i}].d(obj+0x564)"))?;
        let unknown_result_d6 = r.f64(format_args!("rec[{i}].d(obj+0x5c8)"))?;
        let unknown_result_d7 = r.f64(format_args!("rec[{i}].d(obj+0x5b4)"))?;
        let unknown_result_d8 = r.f64(format_args!("rec[{i}].d(obj+0x5dc)"))?;
        let unknown_result_d9 = r.f64(format_args!("rec[{i}].d(obj+0x654)"))?;
        let unknown_result_d10 = r.f64(format_args!("rec[{i}].d(obj+0x668)"))?;
        let c_wert = if v > 214 {
            Some(r.f64(format_args!("rec[{i}].d(v>214,obj+0x344)"))?)
        } else {
            None
        };
        rows.push(BerechnungRow {
            s1,
            s2,
            s3,
            unknown_obj_0x268,
            design_value,
            node_i2,
            node_i3,
            node_i4,
            node_i5,
            unknown_result_d2,
            unknown_obj_0x58c,
            dn,
            length_m,
            total_length_m,
            unknown_result_d5,
            unknown_result_d6,
            unknown_result_d7,
            unknown_result_d8,
            unknown_result_d9,
            unknown_result_d10,
            c_wert,
        });
    }

    Ok(CSprinkCalc {
        unknown_obj_0x1e0,
        unknown_double_0x1e8,
        unknown_double_0x1f0,
        unknown_blk_a,
        unknown_blk_b,
        unknown_obj_0x4d8,
        unknown_label_0x4b4,
        unknown_label_0x4d4,
        unknown_double_0x8c0,
        unknown_count1_0x41c,
        group: BerechnungGroup {
            unknown_d_0x1a8,
            unknown_d_0x1b0,
            unknown_d_0x1b8,
            unknown_d_0x1c0,
            unknown_d_0x1c8,
            unknown_d_0x890,
            unknown_d_0x898,
            unknown_d_0x8a0,
            unknown_d_0x8a8,
            unknown_i_0x1d0,
            last_index,
        },
        rows,
        // Placeholders — the stream dispatcher overwrites both with the
        // real `size` and `finish(r, options)` log (`..struct` update).
        size: 0,
        log: None,
    })
}
