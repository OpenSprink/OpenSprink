//! Open valve equivalent lengths transcribed from manufacturer datasheets.
//!
//! The corresponding **product**
//! values were collected from public manufacturer documents into
//! `data/valves/<maker>.toml`;
//! this module parses that deliberately small TOML subset (in the style of
//! `open_premix`, no `toml` dependency) and exposes one
//! [`OpenValve`] per published size.
//!
//! The data files contain four valve kinds: `check`, `wet_alarm`,
//! `dry_alarm` and `deluge`. Every record carries its own source block, so a
//! manufacturer file can mix documents (e.g. Viking prints a C = 100 dry
//! valve and C = 120 check valves).
//!
//! # Equivalent length and C
//!
//! `equivalent_length_m` is the value **as printed**, and `basis_c` is the
//! Hazen-Williams C that printed value refers to. Most sheets use C = 120;
//! a few (Viking VXR, Tyco DPV-1) print C = 100. [`OpenValve::as_c120`]
//! converts a printed value to the C = 120 basis with
//!
//! ```text
//! L(C=120) = L(C=p) * (120 / p)^1.852
//! ```
//!
//! because the Hazen-Williams head loss is `h ∝ L · C^-1.852` at a fixed
//! flow. The conversion is deliberately *not* applied to the stored value, so
//! the transcription stays exactly what the manufacturer printed.
//!
//! Nothing here changes a calculation default. The legacy
//! [`crate::aequival`] tables remain the built-ins; these records are an
//! additional, selectable open source.
//!
//! German: *Rückschlagventil* (check valve), *Nassalarmventil* (wet alarm
//! valve), *Trockenalarmventil* (dry alarm valve), *Sprühwasserventil*
//! (deluge valve).

use std::collections::BTreeMap;

/// Kind of valve, as used by the open data files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OpenValveKind {
    /// Check valve (`check`), including swing and in-line types.
    Check,
    /// Wet alarm / alarm check valve (`wet_alarm`).
    WetAlarm,
    /// Dry pipe / dry alarm valve (`dry_alarm`).
    DryAlarm,
    /// Deluge / preaction water-control valve (`deluge`).
    Deluge,
}

impl OpenValveKind {
    /// The stable data-file spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::WetAlarm => "wet_alarm",
            Self::DryAlarm => "dry_alarm",
            Self::Deluge => "deluge",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "check" => Some(Self::Check),
            "wet_alarm" => Some(Self::WetAlarm),
            "dry_alarm" => Some(Self::DryAlarm),
            "deluge" => Some(Self::Deluge),
            _ => None,
        }
    }
}

/// Published source of one open valve record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenValveSource {
    /// Public URL of the manufacturer document.
    pub url: String,
    /// Retrieval date (`YYYY-MM-DD`).
    pub retrieved: String,
    /// Document title.
    pub document: String,
    /// Document revision / edition.
    pub revision: String,
    /// Printed page.
    pub page: String,
    /// Printed table or section.
    pub table: String,
    /// How the value was obtained (`published`, `converted`).
    pub method: String,
    /// Optional transcription note (flow at which the value is quoted, …).
    pub notes: Option<String>,
}

/// One open valve size with its published equivalent length and citation.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenValve {
    /// File name inside `data/valves/` (e.g. `viking.toml`).
    pub file: &'static str,
    /// Manufacturer as printed in the data file.
    pub manufacturer: String,
    /// Product / model name.
    pub name: String,
    /// Valve kind.
    pub kind: OpenValveKind,
    /// Nominal diameter in mm.
    pub dn: i32,
    /// Equivalent length exactly as printed, in m.
    pub equivalent_length_m: f64,
    /// Hazen-Williams C the printed value refers to.
    pub basis_c: f64,
    /// Published Cv (US gpm at 1 psi), when the sheet gives one.
    pub cv: Option<f64>,
    /// Published Kv (m³/h at 1 bar), when the sheet gives one.
    pub kv_m3_h: Option<f64>,
    /// Published source metadata.
    pub source: OpenValveSource,
}

