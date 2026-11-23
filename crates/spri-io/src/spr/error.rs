//! Error type of the `.SPR` decoder.
//!
//! Structural errors carry the OLE stream path and — for payload problems —
//! the byte offset within that stream. Unconsumed bytes are an error.

/// Any failure while reading a `.SPR` project file.
///
/// The decoder fails loudly on unconsumed bytes: there is no
/// lenient/raw-remainder fallback anywhere.
#[derive(Debug, thiserror::Error)]
pub enum SprError {
    /// Filesystem error while opening or reading the `.SPR` file itself.
    #[error("I/O error reading {path}: {source}")]
    Io {
        /// Path of the `.SPR` file.
        path: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The file is not a readable OLE/CFB compound file
    /// (the OLE/CFB `.SPR` container format).
    #[error("not a readable OLE compound file ({path}): {source}")]
    Ole {
        /// Path of the `.SPR` file.
        path: String,
        /// Underlying I/O error reported by the `cfb` crate.
        #[source]
        source: std::io::Error,
    },

    /// I/O error while reading one OLE stream out of an opened container.
    #[error("{stream}: I/O error reading stream: {source}")]
    StreamIo {
        /// Full OLE path of the stream, e.g. `PROJEKTE/PROJEKT 1/Projektdaten`.
        stream: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// A stream exists at a path the container grammar does not allow (only
    /// the root `Contents` and `PROJEKTE/PROJEKT *` subtrees are defined).
    #[error("unexpected stream path {path}")]
    UnexpectedStreamPath {
        /// Full OLE path of the offending stream.
        path: String,
    },

    /// The root `Contents` stream must be 0 bytes long in every known file.
    #[error("Contents stream not empty ({size} bytes)")]
    ContentsNotEmpty {
        /// Actual stream size in bytes.
        size: usize,
    },

    /// The stream ended before a field could be read (short read).
    #[error("{stream}: short read at offset {offset}: need {need}, have {have}")]
    ShortRead {
        /// Full OLE path of the stream.
        stream: String,
        /// Byte offset within the stream where the read failed.
        offset: usize,
        /// Bytes the parser wanted.
        need: usize,
        /// Bytes still available from `offset`.
        have: usize,
    },

    /// Bytes remain after the field list of a stream was parsed — the file
    /// does not match the grammar.
    #[error("{stream}: unconsumed bytes: {remaining} left at offset {offset} (next: {next})")]
    UnconsumedBytes {
        /// Full OLE path of the stream.
        stream: String,
        /// Offset of the first unconsumed byte.
        offset: usize,
        /// Number of unconsumed bytes.
        remaining: usize,
        /// First (up to 24) unconsumed bytes, space-separated lowercase hex.
        next: String,
    },

    /// A stream whose last path component is not one of the known section
    /// names of the format.
    #[error("unknown stream {name:?} (path {path:?})")]
    UnknownStream {
        /// Full OLE path of the stream.
        path: String,
        /// Last path component (the stream name the decoder dispatches on).
        name: String,
    },

    /// A record frame word is neither `0xFFFF` (new class) nor `0x8000|idx`
    /// (known class) — not an MFC `CArchive::ReadObject` frame.
    #[error("{stream}: not a record frame: 0x{word:04x} at offset {offset}")]
    NotRecordFrame {
        /// Full OLE path of the stream.
        stream: String,
        /// Offset of the frame word.
        offset: usize,
        /// The offending 16-bit word.
        word: u16,
    },

    /// The schema word of a `0xFFFF` record frame is not 0 (it is always 0 in
    /// known files).
    #[error("{stream}: record schema {schema} != 0 at offset {offset}")]
    SchemaNotZero {
        /// Full OLE path of the stream.
        stream: String,
        /// Offset of the following field (position after the schema word).
        offset: usize,
        /// The offending schema value.
        schema: u16,
    },

    /// The class-name length of a `0xFFFF` record frame is not in 1..=64.
    #[error("{stream}: record nameLen {len} out of range 1..=64 at offset {offset}")]
    BadClassNameLength {
        /// Full OLE path of the stream.
        stream: String,
        /// Offset of the following field (position after the length word).
        offset: usize,
        /// The offending length.
        len: u16,
    },

    /// A `0x8000|idx` frame references a class index this stream never
    /// introduced.
    #[error("{stream}: unknown class index 0x{word:04x} (idx {index}) at offset {offset}")]
    UnknownClassIndex {
        /// Full OLE path of the stream.
        stream: String,
        /// Offset of the frame word.
        offset: usize,
        /// The raw frame word (`0x8000 | idx`).
        word: u16,
        /// The class index (`word & 0x7fff`).
        index: u16,
    },

    /// A record frame names a class whose `Serialize` payload this decoder
    /// does not know.
    #[error("{stream}: unknown record class {class:?} at offset {offset}")]
    UnknownRecordClass {
        /// Full OLE path of the stream.
        stream: String,
        /// Offset of the payload start (after the frame).
        offset: usize,
        /// The class name from the frame.
        class: String,
    },

    /// A record appeared where only one specific class is valid: `CSubRohr`
    /// inside a `CRohrObj` sub-pipe list, `CSpriObj` in the `Sprinkler` list,
    /// `CExtElObj` in `ExtElem`, `CRohrObj` in a pipe list. A generic record
    /// parser would accept it; this typed decoder rejects it loudly instead of
    /// dropping it.
    #[error("{stream}: expected record class {expected}, found {class:?} at offset {offset}")]
    UnexpectedRecordClass {
        /// Full OLE path of the stream.
        stream: String,
        /// Offset of the record frame.
        offset: usize,
        /// The class expected at this position.
        expected: &'static str,
        /// The class name from the frame.
        class: String,
    },

    /// A record-count field is outside its plausible range; the guard prevents
    /// a corrupt count from making the parser run away over the whole stream.
    #[error("{stream}: {what} {value} out of range at offset {offset}")]
    CountOutOfRange {
        /// Full OLE path of the stream.
        stream: String,
        /// Offset of the count field.
        offset: usize,
        /// Which count (e.g. `Schutz count`, `Berechnung record count`).
        what: String,
        /// The offending value.
        value: i64,
    },

    /// A version-gated legacy code path that is not implemented (file versions
    /// < 200 for `Stempelfeld`/`Berechnung`; no known file takes them).
    #[error(
        "{what}: fileVersion {version} < 200 (legacy file version, \
         not supported)"
    )]
    LegacyPathUnsupported {
        /// Full OLE path of the stream.
        stream: String,
        /// The file version that triggered the legacy branch.
        version: i32,
        /// Which section refused (`Stempelfeld` or `Berechnung`).
        what: &'static str,
    },

