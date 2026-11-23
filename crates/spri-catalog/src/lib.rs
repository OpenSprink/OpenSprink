//! Catalog (spri-catalog): pipe series, fittings/valves (equivalent lengths),
//! sprinklers, pumps, fluids.
//!
//! Phase 1 = the **equivalent-length tables**: a typed parser
//! for the built-in table format ([`aequival`]) plus the built-in seamless
//! default table, replacing the hand-written DN→ID tables that were duplicated in
//! `spri-hydraulics` and `spri-io`. Later phases add the SQLite-backed layered
//! catalog (built-in / company / project overrides).
//!
//! # Modules
//! * [`aequival`] — [`aequival::AequivalFile`] (parse the built-in table file),
//!   [`aequival::EquivalentLengthTable`] (per-DN inner diameter + equivalent
//!   lengths), [`aequival::CatalogLookup`] (the lookup trait `spri-calc`
//!   consumes), [`aequival::default_table_file`].
//! * [`open_tables`] — [`open_tables::open_equivalent_tables`]: the same
//!   table shape loaded from the published standards (`data/equivalent_lengths/`).
//!
//! German: *Äquivalentlängentabelle* (equivalent-length table),
//! *Formstück* (fitting), *Armatur* (valve), *Nennweite* (nominal diameter).
#![forbid(unsafe_code)]

pub mod aequival;
pub mod flex_hoses;

pub mod open_tables;

pub mod open_premix;

pub mod open_pipes;

pub mod open_pumps;

pub mod open_valves;

pub mod premix;

pub mod project_tables;

pub mod pumps;

pub mod suction_reducers;

pub use aequival::{
    canonical_series_id, default_equivalent_table, default_table_file, pipe_standard_variants,
    pipe_standards, pipe_variant, pipe_variants, seamless_inner_diameter_mm,
    variant_inner_diameter_mm, variant_with_dn, AequivalFile, CatalogError, CatalogLookup,
    EquivalentLengthTable, PipeStandard, PipeVariant, PipeVariantRow, TableRow,
};

pub use open_tables::{
    open_default_table, open_equivalent_table, open_equivalent_tables, OpenEquivalentTable,
    OpenTableError, SourceCitation,
};

pub use open_premix::{
    open_premix, open_premix_by_name, OpenPremix, OpenPremixError, OpenPremixSource,
    ViscosityBasis, MODEL_MAX_SHEAR_RATE_1_S, MODEL_MIN_SHEAR_RATE_1_S, OPEN_PREMIX_ID_BASE,
};

pub use open_pipes::{
    inner_diameter_mm, open_pipe_series, open_pipes, OpenPipe, OpenPipeError, OpenPipeSource,
};

pub use open_pumps::{
    open_pump_catalog, open_pump_catalogs, open_pumps_combined, OpenPumpCatalog, OpenPumpError,
    OpenPumpFile, OPEN_PUMP_FILES,
};

pub use open_valves::{
    open_valve, open_valves, open_valves_by_kind, open_valves_by_manufacturer, OpenValve,
    OpenValveError, OpenValveKind, OpenValveSource,
};

pub use project_tables::{
    check_equivalent, fill_imported_tables, from_equivalent_table, from_open_table,
    from_pipe_variant, migrate_native_tables, migrate_native_tables_with_standard,
    native_default_table, native_default_tables, premix_snapshot, pump_snapshot_from_curve,
    status_text, update_equivalent_from_library, TableChange, TableStatus,
};
