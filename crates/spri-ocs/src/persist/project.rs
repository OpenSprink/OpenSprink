//! The authoritative project record in the drawing's named-object dictionary.
//!
//! Record path: `SPRINKLER_OCS/PROJECT` (dictionary `SPRINKLER_OCS`, record
//! `PROJECT`).
//!
//! # Record layout
//!
//! XRecord string entries (DXF group code 1), one `key=value` token each:
//!
//! ```text
//! schema=spri-ocs/1
//! chunks=<count>
//! length=<Unicode scalar values in the joined JSON>
//! checksum=<CRC-32/IEEE of the UTF-8 JSON, decimal>
//! model=<chunk 0>
//! model=<chunk 1>
//! …
//! ```
//!
//! Chunks are 2 000 Unicode scalar values each ([`PROJECT_CHUNK_CHARS`]). The
//! count/length/checksum triple makes a truncated or damaged record detectable
//! before JSON parsing; a missing chunk is therefore a typed error rather than
//! a partial project.
//!
//! The record is written atomically: the host turns the create/update into one
//! undo step when the caller wraps it in [`HostApi::push_undo`]. Batched
//! XRecord calls (API v13) are used when the host implements them, with a
//! single-record fallback for hosts that do not.

use ocs_plugin_api::host::{HostApi, XRecordEntry, XRecordRead, XRecordUpdate, XRecordValue};
use spri_catalog::AequivalFile;
use spri_model::{ModelError, Project};

use super::{PersistError, NOD_DICTIONARY};

/// Dictionary path component that owns the project record.
pub const PROJECT_APPLICATION: &str = NOD_DICTIONARY;

/// Name of the project record inside [`PROJECT_APPLICATION`].
pub const PROJECT_RECORD_NAME: &str = "PROJECT";

/// Schema tag of the record envelope (not the [`spri_model`] JSON version).
pub const PROJECT_RECORD_SCHEMA: &str = "spri-ocs/1";

/// Envelope schema version written by this build.
pub const PROJECT_RECORD_VERSION: u32 = 1;

/// Maximum chunk size in Unicode scalar values.
///
/// A chunk of 2 000 characters is small enough
/// for every XRecord string path and large enough that a normal project is a
/// handful of entries.
pub const PROJECT_CHUNK_CHARS: usize = 2_000;

/// Load the project record, or `Ok(None)` when the drawing has none.
///
/// # Errors
/// [`PersistError`] when the record exists but is corrupt, has a missing chunk,
/// a checksum/length mismatch, an unsupported envelope schema, or malformed
/// [`Project`] JSON.
pub fn load_project(host: &dyn HostApi) -> Result<Option<Project>, PersistError> {
    let Some(entries) = read_project_entries(host)? else {
        return Ok(None);
    };
    let json = decode_project_entries(&entries)?;
    migrate_project(PROJECT_RECORD_VERSION, &json).map(Some)
}

/// Save `project` into the drawing, replacing any existing project record.
///
/// The caller decides undo composition; wrap this in
/// [`HostApi::push_undo`] to make the write one labeled step.
///
/// # Errors
/// [`PersistError`] when the model cannot be serialized or the host refuses the
/// XRecord write.
pub fn save_project(host: &mut dyn HostApi, project: &Project) -> Result<(), PersistError> {
    let json = project
        .to_json()
        .map_err(|error| PersistError::MalformedProjectJson(error.to_string()))?;
    let entries = encode_project_entries(&json)?;
    write_project_entries(host, entries)
}

/// Migration hook for future project-record schemas.
///
/// Version 1 is the current envelope: the JSON is handed to
/// [`Project::from_json`], which enforces [`spri_model::SCHEMA_VERSION`].
/// A future record version adds an arm here that converts its JSON to the
/// current model before returning. Unknown versions are refused; the drawing is
/// never guessed at.
///
/// # Errors
/// [`PersistError::UnsupportedProjectSchema`] for an unknown envelope version,
/// [`PersistError::UnsupportedProjectSchemaVersion`] when the model JSON itself
/// carries an unsupported `schema_version`, and
/// [`PersistError::MalformedProjectJson`] for invalid JSON.
pub fn migrate_project(version: u32, json: &str) -> Result<Project, PersistError> {
    let mut project = match version {
        PROJECT_RECORD_VERSION => Project::from_json(json).map_err(|error| match error {
            ModelError::UnsupportedSchemaVersion { found, supported } => {
                PersistError::UnsupportedProjectSchemaVersion { found, supported }
            }
            other => PersistError::MalformedProjectJson(other.to_string()),
        })?,
        other => {
            return Err(PersistError::UnsupportedProjectSchema {
                found: format!("spri-ocs/{other}"),
                expected: PROJECT_RECORD_SCHEMA,
            })
        }
    };
    // A schema-1 record has no table snapshots. Capture them
    // once from the current library and record the migration. A missing
    // referenced table stays unresolved (the calculation fails closed).
    let warnings = ensure_project_tables(&mut project);
    if let Some(migrated) = project.tables.migrated.as_mut() {
        for warning in warnings {
            if !migrated.warnings.contains(&warning) {
                migrated.warnings.push(warning);
            }
        }
    }
    Ok(project)
}

