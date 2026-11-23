//! Open equivalent-length tables transcribed from the published standards.
//!
//! [`crate::aequival::default_equivalent_table`] returns the open
//! `default.toml` table below, so the built-in default is publishable. This
//! module loads the data files under `data/equivalent_lengths/*.toml`, which
//! contain **only** values transcribed from public sources (VdS CEA 4001
//! the VdS CEA 4001 equivalent-length table, FM Global Data Sheet 3-0 Table 12(a), the aquatherm red pipe
//! catalogue) plus inner diameters derived from public pipe-dimension tables
//! (EN 10255, EN 10220, DIN 2463, DIN 8074/8078, ASME B36.10M, Geberit
//! Mapress).
//!
//! The files are compiled in with [`include_str!`], so a release binary needs
//! no data directory at run time. Each file carries its own citation header;
//! [`OpenEquivalentTable::source`] exposes the same metadata to callers.
//!
//! The format is a deliberately small TOML subset: top-level `key = value`
//! pairs, strings, numbers, booleans and (nested) arrays. There are no tables,
//! date values or inline tables, so the module needs no `toml` dependency.
//!
//! German: *Äquivalentlängentabelle* (equivalent-length table).

use std::collections::BTreeMap;

use crate::aequival::{EquivalentLengthTable, TableRow};

/// Number of columns in one `rows` entry: `dn, inner_diameter_mm, tee_m,
/// elbow_welded_m, elbow_m, gate_m, check_m, wet_alarm_m, dry_alarm_m,
/// deluge_m`.
const ROW_COLUMNS: usize = 10;

/// The published-source metadata of one open table (the TOML header).
#[derive(Debug, Clone, PartialEq)]
pub struct SourceCitation {
    /// Standard or handbook (e.g. `VdS CEA 4001`).
    pub standard: String,
    /// Edition / revision (e.g. `2010-11 (04)`).
    pub edition: String,
    /// Table or section number (e.g. `12(a)`).
    pub table: String,
    /// Public URL the values were retrieved from.
    pub url: String,
    /// Retrieval date (`YYYY-MM-DD`).
    pub retrieved: String,
    /// Unit of the equivalent lengths (always `m` in the shipped files).
    pub units: String,
    /// Hazen-Williams C factor named by the table title (120, 140 or 150).
    pub c_factor: f64,
    /// C factor the printed equivalent lengths themselves refer to (usually
    /// 120 for the VdS/FM tables; the calculator applies `(C/120)^1.85`).
    pub base_c: f64,
    /// What the `dn` key means in this table (`DN` or `OD`, with unit).
    pub dn_semantics: String,
}

/// One loaded open table: the lookup table plus its citation.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenEquivalentTable {
    /// File name inside `data/equivalent_lengths/` (e.g. `01.toml`).
    pub file: &'static str,
    /// Stable slug (e.g. `vds_cea4001_welded`).
    pub slug: String,
    /// Published-source metadata.
    pub source: SourceCitation,
    /// The table in the same shape as the legacy `AEQUIVAL.dat` tables.
    pub table: EquivalentLengthTable,
}

/// Errors produced while reading the open data files.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenTableError {
    /// A structural problem in the TOML subset.
    #[error("{file}: line {line}: {message}")]
    Syntax {
        /// File name (`01.toml` …).
        file: String,
        /// 1-based line number.
        line: usize,
        /// What is wrong.
        message: String,
    },

    /// A required key is missing.
    #[error("{file}: missing key `{key}`")]
    Missing {
        /// File name.
        file: String,
        /// Missing key.
        key: String,
    },

    /// A key has the wrong value type.
    #[error("{file}: key `{key}` has the wrong type (found {found})")]
    Type {
        /// File name.
        file: String,
        /// Offending key.
        key: String,
        /// Type that was found.
        found: &'static str,
    },

    /// A `rows` entry is malformed.
    #[error("{file}: row {row}: {message}")]
    Row {
        /// File name.
        file: String,
        /// 1-based row index inside `rows`.
        row: usize,
        /// What is wrong.
        message: String,
    },

    /// Two rows use the same `dn`.
    #[error("{file}: duplicate DN/OD {dn}")]
    DuplicateDn {
        /// File name.
        file: String,
        /// Duplicated key.
        dn: i32,
    },

    /// The requested table id does not exist.
    #[error("no open equivalent-length table with id {id}")]
    TableNotFound {
        /// Requested id.
        id: i32,
    },
}

