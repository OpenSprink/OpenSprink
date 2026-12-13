//! `spri-model` — the typed internal network model of the sprinkler
//! calculation: units, stable ids, the network graph, project
//! design inputs, results and validation.
//!
//! # Design
//! * **One internal truth.** Input formats (`.SPR`, `Sprink.dat`, DWG objects)
//!   are imported *into* this model at the boundary and never used internally.
//! * **Units** ([`units`]): SI internally — Pa, m³/s, m, kg/m³, m²/s — with
//!   exact, sourced conversions to/from the legacy display units (bar, psi,
//!   mwc, l/min, gpm, mm, ft, inch, mm²/s). All quantity types are
//!   serde-transparent `f64` newtypes.
//! * **Ids** ([`ids`]): UUID newtypes per element; presentation numbers/labels
//!   (`R1.2`, node names) live on the elements, not in the id.
//! * **Deterministic order**: every collection is a `BTreeMap` keyed by id, so
//!   iteration and serialized output are reproducible.
//! * **Lossless import**: fields not yet typed live in [`Project::legacy`]
//!   under namespaced keys (see its docs for the recommended key names).
//!
//! # Modules
//! * [`units`] — [`Pressure`], [`Flow`], [`Length`], [`Density`], [`Viscosity`].
//! * [`ids`] — [`NodeId`], [`PipeId`], [`EmitterId`], [`PumpId`], [`SupplyId`],
//!   [`ValveId`], [`DesignAreaId`].
//! * [`network`] — [`Network`] and its elements ([`PipeRole`], [`GeometrySource`], …).
//! * [`project`] — [`Project`], [`ProjectHeader`], [`DesignArea`], [`SCHEMA_VERSION`].
//! * [`results`] — [`Results`] and per-element result records.
//! * [`validation`] — [`Issue`], [`IssueKind`], [`Severity`];
//!   [`Network::validate`] / [`Project::validate`].
//! * [`error`] — [`ModelError`].
#![forbid(unsafe_code)]

pub mod anlagenart;
pub mod error;
pub mod foam;
pub mod ids;
pub mod network;
pub mod premix;
pub mod project;
pub mod requirements;
pub mod results;
pub mod tables;
pub mod units;
pub mod validation;

pub use anlagenart::{
    anlagenart_from_dat_field, anlagenart_has_quick_opener, system_type_slug_from_anlagenart,
    valve_kind_from_anlagenart,
};
pub use error::ModelError;
pub use foam::{
    ConcentrateLine, ConcentrateLineMaterial, FoamData, FoamPump, FoamSizing, NpshCheck,
    ProportionerType, NPSH_MARGIN_M,
};
pub use ids::{DesignAreaId, EmitterId, NodeId, PipeId, PumpId, SupplyId, ValveId};
pub use network::{
    CurvePoint, CustomFitting, Emitter, EmitterConnection, EmitterKind, FittingCount, FittingKind,
    GeometrySource, Network, Node, Pipe, PipeRole, Pump, Supply, SupplyKind, SupplyPoint, Valve,
    ValveKind,
};
pub use premix::{
    fit_power_law, NonNewtonianCorrection, PowerLawFit, PremixFitError, PremixFluid, PremixPoint,
    PremixRef,
};
pub use project::{
    AreaFavourability, DesignArea, Floor, FrictionMethod, Project, ProjectHeader, ProtectionColumn,
    LEGACY_COVER_KEYS, SCHEMA_VERSION,
};
pub use results::{
    DeliveryHead, DeliveryRecord, EmitterResult, NodeResult, PipeResult, Results, RunSnapshot,
    Summary, Warning,
};
pub use tables::{
    fnv1a64, hash_json, now_unix_s, Acknowledgement, BasisCitation, EquivalentRow,
    EquivalentTableSnapshot, MigrationRecord, PipeVariantSnapshot, PremixSnapshot, ProjectTables,
    PumpSnapshot, SprinklerTypeSnapshot, StandardBasisSnapshot, TableProvenance, TableSource,
    UnresolvedTable, VariantRow, TABLES_SCHEMA_VERSION,
};
pub use units::{Density, Flow, KFactor, Length, Pressure, Viscosity, HEAD_BAR_PER_M};
pub use validation::{Issue, IssueKind, Severity};
