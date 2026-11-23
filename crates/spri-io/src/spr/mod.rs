//! `.SPR` decoder.
//!
//! Produces a **lossless, typed decode** of the OLE/CFB `.SPR` project
//! container: every stream of every project, every version-gated field,
//! nothing dropped — errors carry stream name + byte offset and any
//! unconsumed byte fails the decode.
//!
//! The decoder walks the container, applies the version gates, reads the
//! field lists and enforces exact consumption of every stream.
//! Mapping onto `spri-model` is a separate layer; this module has no
//! dependency on it.
//!
//! Public entry points:
//! * [`read`] / [`read_bytes`] — decode a file / an in-memory buffer into
//!   [`SprFile`];
//! * [`summary`] — per-stream counts for the `spri-cli`;
//! * [`decode_report_json`] — raw-decode JSON (used by the differential
//!   test and useful for debugging).
//!
//! String encoding is CP1252 (`encoding_rs`), the codepage of the ANSI
//! `[BYTE len][chars]` archive strings.

mod decode;
mod encode;
mod error;
mod model;
mod reader;
pub mod report;
mod writer;

#[cfg(test)]
mod encode_tests;
pub(crate) mod template;
#[cfg(test)]
mod tests;

pub use error::SprError;
pub use model::{
    BerechnungGroup, BerechnungRow, CAnlageDat, CExtElObj, CGittMax, COutFlagsArray, CProjDat,
    CRohrObj, CSchutzObj, CSpriObj, CSprinkCalc, CSubRohr, ContentsStream, DruckseitenStream,
    ExtElemStream, IntOrDouble, ObjHeader, PipeListStream, ProjTailRow, ProjectStream,
    ProjektdatenStream, ProjektdatenTail, SchutzRow, SprFile, SprProject, SprRef, SprinklerStream,
    StreamKind, VersionStream,
};
pub use reader::{FieldLog, StreamLog};
pub use report::decode_report_json;

use std::path::Path;

/// Options controlling a decode run.
///
/// The production path ([`read`] / [`read_bytes`]) uses
/// [`ReadOptions::default`] — **no field log**: the reader skips every
/// `push`, never stringifies a field name (names are passed as
/// [`fmt::Display`](std::fmt::Display) values) and never builds a
/// `serde_json::Value`, so decoding 100k+ segments carries no per-field
/// overhead. The typed model holds only `size` (stream length) plus an
/// `Option<StreamLog>` that is `None` in this mode.
///
/// The differential test and [`decode_report_json`] need
/// `ReadOptions { field_log: true }` via [`read_with_options`] /
/// [`read_bytes_with_options`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadOptions {
    /// Record every field read into a [`StreamLog`] (name/type/value/
    /// offset). Default: `false`.
    pub field_log: bool,
}

impl ReadOptions {
    /// Decode with the per-field log captured (needed by
    /// [`decode_report_json`] and the differential test).
    pub fn with_field_log() -> Self {
        ReadOptions { field_log: true }
    }
}

/// Reads and fully decodes the `.SPR` file at `path` **without** a field
/// log (production default; see [`ReadOptions`]).
///
/// # Errors
///
/// [`SprError`] for I/O problems, non-OLE files, unknown streams/classes,
/// short reads, version-gated legacy paths that the format does not define
/// (`fileVersion < 200`), and **any** leftover byte in any stream
/// (stream name + byte offset included).
pub fn read<P: AsRef<Path>>(path: P) -> Result<SprFile, SprError> {
    read_with_options(path, ReadOptions::default())
}

/// [`read`] with explicit [`ReadOptions`]; `field_log: true` captures the
/// per-field log required by [`decode_report_json`].
pub fn read_with_options<P: AsRef<Path>>(
    path: P,
    options: ReadOptions,
) -> Result<SprFile, SprError> {
    decode::read_file(path.as_ref(), options)
}

/// Decodes a `.SPR` file held in memory **without** a field log — the
/// `&[u8]` variant of [`read`].
///
/// The error semantics are identical; container errors report the synthetic
/// path `<in-memory .SPR bytes>`.
pub fn read_bytes(bytes: &[u8]) -> Result<SprFile, SprError> {
    read_bytes_with_options(bytes, ReadOptions::default())
}

/// [`read_bytes`] with explicit [`ReadOptions`]; `field_log: true`
/// captures the per-field log required by [`decode_report_json`].
pub fn read_bytes_with_options(bytes: &[u8], options: ReadOptions) -> Result<SprFile, SprError> {
    decode::read_bytes(bytes, options)
}