/// The compiled-in data files, in id order.
const FILES: [(&str, &str); 11] = [
    (
        "01.toml",
        include_str!("../data/equivalent_lengths/01.toml"),
    ),
    (
        "02.toml",
        include_str!("../data/equivalent_lengths/02.toml"),
    ),
    (
        "03.toml",
        include_str!("../data/equivalent_lengths/03.toml"),
    ),
    (
        "04.toml",
        include_str!("../data/equivalent_lengths/04.toml"),
    ),
    (
        "05.toml",
        include_str!("../data/equivalent_lengths/05.toml"),
    ),
    (
        "06.toml",
        include_str!("../data/equivalent_lengths/06.toml"),
    ),
    (
        "07.toml",
        include_str!("../data/equivalent_lengths/07.toml"),
    ),
    (
        "08.toml",
        include_str!("../data/equivalent_lengths/08.toml"),
    ),
    (
        "09.toml",
        include_str!("../data/equivalent_lengths/09.toml"),
    ),
    (
        "10.toml",
        include_str!("../data/equivalent_lengths/10.toml"),
    ),
    (
        "11.toml",
        include_str!("../data/equivalent_lengths/11.toml"),
    ),
];

/// The candidate replacement for the built-in default table.
///
/// It is kept out of [`FILES`] so the built-in table stays the production
/// default until the switch is approved; [`open_default_table`] loads it for
/// tests and for a future opt-in.
const DEFAULT_FILE: &str = include_str!("../data/equivalent_lengths/default.toml");

/// Loads the candidate replacement of the built-in default table
/// (`data/equivalent_lengths/default.toml`).
///
/// Every row carries a public source (see the file header). The table is
/// deliberately not the production default yet.
///
/// # Errors
/// [`OpenTableError`] when the data file is malformed. The file is part of the
/// crate, so this is a build-time data bug, not a runtime input error.
pub fn open_default_table() -> Result<OpenEquivalentTable, OpenTableError> {
    parse_table("default.toml", DEFAULT_FILE)
}

/// Loads every compiled-in open table, in id order.
///
/// # Errors
/// [`OpenTableError`] when a data file is malformed. The files are part of the
/// crate, so this is a build-time data bug, not a runtime input error.
pub fn open_equivalent_tables() -> Result<Vec<OpenEquivalentTable>, OpenTableError> {
    FILES
        .iter()
        .map(|(file, text)| parse_table(file, text))
        .collect()
}

/// Loads the open table with `id` (1-based, matching the legacy
/// `AEQUIVAL.dat` `ID` column).
///
/// # Errors
/// [`OpenTableError::TableNotFound`] when no file has that id, or any parse
/// error from [`open_equivalent_tables`].
pub fn open_equivalent_table(id: i32) -> Result<OpenEquivalentTable, OpenTableError> {
    open_equivalent_tables()?
        .into_iter()
        .find(|table| table.table.id == id)
        .ok_or(OpenTableError::TableNotFound { id })
}

/// One parsed value of the TOML subset.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    /// `"text"`
    Str(String),
    /// Integer or float.
    Num(f64),
    /// `true` / `false`.
    Bool(bool),
    /// `[a, b, …]`
    Array(Vec<Value>),
}

impl Value {
    /// Human-readable type name for error messages.
    fn type_name(&self) -> &'static str {
        match self {
            Value::Str(_) => "string",
            Value::Num(_) => "number",
            Value::Bool(_) => "boolean",
            Value::Array(_) => "array",
        }
    }
}

/// A tiny recursive-descent parser for the TOML subset used by the data files.
struct Parser<'a> {
    file: &'a str,
    chars: Vec<char>,
    pos: usize,
    line: usize,
}

impl<'a> Parser<'a> {
    fn new(file: &'a str, text: &'a str) -> Self {
        Self {
            file,
            chars: text.chars().collect(),
            pos: 0,
            line: 1,
        }
    }

    fn error(&self, line: usize, message: impl Into<String>) -> OpenTableError {
        OpenTableError::Syntax {
            file: self.file.to_string(),
            line,
            message: message.into(),
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
        }
        Some(c)
    }

