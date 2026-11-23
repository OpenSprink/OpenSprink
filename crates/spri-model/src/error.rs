//! Error type for `spri-model` (JSON I/O and version gating).

/// Errors surfaced by `spri-model` operations.
#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    /// JSON serialization/deserialization failed.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// The document carries no `schema_version` field.
    #[error("missing 'schema_version' field in project document")]
    MissingSchemaVersion,

    /// The document was written by a different schema version.
    #[error("unsupported schema version {found} (this build supports {supported})")]
    UnsupportedSchemaVersion {
        /// Version found in the document.
        found: u32,
        /// Version this build reads/writes.
        supported: u32,
    },
}