impl OpenValve {
    /// The printed equivalent length converted to the C = 120 basis.
    ///
    /// A record already on C = 120 is returned unchanged.
    pub fn as_c120(&self) -> f64 {
        if (self.basis_c - 120.0).abs() < f64::EPSILON {
            self.equivalent_length_m
        } else {
            self.equivalent_length_m * (120.0 / self.basis_c).powf(1.852)
        }
    }
}

/// Errors produced while reading the open valve files.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum OpenValveError {
    /// A structural problem in the TOML subset.
    #[error("{file}: line {line}: {message}")]
    Syntax {
        /// File name (`viking.toml` …).
        file: &'static str,
        /// 1-based line number.
        line: usize,
        /// What is wrong.
        message: String,
    },

    /// A required key is missing.
    #[error("{file}: missing key `{key}`")]
    Missing {
        /// File name.
        file: &'static str,
        /// Missing key.
        key: String,
    },

    /// A key has the wrong value type.
    #[error("{file}: key `{key}` has the wrong type (found {found})")]
    Type {
        /// File name.
        file: &'static str,
        /// Offending key.
        key: String,
        /// Type that was found.
        found: &'static str,
    },

    /// A record is invalid.
    #[error("{file}: valve `{valve}`: {message}")]
    Valve {
        /// File name.
        file: &'static str,
        /// Valve name.
        valve: String,
        /// What is wrong.
        message: String,
    },
}

/// The compiled-in valve files, in registry order.
const FILES: [(&str, &str); 10] = [
    ("viking.toml", include_str!("../data/valves/viking.toml")),
    (
        "reliable.toml",
        include_str!("../data/valves/reliable.toml"),
    ),
    ("tyco.toml", include_str!("../data/valves/tyco.toml")),
    (
        "victaulic.toml",
        include_str!("../data/valves/victaulic.toml"),
    ),
    ("bermad.toml", include_str!("../data/valves/bermad.toml")),
    (
        "rapidrop.toml",
        include_str!("../data/valves/rapidrop.toml"),
    ),
    ("hdfire.toml", include_str!("../data/valves/hdfire.toml")),
    ("wormald.toml", include_str!("../data/valves/wormald.toml")),
    ("raphael.toml", include_str!("../data/valves/raphael.toml")),
    ("minimax.toml", include_str!("../data/valves/minimax.toml")),
];

/// Loads every compiled-in open valve record, in registry/file order.
///
/// # Errors
/// [`OpenValveError`] when a file or record is malformed, a source is not an
/// `https://` URL, or two records share manufacturer, name and DN. The files
/// are part of the crate, so this is a build-time data bug.
pub fn open_valves() -> Result<Vec<OpenValve>, OpenValveError> {
    let mut valves = Vec::new();
    for (file, text) in FILES {
        let document = parse_document(file, text)?;
        let schema = required_num(&document.top, file, "schema")?;
        if schema != 1.0 {
            return Err(OpenValveError::Syntax {
                file,
                line: 1,
                message: format!("unsupported schema {schema} (expected 1)"),
            });
        }
        let manufacturer = required_str(&document.top, file, "manufacturer")?;
        if manufacturer.trim().is_empty() {
            return Err(OpenValveError::Syntax {
                file,
                line: 1,
                message: "empty manufacturer".to_string(),
            });
        }
        if document.valves.is_empty() {
            return Err(OpenValveError::Syntax {
                file,
                line: 1,
                message: "no [[valve]] records".to_string(),
            });
        }
        for raw in &document.valves {
            valves.push(parse_valve(file, &manufacturer, raw)?);
        }
    }
    valves.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| a.manufacturer.cmp(&b.manufacturer))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.dn.cmp(&b.dn))
    });
    for pair in valves.windows(2) {
        if pair[0].manufacturer == pair[1].manufacturer
            && pair[0].name == pair[1].name
            && pair[0].dn == pair[1].dn
        {
            return Err(OpenValveError::Valve {
                file: pair[0].file,
                valve: pair[0].name.clone(),
                message: format!("duplicate DN {}", pair[0].dn),
            });
        }
    }
    Ok(valves)
}

/// All open records of one valve kind, sorted by manufacturer, name and DN.
pub fn open_valves_by_kind(kind: OpenValveKind) -> Result<Vec<OpenValve>, OpenValveError> {
    Ok(open_valves()?
        .into_iter()
        .filter(|valve| valve.kind == kind)
        .collect())
}

