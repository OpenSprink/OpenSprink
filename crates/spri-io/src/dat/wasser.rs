//! `WASSER.DAT` — the hydraulic results file (German: *Wasser* = water).
//!
//! Written by the calculation program and read back by the drawing add-in.
//!
//! ```text
//!  %4i %4i %8.1f  %9.4f %9.4f %9.4f     one line per pipe with results
//!  %4i%5i                               terminator / worst-element marker
//!  %9.3f                                trailer 1
//!  %9.3f                                trailer 2
//! ```
//!
//! Properties of the format:
//!
//! * two `%9.3f` summary lines follow the terminator; the reading add-in stops
//!   at the terminator and never sees them (meaning open);
//! * the velocity field is a **magnitude ≥ 0** in observed files; direction
//!   comes from `Q`/`dp`, not from `v`;
//! * the marker line is written on *successful* runs too and uses the
//!   **pre-move (input) sprinkler numbering** while the records use the
//!   transformed numbering;
//! * pipes without results (the format-D zero stubs) produce no line, so
//!   `records = SPRINK.NEU pipes − format-D stubs`.
//!
//! The known files carry **signed** flows in stored orientation; the newer
//! writer swaps nodes and negates `Q`/`dp` when the flow is negative. This
//! reader/writer stores the file's own bytes, so both shapes round-trip.
//!
//! German: *Durchfluss* (flow), *Druck* (pressure), *Druckverlust* (pressure
//! loss), *Geschwindigkeit* (velocity), *Knoten* (node).

use crate::dat::fields::{w_double, w_int};
use crate::dat::{decode_text, encode_text, DatError, Encoding, Result};

/// One pipe result line of `WASSER.DAT`.
#[derive(Debug, Clone, PartialEq)]
pub struct WasserRecord {
    /// First node (1-based).
    pub node_a: i32,
    /// Second node (1-based).
    pub node_b: i32,
    /// Flow `Q` [l/min] — **signed** in the known files (direction comes from
    /// this field, never from the velocity).
    pub flow_l_min: f64,
    /// Pressure `p` at node B [bar], including the elevation head.
    pub pressure_at_node_b_bar: f64,
    /// Pressure loss `Δp` from A to B [bar] (friction only; the height
    /// difference lives in `p`).
    pub pressure_loss_a_to_b_bar: f64,
    /// Velocity `v` [m/s], a magnitude ≥ 0 in observed files.
    pub velocity_m_s: f64,
}

impl WasserRecord {
    /// The line as the writer emits it, without the terminator.
    pub fn to_line(&self) -> String {
        format!(
            "{} {} {}  {} {} {}",
            w_int(self.node_a, 4),
            w_int(self.node_b, 4),
            w_double(self.flow_l_min, 8, 1),
            w_double(self.pressure_at_node_b_bar, 9, 4),
            w_double(self.pressure_loss_a_to_b_bar, 9, 4),
            w_double(self.velocity_m_s, 9, 4),
        )
    }

    fn from_parts(parts: &[&str], line_no: usize) -> Result<Self> {
        // The caller only invokes this for exactly six fields.
        let field = |index: usize| -> Result<&str> {
            parts
                .get(index)
                .copied()
                .ok_or(DatError::Truncated("WASSER.DAT record"))
        };
        Ok(Self {
            node_a: parse_i32(field(0)?, line_no, "WASSER.DAT record")?,
            node_b: parse_i32(field(1)?, line_no, "WASSER.DAT record")?,
            flow_l_min: parse_f64(field(2)?, line_no)?,
            pressure_at_node_b_bar: parse_f64(field(3)?, line_no)?,
            pressure_loss_a_to_b_bar: parse_f64(field(4)?, line_no)?,
            velocity_m_s: parse_f64(field(5)?, line_no)?,
        })
    }
}

/// A parsed `WASSER.DAT`.
#[derive(Debug, Clone, PartialEq)]
pub struct WasserDat {
    /// The per-pipe result lines, in file order.
    pub records: Vec<WasserRecord>,
    /// First field of the terminator line: the marker node (written on
    /// successful runs, in the *input* numbering).
    pub marker_node: i32,
    /// Second field of the terminator line (always `0`, the ARX contract).
    pub marker_second: i32,
    /// The two `%9.3f` summary lines after the terminator. Meaning open.
    pub trailing: Vec<f64>,
}

impl WasserDat {
    /// Reads `WASSER.DAT` from raw file bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let text = decode_text(bytes);
        let lines = super::sprink::split_lines(&text);
        let mut records = Vec::new();
        let mut marker_node = None;
        let mut marker_second = 0;
        let mut trailing = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let line_no = index + 1;
            if line.trim().is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if marker_node.is_none() {
                match parts.len() {
                    6 => records.push(WasserRecord::from_parts(&parts, line_no)?),
                    2 => {
                        marker_node = Some(parse_i32(parts[0], line_no, "terminator")?);
                        marker_second = parse_i32(parts[1], line_no, "terminator")?;
                    }
                    other => {
                        return Err(DatError::Malformed {
                            line_no,
                            context: "WASSER.DAT",
                            message: format!(
                                "expected 6 fields (record) or 2 (terminator), found {other}"
                            ),
                        });
                    }
                }
            } else {
                // Everything after the terminator is a `%9.3f` trailer.
                let token = parts
                    .first()
                    .ok_or(DatError::Truncated("WASSER.DAT trailer"))?;
                trailing.push(parse_f64(token, line_no)?);
            }
        }
        Ok(Self {
            records,
            marker_node: marker_node.ok_or(DatError::Missing("WASSER.DAT terminator line"))?,
            marker_second,
            trailing,
        })
    }

    /// Serialises back to file bytes (CRLF after every line).
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.to_bytes_with(Encoding::Cp850)
    }

    /// [`WasserDat::to_bytes`] with an explicit code page (content is numeric
    /// ASCII, so the choice never matters for valid files).
    pub fn to_bytes_with(&self, encoding: Encoding) -> Result<Vec<u8>> {
        let mut out = String::new();
        for record in &self.records {
            out.push_str(&record.to_line());
            out.push_str("\r\n");
        }
        out.push_str(&format!(
            "{}{}\r\n",
            w_int(self.marker_node, 4),
            w_int(self.marker_second, 5)
        ));
        for value in &self.trailing {
            out.push_str(&w_double(*value, 9, 3));
            out.push_str("\r\n");
        }
        encode_text(&out, encoding)
    }
}

/// Strict `atoi` over a whitespace-separated token (rejects non-integers so a
/// malformed record cannot be silently read as `0`).
fn parse_i32(token: &str, line_no: usize, context: &'static str) -> Result<i32> {
    let text = token.trim();
    let digits = text
        .strip_prefix('-')
        .or_else(|| text.strip_prefix('+'))
        .unwrap_or(text);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(DatError::Malformed {
            line_no,
            context,
            message: format!("not an integer: {token:?}"),
        });
    }
    text.parse::<i32>().map_err(|_| DatError::Malformed {
        line_no,
        context,
        message: format!("integer out of range: {token:?}"),
    })
}

/// Strict `atof` over a token (German decimal commas accepted).
fn parse_f64(token: &str, line_no: usize) -> Result<f64> {
    token
        .trim()
        .replace(',', ".")
        .parse::<f64>()
        .map_err(|_| DatError::Malformed {
            line_no,
            context: "WASSER.DAT number",
            message: format!("not a number: {token:?}"),
        })
}