    /// Skips whitespace and `#` comments.
    fn skip_trivia(&mut self) {
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() => {
                    self.bump();
                }
                Some('#') => {
                    while let Some(c) = self.bump() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
    }

    fn parse_document(&mut self) -> Result<BTreeMap<String, Value>, OpenTableError> {
        let mut map = BTreeMap::new();
        loop {
            self.skip_trivia();
            if self.peek().is_none() {
                return Ok(map);
            }
            let line = self.line;
            let key = self.parse_key()?;
            self.skip_trivia();
            if self.bump() != Some('=') {
                return Err(self.error(line, format!("expected `=` after key `{key}`")));
            }
            let value = self.parse_value()?;
            if map.insert(key.clone(), value).is_some() {
                return Err(self.error(line, format!("duplicate key `{key}`")));
            }
        }
    }

    fn parse_key(&mut self) -> Result<String, OpenTableError> {
        let line = self.line;
        let mut key = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                key.push(c);
                self.bump();
            } else {
                break;
            }
        }
        if key.is_empty() {
            return Err(self.error(line, "expected a key"));
        }
        Ok(key)
    }

    fn parse_value(&mut self) -> Result<Value, OpenTableError> {
        self.skip_trivia();
        let line = self.line;
        match self.peek() {
            Some('"') => self.parse_string(),
            Some('[') => self.parse_array(),
            Some(c) if c.is_ascii_digit() || c == '-' || c == '+' => self.parse_number(),
            Some('t') | Some('f') => self.parse_bool(),
            Some(other) => Err(self.error(line, format!("unexpected character `{other}`"))),
            None => Err(self.error(line, "unexpected end of file")),
        }
    }

    fn parse_string(&mut self) -> Result<Value, OpenTableError> {
        let line = self.line;
        self.bump(); // opening quote
        let mut out = String::new();
        loop {
            match self.bump() {
                Some('"') => return Ok(Value::Str(out)),
                Some('\\') => match self.bump() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        return Err(self.error(line, format!("unknown escape `\\{other}`")))
                    }
                    None => return Err(self.error(line, "unterminated escape")),
                },
                Some(c) => out.push(c),
                None => return Err(self.error(line, "unterminated string")),
            }
        }
    }

    fn parse_array(&mut self) -> Result<Value, OpenTableError> {
        let line = self.line;
        self.bump(); // opening bracket
        let mut items = Vec::new();
        loop {
            self.skip_trivia();
            if self.peek() == Some(']') {
                self.bump();
                return Ok(Value::Array(items));
            }
            items.push(self.parse_value()?);
            self.skip_trivia();
            match self.bump() {
                Some(',') => continue,
                Some(']') => return Ok(Value::Array(items)),
                Some(other) => {
                    return Err(self.error(
                        self.line,
                        format!("expected `,` or `]` in array, found `{other}`"),
                    ))
                }
                None => return Err(self.error(line, "unterminated array")),
            }
        }
    }

    fn parse_number(&mut self) -> Result<Value, OpenTableError> {
        let line = self.line;
        let mut text = String::new();
        if let Some(sign) = self.peek() {
            if sign == '-' || sign == '+' {
                text.push(sign);
                self.bump();
            }
        }
        while let Some(c) = self.peek() {
            let exponent_sign =
                (c == '-' || c == '+') && matches!(text.chars().last(), Some('e' | 'E'));
            if c.is_ascii_digit() || c == '.' || c == 'e' || c == 'E' || exponent_sign {
                text.push(c);
                self.bump();
            } else {
                break;
            }
        }
        text.parse::<f64>()
            .map(Value::Num)
            .map_err(|_| self.error(line, format!("invalid number `{text}`")))
    }

    fn parse_bool(&mut self) -> Result<Value, OpenTableError> {
        let line = self.line;
        if self.chars[self.pos..].starts_with(&['t', 'r', 'u', 'e']) {
            self.pos += 4;
            Ok(Value::Bool(true))
        } else if self.chars[self.pos..].starts_with(&['f', 'a', 'l', 's', 'e']) {
            self.pos += 5;
            Ok(Value::Bool(false))
        } else {
            Err(self.error(line, "invalid literal (expected `true` or `false`)"))
        }
    }
}

fn required<'a>(
    map: &'a BTreeMap<String, Value>,
    file: &str,
    key: &str,
) -> Result<&'a Value, OpenTableError> {
    map.get(key).ok_or_else(|| OpenTableError::Missing {
        file: file.to_string(),
        key: key.to_string(),
    })
}

fn required_str(
    map: &BTreeMap<String, Value>,
    file: &str,
    key: &str,
) -> Result<String, OpenTableError> {
    match required(map, file, key)? {
        Value::Str(value) => Ok(value.clone()),
        other => Err(OpenTableError::Type {
            file: file.to_string(),
            key: key.to_string(),
            found: other.type_name(),
        }),
    }
}

