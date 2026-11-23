//! Byte-level writer: the counterpart of [`Reader`](super::reader::Reader),
//! plus the OLE/CFB container writer.
//!
//! Every primitive here writes exactly what the matching reader call reads:
//!
//! * `int32`/`uint16`/`uint8` little-endian, `double` little-endian IEEE-754;
//! * [`Writer::st`] — MFC `CArchive` string with the same length escapes
//!   `Reader::st` accepts (`0xFF` + WORD, `0xFF` + `0xFFFF` + DWORD);
//! * [`Writer::count16`] — MFC count (`0xFFFF` → DWORD follows);
//! * [`Writer::record_frame`] — `FFFF 0000 nameLen className` on the first
//!   use of a class in this stream and `0x8000|idx` afterwards, with the
//!   reader's index assignment (first class → 1, the `idx 2` back-fill, so
//!   the second class → 3 …).
//!
//! [`write_container`] builds the CFB file with the `cfb` crate (v3,
//! 512-byte sectors) in the physical layout the reader walks: root
//! `Contents` plus `PROJEKTE/PROJEKT n/<storage>/<stream>`. The container
//! need not be byte-identical to the one the writing program produced
//! (sector allocation differs); the **stream payloads** are
//! (`spri/crates/spri-io/src/spr/encode.rs`).

use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::path::Path;

use cfb::{CompoundFile, Version};

use super::error::SprError;
use super::model::SprFile;

/// Appends little-endian bytes to an in-memory stream buffer.
///
/// `stream` is the full OLE path of the stream being built — used verbatim in
/// error messages so an encode failure names the same stream a decode
/// failure would.
pub(super) struct Writer<'a> {
    stream: &'a str,
    buf: Vec<u8>,
    /// Class name → MFC class index for this stream.
    classes: HashMap<String, u16>,
    /// Number of slots the reader's class map would hold. The reader
    /// back-fills index 2 when the first class is registered
    /// ([`Reader::register_class`](super::reader::Reader)), so the second
    /// class gets index 3 — the same assignment is used here.
    class_slots: u16,
}

impl<'a> Writer<'a> {
    /// Starts an empty stream buffer; `stream` is the full OLE path used in
    /// error messages.
    pub(super) fn new(stream: &'a str) -> Self {
        Writer {
            stream,
            buf: Vec::new(),
            classes: HashMap::new(),
            class_slots: 0,
        }
    }

    /// Full OLE path of the stream being written.
    pub(super) fn stream(&self) -> &'a str {
        self.stream
    }

    /// Finishes the stream and returns its bytes.
    pub(super) fn finish(self) -> Vec<u8> {
        self.buf
    }

    /// Appends raw bytes (no field framing).
    pub(super) fn raw(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// `BYTE` — 1 unsigned byte.
    pub(super) fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    /// `uint16` little-endian, plain WORD field.
    pub(super) fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// `uint32` little-endian — only used inside the escaped string/count
    /// forms.
    pub(super) fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// `int32` little-endian.
    pub(super) fn i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// `double` — little-endian IEEE-754. `from_le_bytes`/`to_le_bytes` is a
    /// bit-preserving round trip for every value including NaN payloads and
    /// `-0.0`, so the stored bits are reproduced exactly.
    pub(super) fn f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// MFC `CArchive` string — the encoder side of
    /// [`Reader::st`](super::reader::Reader::st):
    ///
    /// * `len < 0xFF` → `[BYTE len]`;
    /// * `len < 0xFFFE` → `0xFF` + `[WORD len]`;
    /// * else → `0xFF` + `[WORD 0xFFFF]` + `[DWORD len]`.
    ///
    /// The `0xFFFE` word is the reader's UTF-16 marker and is therefore never
    /// written as a length. Payloads are CP1252 (the only encoding the
    /// decoder produces); a model string that CP1252 cannot represent is an
    /// error, never a substitution.
    pub(super) fn st(&mut self, s: &str) -> Result<(), SprError> {
        let bytes = encode_cp1252(self.stream, s)?;
        let len = bytes.len();
        if len < 0xFF {
            self.u8(u8::try_from(len).unwrap_or(0xFF));
        } else if len < 0xFFFE {
            self.u8(0xFF);
            self.u16(u16::try_from(len).unwrap_or(0xFFFE));
        } else {
            let len = u32::try_from(len).map_err(|_| SprError::ModelShape {
                stream: self.stream.to_string(),
                what: "string length",
                detail: "longer than 4 GiB",
            })?;
            self.u8(0xFF);
            self.u16(0xFFFF);
            self.u32(len);
        }
        self.raw(&bytes);
        Ok(())
    }

    /// MFC `CArchive::ReadCount`-style count — the encoder side of
    /// [`Reader::count16`](super::reader::Reader::count16): a WORD, or
    /// `0xFFFF` + DWORD when the count is `>= 0xFFFF`.
    pub(super) fn count16(&mut self, v: u32) {
        if v < 0xFFFF {
            self.u16(u16::try_from(v).unwrap_or(0xFFFF));
        } else {
            self.u16(0xFFFF);
            self.u32(v);
        }
    }

    /// Writes an MFC `CArchive::ReadObject` frame for `class`: the full
    /// `FFFF 0000 nameLen className` form on first use in this stream,
    /// `0x8000|idx` afterwards.
    ///
    /// The index assignment follows
    /// [`Reader::register_class`](super::reader::Reader::register_class):
    /// first class → 1 (and slot 2 is back-filled), second class → 3, …
    pub(super) fn record_frame(&mut self, class: &str) -> Result<(), SprError> {
        if let Some(&idx) = self.classes.get(class) {
            self.u16(0x8000 | idx);
            return Ok(());
        }
        let name = encode_cp1252(self.stream, class)?;
        let len = u16::try_from(name.len()).map_err(|_| SprError::ModelShape {
            stream: self.stream.to_string(),
            what: "record class name length",
            detail: "longer than 64 characters",
        })?;
        // Apply the reader's `1..=64` class-name-length validation so a
        // written file always decodes.
        if !(1..=64).contains(&len) {
            return Err(SprError::ModelShape {
                stream: self.stream.to_string(),
                what: "record class name length",
                detail: "not in 1..=64",
            });
        }
        let idx = self.class_slots.saturating_add(1);
        if idx >= 0x8000 {
            return Err(SprError::ClassIndexOverflow {
                stream: self.stream.to_string(),
            });
        }
        self.u16(0xFFFF);
        self.u16(0);
        self.u16(len);
        self.raw(&name);
        // Reader semantics: insert at `len + 1`; index 1 also fills slot 2.
        self.class_slots = if idx == 1 { 2 } else { idx };
        self.classes.insert(class.to_string(), idx);
        Ok(())
    }
}

