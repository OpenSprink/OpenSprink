//! Persistence of the sprinkler model in the drawing.
//!
//! Two carriers:
//!
//! * **Per-entity XDATA** application `SPRINKLER_OCS` — a small, typed identity
//!   stamp ([`EntityStamp`]) that lets the plugin rediscover an entity and link
//!   it back to the authoritative model. Written through the host's
//!   `read_record` / `write_record` / `remove_record` API.
//! * **One NOD XRecord** `SPRINKLER_OCS/PROJECT` — the complete
//!   [`spri_model::Project`] as JSON, chunked and checksummed
//!   ([`load_project`] / [`save_project`]).
//!
//! Discovery uses the host's `query_entities` filter by XDATA application
//! ([`find_stamped_entities`]) with paging.
//!
//! Nothing in this module panics on malformed drawing data: every malformed
//! record becomes a [`PersistError`].

#![forbid(unsafe_code)]

mod find;
mod project;
pub(crate) mod record;
mod stamp;
#[cfg(test)]
mod tests;

pub use find::{
    find_stamped_entities, mark_reference_only, note_document_opened, remark_display_after_open,
    remove_entities, repair_duplicate_ids, StampedEntity, QUERY_PAGE_LIMIT,
};
pub use project::{
    chunk_text, ensure_project_tables, join_chunks, load_aequival_library, load_project,
    migrate_project, project_checksum, save_project, PROJECT_APPLICATION, PROJECT_CHUNK_CHARS,
    PROJECT_RECORD_NAME, PROJECT_RECORD_SCHEMA, PROJECT_RECORD_VERSION,
};
pub use record::{
    apply_records_to_network, class_for_stamp, ensure_element_records, parse_bool, parse_fittings,
    parse_role, parse_sprinkler_type, read_element_record, record_from_stamp,
    register_plugin_classes, sync_records, write_class_stamp, write_element_record,
    write_fitting_rows, write_result_rows, write_stamp_and_record, ElementRecord, RecordValue,
    CLASS_KEYS, ELEMENTS_DICTIONARY, ELEMENT_CLASS_SCHEMA_VERSION, PIPE_CLASS, PIPE_FITTINGS,
    PIPE_FITTINGS_AUTO, PIPE_INNER_DIAMETER, PIPE_INNER_DIAMETER_SOURCE, SPRINKLER_CLASS,
    SUPPLY_CLASS, SUPPLY_FIXED_PRESSURE, SUPPLY_STATE, VALVE_CLASS,
};
pub use stamp::{
    read_stamp, remove_stamp, stamp_coverage_m2, write_stamp, AreaStamp, EmitterStamp, EntityStamp,
    PipeStamp, PumpStamp, ResultStamp, SupplyKindToken, SupplyStamp, ValveStamp, EXTRA_COVERAGE,
    STAMP_VERSION,
};

use thiserror::Error;

/// Application name of the per-entity XDATA identity record.
pub const XDATA_APP: &str = "SPRINKLER_OCS";

/// NOD dictionary path component that owns the project record.
///
/// The same string as [`XDATA_APP`], so a drawing contains exactly one plugin
/// namespace (`SPRINKLER_OCS`).
pub const NOD_DICTIONARY: &str = XDATA_APP;

/// Errors from reading or writing plugin persistence data.
///
/// `PersistError` deliberately does not carry `Handle`/`EntityType` internals;
/// callers that need the offending entity add its handle with
/// [`PersistError::BadEntityStamp`].
#[derive(Debug, Error)]
pub enum PersistError {
    // ── per-entity XDATA stamp ──────────────────────────────────────────────
    /// The record's first value was not a string.
    #[error("XDATA record contains a non-string value")]
    NonStringValue,

    /// The record is not the plugin's XDATA application.
    #[error("XDATA record belongs to application {found:?}, expected {expected:?}")]
    WrongApplication {
        /// Application name found on the record.
        found: String,
        /// Application name this parser expects.
        expected: &'static str,
    },

    /// The record has no version token.
    #[error("XDATA stamp has no version token (expected `v={STAMP_VERSION}`)")]
    MissingVersion,

