//! `FERTIG.DAT` — the "calculation finished" flag file (German: *fertig* =
//! done).
//!
//! The file holds a single `Error No : %i` line. The reader only uses the
//! first `%s` token and does not branch on the number.
//!
//! A known file is exactly `Error No : 0\r\n` — 14 bytes, no BOM, one line.
//! A newer layout adds a UTF-8 BOM and an optional second line.
//!
//! Error codes: `0` ok, `-1` read failed, `-2` pre-check failed, `-21`,
//! otherwise the solver's own code.

use crate::dat::{decode_text, encode_text, DatError, Encoding, Result};

/// A parsed `FERTIG.DAT`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FertigDat {
    /// The `%i` of `"Error No : %i"` (`0` = success).
    pub error_no: i32,
    /// Any additional lines (the newer layout writes an optional second line;
    /// the older one never does). Kept verbatim so a rewrite is byte-exact.
    pub extra_lines: Vec<String>,
}

impl FertigDat {
    /// Creates the file content for a run result.
    pub fn new(error_no: i32) -> Self {
        Self {
            error_no,
            extra_lines: Vec::new(),
        }
    }

    /// Reads `FERTIG.DAT` from raw file bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let text = decode_text(bytes);
        let lines = super::sprink::split_lines(&text);
        let first = lines.first().ok_or(DatError::Truncated("FERTIG.DAT"))?;
        let rest = first
            .strip_prefix("Error No :")
            .ok_or_else(|| DatError::Malformed {
                line_no: 1,
                context: "FERTIG.DAT",
                message: format!("expected `Error No : <int>`, found {first:?}"),
            })?;
        let number: Vec<char> = rest.trim().chars().collect();
        let error_no = crate::dat::fields::read_int(&number, 0, number.len());
        Ok(Self {
            error_no,
            extra_lines: lines.iter().skip(1).map(|s| (*s).to_string()).collect(),
        })
    }

    /// Serialises back to file bytes (`"Error No : %i\r\n"` + extra lines).
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.to_bytes_with(Encoding::Cp850)
    }

    /// [`FertigDat::to_bytes`] with an explicit code page (content is ASCII).
    pub fn to_bytes_with(&self, encoding: Encoding) -> Result<Vec<u8>> {
        let mut out = format!("Error No : {}\r\n", self.error_no);
        for line in &self.extra_lines {
            out.push_str(line);
            out.push_str("\r\n");
        }
        encode_text(&out, encoding)
    }
}
