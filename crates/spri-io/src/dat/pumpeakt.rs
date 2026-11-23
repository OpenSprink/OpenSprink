//! `PumpeAkt.DAT` — the pump operating-point file (German: *Pumpe aktuell*).
//!
//! The calculation program writes it; only the CAD side reads it back, taking
//! the **first line** verbatim into `Sprink.dat` line 29. The calculation
//! program itself never opens it for reading.
//!
//! Two shapes exist:
//!
//! * **single-line variant**: a single `%5i` field — the pump-curve id, the
//!   same value as `Sprink.dat` line 17 field 5 — and **no line terminator at
//!   all** (5 bytes: `"   31"`).
//! * **three-line variant**: always three lines — `%5i\n`, a curve line that
//!   is either empty or two concatenated `"%10.2f%10.2f%10.2f%5i%5i"` groups,
//!   and a third `%5i\n`. The known single-line file does *not* have this
//!   shape, so this path is not exercised by a known file.
//!
//! Field semantics of the curve grid (pressures/flows/points) are **open**.

use crate::dat::fields::{read_double, read_int, w_double, w_int};
use crate::dat::{decode_text, encode_text, DatError, Encoding, Result};

/// One `"%10.2f%10.2f%10.2f%5i%5i"` group of the three-line curve line
/// (40 characters).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PumpCurveGroup {
    /// Three grid values (pressures/flows — semantics open).
    pub values: [f64; 3],
    /// Two grid indices.
    pub indices: [i32; 2],
}

impl PumpCurveGroup {
    /// The group as its 40-character line fragment (no terminator).
    pub fn to_text(&self) -> String {
        format!(
            "{}{}{}{}{}",
            w_double(self.values[0], 10, 2),
            w_double(self.values[1], 10, 2),
            w_double(self.values[2], 10, 2),
            w_int(self.indices[0], 5),
            w_int(self.indices[1], 5),
        )
    }

    fn from_text(text: &[char], offset: usize) -> Self {
        Self {
            values: [
                read_double(text, offset, 10),
                read_double(text, offset + 10, 10),
                read_double(text, offset + 20, 10),
            ],
            indices: [
                read_int(text, offset + 30, 5),
                read_int(text, offset + 35, 5),
            ],
        }
    }
}

/// The curve line of the three-line variant: one or more 40-character groups.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PumpCurveGrid {
    /// The groups in file order (the writer emits exactly two).
    pub groups: Vec<PumpCurveGroup>,
}

/// A parsed `PumpeAkt.DAT`.
#[derive(Debug, Clone, PartialEq)]
pub enum PumpeAktDat {
    /// Single-line variant: a single `%5i` pump-curve id with **no** line
    /// terminator.
    Single {
        /// Pump-curve id (`%5i`, e.g. `31` in the known files).
        grid_id: i32,
    },
    /// Three-line variant: three lines.
    V523 {
        /// Line 1: `%5i` grid/grid-lookup id + 1.
        grid_id: i32,
        /// Line 2: the curve grid, or `None` for an empty line.
        curve: Option<PumpCurveGrid>,
        /// Line 3: `%5i` third index + 1.
        tail_id: i32,
    },
}

impl PumpeAktDat {
    /// Reads `PumpeAkt.DAT` from raw file bytes. The shape is detected from
    /// the presence of any line terminator.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let text = decode_text(bytes);
        if !text.contains('\n') && !text.contains('\r') {
            let chars: Vec<char> = text.chars().collect();
            if text.trim().is_empty() {
                return Err(DatError::Truncated("PumpeAkt.DAT grid id"));
            }
            return Ok(PumpeAktDat::Single {
                grid_id: read_int(&chars, 0, 5),
            });
        }
        let lines = super::sprink::split_lines(&text);
        if lines.len() < 3 {
            return Err(DatError::Truncated("PumpeAkt.DAT v5.23 shape (3 lines)"));
        }
        let first: Vec<char> = lines[0].chars().collect();
        let last: Vec<char> = lines[2].chars().collect();
        let curve_text: Vec<char> = lines[1].chars().collect();
        let curve = if lines[1].trim().is_empty() {
            None
        } else {
            let group_count = curve_text.len() / 40;
            if group_count * 40 != curve_text.len() {
                return Err(DatError::Malformed {
                    line_no: 2,
                    context: "PumpeAkt.DAT curve line",
                    message: format!(
                        "expected a multiple of 40 characters (2 × \
                         `%10.2f%10.2f%10.2f%5i%5i`), found {}",
                        curve_text.len()
                    ),
                });
            }
            let mut groups = Vec::new();
            let mut offset = 0;
            while offset < curve_text.len() {
                groups.push(PumpCurveGroup::from_text(&curve_text, offset));
                offset += 40;
            }
            Some(PumpCurveGrid { groups })
        };
        Ok(PumpeAktDat::V523 {
            grid_id: read_int(&first, 0, 5),
            curve,
            tail_id: read_int(&last, 0, 5),
        })
    }

    /// The pump-curve/grid id both variants start with.
    pub fn grid_id(&self) -> i32 {
        match self {
            PumpeAktDat::Single { grid_id } => *grid_id,
            PumpeAktDat::V523 { grid_id, .. } => *grid_id,
        }
    }

    /// Serialises back to file bytes.
    ///
    /// The `Single` shape deliberately has **no** trailing newline (the file is
    /// 5 bytes in the known files); the three-line shape always writes three
    /// CRLF-terminated lines.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.to_bytes_with(Encoding::Cp850)
    }

    /// [`PumpeAktDat::to_bytes`] with an explicit code page (the content is
    /// numeric ASCII, so the choice never matters for valid files).
    pub fn to_bytes_with(&self, encoding: Encoding) -> Result<Vec<u8>> {
        let text = match self {
            PumpeAktDat::Single { grid_id } => w_int(*grid_id, 5),
            PumpeAktDat::V523 {
                grid_id,
                curve,
                tail_id,
            } => {
                let curve_line = match curve {
                    Some(grid) => grid
                        .groups
                        .iter()
                        .map(PumpCurveGroup::to_text)
                        .collect::<String>(),
                    None => String::new(),
                };
                format!(
                    "{}\r\n{}\r\n{}\r\n",
                    w_int(*grid_id, 5),
                    curve_line,
                    w_int(*tail_id, 5)
                )
            }
        };
        encode_text(&text, encoding)
    }
}