    /// The record was written by a newer/unknown stamp format.
    #[error("unsupported XDATA stamp version {found} (supported: {supported})")]
    UnsupportedStampVersion {
        /// Version found in the drawing.
        found: u32,
        /// Version this build understands.
        supported: u32,
    },

    /// A field token was not `key=value` and was not a version token.
    #[error("malformed XDATA token {token:?}: expected `key=value`")]
    MalformedField {
        /// The offending token.
        token: String,
    },

    /// A required key is absent.
    #[error("stamp {kind} is missing required key {key:?}")]
    MissingField {
        /// Stamp kind (`pipe`, `emitter`, …).
        kind: &'static str,
        /// Required key.
        key: &'static str,
    },

    /// A known key carried a value that cannot be parsed for its type.
    #[error("invalid value {value:?} for stamp key {key:?}")]
    InvalidValue {
        /// Key whose value failed to parse.
        key: &'static str,
        /// The offending value.
        value: String,
    },

    /// `kind=` named no stamp this build knows.
    #[error("unknown entity stamp kind {0:?}")]
    UnknownKind(String),

    // ── host interaction ─────────────────────────────────────────────────────
    /// The host refused a write (the entity no longer exists, for example).
    #[error("host refused {operation}")]
    HostRefused {
        /// Name of the refused host operation.
        operation: &'static str,
    },

    /// The host reported an error string.
    #[error("host error: {0}")]
    Host(String),

    // ── project record ──────────────────────────────────────────────────────
    /// The project record's schema entry is absent or unknown.
    #[error("unsupported project record schema {found:?} (expected {expected:?})")]
    UnsupportedProjectSchema {
        /// Schema found in the record.
        found: String,
        /// Schema this build writes.
        expected: &'static str,
    },

    /// The stored `Project` JSON declares a model schema this build cannot read.
    #[error("unsupported project JSON schema {found} (supported: {supported})")]
    UnsupportedProjectSchemaVersion {
        /// Version found in the JSON.
        found: u32,
        /// Version this build supports.
        supported: u32,
    },

    /// The stored project JSON is not valid for [`spri_model::Project`].
    #[error("malformed project JSON: {0}")]
    MalformedProjectJson(String),

    /// The chunk-count header and the actual repeated `model=` entries disagree.
    #[error("project record chunk count mismatch: header {expected}, found {actual}")]
    ChunkCountMismatch {
        /// Count declared by the record.
        expected: usize,
        /// Count actually present.
        actual: usize,
    },

    /// The total-length header and the joined text disagree.
    #[error("project record length mismatch: header {expected}, found {actual}")]
    LengthMismatch {
        /// Length (Unicode scalar values) declared by the record.
        expected: usize,
        /// Length actually joined.
        actual: usize,
    },

    /// The checksum header and the joined text disagree.
    #[error("project record checksum mismatch: header {expected:#010x}, found {actual:#010x}")]
    ChecksumMismatch {
        /// Checksum declared by the record.
        expected: u32,
        /// Checksum computed from the joined text.
        actual: u32,
    },

    /// A header field that the record format requires is missing.
    #[error("project record is missing header field {0:?}")]
    MissingHeader(&'static str),

    /// A header field was not a decimal number.
    #[error("project record header {key:?} is not a number: {value:?}")]
    InvalidHeader {
        /// Header key.
        key: &'static str,
        /// Offending value.
        value: String,
    },

    /// A chunk limit of zero cannot carry non-empty text.
    #[error("chunk limit must be greater than zero")]
    ZeroChunkLimit,

    // ── discovery ────────────────────────────────────────────────────────────
    /// `query_entities` failed.
    #[error("entity query failed: {0}")]
    Query(String),

    /// `query_entities` paging did not advance.
    #[error("entity query paging did not advance (offset {offset})")]
    QueryStalled {
        /// Offset the host returned as the next page.
        offset: u64,
    },

    /// One discovered entity carries a malformed stamp.
    #[error("entity {handle} has a malformed stamp: {source}")]
    BadEntityStamp {
        /// The entity's handle, as printed by the host API.
        handle: String,
        /// The parse error.
        #[source]
        source: Box<PersistError>,
    },

    /// A design XRecord does not follow the alternating `(name, value)` layout
    /// the host's Properties panel reads.
    #[error("malformed element record: {0}")]
    MalformedElementRecord(String),
}
