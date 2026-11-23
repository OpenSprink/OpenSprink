//! Byte-level reader with an **optional** per-field decode log.
//!
//! Logging is opt-in (`ReadOptions { field_log: true }`, see the crate
//! root): production decodes never build field names (names are passed as
//! [`fmt::Display`](std::fmt::Display) values — static `&str` or
//! `format_args!` — and only stringified when logging) and never construct
//! a [`serde_json::Value`]. The differential test enables the log to compare
//! field by field.
//!
//! The archive primitives use this layout:
//! int32/uint16 are little-endian, doubles are little-endian IEEE-754, and
//! strings/counts use the MFC `CArchive` length/count escapes documented on
//! [`Reader::st`] and [`Reader::count16`].

use std::collections::HashMap;
use std::fmt::Display;

use serde_json::Value;

use super::error::SprError;

/// One logged field read (an entry of the JSON `fields` array).
#[derive(Debug, Clone, serde::Serialize)]
pub struct FieldLog {
    /// Byte offset of the field within its stream.
    pub off: usize,
    /// Field name (e.g. `hdr.title`, `rec.frame`).
    pub name: String,
    /// Type tag: `uint8`, `uint16`, `int32`, `double`,
    /// `string[len]` (JSON key `type`, a Rust keyword); escaped reads may
    /// carry `uint32`/`u16string[len]` instead — see [`Reader::st`] /
    /// [`Reader::count16`].
    #[serde(rename = "type")]
    pub typ: String,
    /// Decoded value. Floats that are not finite (not seen in practice)
    /// fall back to `null`, because `serde_json` cannot represent
    /// NaN/Infinity — the differential test would flag such a file loudly.
    pub value: Value,
}

/// Field log of one stream: where parsing ended and every field read.
///
/// Only present when the decode ran with `ReadOptions { field_log: true }`;
/// the stream *length* lives on the stream structs as a plain `size` field.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct StreamLog {
    /// Offset just past the last parsed byte. Equal to the stream length —
    /// anything else is an `UnconsumedBytes` error (exact-consumption
    /// requirement).
    pub end_offset: usize,
    /// All fields read while parsing this stream, in read order.
    pub fields: Vec<FieldLog>,
}

/// MFC `CArchive` reader over one stream payload.
///
/// `pos` is the read cursor; `classmap` is the per-stream class-index map
/// used by `0x8000|idx` record frames.
pub(super) struct Reader<'a> {
    stream: &'a str,
    buf: &'a [u8],
    pos: usize,
    /// `ReadOptions::field_log` — when false, no [`FieldLog`] entries are
    /// produced and no name/value strings are allocated.
    log_enabled: bool,
    fields: Vec<FieldLog>,
    classmap: HashMap<u16, String>,
}

impl<'a> Reader<'a> {
    /// Starts a reader over `buf`; `stream` is the full OLE path used in
    /// error messages, `log_enabled` comes from `ReadOptions::field_log`.
    pub(super) fn new(stream: &'a str, buf: &'a [u8], log_enabled: bool) -> Self {
        Reader {
            stream,
            buf,
            pos: 0,
            log_enabled,
            fields: Vec::new(),
            classmap: HashMap::new(),
        }
    }

    /// Current read position (byte offset within the stream).
    pub(super) fn pos(&self) -> usize {
        self.pos
    }

    /// True when the whole buffer has been consumed.
    pub(super) fn is_eof(&self) -> bool {
        self.pos >= self.buf.len()
    }

    /// Bytes not yet consumed.
    pub(super) fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Remaining bytes as lowercase hex, space-separated, at most 24 — the
    /// unconsumed-bytes message format.
    pub(super) fn head_hex(&self) -> String {
        let end = (self.pos + 24).min(self.buf.len());
        self.buf[self.pos..end]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Full OLE path of the stream (for error construction).
    pub(super) fn stream(&self) -> &'a str {
        self.stream
    }

    fn short_read(&self, need: usize) -> SprError {
        SprError::ShortRead {
            stream: self.stream.to_string(),
            offset: self.pos,
            need,
            have: self.buf.len().saturating_sub(self.pos),
        }
    }

