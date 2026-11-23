//! `FormSt.dat` — the fitting list report (German: *Formstückliste*).
//!
//! The drawing add-in writes it; the calculation program **reads** it, skipping
//! the 7 header lines and then tokenising each row from the right.
//!
//! ```text
//!  1–7   report page header (localised, free-form — stored verbatim)
//!  ≥8    one row per (fitting type, diameter combination):
//!        `      %4i   <name padded to 18>     %3i         %3i         %3i     `
//!        (terminated by the first blank line / the trailing form feed)
//!  EOF   form feed `\f`
//! ```
//!
//! The first token is **`Anzahl`** — how many fittings of this type/diameter
//! combination the project uses — not a key. The three numbers are the fitting
//! diameters 1–3 [mm].
//!
//! The reader scans from the right for the third run of spaces (`n = 3`;
//! `n = 4` only when line 28 field 7 is 1, which no writer produces — that
//! legacy mode is not modelled here) and splits the head into `Anzahl` +
//! name. The display name is written **centred in 18 columns** with the extra
//! space of an odd gap on the left — that is what all eight padding formats of
//! `displayName` produce, e.g.
//! `Winkel` → `      Winkel      `, `Bogen` → `       Bogen      `.
//!
//! German: *Anzahl* (quantity/count), *Durchmesser* (diameter), *Durchm.* (abbr.).

use crate::dat::fields::{read_int, w_int};
use crate::dat::{decode_text, encode_text, DatError, Encoding, Result};

/// Number of report header lines skipped before the first entry.
const HEADER_LINES: usize = 7;

/// Width of the padded display-name column (18 characters).
const NAME_WIDTH: usize = 18;

/// One entry of `FormSt.dat` (a 68-character row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormStEntry {
    /// Anzahl — number of fittings of this type/diameter combination used in
    /// the project.
    pub anzahl: i32,
    /// Display name (Typ), e.g. `Winkel`, `Bogen`, `T-Stück`, `Schieber`,
    /// `Klappe`, `Naßalarmventil`, `Trockenalarmventil`, `Kreuzstück`. Empty
    /// names are legal (one occurs in the known files).
    pub name: String,
    /// 1. Durchm. (first diameter) [mm].
    pub diameter1: i32,
    /// 2. Durchm. (second diameter) [mm].
    pub diameter2: i32,
    /// 3. Durchm. (third diameter) [mm].
    pub diameter3: i32,
}

impl FormStEntry {
    /// Creates an entry; the name is centred into the 18-column display field
    /// on write.
    pub fn new(anzahl: i32, name: impl Into<String>, d1: i32, d2: i32, d3: i32) -> Self {
        Self {
            anzahl,
            name: name.into(),
            diameter1: d1,
            diameter2: d2,
            diameter3: d3,
        }
    }

    /// The display name centred in 18 columns (extra space on the left).
    fn padded_name(&self) -> String {
        let len = self.name.chars().count();
        if len >= NAME_WIDTH {
            return self.name.clone();
        }
        let gap = NAME_WIDTH - len;
        let left = gap.div_ceil(2);
        format!(
            "{}{}{}",
            " ".repeat(left),
            self.name,
            " ".repeat(gap - left)
        )
    }

    /// Serialises the row (no line terminator).
    pub fn to_line(&self) -> String {
        format!(
            "      {:>4}   {}     {:>3}         {:>3}         {:>3}     ",
            w_int(self.anzahl, 4),
            self.padded_name(),
            w_int(self.diameter1, 3),
            w_int(self.diameter2, 3),
            w_int(self.diameter3, 3),
        )
    }

    /// Parses one row with the fixed structure the writer emits; the numeric
    /// tail is 27 characters wide
    /// (3 fields of 3 separated by two 9-space gaps) behind 5 trailing blanks.
    fn from_line(line: &[char], line_no: usize) -> Result<Self> {
        let raw: String = line.iter().collect();
        let trimmed = raw.trim_end();
        let width = trimmed.chars().count();
        if width < 40 {
            return Err(DatError::Malformed {
                line_no,
                context: "FormSt.dat row",
                message: format!("expected at least 40 characters, found {width}"),
            });
        }
        let tail_start = width - 27;
        if !(10..13).all(|i| line[i] == ' ') {
            return Err(DatError::Malformed {
                line_no,
                context: "FormSt.dat row",
                message: "expected three blanks between the count and the name".to_string(),
            });
        }
        Ok(Self {
            anzahl: read_int(line, 6, 4),
            name: line[13..tail_start]
                .iter()
                .collect::<String>()
                .trim()
                .to_string(),
            diameter1: read_int(line, tail_start, 3),
            diameter2: read_int(line, tail_start + 12, 3),
            diameter3: read_int(line, tail_start + 24, 3),
        })
    }
}

/// A parsed `FormSt.dat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormStDat {
    /// The 7 report header lines, verbatim (localised free text — the header
    /// formats are free-form).
    pub header: Vec<String>,
    /// The fitting entries in file order.
    pub entries: Vec<FormStEntry>,
    /// Whether the file ends with the writer's form-feed page break (`\f`).
    pub form_feed: bool,
}

impl FormStDat {
    /// Reads `FormSt.dat` from raw file bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let text = decode_text(bytes);
        let lines = super::sprink::split_lines(&text);
        if lines.len() < HEADER_LINES {
            return Err(DatError::Truncated("FormSt.dat header (7 lines)"));
        }
        let header = lines[..HEADER_LINES]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let mut entries = Vec::new();
        let mut form_feed = false;
        for (index, line) in lines.iter().enumerate().skip(HEADER_LINES) {
            if line.trim_end().is_empty() {
                form_feed = line.contains('\u{000C}');
                break;
            }
            entries.push(FormStEntry::from_line(
                &line.chars().collect::<Vec<_>>(),
                index + 1,
            )?);
        }
        Ok(Self {
            header,
            entries,
            form_feed,
        })
    }

    /// Sum of all `Anzahl` values — equals the summed packed fitting counts of
    /// the `A`/`C` pipe records of the matching `Sprink.dat`.
    pub fn total_uses(&self) -> i64 {
        self.entries.iter().map(|e| i64::from(e.anzahl)).sum()
    }

    /// Serialises back to file bytes (CRLF after every header line and row).
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.to_bytes_with(Encoding::Cp850)
    }

    /// [`FormStDat::to_bytes`] with an explicit code page for the header and
    /// name text (the known files are CP850: `ü = 0x81`, `ä = 0x84`,
    /// `ß = 0xDF`).
    pub fn to_bytes_with(&self, encoding: Encoding) -> Result<Vec<u8>> {
        let mut out = String::new();
        for line in &self.header {
            out.push_str(line);
            out.push_str("\r\n");
        }
        for entry in &self.entries {
            out.push_str(&entry.to_line());
            out.push_str("\r\n");
        }
        if self.form_feed {
            out.push('\u{000C}');
        }
        encode_text(&out, encoding)
    }
}
