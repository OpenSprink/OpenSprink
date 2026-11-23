//! Open pipe inner diameters from manufacturer dimension tables.
//!
//! Public steel-pipe dimension tables are stored in
//! `data/pipes/<manufacturer>.toml`. This module parses them (same small TOML
//! subset as `open_premix`, no `toml` dependency) and exposes one
//! [`OpenPipe`] per published DN/series.
//!
//! # Scope
//!
//! The files cover the two series that matter for the legacy equivalent-length
//! tables:
//!
//! * **EN 10255** threaded steel pipe, medium and heavy, DN6/DN15–DN150
//!   (Georg Fischer p. 74; Tata Steel INSTALL PLUS 235), and
//! * **EN 10220** steel pipe, *normal wall* (the DIN 2458/DIN 2448 series,
//!   Sikla `Normalwanddicke`), welded p. 17.3 and seamless p. 17.2, DN10–DN600,
//!   and **DIN 2440** medium threaded tube (the older small-size series), DN6–DN125.
//!
//! The normal-wall series is the one that reproduces the familiar sprinkler
//! bore sizes (`DN50 60.3 × 2.3 = 55.7 mm`, `DN100 114.3 × 3.2 = 107.9 mm`,
//! `DN150 168.3 × 4.0 = 160.3 mm`). EN 10255 medium gives
//! `DN25 33.7 × 3.2 = 27.3 mm`.
//!
//! Every row stores the printed outside diameter, wall and inside diameter.
//! The loader verifies `id ≈ od - 2·wall` (within 0.3 mm, because the
//! catalogues round the printed inside diameter) rather than recomputing it,
//! so the published value is the one callers receive.
//!
//! Nothing here changes a calculation default. [`crate::aequival`] remains the
//! built-in source.
//!
//! German: *Innendurchmesser* (inner diameter), *Wanddicke* (wall thickness),
//! *Nennweite* (nominal diameter).

use std::collections::BTreeMap;

/// One published pipe size.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenPipe {
    /// File name inside `data/pipes/`.
    pub file: &'static str,
    /// Manufacturer / publisher as printed in the data file.
    pub manufacturer: String,
    /// Dimensional standard (`EN 10255`, `EN 10220`, …).
    pub standard: String,
    /// Wall series (`medium`, `heavy`, `normal wall (DIN 2458)`).
    pub series: String,
    /// Nominal diameter in mm.
    pub dn: i32,
    /// Published outside diameter in mm.
    pub od_mm: f64,
    /// Published wall thickness in mm.
    pub wall_mm: f64,
    /// Published inside diameter in mm.
    pub id_mm: f64,
    /// Published source metadata of the table.
    pub source: OpenPipeSource,
}

/// Published source of one pipe-dimension table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPipeSource {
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
    /// Printed table name.
    pub table: String,
    /// How the values were obtained (`table`).
    pub method: String,
}

/// Errors produced while reading the open pipe files.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum OpenPipeError {
    /// A structural problem in the TOML subset.
    #[error("{file}: line {line}: {message}")]
    Syntax {
        /// File name (`georg_fischer.toml` …).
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

    /// A row is invalid or inconsistent.
    #[error("{file}: DN {dn}: {message}")]
    Row {
        /// File name.
        file: &'static str,
        /// Nominal diameter of the row.
        dn: i32,
        /// What is wrong.
        message: String,
    },
}

/// The compiled-in pipe files, in registry order.
const FILES: [(&str, &str); 7] = [
    (
        "georg_fischer.toml",
        include_str!("../data/pipes/georg_fischer.toml"),
    ),
    (
        "georg_fischer_heavy.toml",
        include_str!("../data/pipes/georg_fischer_heavy.toml"),
    ),
    (
        "tata_steel.toml",
        include_str!("../data/pipes/tata_steel.toml"),
    ),
    (
        "tata_steel_heavy.toml",
        include_str!("../data/pipes/tata_steel_heavy.toml"),
    ),
    (
        "en10220_normal_wall.toml",
        include_str!("../data/pipes/en10220_normal_wall.toml"),
    ),
    (
        "en10220_seamless_normal_wall.toml",
        include_str!("../data/pipes/en10220_seamless_normal_wall.toml"),
    ),
    (
        "din_2440_medium.toml",
        include_str!("../data/pipes/din_2440_medium.toml"),
    ),
];

