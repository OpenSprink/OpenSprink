//! Geometry → network topology (`spri-geom`): pure, CAD-independent.
//!
//! Turns drawn pipe segments (`LINE`s, one hydraulic segment each) and placed
//! symbols (`INSERT`s: sprinkler/supply/valve) into a [`spri_model::Network`],
//! with the identity maps and issue catalogue the OCS plugin needs.
//!
//! The builder is deterministic and side-effect free; it never talks to CAD.
//! The plugin converts entities to
//! [`input::PipeSegment`]/[`input::Symbol`], calls [`build_network`], then
//! applies [`TopologyResult::line_splits`] to the drawing.
//!
//! # Units
//! All coordinates and elevations are **metres**; nominal diameters are
//! **millimetres**; pressures are **pascals** (via `spri-model`).
//!
//! # Example
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use spri_geom::{build_network, PipeSegment, Symbol, TopologyOptions};
//! use spri_model::{PipeRole, SupplyKind};
//!
//! let seg = PipeSegment::new(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], PipeRole::Strangrohr, 50);
//! let supply = Symbol::supply(2, [0.0, 0.0, 0.0], SupplyKind::FixedPressure(spri_model::Pressure::from_bar(4.0)));
//! let sprinkler = Symbol::sprinkler(3, [10.0, 0.0, 0.0]);
//! let result = build_network(&[seg], &[supply, sprinkler], &TopologyOptions::default())?;
//! assert_eq!(result.network.pipes.len(), 1);
//! assert_eq!(result.network.nodes.len(), 2);
//! # Ok(())
//! # }
//! ```
#![forbid(unsafe_code)]

mod build;
pub mod entity_map;
pub mod fittings;
pub mod input;
pub mod issue;
pub mod numbering;
mod spatial;
mod union_find;

pub use build::{build_network, TopologyResult};
pub use entity_map::{EntityMap, LineSplit};
pub use fittings::{
    applied_summary, applied_summary_with_options, apply_to_network as apply_automatic_fittings,
    apply_to_network_with_flow_directions,
    apply_to_network_with_options as apply_automatic_fittings_with_options, derive_fittings,
    derive_fittings_with_flow_directions, derive_fittings_with_options, DerivedFitting,
    DerivedFittings, FittingClass, FittingConvention, FittingOptions, FittingSummary, SprinklerTee,
    ZERO_LENGTH_BRANCH_M,
};
pub use input::{
    PipeSegment, PumpData, SprinklerData, SupplyData, Symbol, SymbolData, SymbolKind,
    TopologyOptions, ValveData, ZMode,
};
pub use issue::{TopoCode, TopoError, TopoIssue};