/// Fill the project-owned table snapshots of an older/native project once.
///
/// The library is read here only for migration/import. Calculation never calls
/// this; it reads the snapshots. Returns the warnings for the migration notice.
pub fn ensure_project_tables(project: &mut Project) -> Vec<String> {
    let library = load_aequival_library();
    // One standard source: the same settings standard `apply_stored_fittings`
    // canonicalises the legacy series with and the solver reads. Keying the
    // migration on the header copy captured another variant set and zeroed
    // the derived inner-diameter cache when the two disagreed.
    let standard = crate::setup::command::settings_of(project).standard.label();
    let mut warnings = spri_catalog::project_tables::migrate_native_tables_with_standard(
        project,
        library.as_ref(),
        standard,
    );
    project.sync_derived_inner_diameters();
    if project.tables.standard_basis.is_none() {
        if let Some(standard) = spri_design::Standard::parse(&project.header.standard) {
            match spri_design::design_basis(standard, project) {
                Ok(basis) => {
                    let snapshot = basis.to_snapshot("migration");
                    project.tables.set_standard_basis(snapshot);
                }
                Err(error) => warnings.push(format!("standard basis not captured: {error}")),
            }
        }
    }
    warnings
}

/// Read the AEQUIVAL library for migration/import if one is configured.
///
/// Order: `SPRI_AEQUIVAL` (explicit file), then `$HOME/.config/OpenSprink/
/// AEQUIVAL.dat`. A missing file is `None`, not an error.
pub fn load_aequival_library() -> Option<AequivalFile> {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("SPRI_AEQUIVAL") {
        candidates.push(std::path::PathBuf::from(path));
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        candidates.push(std::path::PathBuf::from(home).join(".config/OpenSprink/AEQUIVAL.dat"));
    }
    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(file) = AequivalFile::parse(&bytes) {
                return Some(file);
            }
        }
    }
    None
}

/// Split `text` into chunks of at most `limit_chars` Unicode scalar values.
///
/// An empty text yields zero chunks. A zero limit is an error for non-empty
/// text (and zero chunks for empty text), so the boundary cases are explicit.
///
/// # Errors
/// [`PersistError::ZeroChunkLimit`] when `limit_chars == 0` and `text` is not
/// empty.
pub fn chunk_text(text: &str, limit_chars: usize) -> Result<Vec<String>, PersistError> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    if limit_chars == 0 {
        return Err(PersistError::ZeroChunkLimit);
    }

    let mut chunks = Vec::with_capacity(text.chars().count().div_ceil(limit_chars));
    let mut current = String::new();
    let mut count = 0usize;
    for character in text.chars() {
        current.push(character);
        count += 1;
        if count == limit_chars {
            chunks.push(std::mem::take(&mut current));
            count = 0;
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    Ok(chunks)
}

/// Concatenate chunks back into one string.
pub fn join_chunks(chunks: &[String]) -> String {
    chunks.concat()
}

/// CRC-32/IEEE checksum of `bytes` (the same polynomial as `zlib`/PNG).
///
/// Implemented here rather than pulled in as a dependency: the workspace's
/// allowed-dependency list has no checksum crate and the loop is tiny.
pub fn project_checksum(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

pub(crate) fn encode_project_entries(json: &str) -> Result<Vec<XRecordEntry>, PersistError> {
    let chunks = chunk_text(json, PROJECT_CHUNK_CHARS)?;
    let mut entries = Vec::with_capacity(chunks.len() + 4);
    entries.push(XRecordEntry::string(
        1,
        format!("schema={PROJECT_RECORD_SCHEMA}"),
    ));
    entries.push(XRecordEntry::string(1, format!("chunks={}", chunks.len())));
    entries.push(XRecordEntry::string(
        1,
        format!("length={}", json.chars().count()),
    ));
    entries.push(XRecordEntry::string(
        1,
        format!("checksum={}", project_checksum(json.as_bytes())),
    ));
    for chunk in chunks {
        entries.push(XRecordEntry::string(1, format!("model={chunk}")));
    }
    Ok(entries)
}

pub(crate) fn decode_project_entries(entries: &[XRecordEntry]) -> Result<String, PersistError> {
    let mut schema: Option<String> = None;
    let mut chunk_count: Option<u32> = None;
    let mut length: Option<u32> = None;
    let mut checksum: Option<u32> = None;
    let mut chunks: Vec<String> = Vec::new();

    for entry in entries {
        let XRecordValue::String(token) = &entry.value else {
            // Unknown non-string entries are ignored: a future envelope may add
            // typed metadata without breaking this reader.
            continue;
        };
        let Some((key, value)) = token.split_once('=') else {
            // Literal `model=<chunk>` chunks always have `=`. A stray token is
            // damage in a v1 record, not a future extension.
            return Err(PersistError::MalformedField {
                token: token.clone(),
            });
        };
        match key {
            "schema" => schema = Some(value.to_string()),
            "chunks" => chunk_count = Some(parse_u32_header("chunks", value)?),
            "length" => length = Some(parse_u32_header("length", value)?),
            "checksum" => checksum = Some(parse_u32_header("checksum", value)?),
            "model" => chunks.push(value.to_string()),
            // Unknown keys are part of the forward-compatible envelope.
            _ => {}
        }
    }

    let found_schema = schema.ok_or(PersistError::MissingHeader("schema"))?;
    if found_schema != PROJECT_RECORD_SCHEMA {
        return Err(PersistError::UnsupportedProjectSchema {
            found: found_schema,
            expected: PROJECT_RECORD_SCHEMA,
        });
    }

    let expected_chunks = chunk_count.ok_or(PersistError::MissingHeader("chunks"))? as usize;
    if chunks.len() != expected_chunks {
        return Err(PersistError::ChunkCountMismatch {
            expected: expected_chunks,
            actual: chunks.len(),
        });
    }

    let joined = join_chunks(&chunks);
    let expected_length = length.ok_or(PersistError::MissingHeader("length"))? as usize;
    let actual_length = joined.chars().count();
    if actual_length != expected_length {
        return Err(PersistError::LengthMismatch {
            expected: expected_length,
            actual: actual_length,
        });
    }

    let expected_checksum = checksum.ok_or(PersistError::MissingHeader("checksum"))?;
    let actual_checksum = project_checksum(joined.as_bytes());
    if actual_checksum != expected_checksum {
        return Err(PersistError::ChecksumMismatch {
            expected: expected_checksum,
            actual: actual_checksum,
        });
    }

    Ok(joined)
}

fn parse_u32_header(key: &'static str, value: &str) -> Result<u32, PersistError> {
    let parsed = if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16)
    } else {
        value.parse::<u32>()
    };
    parsed.map_err(|_| PersistError::InvalidHeader {
        key,
        value: value.to_string(),
    })
}