/// Encodes a decoded [`SprFile`] back into a complete `.SPR` file (CFB v3)
/// and returns the bytes.
///
/// Every stream payload is written field for field in the order the decoder
/// reads it, honouring all version gates; the CFB container is rebuilt with
/// the `cfb` crate. Stream contents are byte-exact for every decoded file
/// (the encoder tests assert this); the container's sector allocation need
/// not be identical to that of the program that wrote the file, which does
/// not matter — the loader looks sections up by name.
///
/// # Errors
///
/// [`SprError`] for model values that cannot be represented on the wire
/// (string not encodable as CP1252, a gated field missing, a count that
/// disagrees with its record vector, legacy `< 200` streams the format does
/// not define) and for container I/O failures.
pub fn write_bytes(file: &SprFile) -> Result<Vec<u8>, SprError> {
    writer::write_container(file)
}

/// Encodes `file` and writes the result to `path` — the file form of
/// [`write_bytes`].
///
/// # Errors
///
/// The errors of [`write_bytes`], plus [`SprError::WriteIo`] when the file
/// cannot be written.
pub fn write<P: AsRef<Path>>(path: P, file: &SprFile) -> Result<(), SprError> {
    writer::write_file(path.as_ref(), file)
}

/// One-line-per-stream summary of a decoded file: the record/entity counts
/// of every stream.
///
/// The output is deterministic (project streams in stored order, counts
/// derived from the typed model), e.g.:
///
/// ```text
/// PROJEKT 1 (fileVersion 425), 13 streams
///   Version              version 425 (8 B)
///   Strangrohre          61 pipes, 366 segments (42248 B)
///   Sprinkler            9 types (2760 B)
///   Berechnung           461 rows (63864 B)
/// ```
pub fn summary(file: &SprFile) -> String {
    use model::StreamKind;

    let mut out = String::new();
    if file.root_contents.is_some() {
        out.push_str("Contents              empty (0 B)\n");
    }
    for proj in &file.projects {
        out.push_str(&format!(
            "{} (fileVersion {}), {} streams\n",
            proj.name,
            proj.file_version,
            proj.streams.len()
        ));
        for ps in &proj.streams {
            let name = ps.path.rsplit('/').next().unwrap_or(ps.path.as_str());
            let (label, count) = match &ps.kind {
                StreamKind::Empty => ("empty".to_string(), "0 B".to_string()),
                StreamKind::Contents(_) => ("empty".to_string(), "0 B".to_string()),
                StreamKind::Version(s) => (
                    format!("version {}", s.data_version),
                    format!("{} B", s.size),
                ),
                StreamKind::Projektdaten(s) => (
                    format!(
                        "{} DN-table rows",
                        s.tail.as_ref().map_or(0, |t| t.rows.len())
                    ),
                    format!("{} B", s.size),
                ),
                StreamKind::Stempelfeld(s) => {
                    ("1 stamp record".to_string(), format!("{} B", s.size))
                }
                StreamKind::Schutz(s) => (
                    format!("{} coverage rows", s.rows.len()),
                    format!("{} B", s.size),
                ),
                StreamKind::Sprinkler(s) => (
                    format!("{} types", s.records.len()),
                    format!("{} B", s.size),
                ),
                StreamKind::ExtElem(s) => (
                    format!("{} elements", s.elements.len()),
                    format!("{} B", s.size),
                ),
                StreamKind::PipeList(s) => {
                    let segs: usize = s.pipes.iter().map(|p| p.sub_pipes.len()).sum();
                    (
                        format!("{} pipes, {} segments", s.pipes.len(), segs),
                        format!("{} B", s.size),
                    )
                }
                StreamKind::Kennungen(s) => (
                    format!("{} names, {} flags", s.strings.len(), s.flags.len()),
                    format!("{} B", s.size),
                ),
                StreamKind::Druckseiten(s) => {
                    (format!("{} pages", s.pages.len()), format!("{} B", s.size))
                }
                StreamKind::Berechnung(s) => {
                    (format!("{} rows", s.rows.len()), format!("{} B", s.size))
                }
            };
            out.push_str(&format!("  {name:<20} {label} ({count})\n"));
        }
    }
    out
}

/// The empty export project (for tools and tests).
#[doc(hidden)]
pub fn template_for_tools() -> SprFile {
    template::empty_project()
}
