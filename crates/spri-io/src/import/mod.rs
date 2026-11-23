//! Mapping of decoded files onto `spri-model` (submodules `spr` and `dat`).

pub mod dat;
pub mod dwg;
pub mod ids;
pub mod report;

pub use ids::ImportIds;
pub use report::{ImportError, ImportNote, ImportReport, ImportResult, Severity};
pub mod spr;