/// All open records of one manufacturer (case-insensitive).
pub fn open_valves_by_manufacturer(manufacturer: &str) -> Result<Vec<OpenValve>, OpenValveError> {
    let wanted = manufacturer.trim();
    Ok(open_valves()?
        .into_iter()
        .filter(|valve| valve.manufacturer.eq_ignore_ascii_case(wanted))
        .collect())
}

/// The first open record of a kind at a DN, if any.
///
/// Several manufacturers can publish the same DN; use
/// [`open_valves_by_kind`] when the choice matters.
pub fn open_valve(kind: OpenValveKind, dn: i32) -> Result<Option<OpenValve>, OpenValveError> {
    Ok(open_valves()?
        .into_iter()
        .find(|valve| valve.kind == kind && valve.dn == dn))
}

/// The longest published equivalent length (C = 120 basis) of any open record
/// of `kind` at `dn`, `None` when no manufacturer publishes that size.
///
/// The open tables' valve columns default to the more conservative of the
/// table value and this maximum ([`crate::project_tables`]); a single valve
/// can still use one manufacturer's own value.
pub fn open_valve_max_c120(kind: OpenValveKind, dn: i32) -> Option<f64> {
    static MAXIMA: std::sync::OnceLock<BTreeMap<(OpenValveKind, i32), f64>> =
        std::sync::OnceLock::new();
    MAXIMA
        .get_or_init(|| {
            let mut maxima: BTreeMap<(OpenValveKind, i32), f64> = BTreeMap::new();
            for valve in open_valves().unwrap_or_default() {
                let entry = maxima.entry((valve.kind, valve.dn)).or_insert(0.0);
                *entry = entry.max(valve.as_c120());
            }
            maxima
        })
        .get(&(kind, dn))
        .copied()
}

/// The selectable product key of a valve record: `manufacturer — name`.
pub fn product_key(valve: &OpenValve) -> String {
    format!("{} — {}", valve.manufacturer, valve.name)
}

/// Every distinct valve product (all sizes of one model are one product), in
/// kind/manufacturer/name order, as `(key, kind)`.
pub fn open_valve_products() -> Vec<(String, OpenValveKind)> {
    let mut products: Vec<(String, OpenValveKind)> = Vec::new();
    for valve in open_valves().unwrap_or_default() {
        let key = product_key(&valve);
        if !products.iter().any(|(existing, _)| *existing == key) {
            products.push((key, valve.kind));
        }
    }
    products
}

/// The record of product `key` ([`product_key`]) at `dn`, if published.
pub fn open_valve_product(key: &str, dn: i32) -> Option<OpenValve> {
    open_valves()
        .unwrap_or_default()
        .into_iter()
        .find(|valve| valve.dn == dn && product_key(valve) == key.trim())
}

/// One parsed value of the TOML subset.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Str(String),
    Num(f64),
    Bool(bool),
    Array(Vec<Value>),
}

impl Value {
    fn type_name(&self) -> &'static str {
        match self {
            Self::Str(_) => "string",
            Self::Num(_) => "number",
            Self::Bool(_) => "boolean",
            Self::Array(_) => "array",
        }
    }
}

/// One raw `[[valve]]` block.
#[derive(Debug, Default)]
struct RawValve {
    values: BTreeMap<String, Value>,
}

/// A parsed valve file.
#[derive(Debug, Default)]
struct Document {
    top: BTreeMap<String, Value>,
    valves: Vec<RawValve>,
}

fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    let mut escaped = false;
    for (index, character) in line.char_indices() {
        if escaped {
            escaped = false;
        } else if character == '\\' && quoted {
            escaped = true;
        } else if character == '"' {
            quoted = !quoted;
        } else if character == '#' && !quoted {
            return &line[..index];
        }
    }
    line
}

fn parse_scalar(text: &str) -> Option<Value> {
    let text = text.trim();
    if let Some(inner) = text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        return Some(Value::Str(
            inner.replace("\\\"", "\"").replace("\\\\", "\\"),
        ));
    }
    if text == "true" {
        return Some(Value::Bool(true));
    }
    if text == "false" {
        return Some(Value::Bool(false));
    }
    if let Some(inner) = text
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        let mut items = Vec::new();
        for item in inner.split(',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            items.push(parse_scalar(item)?);
        }
        return Some(Value::Array(items));
    }
    text.parse::<f64>().ok().map(Value::Num)
}