    /// [`decode_report_json`](super::decode_report_json) needs the per-field log,
    /// but the file was decoded without `ReadOptions { field_log: true }`
    /// (the production decode carries no log).
    #[error(
        "{stream}: no field log — decode with `read_with_options`/\
         `read_bytes_with_options` and `ReadOptions {{ field_log: true }}` \
         before building the decode report"
    )]
    MissingFieldLog {
        /// Full OLE path of the stream whose log is missing.
        stream: String,
    },

    /// The decode report could not serialize one field (it would otherwise
    /// become JSON `null` silently).
    #[error("{stream}: cannot serialize field log entry: {message}")]
    JsonSerialization {
        /// Full OLE path of the stream being reported.
        stream: String,
        /// Underlying `serde_json` error message.
        message: String,
    },

    // ---- encoder ---------------------------------------------------------
    /// A model string cannot be represented in CP1252 — the encoding of every
    /// archive string on disk. Writing a replacement character instead would
    /// silently change the project.
    #[error("{stream}: string not encodable as CP1252 ({offenders:?}): {text:?}")]
    StringNotEncodable {
        /// Full OLE path of the stream being written.
        stream: String,
        /// The offending model string.
        text: String,
        /// The characters CP1252 cannot represent (for a quick diagnosis).
        offenders: String,
    },

    /// A stored count field disagrees with the number of records the model
    /// holds (e.g. `count = 3` but two `CRohrObj` records) — writing it would
    /// produce a stream the decoder cannot read back.
    #[error("{stream}: {what} is {field} but {actual} records are present")]
    CountMismatch {
        /// Full OLE path of the stream being written.
        stream: String,
        /// Which count (e.g. `pipe list count`).
        what: &'static str,
        /// The stored count.
        field: u32,
        /// Number of records actually present in the model.
        actual: usize,
    },

    /// A version-gated model field is absent (or has the wrong stored type)
    /// although the project's file version requires it. The decoder would
    /// read bytes that the encoder cannot produce from this model.
    #[error("{stream}: field {field} does not fit fileVersion {version} ({detail})")]
    FieldGate {
        /// Full OLE path of the stream being written.
        stream: String,
        /// Model field name (read-side name).
        field: &'static str,
        /// The project file version that gates this field.
        version: i32,
        /// What is wrong (absent, wrong int/double variant, wrong block
        /// length, …).
        detail: &'static str,
    },

    /// The model cannot be encoded as read: a variable-length block, a
    /// header word count or a length field disagrees with the layout the
    /// decoder would expect (e.g. a 5-entry `v>503` block in a project with an
    /// older file version).
    #[error("{stream}: cannot encode {what}: {detail}")]
    ModelShape {
        /// Full OLE path of the stream being written.
        stream: String,
        /// Which model part (`object header words`, `CAnlageDat blk1`, …).
        what: &'static str,
        /// What is wrong.
        detail: &'static str,
    },

    /// More distinct MFC record classes in one stream than a `0x8000|idx`
    /// frame can address (15-bit index).
    #[error("{stream}: too many record classes for the 15-bit class index")]
    ClassIndexOverflow {
        /// Full OLE path of the stream being written.
        stream: String,
    },

    /// I/O error while building or writing the `.SPR` container.
    #[error("cannot write OLE compound file ({path}): {source}")]
    ContainerWrite {
        /// Path of the `.SPR` file (or the synthetic in-memory path).
        path: String,
        /// Underlying `cfb`/`std::io` error.
        #[source]
        source: std::io::Error,
    },

    /// I/O error while writing the finished `.SPR` file to disk.
    #[error("I/O error writing {path}: {source}")]
    WriteIo {
        /// Path of the `.SPR` file.
        path: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
}
