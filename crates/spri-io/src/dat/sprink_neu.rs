//! `SPRINK.NEU` — the transformed hand-back file written after reading
//! `Sprink.dat` (German: *neu* = new).
//!
//! It is a write-only hand-back for the CAD side, which also does not read it.
//! This module therefore provides a **reader only**.
//!
//! Content = the record section of `Sprink.dat` after the network transform:
//!
//! * every sprinkler is moved to a fresh node appended after the drawing's
//!   nodes, and a format-B Zuleitung stub is inserted in the branch section;
//! * the `*` markers of the branch records touching sprinkler nodes are blanked;
//! * the base pipe records keep their order and content, but every line is
//!   **re-serialised** with an 8-character spacer:
//!   - format A/C/stub: 8 spaces **after** column 92 (A 93→101, C 98→106,
//!     the `%5i` moving from column 93 to 101, B-stub tail ` `),
//!   - format D and sprinkler records: an 8-space **prefix** (node columns
//!     shift by +8, so column 10 is no longer `P`/`S`),
//!   - one final line of 8 spaces at EOF;
//! * one format-D record in the known data (e.g. `140  139`) happens to carry
//!   **no** prefix — why is open, so this reader simply accepts both shapes.
//!
//! Because the field offsets 0…92 stay valid for A/C/B/stub records, stripping
//! the prefix is all a re-reader needs; that is what this module does.
//!
//! German: *Strangrohr* (branch pipe), *Zuleitung* (supply pipe),
//! *Knoten* (node), *Sprinkler*.

use crate::dat::sprink::{parse_record, PipeKind, PipeRecord, Record, SprinklerRecord};
use crate::dat::{decode_text, DatError, Result};

/// A parsed `SPRINK.NEU`.
#[derive(Debug, Clone, PartialEq)]
pub struct SprinkNeu {
    /// All record lines in file order (the 8-character spacer already
    /// stripped from the affected records).
    pub records: Vec<Record>,
    /// The final blank line, verbatim (the known files end with 8 spaces).
    pub trailer: Option<String>,
}

impl SprinkNeu {
    /// Reads `SPRINK.NEU` from raw file bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let text = decode_text(bytes);
        let lines = super::sprink::split_lines(&text);
        let mut records = Vec::new();
        let mut trailer = None;
        for (index, line) in lines.iter().enumerate() {
            let line_no = index + 1;
            if line.trim_end().is_empty() {
                trailer = Some((*line).to_string());
                break;
            }
            let stripped = strip_spacer(line);
            let chars: Vec<char> = stripped.chars().collect();
            records.push(parse_record(&chars, line_no, None)?);
        }
        Ok(Self { records, trailer })
    }

    /// All pipe records in file order.
    pub fn pipes(&self) -> impl Iterator<Item = &PipeRecord> {
        self.records.iter().filter_map(Record::pipe)
    }

    /// All sprinkler records in file order.
    pub fn sprinklers(&self) -> impl Iterator<Item = &SprinklerRecord> {
        self.records.iter().filter_map(Record::sprinkler)
    }

    /// Number of format-D stubs (these produce no `WASSER.DAT` line).
    pub fn stub_count(&self) -> usize {
        self.pipes().filter(|p| p.kind == PipeKind::Stub).count()
    }
}

/// Removes the 8-character spacer prefixed to format-D and sprinkler records.
///
/// Detection: column 10 is not `P`/`S` while column 18 is.
fn strip_spacer(line: &str) -> &str {
    let nth = |index: usize| line.chars().nth(index);
    let unprefixed = matches!(nth(10), Some('P') | Some('S'));
    let prefixed = matches!(nth(18), Some('P') | Some('S'));
    if line.chars().count() > 19 && !unprefixed && prefixed {
        // The spacer is 8 blanks — 8 bytes *and* 8 characters here, so the
        // byte index of the 9th character is where the record starts.
        let start = line
            .char_indices()
            .nth(8)
            .map(|(index, _)| index)
            .unwrap_or(line.len());
        &line[start..]
    } else {
        line
    }
}

/// Convenience: the raw record list (alias kept close to the other readers).
impl SprinkNeu {
    /// True when the file ended with the 8-space trailer line.
    pub fn has_trailer(&self) -> bool {
        self.trailer.is_some()
    }

    /// Fails when a record is not of the expected kind — used by the
    /// cross-check tests.
    pub fn expect_pipe(&self, index: usize) -> Result<&PipeRecord> {
        self.records
            .get(index)
            .and_then(Record::pipe)
            .ok_or(DatError::Missing("SPRINK.NEU pipe record"))
    }
}
