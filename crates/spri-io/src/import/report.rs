//! Shared import result and report types for all importers (`.SPR`, exchange
//! files).
//!
//! Every importer returns an [`ImportResult`]: the project plus an [`ImportReport`] that lists
//! everything that was guessed, defaulted or could not be mapped. That report is shown to the
//! user after an import, so each entry must be understandable on its own.

use spri_model::Project;

/// How serious an import note is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
pub enum Severity {
    /// Informational: a value was mapped with a documented convention.
    Info,
    /// A value was guessed or defaulted; the user should check it.
    Guessed,
    /// A value could not be mapped and was kept only in `Project::legacy`.
    Unmapped,
}

/// One import note.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ImportNote {
    /// Severity of the note.
    pub severity: Severity,
    /// Legacy element the note refers to (e.g. `R 3-2`, `S 14`, `Projektdaten`), if any.
    pub element: Option<String>,
    /// Machine-readable code, kebab-case (e.g. `inner-diameter-from-catalog`).
    pub code: &'static str,
    /// Human-readable explanation (English), including the value used.
    pub message: String,
}

/// All notes of one import, in the order they were produced.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct ImportReport {
    /// The notes.
    pub notes: Vec<ImportNote>,
}

impl ImportReport {
    /// Adds a note.
    pub fn push(
        &mut self,
        severity: Severity,
        element: Option<String>,
        code: &'static str,
        message: impl Into<String>,
    ) {
        self.notes.push(ImportNote {
            severity,
            element,
            code,
            message: message.into(),
        });
    }

    /// Number of notes with the given severity.
    pub fn count(&self, severity: Severity) -> usize {
        self.notes.iter().filter(|n| n.severity == severity).count()
    }
}

/// Result of a successful import.
#[derive(Debug, Clone)]
pub struct ImportResult {
    /// The imported project.
    pub project: Project,
    /// What was guessed, defaulted or left unmapped.
    pub report: ImportReport,
}

/// Fatal import errors (the input can't be turned into a project at all).
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    /// The requested project index does not exist in the file.
    #[error("project index {index} out of range (file has {count} projects)")]
    NoSuchProject {
        /// Requested index.
        index: usize,
        /// Number of projects in the file.
        count: usize,
    },
    /// The legacy data is structurally inconsistent (e.g. a pipe refers to a missing node).
    #[error("inconsistent legacy data at {element}: {message}")]
    Inconsistent {
        /// Legacy element (pipe/node/record id).
        element: String,
        /// What is wrong.
        message: String,
    },
}
