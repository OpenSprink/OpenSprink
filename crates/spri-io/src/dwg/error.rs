//! Typed errors of the DWG decoder.
//!
//! A malformed record never panics and is never skipped silently: the caller
//! receives [`DwgError::Decode`] with the class name, the DWG handle and the
//! bit offset inside the record where decoding failed.

/// Why a record could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DwgError {
    /// The class has no field map in this decoder.
    #[error("no field map for SpriCAD class {class:?} (handle {handle:#x})")]
    UnknownClass {
        /// DWG class name (normalised C++ name).
        class: String,
        /// DWG handle.
        handle: u64,
    },
    /// The record did not decode.
    #[error(
        "cannot decode SpriCAD class {class:?} (handle {handle:#x}) at bit {bit_offset}: {message}"
    )]
    Decode {
        /// DWG class name (normalised C++ name).
        class: String,
        /// DWG handle.
        handle: u64,
        /// Bit offset from the start of the class data where decoding failed.
        bit_offset: i64,
        /// What went wrong.
        message: String,
    },
    /// The underlying DWG reader reported a truncated/corrupt stream.
    #[error(
        "SpriCAD class {class:?} (handle {handle:#x}) read error at bit {bit_offset}: {message}"
    )]
    Reader {
        /// DWG class name.
        class: String,
        /// DWG handle.
        handle: u64,
        /// Bit offset from the start of the class data.
        bit_offset: i64,
        /// Reader error text.
        message: String,
    },
}
