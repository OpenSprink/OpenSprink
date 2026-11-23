//! Solve recorder for the old-vs-new differential harness.
//!
//! Compiled only with the `record` feature. When `SPRI_CALC_RECORD=<dir>` is set, every
//! [`crate::solve_project`] call writes one JSON file `<dir>/<hash>.json.gz` holding the project,
//! the options and the outcome (results or error text). Identical inputs share a hash, so the
//! corpus is deduplicated. `SPRI_CALC_RECORD_COUNT=<file>` instead only appends one line per
//! call (hash and input size), to size a recording before writing it.
//!
//! The replay side ([`load`]) reads the same files back.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use spri_hydraulics::CompatProfile;
use spri_model::{FrictionMethod, Project, Results, ValveKind};

use crate::options::CalcOptions;
use crate::CalcError;

/// [`CalcOptions`] in a serializable form (the solver crate's profile enum has no serde).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordedOptions {
    /// `CompatProfile` variant name.
    pub profile: String,
    /// Valve column.
    pub valve_kind: ValveKind,
    /// `k_C` correction on/off.
    pub apply_c_correction: bool,
    /// Run pipe standard.
    pub standard: Option<String>,
    /// Run friction method.
    pub friction_method: Option<FrictionMethod>,
    /// Run C default.
    pub c_value_default: Option<f64>,
}

impl RecordedOptions {
    /// Snapshot of `opts`.
    pub fn from_options(opts: &CalcOptions) -> Self {
        RecordedOptions {
            profile: format!("{:?}", opts.profile),
            valve_kind: opts.valve_kind,
            apply_c_correction: opts.apply_c_correction,
            standard: opts.standard.clone(),
            friction_method: opts.friction_method,
            c_value_default: opts.c_value_default,
        }
    }

    /// The options back, or `None` for an unknown profile name.
    pub fn to_options(&self) -> Option<CalcOptions> {
        let profile = match self.profile.as_str() {
            "Classic2009" => CompatProfile::Classic2009,
            "Production" => CompatProfile::Production,
            "GgaComparison" => CompatProfile::GgaComparison,
            "Exact" => CompatProfile::Exact,
            _ => return None,
        };
        Some(CalcOptions {
            profile,
            valve_kind: self.valve_kind,
            apply_c_correction: self.apply_c_correction,
            standard: self.standard.clone(),
            friction_method: self.friction_method,
            c_value_default: self.c_value_default,
        })
    }
}

/// One recorded solve.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recording {
    /// The solved project.
    pub project: Project,
    /// The options.
    pub options: RecordedOptions,
    /// The results, when the solve succeeded.
    pub results: Option<Results>,
    /// The error text, when it failed.
    pub error: Option<String>,
}

fn input_hash(project_json: &str, options: &RecordedOptions) -> u64 {
    let mut hasher = DefaultHasher::new();
    project_json.hash(&mut hasher);
    format!("{options:?}").hash(&mut hasher);
    hasher.finish()
}

/// Record one solve if `SPRI_CALC_RECORD` or `SPRI_CALC_RECORD_COUNT` is set. Failures to write are
/// reported on stderr and never change the calculation.
pub fn record(project: &Project, opts: &CalcOptions, outcome: &Result<Results, CalcError>) {
    let dir = std::env::var_os("SPRI_CALC_RECORD");
    let count = std::env::var_os("SPRI_CALC_RECORD_COUNT");
    if dir.is_none() && count.is_none() {
        return;
    }
    let Ok(project_json) = serde_json::to_string(project) else {
        eprintln!("spri-calc record: project does not serialize");
        return;
    };
    let options = RecordedOptions::from_options(opts);
    let hash = input_hash(&project_json, &options);
    if let Some(count) = count {
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(count)
        {
            let _ = writeln!(file, "{hash:016x} {}", project_json.len());
        }
    }
    let Some(dir) = dir else { return };
    let path = PathBuf::from(dir).join(format!("{hash:016x}.json.gz"));
    if path.exists() {
        return;
    }
    let recording = Recording {
        project: project.clone(),
        options,
        results: outcome.as_ref().ok().cloned(),
        error: outcome.as_ref().err().map(|error| error.to_string()),
    };
    let tmp = path.with_extension("tmp");
    let written = serde_json::to_vec(&recording)
        .map_err(|error| error.to_string())
        .and_then(|bytes| {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder
                .write_all(&bytes)
                .map_err(|error| error.to_string())?;
            let compressed = encoder.finish().map_err(|error| error.to_string())?;
            std::fs::write(&tmp, compressed).map_err(|error| error.to_string())
        })
        .and_then(|()| std::fs::rename(&tmp, &path).map_err(|error| error.to_string()));
    if let Err(error) = written {
        eprintln!("spri-calc record: {}: {error}", path.display());
    }
}

/// Read one recording.
pub fn load(path: &Path) -> Result<Recording, String> {
    let file = std::fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let reader: Box<dyn std::io::Read> = if path.extension().is_some_and(|ext| ext == "gz") {
        Box::new(flate2::read::GzDecoder::new(file))
    } else {
        Box::new(file)
    };
    serde_json::from_reader(std::io::BufReader::new(reader))
        .map_err(|error| format!("{}: {error}", path.display()))
}