/// Encodes a model string as CP1252 bytes (the encoding of `[BYTE len]`
/// archive strings).
///
/// `encoding_rs` replaces unmappable characters with `&#NNNN;` and reports
/// `had_errors`; that is turned into a hard error here (a replacement would
/// silently change the project name or an element label).
fn encode_cp1252(stream: &str, text: &str) -> Result<Vec<u8>, SprError> {
    let (bytes, _, had_errors) = encoding_rs::WINDOWS_1252.encode(text);
    if had_errors {
        let offenders: String = text
            .chars()
            .filter(|&c| {
                let mut buf = [0u8; 4];
                let (_, _, unmappable) = encoding_rs::WINDOWS_1252.encode(c.encode_utf8(&mut buf));
                unmappable
            })
            .collect();
        return Err(SprError::StringNotEncodable {
            stream: stream.to_string(),
            text: text.to_string(),
            offenders,
        });
    }
    Ok(bytes.into_owned())
}

// ==========================================================================
// container
// ==========================================================================

/// Writes a whole `.SPR` (CFB v3) into memory — the buffer form of
/// [`crate::spr::write`].
///
/// Stream payloads are produced by
/// [`encode_stream`](super::encode::encode_stream); the container follows the
/// reader's paths (`PROJEKTE/PROJEKT n/<storage>/<stream>`, root `Contents`).
/// Empty storages that the writing program creates (e.g. `DRUCKSEITEN`
/// without a `Druckseiten` stream) are not part of the typed model and are
/// therefore not replicated; the loader looks sections up by stream name
/// (inferred).
pub(super) fn write_container(file: &SprFile) -> Result<Vec<u8>, SprError> {
    write_container_as("<in-memory .SPR bytes>", file)
}

/// [`write_container`] with the display path used in error messages.
fn write_container_as(display: &str, file: &SprFile) -> Result<Vec<u8>, SprError> {
    let mut cfb = CompoundFile::create_with_version(Version::V3, Cursor::new(Vec::new())).map_err(
        |source| SprError::ContainerWrite {
            path: display.to_string(),
            source,
        },
    )?;

    if file.root_contents.is_some() {
        create_stream(&mut cfb, display, "/Contents", &[])?;
    }

    for project in &file.projects {
        for ps in &project.streams {
            let data = super::encode::encode_stream(&ps.kind, project.file_version, &ps.path)?;
            let path = normalize_path(&ps.path, display)?;
            let parent =
                path.rsplit_once('/')
                    .map(|(p, _)| p)
                    .ok_or_else(|| SprError::ContainerWrite {
                        path: display.to_string(),
                        source: std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            format!("stream path {:?} has no storage component", ps.path),
                        ),
                    })?;
            cfb.create_storage_all(parent)
                .map_err(|source| SprError::ContainerWrite {
                    path: display.to_string(),
                    source,
                })?;
            create_stream(&mut cfb, display, &path, &data)?;
        }
    }

    let cursor = cfb.into_inner();
    Ok(cursor.into_inner())
}

/// Normalizes a model stream path to an absolute CFB path (`/`-separated,
/// leading slash added, duplicate slashes removed).
fn normalize_path(path: &str, display: &str) -> Result<String, SprError> {
    let components: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
    if components.is_empty() {
        return Err(SprError::ContainerWrite {
            path: display.to_string(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "empty stream path in model",
            ),
        });
    }
    Ok(format!("/{}", components.join("/")))
}

/// Creates one stream and writes `data` into it.
fn create_stream<F: std::io::Read + Write + std::io::Seek>(
    cfb: &mut CompoundFile<F>,
    display: &str,
    path: &str,
    data: &[u8],
) -> Result<(), SprError> {
    let mut stream = cfb
        .create_stream(path)
        .map_err(|source| SprError::ContainerWrite {
            path: display.to_string(),
            source,
        })?;
    stream.write_all(data).map_err(|source| SprError::WriteIo {
        path: display.to_string(),
        source,
    })?;
    Ok(())
}

/// Writes a whole `.SPR` to `path` (the buffer form is [`write_container`]).
pub(super) fn write_file(path: &Path, file: &SprFile) -> Result<(), SprError> {
    let display = path.display().to_string();
    let bytes = write_container_as(&display, file)?;
    std::fs::write(path, bytes).map_err(|source| SprError::WriteIo {
        path: display,
        source,
    })
}