    /// Consumes `need` bytes without logging (bounds-checked).
    fn take(&mut self, need: usize) -> Result<&'a [u8], SprError> {
        if self.pos.saturating_add(need) > self.buf.len() {
            return Err(self.short_read(need));
        }
        let buf = self.buf; // copy of the &'a [u8] reference — result lives for 'a
        let raw = &buf[self.pos..self.pos + need];
        self.pos += need;
        Ok(raw)
    }

    fn take_u8(&mut self) -> Result<u8, SprError> {
        Ok(self.take(1)?[0])
    }

    fn take_u16(&mut self) -> Result<u16, SprError> {
        let raw = self.take(2)?;
        Ok(u16::from_le_bytes([raw[0], raw[1]]))
    }

    fn take_u32(&mut self) -> Result<u32, SprError> {
        let raw = self.take(4)?;
        Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    /// Records one field — **no-op unless logging is enabled**:
    /// `name`/`typ` are only stringified here, so call
    /// sites pass static `&str` or allocation-free `format_args!`.
    fn push(&mut self, off: usize, name: impl Display, typ: impl Display, value: Value) {
        if !self.log_enabled {
            return;
        }
        self.fields.push(FieldLog {
            off,
            name: name.to_string(),
            typ: typ.to_string(),
            value,
        });
    }

    /// `BYTE` — 1 unsigned byte.
    pub(super) fn u8(&mut self, name: impl Display) -> Result<u8, SprError> {
        let off = self.pos;
        let v = self.take_u8()?;
        self.push(off, name, "uint8", Value::from(v));
        Ok(v)
    }

    /// `uint16` little-endian, plain WORD field.
    pub(super) fn u16(&mut self, name: impl Display) -> Result<u16, SprError> {
        let off = self.pos;
        let v = self.take_u16()?;
        self.push(off, name, "uint16", Value::from(v));
        Ok(v)
    }

    /// `int32` little-endian.
    pub(super) fn i32(&mut self, name: impl Display) -> Result<i32, SprError> {
        let off = self.pos;
        let raw = self.take(4)?;
        let v = i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        self.push(off, name, "int32", Value::from(v));
        Ok(v)
    }

    /// `double` — little-endian IEEE-754.
    pub(super) fn f64(&mut self, name: impl Display) -> Result<f64, SprError> {
        let off = self.pos;
        let raw = self.take(8)?;
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(raw);
        let v = f64::from_le_bytes(bytes);
        self.push(off, name, "double", Value::from(v));
        Ok(v)
    }

    /// MFC `CArchive` string (`AfxWriteStringLength` /
    /// `CArchive::ReadStringLength`), the full length-escape scheme:
    ///
    /// * `len < 0xFF` → `[BYTE len]` (the common case);
    /// * `0xFF` + `WORD len` (`len < 0xFFFE`);
    /// * `0xFF` + `WORD 0xFFFF` → `DWORD len` follows (the `0xFFFF` WORD
    ///   carries the shared `0xFF` prefix of the extended forms — after
    ///   `0xFF` the WORD selects the variant, which is what makes the
    ///   encoding self-delimiting);
    /// * `0xFF` + `WORD 0xFFFE` marks a **UTF-16 (Unicode) string** — the
    ///   length is then re-read with the same three-case scheme (in code
    ///   units) and the payload is UTF-16LE, not CP1252.
    ///
    /// The extended forms and the UTF-16 marker are implemented here because
    /// a decoder that handled only the plain `[BYTE len]` form would
    /// mis-decode a ≥255-character string.
    ///
    /// Logs `name.len` (type = the wire type of the final length) and
    /// `name` (`string[len]` for CP1252, `u16string[len]` for UTF-16).
    pub(super) fn st(&mut self, name: impl Display) -> Result<String, SprError> {
        // --- length prefix ---------------------------------------------
        let len_off = self.pos;
        let first = self.take_u8()?;
        let mut unicode = false;
        let (len, len_typ): (u32, &str) = if first < 0xFF {
            (u32::from(first), "uint8")
        } else {
            let word = self.take_u16()?;
            if word == 0xFFFE {
                // Unicode marker: re-read the length with the same scheme.
                unicode = true;
                let inner = self.take_u8()?;
                if inner < 0xFF {
                    (u32::from(inner), "uint8")
                } else {
                    let inner_word = self.take_u16()?;
                    if inner_word == 0xFFFF {
                        (self.take_u32()?, "uint32")
                    } else {
                        (u32::from(inner_word), "uint16")
                    }
                }
            } else if word == 0xFFFF {
                (self.take_u32()?, "uint32")
            } else {
                (u32::from(word), "uint16")
            }
        };
        if self.log_enabled {
            self.fields.push(FieldLog {
                off: len_off,
                name: format!("{name}.len"),
                typ: len_typ.to_string(),
                value: Value::from(len),
            });
        }

        // --- payload -----------------------------------------------------
        let chars_off = self.pos;
        let need = if unicode {
            usize::try_from(len)
                .ok()
                .and_then(|n| n.checked_mul(2))
                .unwrap_or(usize::MAX)
        } else {
            usize::try_from(len).unwrap_or(usize::MAX)
        };
        let raw = self.take(need)?;
        let s = if unicode {
            let units: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            // Unpaired surrogates (never seen) are replaced rather than
            // rejected — a name with odd data still decodes losslessly as
            // a string; structural errors stay hard errors.
            String::from_utf16_lossy(&units)
        } else {
            decode_cp1252(raw)
        };
        if self.log_enabled {
            let typ: String = if unicode {
                format!("u16string[{len}]")
            } else {
                format!("string[{len}]")
            };
            self.fields.push(FieldLog {
                off: chars_off,
                name: name.to_string(),
                typ,
                value: Value::String(s.clone()),
            });
        }
        Ok(s)
    }

    /// MFC `CArchive::ReadCount`-style count: a WORD; `0xFFFF` → a DWORD
    /// follows.
    ///
    /// Applied to every *count* field (list counts, `subList.count`,
    /// `Druckseiten` count, Kennungen `n`/`m` — for Kennungen the escape is
    /// inferred from the format). It is inert below `0xFFFF`, so ordinary
    /// counts read unchanged. Returns `u32` because an escaped count can
    /// exceed 65 535.
    ///
    /// Plain `uint16` fields that are **not** counts (object-header words,
    /// record-frame words, Kennungen flag *values*, `CGittMax` words) keep
    /// [`Reader::u16`] — see the comments at those read sites.
    pub(super) fn count16(&mut self, name: impl Display) -> Result<u32, SprError> {
        let off = self.pos;
        let word = self.take_u16()?;
        if word == 0xFFFF {
            let count = self.take_u32()?;
            self.push(off, name, "uint32", Value::from(count));
            Ok(count)
        } else {
            self.push(off, name, "uint16", Value::from(word));
            Ok(u32::from(word))
        }
    }

    /// Reads `len` raw bytes as a CP1252 class name.
    ///
    /// `nameLen` of the `FFFF 0000 nameLen className` record frame is a
    /// **plain WORD** (MFC `CArchive::ReadObject` framing) — no count escape
    /// here.
    pub(super) fn class_name(&mut self, len: u16) -> Result<String, SprError> {
        let off = self.pos;
        let raw = self.take(usize::from(len))?;
        let name = decode_cp1252(raw);
        if self.log_enabled {
            self.fields.push(FieldLog {
                off,
                name: "rec.className".to_string(),
                typ: format!("string[{len}]"),
                value: Value::String(name.clone()),
            });
        }
        Ok(name)
    }

    /// Returns the finished decode log for this stream.
    pub(super) fn into_log(self, end_offset: usize) -> StreamLog {
        StreamLog {
            end_offset,
            fields: self.fields,
        }
    }

    // ---- record class map -----------------------------------------------

    /// Logs the `rec.classIdx` entry of a `0x8000|idx` frame — the type tag
    /// is `uint16(idx=<dec>)` and the value is the *resolved class name*
    /// (not the raw word).
    pub(super) fn push_class_idx(&mut self, off: usize, idx: u16, class: &str) {
        if !self.log_enabled {
            return;
        }
        self.fields.push(FieldLog {
            off,
            name: "rec.classIdx".to_string(),
            typ: format!("uint16(idx={idx})"),
            value: Value::String(class.to_string()),
        });
    }

    /// Looks up a class by index for a `0x8000|idx` frame.
    pub(super) fn class_by_index(&self, idx: u16) -> Option<&str> {
        self.classmap.get(&idx).map(String::as_str)
    }

    /// Registers a newly introduced class. The map gains **two** entries for
    /// the first class (idx 1 and idx 2 — the `idx 2` back-fill observed in
    /// the format), then one entry per class.
    pub(super) fn register_class(&mut self, name: &str) {
        let idx = u16::try_from(self.classmap.len())
            .unwrap_or(u16::MAX)
            .saturating_add(1);
        self.classmap.insert(idx, name.to_string());
        if idx == 1 {
            self.classmap.insert(2, name.to_string());
        }
    }
}

/// Decodes bytes as CP1252 with replacement of undefined bytes.
///
/// CP1252 leaves five bytes undefined (`81 8D 8F 90 9D`); they become
/// `U+FFFD`. `encoding_rs` follows WHATWG and maps them to C1 control
/// characters, so those five code points are replaced afterwards. Every
/// other byte is a one-to-one mapping.
pub(super) fn decode_cp1252(raw: &[u8]) -> String {
    let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(raw);
    let decoded = cow.into_owned();
    if decoded
        .chars()
        .any(|c| matches!(c, '\u{81}' | '\u{8d}' | '\u{8f}' | '\u{90}' | '\u{9d}'))
    {
        decoded
            .chars()
            .map(|c| match c {
                '\u{81}' | '\u{8d}' | '\u{8f}' | '\u{90}' | '\u{9d}' => '\u{fffd}',
                other => other,
            })
            .collect()
    } else {
        decoded
    }
}