/// Loads every compiled-in open pipe row, in registry/file order.
///
/// # Errors
/// [`OpenPipeError`] when a file or row is malformed, a source is not an
/// `https://` URL, the printed inside diameter differs from
/// `od - 2·wall` by more than 0.3 mm, or a manufacturer/standard/series/DN
/// combination is duplicated.
pub fn open_pipes() -> Result<Vec<OpenPipe>, OpenPipeError> {
    let mut pipes = Vec::new();
    for (file, text) in FILES {
        let document = parse_document(file, text)?;
        let schema = required_num(&document.top, file, "schema")?;
        if schema != 1.0 {
            return Err(OpenPipeError::Syntax {
                file,
                line: 1,
                message: format!("unsupported schema {schema} (expected 1)"),
            });
        }
        let manufacturer = required_str(&document.top, file, "manufacturer")?;
        let standard = required_str(&document.top, file, "standard")?;
        let series = required_str(&document.top, file, "series")?;
        let source = OpenPipeSource {
            url: required_str(&document.top, file, "source_url")?,
            retrieved: required_str(&document.top, file, "source_retrieved")?,
            document: required_str(&document.top, file, "source_document")?,
            revision: required_str(&document.top, file, "source_revision")?,
            page: required_str(&document.top, file, "source_page")?,
            table: required_str(&document.top, file, "source_table")?,
            method: required_str(&document.top, file, "source_method")?,
        };
        if !source.url.starts_with("https://") {
            return Err(OpenPipeError::Syntax {
                file,
                line: 1,
                message: format!("source URL is not https: {}", source.url),
            });
        }
        if !is_date(&source.retrieved) {
            return Err(OpenPipeError::Syntax {
                file,
                line: 1,
                message: format!("retrieval date `{}` is not YYYY-MM-DD", source.retrieved),
            });
        }
        if document.pipes.is_empty() {
            return Err(OpenPipeError::Syntax {
                file,
                line: 1,
                message: "no [[pipe]] records".to_string(),
            });
        }
        for raw in &document.pipes {
            let dn = required_num(&raw.values, file, "dn")?;
            if dn.fract() != 0.0 || dn < 1.0 || dn > 2200.0 {
                return Err(OpenPipeError::Row {
                    file,
                    dn: dn as i32,
                    message: format!("DN {dn} is not a positive integer"),
                });
            }
            let od = required_num(&raw.values, file, "od_mm")?;
            let wall = required_num(&raw.values, file, "wall_mm")?;
            let id = required_num(&raw.values, file, "id_mm")?;
            if od <= 0.0 || wall <= 0.0 || id <= 0.0 {
                return Err(OpenPipeError::Row {
                    file,
                    dn: dn as i32,
                    message: "diameter or wall is not positive".to_string(),
                });
            }
            if wall * 2.0 >= od {
                return Err(OpenPipeError::Row {
                    file,
                    dn: dn as i32,
                    message: format!("wall {wall} leaves no bore in OD {od}"),
                });
            }
            let derived = od - 2.0 * wall;
            if (derived - id).abs() > 0.3 {
                return Err(OpenPipeError::Row {
                    file,
                    dn: dn as i32,
                    message: format!(
                        "printed ID {id} differs from OD - 2*wall ({derived:.2}) by more than 0.3 mm"
                    ),
                });
            }
            pipes.push(OpenPipe {
                file,
                manufacturer: manufacturer.clone(),
                standard: standard.clone(),
                series: series.clone(),
                dn: dn as i32,
                od_mm: od,
                wall_mm: wall,
                id_mm: id,
                source: source.clone(),
            });
        }
    }
    pipes.sort_by(|a, b| {
        a.manufacturer
            .cmp(&b.manufacturer)
            .then_with(|| a.standard.cmp(&b.standard))
            .then_with(|| a.series.cmp(&b.series))
            .then_with(|| a.dn.cmp(&b.dn))
    });
    for pair in pipes.windows(2) {
        if pair[0].manufacturer == pair[1].manufacturer
            && pair[0].standard == pair[1].standard
            && pair[0].series == pair[1].series
            && pair[0].dn == pair[1].dn
        {
            return Err(OpenPipeError::Row {
                file: pair[0].file,
                dn: pair[0].dn,
                message: "duplicate DN in the same series".to_string(),
            });
        }
    }
    Ok(pipes)
}

/// All rows of one standard/series (both case-insensitive), sorted by DN.
pub fn open_pipe_series(standard: &str, series: &str) -> Result<Vec<OpenPipe>, OpenPipeError> {
    let mut rows: Vec<OpenPipe> = open_pipes()?
        .into_iter()
        .filter(|pipe| {
            pipe.standard.eq_ignore_ascii_case(standard.trim())
                && pipe.series.eq_ignore_ascii_case(series.trim())
        })
        .collect();
    rows.sort_by_key(|pipe| pipe.dn);
    Ok(rows)
}

