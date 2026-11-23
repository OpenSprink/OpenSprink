//! Model → legacy exchange files.
//!
//! The counterpart of [`crate::import`]: [`dat`] writes the calculation input
//! set (`Sprink.dat`, plus `PumpeAkt.DAT` when the project keeps a pump curve)
//! from a [`spri_model::Project`], so a project can be calculated without a
//! drawing.
//!
//! The writer is not a second model: every value either comes from a typed
//! project field or from the lossless `Project::legacy` records the DAT
//! importer wrote (`dat.projectStrings`, `dat.line17`, `dat.regelschutz`,
//! `dat.line27`, `dat.keyNode`, `dat.gitterLine`, `dat.pumpeAkt`).

#![forbid(unsafe_code)]

pub mod dat;
pub mod spr;

#[cfg(test)]
mod spr_tests;
#[cfg(test)]
mod tests;

pub use dat::{
    export_project, project_to_pumpe_akt, project_to_set, project_to_sprink_dat, ExportError,
    ExportOptions, ExportReport, ExportSupplyMode, ExportedSet,
};
pub use spr::{
    network_to_spr, network_to_spr_with_area, network_to_spr_with_areas,
    network_to_spr_with_areas_and_calculation, SprCalculation, SprExport, SprExportError,
};