fn parse_document(file: &'static str, text: &str) -> Result<Document, OpenValveError> {
    let mut document = Document::default();
    let mut in_valve = false;
    for (index, raw) in text.lines().enumerate() {
        let line_number = index + 1;
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[valve]]" {
            document.valves.push(RawValve::default());
            in_valve = true;
            continue;
        }
        if line.starts_with('[') {
            return Err(OpenValveError::Syntax {
                file,
                line: line_number,
                message: format!("unsupported section `{line}`"),
            });
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(OpenValveError::Syntax {
                file,
                line: line_number,
                message: "expected `key = value`".to_string(),
            });
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(OpenValveError::Syntax {
                file,
                line: line_number,
                message: "empty key".to_string(),
            });
        }
        let Some(value) = parse_scalar(value) else {
            return Err(OpenValveError::Syntax {
                file,
                line: line_number,
                message: format!("invalid value for `{key}`"),
            });
        };
        let map = if in_valve {
            &mut document.valves.last_mut().expect("valve pushed").values
        } else {
            &mut document.top
        };
        if map.insert(key.to_string(), value).is_some() {
            return Err(OpenValveError::Syntax {
                file,
                line: line_number,
                message: format!("duplicate key `{key}`"),
            });
        }
    }
    Ok(document)
}

fn required<'a>(
    map: &'a BTreeMap<String, Value>,
    file: &'static str,
    key: &str,
) -> Result<&'a Value, OpenValveError> {
    map.get(key).ok_or_else(|| OpenValveError::Missing {
        file,
        key: key.to_string(),
    })
}

fn required_str(
    map: &BTreeMap<String, Value>,
    file: &'static str,
    key: &str,
) -> Result<String, OpenValveError> {
    match required(map, file, key)? {
        Value::Str(value) => Ok(value.clone()),
        other => Err(OpenValveError::Type {
            file,
            key: key.to_string(),
            found: other.type_name(),
        }),
    }
}

fn required_num(
    map: &BTreeMap<String, Value>,
    file: &'static str,
    key: &str,
) -> Result<f64, OpenValveError> {
    match required(map, file, key)? {
        Value::Num(value) => Ok(*value),
        other => Err(OpenValveError::Type {
            file,
            key: key.to_string(),
            found: other.type_name(),
        }),
    }
}

fn optional_num(
    map: &BTreeMap<String, Value>,
    file: &'static str,
    key: &str,
) -> Result<Option<f64>, OpenValveError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Num(value)) => Ok(Some(*value)),
        Some(other) => Err(OpenValveError::Type {
            file,
            key: key.to_string(),
            found: other.type_name(),
        }),
    }
}

fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
}