/// The printed inside diameter for a standard/series at a DN, if published.
///
/// When more than one manufacturer publishes the same combination, the first
/// in registry order is returned; [`open_pipe_series`] exposes all of them.
pub fn inner_diameter_mm(
    standard: &str,
    series: &str,
    dn: i32,
) -> Result<Option<f64>, OpenPipeError> {
    Ok(open_pipes()?
        .into_iter()
        .find(|pipe| {
            pipe.standard.eq_ignore_ascii_case(standard.trim())
                && pipe.series.eq_ignore_ascii_case(series.trim())
                && pipe.dn == dn
        })
        .map(|pipe| pipe.id_mm))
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

#[derive(Debug, Default)]
struct RawPipe {
    values: BTreeMap<String, Value>,
}

#[derive(Debug, Default)]
struct Document {
    top: BTreeMap<String, Value>,
    pipes: Vec<RawPipe>,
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

fn parse_document(file: &'static str, text: &str) -> Result<Document, OpenPipeError> {
    let mut document = Document::default();
    let mut in_pipe = false;
    for (index, raw) in text.lines().enumerate() {
        let line_number = index + 1;
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[pipe]]" {
            document.pipes.push(RawPipe::default());
            in_pipe = true;
            continue;
        }
        if line.starts_with('[') {
            return Err(OpenPipeError::Syntax {
                file,
                line: line_number,
                message: format!("unsupported section `{line}`"),
            });
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(OpenPipeError::Syntax {
                file,
                line: line_number,
                message: "expected `key = value`".to_string(),
            });
        };
        let key = key.trim();
        let Some(value) = parse_scalar(value) else {
            return Err(OpenPipeError::Syntax {
                file,
                line: line_number,
                message: format!("invalid value for `{key}`"),
            });
        };
        let map = if in_pipe {
            &mut document.pipes.last_mut().expect("pipe pushed").values
        } else {
            &mut document.top
        };
        if map.insert(key.to_string(), value).is_some() {
            return Err(OpenPipeError::Syntax {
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
) -> Result<&'a Value, OpenPipeError> {
    map.get(key).ok_or_else(|| OpenPipeError::Missing {
        file,
        key: key.to_string(),
    })
}

fn required_str(
    map: &BTreeMap<String, Value>,
    file: &'static str,
    key: &str,
) -> Result<String, OpenPipeError> {
    match required(map, file, key)? {
        Value::Str(value) => Ok(value.clone()),
        other => Err(OpenPipeError::Type {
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
) -> Result<f64, OpenPipeError> {
    match required(map, file, key)? {
        Value::Num(value) => Ok(*value),
        other => Err(OpenPipeError::Type {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_loads_and_the_ids_match_od_and_wall() {
        let pipes = open_pipes().expect("open pipe data");
        assert!(pipes.len() >= 50, "only {} rows", pipes.len());
        for pipe in &pipes {
            assert!(pipe.source.url.starts_with("https://"));
            assert!((pipe.od_mm - 2.0 * pipe.wall_mm - pipe.id_mm).abs() <= 0.3);
        }
    }

    #[test]
    fn gf_en10255_medium_dn25_is_27_3() {
        let rows = open_pipe_series("EN 10255", "medium").expect("EN 10255 medium");
        let dn25 = rows
            .iter()
            .find(|pipe| pipe.manufacturer == "Georg Fischer" && pipe.dn == 25)
            .expect("GF DN25");
        assert_eq!(dn25.od_mm, 33.7);
        assert_eq!(dn25.wall_mm, 3.2);
        assert_eq!(dn25.id_mm, 27.3);
    }

    #[test]
    fn normal_wall_reproduces_the_sprinkler_bores() {
        let rows = open_pipe_series("EN 10220", "normal wall (DIN 2458)").expect("normal wall");
        let expected = [
            (50, 55.7),
            (65, 70.9),
            (80, 83.1),
            (100, 107.9),
            (150, 160.3),
            (200, 210.1),
            (300, 312.7),
            (600, 597.4),
        ];
        for (dn, id) in expected {
            let row = rows.iter().find(|pipe| pipe.dn == dn).expect("DN row");
            assert!(
                (row.id_mm - id).abs() < 1e-9,
                "DN{dn}: {} != {id}",
                row.id_mm
            );
        }
    }

    #[test]
    fn lookup_is_case_insensitive() {
        assert_eq!(
            inner_diameter_mm("en 10255", "MEDIUM", 25).expect("lookup"),
            Some(27.3)
        );
        assert_eq!(
            inner_diameter_mm("EN 10220", "normal wall (DIN 2458)", 999).expect("lookup"),
            None
        );
    }
}
