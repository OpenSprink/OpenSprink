//! `Rohre.dat` — the pipe-list report (German: *Rohrdatenliste*).
//!
//! The drawing add-in writes it; the calculation program **reads** it, skipping
//! the 7 header lines. It is never written back.
//!
//! ```text
//!  1–7   report page header (localised, free-form — stored verbatim)
//!  ≥8    one row per pipe of SPRINK.NEU:  <DN>  <len.m>  <Kennung>  <start>  <end>
//!        (terminated by the first blank line / the trailing form feed)
//!  EOF   form feed `\f` (the writer's page break, no line terminator of its own)
//! ```
//!
//! Rows are sorted by **DN descending, then length descending**, and within a
//! run of equal `(DN, length)` only the first row prints the two values — the
//! rest leave columns 8–26 blank. Those blank rows are *continuation* rows,
//! **not** zero-diameter pipes; the reader parses them as `DN 0 / len 0`,
//! which is harmless because the pipe lengths are aggregated from the pipe
//! objects anyway.
//!
//! German: *Durchmesser* (diameter), *Kennung* (designation),
//! *Anfangsknoten* (start node), *Endknoten* (end node).

use crate::dat::fields::{read_double, read_int, read_str, w_double, w_int};
use crate::dat::{decode_text, encode_text, DatError, Encoding, Result};

/// Number of report header lines skipped before the first row.
const HEADER_LINES: usize = 7;

/// One data row of `Rohre.dat` (69 characters).
#[derive(Debug, Clone, PartialEq)]
pub struct RohreRow {
    /// Durchmesser (DN) [mm]; `0` on a continuation row (values suppressed).
    pub dn: i32,
    /// Länge [m]; `0.0` on a continuation row.
    pub length_m: f64,
    /// `false` when this row repeats the previous `(DN, length)` run and the
    /// two value columns are therefore blank.
    pub values_printed: bool,
    /// Kennung (designation), e.g. `Z 3-1` = type letter, Nummer, UnterNummer.
    pub kennung: String,
    /// Anfangsknoten (start node).
    pub start_node: i32,
    /// Endknoten (end node).
    pub end_node: i32,
}

impl RohreRow {
    /// A row that prints its DN/length values.
    pub fn with_values(
        dn: i32,
        length_m: f64,
        kennung: impl Into<String>,
        start_node: i32,
        end_node: i32,
    ) -> Self {
        Self {
            dn,
            length_m,
            values_printed: true,
            kennung: kennung.into(),
            start_node,
            end_node,
        }
    }

    /// Serialises the row (no line terminator).
    pub fn to_line(&self) -> String {
        if self.values_printed {
            format!(
                "         {}      {}   {:<9}      {}           {}     ",
                w_int(self.dn, 3),
                w_double(self.length_m, 9, 3),
                self.kennung,
                w_int(self.start_node, 4),
                w_int(self.end_node, 4),
            )
        } else {
            // 30 blank columns in place of the DN/length pair (the writer
            // emits a 29-space literal plus format (b)'s own leading space),
            // then the same tail.
            format!(
                "{}{:<9}      {}           {}     ",
                " ".repeat(30),
                self.kennung,
                w_int(self.start_node, 4),
                w_int(self.end_node, 4),
            )
        }
    }

    /// Parses one row using the fixed offsets: DN `Mid(8,4)`, length
    /// `(18,9)`, name `Mid(30,10)`, node 1 `Mid(45,4)`, node 2 `Mid(60,4)`.
    fn from_line(line: &[char], line_no: usize) -> Result<Self> {
        if line.len() < 64 {
            return Err(DatError::Malformed {
                line_no,
                context: "Rohre.dat row",
                message: format!("expected at least 64 characters, found {}", line.len()),
            });
        }
        let dn_field = super::fields::slice(line, 9, 3);
        let len_field = super::fields::slice(line, 18, 9);
        Ok(Self {
            dn: read_int(line, 8, 4),
            length_m: read_double(line, 18, 9),
            values_printed: !dn_field.trim().is_empty() || !len_field.trim().is_empty(),
            kennung: read_str(line, 30, 10),
            start_node: read_int(line, 45, 4),
            end_node: read_int(line, 60, 4),
        })
    }
}

/// A parsed `Rohre.dat`.
#[derive(Debug, Clone, PartialEq)]
pub struct RohreDat {
    /// The 7 report header lines, verbatim (localised free text — the header
    /// formats are free-form).
    pub header: Vec<String>,
    /// The pipe rows in file order.
    pub rows: Vec<RohreRow>,
    /// Whether the file ends with the writer's form-feed page break (`\f`).
    pub form_feed: bool,
}

impl RohreDat {
    /// Reads `Rohre.dat` from raw file bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let text = decode_text(bytes);
        let lines = super::sprink::split_lines(&text);
        if lines.len() < HEADER_LINES {
            return Err(DatError::Truncated("Rohre.dat header (7 lines)"));
        }
        let header = lines[..HEADER_LINES]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let mut rows = Vec::new();
        let mut form_feed = false;
        for (index, line) in lines.iter().enumerate().skip(HEADER_LINES) {
            if line.trim_end().is_empty() {
                // The reader stops at the first blank line; the writer's
                // trailing `\f` is whitespace, so it terminates the loop here.
                form_feed = line.contains('\u{000C}');
                break;
            }
            rows.push(RohreRow::from_line(
                &line.chars().collect::<Vec<_>>(),
                index + 1,
            )?);
        }
        Ok(Self {
            header,
            rows,
            form_feed,
        })
    }

    /// Recomputes [`RohreRow::values_printed`] from the `(DN, length)` runs —
    /// useful when rows were assembled by hand instead of read from a file.
    pub fn recompute_suppression(&mut self) {
        let mut previous: Option<(i32, u64)> = None;
        for row in &mut self.rows {
            let key = (row.dn, row.length_m.to_bits());
            row.values_printed = previous != Some(key);
            previous = Some(key);
        }
    }

    /// Serialises back to file bytes (CRLF after every header line and row,
    /// optional trailing form feed).
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.to_bytes_with(Encoding::Cp850)
    }

    /// [`RohreDat::to_bytes`] with an explicit code page for the header text.
    pub fn to_bytes_with(&self, encoding: Encoding) -> Result<Vec<u8>> {
        let mut out = String::new();
        for line in &self.header {
            out.push_str(line);
            out.push_str("\r\n");
        }
        for row in &self.rows {
            out.push_str(&row.to_line());
            out.push_str("\r\n");
        }
        if self.form_feed {
            out.push('\u{000C}');
        }
        encode_text(&out, encoding)
    }
}