fn required_num(
    map: &BTreeMap<String, Value>,
    file: &str,
    key: &str,
) -> Result<f64, OpenTableError> {
    match required(map, file, key)? {
        Value::Num(value) => Ok(*value),
        other => Err(OpenTableError::Type {
            file: file.to_string(),
            key: key.to_string(),
            found: other.type_name(),
        }),
    }
}

/// Parses one data file into an [`OpenEquivalentTable`].
fn parse_table(file: &'static str, text: &str) -> Result<OpenEquivalentTable, OpenTableError> {
    let map = Parser::new(file, text).parse_document()?;

    // The column list is documentation, but verify it so a reordered `rows`
    // entry cannot silently change the meaning of a column.
    let expected_columns = [
        "dn",
        "inner_diameter_mm",
        "tee_m",
        "elbow_welded_m",
        "elbow_m",
        "gate_m",
        "check_m",
        "wet_alarm_m",
        "dry_alarm_m",
        "deluge_m",
    ];
    match required(&map, file, "columns")? {
        Value::Array(columns) => {
            let names: Vec<&str> = columns
                .iter()
                .map(|value| match value {
                    Value::Str(name) => Ok(name.as_str()),
                    other => Err(OpenTableError::Type {
                        file: file.to_string(),
                        key: "columns".to_string(),
                        found: other.type_name(),
                    }),
                })
                .collect::<Result<_, _>>()?;
            if names != expected_columns {
                return Err(OpenTableError::Syntax {
                    file: file.to_string(),
                    line: 1,
                    message: format!("`columns` must be {expected_columns:?}, found {names:?}"),
                });
            }
        }
        other => {
            return Err(OpenTableError::Type {
                file: file.to_string(),
                key: "columns".to_string(),
                found: other.type_name(),
            })
        }
    }

    let id = required_num(&map, file, "id")?;
    if id.fract() != 0.0 || id < 1.0 || id > i32::MAX as f64 {
        return Err(OpenTableError::Syntax {
            file: file.to_string(),
            line: 1,
            message: format!("`id` = {id} is not a positive integer"),
        });
    }
    let id = id as i32;

    let mut rows: Vec<TableRow> = Vec::new();
    match required(&map, file, "rows")? {
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                let Value::Array(cells) = item else {
                    return Err(OpenTableError::Row {
                        file: file.to_string(),
                        row: index + 1,
                        message: format!("expected an array of {ROW_COLUMNS} numbers"),
                    });
                };
                if cells.len() != ROW_COLUMNS {
                    return Err(OpenTableError::Row {
                        file: file.to_string(),
                        row: index + 1,
                        message: format!("expected {ROW_COLUMNS} values, found {}", cells.len()),
                    });
                }
                let mut numbers = [0.0f64; ROW_COLUMNS];
                for (cell_index, cell) in cells.iter().enumerate() {
                    let Value::Num(value) = cell else {
                        return Err(OpenTableError::Row {
                            file: file.to_string(),
                            row: index + 1,
                            message: format!(
                                "column {cell_index} is a {}, expected a number",
                                cell.type_name()
                            ),
                        });
                    };
                    if !value.is_finite() || *value < 0.0 {
                        return Err(OpenTableError::Row {
                            file: file.to_string(),
                            row: index + 1,
                            message: format!(
                                "column {cell_index} is not a finite non-negative number"
                            ),
                        });
                    }
                    numbers[cell_index] = *value;
                }
                if numbers[0].fract() != 0.0 {
                    return Err(OpenTableError::Row {
                        file: file.to_string(),
                        row: index + 1,
                        message: "`dn` is not an integer".to_string(),
                    });
                }
                let dn = numbers[0] as i32;
                if rows.iter().any(|row| row.dn == dn) {
                    return Err(OpenTableError::DuplicateDn {
                        file: file.to_string(),
                        dn,
                    });
                }
                if numbers[1] <= 0.0 {
                    return Err(OpenTableError::Row {
                        file: file.to_string(),
                        row: index + 1,
                        message: "inner diameter must be greater than zero".to_string(),
                    });
                }
                rows.push(TableRow {
                    dn,
                    inner_diameter_mm: numbers[1],
                    tee_m: numbers[2],
                    elbow_welded_m: numbers[3],
                    elbow_m: numbers[4],
                    gate_m: numbers[5],
                    check_m: numbers[6],
                    wet_alarm_m: numbers[7],
                    dry_alarm_m: numbers[8],
                    deluge_m: numbers[9],
                });
            }
        }
        other => {
            return Err(OpenTableError::Type {
                file: file.to_string(),
                key: "rows".to_string(),
                found: other.type_name(),
            })
        }
    }

    if rows.is_empty() {
        return Err(OpenTableError::Row {
            file: file.to_string(),
            row: 0,
            message: "no rows".to_string(),
        });
    }

    let source = SourceCitation {
        standard: required_str(&map, file, "standard")?,
        edition: required_str(&map, file, "edition")?,
        table: required_str(&map, file, "table")?,
        url: required_str(&map, file, "source_url")?,
        retrieved: required_str(&map, file, "retrieved")?,
        units: required_str(&map, file, "units")?,
        c_factor: required_num(&map, file, "c_factor")?,
        base_c: required_num(&map, file, "base_c")?,
        dn_semantics: required_str(&map, file, "dn_semantics")?,
    };
    if !(source.c_factor.is_finite() && source.c_factor > 0.0) {
        return Err(OpenTableError::Syntax {
            file: file.to_string(),
            line: 1,
            message: format!("`c_factor` = {} is not a positive number", source.c_factor),
        });
    }
    if !(source.base_c.is_finite() && source.base_c > 0.0) {
        return Err(OpenTableError::Syntax {
            file: file.to_string(),
            line: 1,
            message: format!("`base_c` = {} is not a positive number", source.base_c),
        });
    }

    let table = EquivalentLengthTable::from_parts(
        id,
        required_str(&map, file, "name")?,
        Some(required_str(&map, file, "material")?),
        0,
        rows,
    );

    Ok(OpenEquivalentTable {
        file,
        slug: required_str(&map, file, "slug")?,
        source,
        table,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
# one row
id = 1
slug = "test"
name = "Test table"
material = "Steel"
standard = "Test standard"
edition = "2026"
table = "1"
source_url = "https://example.invalid/table"
retrieved = "2026-11-12"
units = "m"
c_factor = 120
base_c = 120
dn_semantics = "DN (nominal diameter, mm)"
columns = ["dn", "inner_diameter_mm", "tee_m", "elbow_welded_m",
           "elbow_m", "gate_m", "check_m", "wet_alarm_m",
           "dry_alarm_m", "deluge_m"]
rows = [
    [50, 53.0, 2.91, 0.69, 1.46, 0.38, 2.42, 0, 0, 0],
]
"#;

    #[test]
    fn parses_a_minimal_file() {
        let table = parse_table("test.toml", MINIMAL).expect("parse");
        assert_eq!(table.table.id, 1);
        assert_eq!(table.table.rows().len(), 1);
        assert_eq!(table.table.row(50).unwrap().tee_m, 2.91);
        assert_eq!(table.source.standard, "Test standard");
        assert_eq!(table.source.c_factor, 120.0);
    }

    #[test]
    fn rejects_a_short_row() {
        let text = MINIMAL.replace(
            "[50, 53.0, 2.91, 0.69, 1.46, 0.38, 2.42, 0, 0, 0],",
            "[50, 53.0, 2.91],",
        );
        let error = parse_table("test.toml", &text).expect_err("short row");
        assert!(error.to_string().contains("expected 10 values"), "{error}");
    }

    #[test]
    fn rejects_a_duplicate_dn() {
        let text = MINIMAL.replace(
            "    [50, 53.0, 2.91, 0.69, 1.46, 0.38, 2.42, 0, 0, 0],\n]",
            "    [50, 53.0, 2.91, 0.69, 1.46, 0.38, 2.42, 0, 0, 0],\n    \
             [50, 53.0, 2.91, 0.69, 1.46, 0.38, 2.42, 0, 0, 0],\n]",
        );
        let error = parse_table("test.toml", &text).expect_err("duplicate");
        assert!(matches!(error, OpenTableError::DuplicateDn { dn: 50, .. }));
    }

    #[test]
    fn rejects_an_unterminated_array() {
        let text = MINIMAL.replace("0, 0, 0],\n]", "0, 0, 0],\n");
        let error = parse_table("test.toml", &text).expect_err("unterminated");
        assert!(matches!(error, OpenTableError::Syntax { .. }), "{error}");
    }

    #[test]
    fn rejects_non_finite_values() {
        let text = MINIMAL.replace("2.91, 0.69", "2.91, -0.69");
        let error = parse_table("test.toml", &text).expect_err("negative");
        assert!(error.to_string().contains("non-negative"), "{error}");
    }
}