fn parse_valve(
    file: &'static str,
    manufacturer: &str,
    raw: &RawValve,
) -> Result<OpenValve, OpenValveError> {
    let name = required_str(&raw.values, file, "name")?;
    let kind_text = required_str(&raw.values, file, "kind")?;
    let kind = OpenValveKind::parse(&kind_text).ok_or_else(|| OpenValveError::Valve {
        file,
        valve: name.clone(),
        message: format!("unknown kind `{kind_text}`"),
    })?;
    let dn = required_num(&raw.values, file, "dn")?;
    if dn.fract() != 0.0 || dn < 1.0 || dn > 1000.0 {
        return Err(OpenValveError::Valve {
            file,
            valve: name,
            message: format!("DN {dn} is not a positive integer"),
        });
    }
    let length = required_num(&raw.values, file, "equivalent_length_m")?;
    if !length.is_finite() || length <= 0.0 {
        return Err(OpenValveError::Valve {
            file,
            valve: name,
            message: format!("equivalent length {length} is not positive"),
        });
    }
    let basis_c = required_num(&raw.values, file, "basis_c")?;
    if !(90.0..=160.0).contains(&basis_c) {
        return Err(OpenValveError::Valve {
            file,
            valve: name,
            message: format!("basis_c {basis_c} outside 90..160"),
        });
    }
    let source = OpenValveSource {
        url: required_str(&raw.values, file, "source_url")?,
        retrieved: required_str(&raw.values, file, "source_retrieved")?,
        document: required_str(&raw.values, file, "source_document")?,
        revision: required_str(&raw.values, file, "source_revision")?,
        page: required_str(&raw.values, file, "source_page")?,
        table: required_str(&raw.values, file, "source_table")?,
        method: required_str(&raw.values, file, "source_method")?,
        notes: raw
            .values
            .get("notes")
            .map(|value| match value {
                Value::Str(text) => Ok(text.clone()),
                other => Err(OpenValveError::Type {
                    file,
                    key: "notes".to_string(),
                    found: other.type_name(),
                }),
            })
            .transpose()?,
    };
    if !source.url.starts_with("https://") {
        return Err(OpenValveError::Valve {
            file,
            valve: name,
            message: format!("source URL is not https: {}", source.url),
        });
    }
    if !is_date(&source.retrieved) {
        return Err(OpenValveError::Valve {
            file,
            valve: name,
            message: format!("retrieval date `{}` is not YYYY-MM-DD", source.retrieved),
        });
    }
    if source.document.trim().is_empty()
        || source.revision.trim().is_empty()
        || source.page.trim().is_empty()
        || source.table.trim().is_empty()
        || source.method.trim().is_empty()
    {
        return Err(OpenValveError::Valve {
            file,
            valve: name,
            message: "incomplete source block".to_string(),
        });
    }
    Ok(OpenValve {
        file,
        manufacturer: manufacturer.to_string(),
        name,
        kind,
        dn: dn as i32,
        equivalent_length_m: length,
        basis_c,
        cv: optional_num(&raw.values, file, "cv")?,
        kv_m3_h: optional_num(&raw.values, file, "kv_m3_h")?,
        source,
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_product_resolves_per_size_and_the_conservative_maximum_covers_it() {
        let valves = open_valves().expect("open valves");
        let sample = valves
            .iter()
            .find(|valve| valve.kind == OpenValveKind::Check)
            .expect("a check valve");
        let found = open_valve_product(&product_key(sample), sample.dn).expect("product");
        assert_eq!(found.equivalent_length_m, sample.equivalent_length_m);
        assert!(open_valve_product(&product_key(sample), 9_999).is_none());
        let max = open_valve_max_c120(OpenValveKind::Check, sample.dn).expect("max");
        assert!(max >= sample.as_c120());
    }

    use super::*;

    #[test]
    fn every_file_loads_with_a_complete_source() {
        let valves = open_valves().expect("open valve data");
        assert!(valves.len() >= 50, "only {} records", valves.len());
        for valve in &valves {
            assert!(valve.source.url.starts_with("https://"));
            assert!(valve.source.retrieved.starts_with("2026-"));
            assert!(!valve.source.document.is_empty());
            assert!(valve.equivalent_length_m > 0.0);
        }
    }

    #[test]
    fn all_four_kinds_are_present() {
        for kind in [
            OpenValveKind::Check,
            OpenValveKind::WetAlarm,
            OpenValveKind::DryAlarm,
            OpenValveKind::Deluge,
        ] {
            let valves = open_valves_by_kind(kind).expect("kind lookup");
            assert!(!valves.is_empty(), "no records for {}", kind.as_str());
        }
    }

    #[test]
    fn c100_values_convert_to_c120() {
        let vxr = open_valves_by_manufacturer("Viking")
            .expect("Viking")
            .into_iter()
            .find(|valve| valve.name.contains("VXR") && valve.dn == 100)
            .expect("VXR DN100");
        assert!((vxr.basis_c - 100.0).abs() < f64::EPSILON);
        assert!((vxr.as_c120() - 6.4 * 1.2_f64.powf(1.852)).abs() < 0.01);
    }

    #[test]
    fn lookup_by_kind_and_dn() {
        let valve = open_valve(OpenValveKind::WetAlarm, 100)
            .expect("lookup")
            .expect("a wet alarm valve at DN100");
        assert!(valve.dn == 100);
        assert!(open_valve(OpenValveKind::Check, 999)
            .expect("lookup")
            .is_none());
    }
}
