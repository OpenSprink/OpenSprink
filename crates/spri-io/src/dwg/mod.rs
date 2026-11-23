//! Decoder for the drawing's DWG custom objects (`ItDb*`).
//!
//! The DWG codec retains the verbatim merged record of every unknown
//! class-based entity/object (`raw_dwg_data`). [`decode_record`] turns those
//! bytes — through the [`DwgBits`] view the host implements — into typed
//! structs, using the field maps validated on the demo drawings.
//!
//! ```text
//! host DWG record ──► DwgBits adapter ──► decode_record ──► SpricadObject
//! ```
//!
//! `tools/dwgdump` and the OCS plugin both use this module, so there is one
//! decoder and one set of version variants.

pub mod encode;
pub mod error;
pub mod legacy;
pub mod model;

mod decode;

pub use decode::{
    decode_record, is_supported, normalise_class, DecodedField, DecodedRecord, DwgBits,
};
pub use encode::{
    encode, to_dxf, write_dxf, EncodeError, EncodeReport, EncodedDrawing, EncodedEntity,
    EncodedGeometry,
};
pub use error::DwgError;
pub use legacy::{decode_legacy, reassemble, LegacyGeometry, LegacyRecord, LegacyValue};
pub use model::*;

#[cfg(test)]
mod tests;