fn dictionary_path() -> Vec<String> {
    vec![PROJECT_APPLICATION.to_string()]
}

/// Read the raw project-record entries, using the batched API when available.
///
/// `Ok(None)` means "no project record in this drawing". The host API cannot
/// distinguish "record missing" from "path missing" by typed error, so both
/// read paths treat a failure as absence; once entries are present, every
/// structural problem is reported by [`decode_project_entries`].
fn read_project_entries(host: &dyn HostApi) -> Result<Option<Vec<XRecordEntry>>, PersistError> {
    let read = XRecordRead {
        dictionary_path: dictionary_path(),
        name: PROJECT_RECORD_NAME.to_string(),
    };
    if let Ok(mut results) = host.read_xrecords(std::slice::from_ref(&read)) {
        return Ok(match results.pop() {
            Some(Ok(entries)) => Some(entries),
            // A batched answer is authoritative: an item error means missing.
            _ => None,
        });
    }

    match host.read_xrecord(&[PROJECT_APPLICATION], PROJECT_RECORD_NAME) {
        Ok(entries) => Ok(Some(entries)),
        Err(_) => Ok(None),
    }
}

/// Write the project record, preferring the batched update (API v13).
fn write_project_entries(
    host: &mut dyn HostApi,
    entries: Vec<XRecordEntry>,
) -> Result<(), PersistError> {
    let update = XRecordUpdate {
        dictionary_path: dictionary_path(),
        name: PROJECT_RECORD_NAME.to_string(),
        entries: entries.clone(),
    };
    if let Ok(mut results) = host.update_xrecords(std::slice::from_ref(&update)) {
        if matches!(results.pop(), Some(Ok(_))) {
            return Ok(());
        }
        // Item error = the record does not exist yet; create it below.
    }

    // `create_xrecord` refuses an existing name, so a create failure falls
    // back to the single-record update path (batch not implemented by host, or
    // a race replaced the record in between).
    match host.create_xrecord(&[PROJECT_APPLICATION], PROJECT_RECORD_NAME, entries.clone()) {
        Ok(_) => Ok(()),
        Err(create_error) => {
            match host.update_xrecord(&[PROJECT_APPLICATION], PROJECT_RECORD_NAME, entries) {
                Ok(_) => Ok(()),
                Err(_) => Err(PersistError::Host(create_error)),
            }
        }
    }
}
