//! Typed, lossless readers **and** writers for the calculation exchange files
//! (Austauschdateien) that the drawing add-in writes and the calculation
//! program reads and writes.
//!
//! | file | struct | direction |
//! |---|---|---|
//! | `Sprink.dat` | [`SprinkDat`] | read + write (two layout variants) |
//! | `Rohre.dat` | [`RohreDat`] | read + write |
//! | `PumpeAkt.DAT` | [`PumpeAktDat`] | read + write |
//! | `FormSt.dat` | [`FormStDat`] | read + write |
//! | `WASSER.DAT` | [`WasserDat`] | read (+ write, for round-trip tests) |
//! | `FERTIG.DAT` | [`FertigDat`] | read (+ write, for round-trip tests) |
//! | `SPRINK.NEU` | [`SprinkNeu`] | read only |
//!
//! The file → struct mapping table lives in the README next to this file.
//!
//! German terms are kept next to the English ones in every doc comment, e.g.
//! *Rohr* (pipe), *Strangrohr* (branch pipe), *Zuleitung* (supply pipe),
//! *Formstück* (fitting), *Knoten* (node), *Einmassepunkt* (feeding point).
//!
//! **Text encoding.** Readers apply the exchange-file decoding: UTF-8 `C3 xx`
//! sequences through a small table, then the CP850→CP1252 umlaut
//! replacements, then CP1252. Writers default to [`Encoding::Cp850`], which
//! reproduces the older files byte for byte; [`Encoding::Cp1252`] writes the
//! ANSI code page.
//!
//! **Line endings.** All files are Windows CRT text-mode output: every line ends
//! with `\r\n`. A source file with bare `\n` normalises to `\r\n` on rewrite
//! (documented normalisation).

mod encoding;
mod fertig;
mod fields;
mod formst;
mod pumpeakt;
mod rohre;
mod sprink;
mod sprink_neu;
mod wasser;

#[cfg(test)]
mod tests;

pub use encoding::{decode_text, encode_text, Encoding};
pub use fertig::FertigDat;
pub use formst::{FormStDat, FormStEntry};
pub use pumpeakt::{PumpCurveGrid, PumpCurveGroup, PumpeAktDat};
pub use rohre::{RohreDat, RohreRow};
pub use sprink::{
    KeyNode, Line17, Line27, PipeKind, PipeRecord, ProjectStrings, Record, RegelschutzRow,
    RegelschutzRows, RegularRole, SprinkDat, SprinkVariant, SprinklerRecord,
};
pub use sprink_neu::SprinkNeu;
pub use wasser::{WasserDat, WasserRecord};

/// Errors produced while reading or writing an exchange file.
///
/// Every variant carries the line number it was found on (1-based) where that
/// is meaningful, so a failing file can be located without re-parsing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DatError {
    /// A line did not have the shape the format demands.
    #[error("line {line_no} ({context}): {message}")]
    Malformed {
        /// 1-based line number inside the file.
        line_no: usize,
        /// Which part of the file was being read (e.g. `Sprink.dat key-node line`).
        context: &'static str,
        /// What was expected / found.
        message: String,
    },

    /// A structurally required part of the file was not there at all.
    #[error("missing {0}")]
    Missing(&'static str),

    /// The file ended before a required section was complete.
    #[error("unexpected end of file while reading {0}")]
    Truncated(&'static str),

    /// A text value cannot be written in the requested code page.
    #[error("character {character:?} cannot be represented in {encoding}")]
    Unencodable {
        /// The offending character.
        character: char,
        /// Name of the target code page.
        encoding: &'static str,
    },
}

/// Convenience alias used throughout the module.
pub type Result<T> = std::result::Result<T, DatError>;

/// Builds a [`DatError::Malformed`] with a `format!`-ed message.
pub(crate) fn malformed(line_no: usize, context: &'static str, message: String) -> DatError {
    DatError::Malformed {
        line_no,
        context,
        message,
    }
}
