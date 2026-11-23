//! `AEQUIVAL.dat` — the legacy equivalent-length tables (Äquivalentlängentabellen).
//!
//! One INI-style file, one record per table (`[AEQUI_00]`…), 11 columns per
//! record in the fixed key order `D_ A_ U_ T_ B_ W_ S_ K_ N_ R_ P_`.
//! Values are stored in 10-value blocks (`D_00`, `D_01`,
//! `D_02` …, `_00` = rows 0–9); a row is one nominal diameter.
//!
//! | column | meaning | unit | used for |
//! |---|---|---|---|
//! | `D_` | nominal diameter DN | – | lookup key |
//! | `A_` | unused (print-DN flag, always 0) | – | ignored |
//! | `U_` | pipe **inner diameter** | mm | [`EquivalentLengthTable::inner_diameter`] |
//! | `T_` | tee, flow through branch (T-Stück) | m | [`FittingKind::TStueck`] |
//! | `B_` | 90° welded elbow (Bogen) | m | [`FittingKind::Bogen`] |
//! | `W_` | 90° screwed elbow (Winkel) | m | [`FittingKind::Winkel`] |
//! | `S_` | gate valve 100 % (Schieber) | m | [`FittingKind::Schieber`], [`ValveKind::Gate`] |
//! | `K_` | check valve (Klappe / Rückschlagklappe) | m | [`FittingKind::Klappe`], [`ValveKind::Check`], [`ValveKind::Butterfly`] |
//! | `N_` | wet-pipe alarm valve (Naß-Ventil) | m | system column for wet/tandem (`ValveKind::WetAlarm`) |
//! | `R_` | dry-pipe alarm valve (Trocken-Ventil) | m | system column for dry/pilot/pre-action (`ValveKind::DryAlarm`) |
//! | `P_` | deluge valve (Sprüh-Ventil) | m | system column for deluge/foam (`ValveKind::Deluge`) |
//!
//! A globe valve (`Ventil`) has **no column of its own**: like every alarm valve
//! it is priced with the column selected by the project's system type
//! (`Anlagenart`). Callers pass that system kind to
//! [`EquivalentLengthTable::alarm_valve`] / [`PipeVariant::valve_length`];
//! [`ValveKind::Globe`] itself returns `None`. A hydrant system
//! (`Anlagenart` 6) has no valve column at all, represented by
//! [`ValveKind::NoColumn`], which also returns `None`.
//!
//! Files parsed here: an `AEQUIVAL.dat` in ASCII or UTF-8-BOM; in the
//! extended file the `FF_*`/`PLC_*` columns are **not** part of the
//! 11-column model and are ignored.
//!
//! German: *Äquivalentlänge* (equivalent length), *Formstück* (fitting),
//! *Armatur* (valve), *Nennweite* (nominal diameter).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use spri_model::units::Length;
use spri_model::{FittingKind, ValveKind};

/// The eleven column keys of an `AEQUI_*` record, in file order.
const COLUMNS: [&str; 11] = [
    "D_", "A_", "U_", "T_", "B_", "W_", "S_", "K_", "N_", "R_", "P_",
];

/// Errors produced while reading `AEQUIVAL.dat`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogError {
    /// The file bytes are not decodable text (not UTF-8 and not CP1252-decodable).
    #[error("AEQUIVAL.dat is not decodable text: {0}")]
    Encoding(String),

    /// A structural part of the file is missing or malformed.
    #[error("AEQUIVAL.dat line {line_no}: {message}")]
    Parse {
        /// 1-based line number inside the file.
        line_no: usize,
        /// What is wrong.
        message: String,
    },

    /// A required section (`[AEQUI_00]` …) or key is absent.
    #[error("AEQUIVAL.dat: missing {what}")]
    Missing {
        /// What is missing (e.g. `[AEQUI_03]` key `Anzahl`).
        what: String,
    },

    /// The requested table does not exist
    /// ("…Äquivalentlängentabelle ist nicht vorhanden!").
    #[error(
        "Äquivalentlängentabelle ist nicht vorhanden (no table at index {index} of {count}; \
         conversionTableID is 1-based)"
    )]
    TableMissing {
        /// 0-based requested index.
        index: usize,
        /// Number of tables in the file.
        count: usize,
    },
}

/// Convenience alias for this module.
pub type Result<T> = std::result::Result<T, CatalogError>;

/// One row of an equivalent-length table: a single nominal diameter with its
/// inner diameter and per-fitting equivalent lengths.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableRow {
    /// Nominal diameter DN in mm (column `D_`).
    pub dn: i32,
    /// Pipe inner diameter in mm (column `U_`) — the diameter the hydraulics
    /// uses for velocity and friction.
    pub inner_diameter_mm: f64,
    /// Equivalent length of a tee, flow through the branch (m, column `T_`).
    pub tee_m: f64,
    /// Equivalent length of a 90° welded elbow (m, column `B_`).
    pub elbow_welded_m: f64,
    /// Equivalent length of a 90° screwed elbow (m, column `W_`).
    pub elbow_m: f64,
    /// Equivalent length of a gate valve, 100 % open (m, column `S_`).
    pub gate_m: f64,
    /// Equivalent length of a check / non-return valve (m, column `K_`).
    pub check_m: f64,
    /// Equivalent length of the wet-pipe alarm valve (m, column `N_`).
    pub wet_alarm_m: f64,
    /// Equivalent length of the dry-pipe alarm valve (m, column `R_`).
    pub dry_alarm_m: f64,
    /// Equivalent length of the deluge valve (m, column `P_`).
    pub deluge_m: f64,
}

/// One `AEQUI_*` record: the named equivalent-length table of one pipe series
/// (VdS welded / VdS seamless / FM EN / FM Schedule 40).
#[derive(Debug, Clone, PartialEq)]
pub struct EquivalentLengthTable {
    /// Record id (file key `ID`, 1-based).
    pub id: i32,
    /// Table title incl. the standard reference (file key `Name_0`).
    pub name: String,
    /// Pipe material title (file key `Material`; `None` in older files).
    pub material: Option<String>,
    /// Group number (file key `GroupNr`, → `[GROUPS]` `G_%02i`).
    pub group_nr: i32,
    /// Rows in file order (DN ascending in every shipped table).
    rows: Vec<TableRow>,
}

impl EquivalentLengthTable {
    /// Builds a table from already parsed rows.
    ///
    /// Used by the open-data loader ([`crate::open_tables`]) and by the legacy
    /// `AEQUIVAL.dat` parser; the fields are otherwise read-only.
    pub fn from_parts(
        id: i32,
        name: String,
        material: Option<String>,
        group_nr: i32,
        rows: Vec<TableRow>,
    ) -> Self {
        Self {
            id,
            name,
            material,
            group_nr,
            rows,
        }
    }

    /// The row for exact nominal diameter `dn` (`None` when the table has no
    /// such DN — lookups are exact, never interpolated).
    pub fn row(&self, dn: i32) -> Option<&TableRow> {
        self.rows.iter().find(|row| row.dn == dn)
    }

    /// All rows in file order.
    pub fn rows(&self) -> &[TableRow] {
        &self.rows
    }

    /// Inner diameter (Innendurchmesser, `U_`) for `dn` in **mm**.
    pub fn inner_diameter(&self, dn: i32) -> Option<Length> {
        self.row(dn)
            .map(|row| Length::from_mm(row.inner_diameter_mm))
    }

    /// Equivalent length (Äquivalentlänge) in **metres** of `fitting` at `dn`.
    ///
    /// Maps `TStueck → T_`, `Bogen → B_`, `Winkel → W_`, `Schieber → S_`,
    /// `Klappe → K_`. `None` means either "this DN is
    /// not in the table" or "this kind has no column": [`FittingKind::Ventil`]
    /// is priced by system type through [`Self::alarm_valve`], and
    /// `Sonstiges`/`Other` have no AEQUIVAL column at all (the
    /// key set is exactly the 11 columns above), so they add no equivalent
    /// length.
    pub fn equivalent_length(&self, dn: i32, fitting: FittingKind) -> Option<Length> {
        let row = self.row(dn)?;
        let metres = match fitting {
            FittingKind::TStueck => row.tee_m,
            FittingKind::Bogen => row.elbow_welded_m,
            // AEQUIVAL has no 45° column; request the
            // hash-labelled table instead, which adds it from NFPA/VdS tables.
            FittingKind::Bogen45 => return None,
            FittingKind::Winkel => row.elbow_m,
            FittingKind::Schieber => row.gate_m,
            FittingKind::Klappe => row.check_m,
            // Priced by system type via `alarm_valve`; no single column.
            FittingKind::Ventil => return None,
            // NFPA 13 28.2.4.8.1(10) exempts tapered reducers and the VdS table
            // has no reducer row: catalog default equivalent length 0.
            FittingKind::Reducer => 0.0,
            // No AEQUIVAL column exists for these (see module docs).
            FittingKind::Sonstiges | FittingKind::Other(_) => return None,
        };
        Some(Length::from_m(metres))
    }

    /// Equivalent length in **metres** of a valve priced with the column of
    /// `valve` at `dn` (columns `N_`/`R_`/`P_`/`S_`/`K_`).
    ///
    /// `valve` is the **system** kind for a "Ventil" (globe or any alarm valve):
    /// wet/tandem → `N_`, dry/accelerator/pilot/pre-action → `R_`, deluge/foam
    /// → `P_`. A gate valve is always `S_`, check/butterfly
    /// always `K_`. [`ValveKind::Globe`] has no own column and returns `None`;
    /// callers must pass the project's system kind instead. A hydrant system's
    /// [`ValveKind::NoColumn`] also returns `None` (the `Ventil` counter is
    /// priced at 0 m).
    pub fn alarm_valve(&self, dn: i32, valve: ValveKind) -> Option<Length> {
        let row = self.row(dn)?;
        let metres = match valve {
            ValveKind::WetAlarm => row.wet_alarm_m,
            ValveKind::DryAlarm => row.dry_alarm_m,
            ValveKind::Deluge => row.deluge_m,
            ValveKind::Gate => row.gate_m,
            ValveKind::Butterfly | ValveKind::Check => row.check_m,
            // A globe valve is a "Ventil": its column is the project's system
            // column, not a per-kind column. A hydrant
            // system has no column at all (`NoColumn`).
            ValveKind::Globe | ValveKind::NoColumn => return None,
        };
        Some(Length::from_m(metres))
    }
}

/// Lookup surface used by `spri-calc` when it assembles the solver network.
/// Implemented today for
/// [`EquivalentLengthTable`]; the layered SQLite catalog
/// implements the same trait later.
pub trait CatalogLookup {
    /// Inner diameter (mm → [`Length`]) of nominal diameter `dn`;
    /// `None` when the catalog has no such DN.
    fn inner_diameter(&self, dn: i32) -> Option<Length>;

    /// Equivalent length of `fitting` at `dn`; `None` = no such DN or no
    /// column for that kind (see [`EquivalentLengthTable::equivalent_length`]).
    fn equivalent_length(&self, dn: i32, fitting: FittingKind) -> Option<Length>;

    /// Equivalent length of `valve` at `dn` (system-type valve column).
    fn alarm_valve(&self, dn: i32, valve: ValveKind) -> Option<Length>;
}

impl CatalogLookup for EquivalentLengthTable {
    fn inner_diameter(&self, dn: i32) -> Option<Length> {
        EquivalentLengthTable::inner_diameter(self, dn)
    }

    fn equivalent_length(&self, dn: i32, fitting: FittingKind) -> Option<Length> {
        EquivalentLengthTable::equivalent_length(self, dn, fitting)
    }

    fn alarm_valve(&self, dn: i32, valve: ValveKind) -> Option<Length> {
        EquivalentLengthTable::alarm_valve(self, dn, valve)
    }
}

/// A parsed `AEQUIVAL.dat`: version stamp, the tables in file order, the
/// `[GROUPS]` titles and the `[ALLGEM]` "currently edited" index.
#[derive(Debug, Clone, PartialEq)]
pub struct AequivalFile {
    /// `[VERSION]` `Version=` value (the data format's own version string;
    /// empty if absent).
    pub version: String,
    /// 0-based index of the table the legacy editor had selected
    /// (`[ALLGEM]` `Aktuell`).
    pub active_index: usize,
    /// Table titles of `[GROUPS]` (`G_00`, `G_01`, …), in index order.
    pub groups: Vec<String>,
    /// The `AEQUI_*` records in file order — index = the reader's 0-based
    /// table index after `conversionTableID -= 1`.
    pub tables: Vec<EquivalentLengthTable>,
}

impl AequivalFile {
    /// Parse an `AEQUIVAL.dat` from its bytes (UTF-8 with or without BOM;
    /// anything that is not valid UTF-8 falls back to CP1252, the code page
    /// used by the file format).
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let text = decode(bytes)?;
        parse_text(&text)
    }

    /// The table at 0-based `index`, or [`CatalogError::TableMissing`]
    /// ("…Äquivalentlängentabelle ist nicht vorhanden!").
    pub fn table(&self, index: usize) -> Result<&EquivalentLengthTable> {
        self.tables.get(index).ok_or(CatalogError::TableMissing {
            index,
            count: self.tables.len(),
        })
    }

    /// Selects the table for a `Sprink.dat` line-27 `conversionTableID`:
    /// the file value is **1-based**; the older reader additionally
    /// maps `4` through line 27 field 3 when that field is `> 0`
    /// (`if (v == 4 && field3 > 0) v = field3; v -= 1`).
    ///
    /// # Errors
    /// [`CatalogError::TableMissing`] when the resolved index is out of range.
    pub fn table_by_conversion_id(
        &self,
        conversion_table_id: i32,
        legacy_field3: i32,
    ) -> Result<&EquivalentLengthTable> {
        let mut id = conversion_table_id;
        if id == 4 && legacy_field3 > 0 {
            id = legacy_field3;
        }
        let index = id - 1;
        if index < 0 {
            return Err(CatalogError::TableMissing {
                index: 0,
                count: self.tables.len(),
            });
        }
        self.table(index as usize)
    }

    /// The single built-in table (see [`default_table_file`]) — convenience for
    /// callers that have no legacy file at hand.
    pub fn built_in() -> Self {
        default_table_file()
    }
}

/// Decodes the file bytes: UTF-8 (with or without BOM) or, as a fallback, the
/// CP1252 code page the file format uses.
fn decode(bytes: &[u8]) -> Result<String> {
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(body) {
        Ok(text) => Ok(text.to_string()),
        Err(_) => {
            let (text, _, _) = encoding_rs::WINDOWS_1252.decode(body);
            Ok(text.into_owned())
        }
    }
}

/// One `[SECTION]` block of the INI dialect (`key = value` lines; `;` alone
/// on a line is a comment between key groups).
#[derive(Debug, Default)]
struct Section {
    /// Line number of the `[SECTION]` header (1-based), for error messages.
    line_no: usize,
    /// Key → value, first occurrence wins (files have no duplicate keys).
    keys: BTreeMap<String, String>,
}

fn parse_text(text: &str) -> Result<AequivalFile> {
    let mut version = String::new();
    let mut active_index = 0usize;
    let mut groups: Vec<String> = Vec::new();
    let mut sections: Vec<(String, Section)> = Vec::new();
    let mut current: Option<(String, Section)> = None;

    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest
                .strip_suffix(']')
                .ok_or_else(|| CatalogError::Parse {
                    line_no,
                    message: format!("unterminated section header `{line}`"),
                })?
                .to_string();
            if let Some(done) = current.replace((
                name,
                Section {
                    line_no,
                    keys: BTreeMap::new(),
                },
            )) {
                sections.push(done);
            }
            continue;
        }
        let Some((_, section)) = current.as_mut() else {
            return Err(CatalogError::Parse {
                line_no,
                message: format!("key outside any section: `{line}`"),
            });
        };
        let Some((key, value)) = line.split_once('=') else {
            return Err(CatalogError::Parse {
                line_no,
                message: format!("expected `key = value`, found `{line}`"),
            });
        };
        section
            .keys
            .entry(key.trim().to_string())
            .or_insert_with(|| value.trim().to_string());
    }
    if let Some(done) = current {
        sections.push(done);
    }

    // Scalar keys from [VERSION] / [ALLGEM] / [GROUPS].
    for (name, section) in &sections {
        match name.as_str() {
            "VERSION" => {
                if let Some(value) = section.keys.get("Version") {
                    version = value.clone();
                }
            }
            "ALLGEM" => {
                if let Some(value) = section.keys.get("Aktuell") {
                    active_index =
                        value
                            .trim()
                            .parse::<usize>()
                            .map_err(|_| CatalogError::Parse {
                                line_no: section.line_no,
                                message: format!(
                                    "[ALLGEM] key `Aktuell` = `{value}` is not a table index"
                                ),
                            })?;
                }
            }
            "GROUPS" => {
                let mut indexed: Vec<(usize, String)> = Vec::new();
                for (key, value) in &section.keys {
                    if let Some(number) = key.strip_prefix("G_") {
                        if let Ok(index) = number.parse::<usize>() {
                            indexed.push((index, value.clone()));
                        }
                    }
                }
                indexed.sort_by_key(|(index, _)| *index);
                groups = indexed.into_iter().map(|(_, title)| title).collect();
            }
            _ => {}
        }
    }

    let mut tables = Vec::new();
    for (name, section) in &sections {
        if !name.starts_with("AEQUI_") {
            continue;
        }
        tables.push(parse_table(name, section)?);
    }
    if tables.is_empty() {
        return Err(CatalogError::Missing {
            what: "any [AEQUI_*] table section".to_string(),
        });
    }

    Ok(AequivalFile {
        version,
        active_index,
        groups,
        tables,
    })
}

/// Parses one `[AEQUI_nn]` record into an [`EquivalentLengthTable`].
fn parse_table(name: &str, section: &Section) -> Result<EquivalentLengthTable> {
    let id = scalar_int(section, "ID")?;
    let row_count = scalar_int(section, "Anzahl")? as usize;
    let group_nr = scalar_int(section, "GroupNr").unwrap_or(0);
    let title = section.keys.get("Name_0").cloned().unwrap_or_default();
    let material = section.keys.get("Material").cloned();

    // Gather every column's values across its 10-value blocks (`_00`, `_01`, …).
    let mut columns: Vec<Vec<f64>> = Vec::with_capacity(COLUMNS.len());
    for column in COLUMNS {
        let mut blocks: Vec<(usize, &String)> = Vec::new();
        for (key, value) in &section.keys {
            if let Some(suffix) = key.strip_prefix(column) {
                if suffix.chars().all(|c| c.is_ascii_digit()) && !suffix.is_empty() {
                    if let Ok(index) = suffix.parse::<usize>() {
                        blocks.push((index, value));
                    }
                }
            }
        }
        if blocks.is_empty() {
            return Err(CatalogError::Missing {
                what: format!("[{name}] column block `{column}00`"),
            });
        }
        blocks.sort_by_key(|(index, _)| *index);
        let mut values = Vec::new();
        for (_, value) in blocks {
            for token in value.split(',') {
                let token = token.trim();
                if token.is_empty() {
                    continue;
                }
                let parsed = token.parse::<f64>().map_err(|_| CatalogError::Parse {
                    line_no: section.line_no,
                    message: format!("[{name}] column {column}: `{token}` is not a number"),
                })?;
                values.push(parsed);
            }
        }
        columns.push(values);
    }

    for (index, column) in columns.iter().enumerate() {
        if column.len() < row_count {
            return Err(CatalogError::Parse {
                line_no: section.line_no,
                message: format!(
                    "[{name}] column {} has {} value(s) but Anzahl = {row_count}",
                    COLUMNS[index],
                    column.len()
                ),
            });
        }
    }

    // Transpose the columns into one array per DN row.
    let mut transposed = vec![[0.0f64; COLUMNS.len()]; row_count];
    for (column_index, values) in columns.iter().enumerate() {
        for (row_index, &value) in values.iter().take(row_count).enumerate() {
            transposed[row_index][column_index] = value;
        }
    }

    let mut rows = Vec::with_capacity(row_count);
    for values in &transposed {
        rows.push(TableRow {
            dn: values[0].round() as i32,
            inner_diameter_mm: values[2],
            tee_m: values[3],
            elbow_welded_m: values[4],
            elbow_m: values[5],
            gate_m: values[6],
            check_m: values[7],
            wet_alarm_m: values[8],
            dry_alarm_m: values[9],
            deluge_m: values[10],
        });
    }

    Ok(EquivalentLengthTable {
        id,
        name: title,
        material,
        group_nr,
        rows,
    })
}

/// Reads a required integer scalar key of a section.
fn scalar_int(section: &Section, key: &str) -> Result<i32> {
    let value = section.keys.get(key).ok_or_else(|| CatalogError::Missing {
        what: format!("key `{key}` (line {})", section.line_no),
    })?;
    value
        .trim()
        .parse::<i32>()
        .map_err(|_| CatalogError::Parse {
            line_no: section.line_no,
            message: format!("key `{key}` = `{value}` is not an integer"),
        })
}

/// The default equivalent-length table: the open VdS CEA 4001 equivalent-length table /
/// C 120 table for seamless steel (`data/equivalent_lengths/default.toml`,
/// DIN 2440 up to DN 50, EN 10220 from DN 65), every value cited to its
/// public source. It exists so tests and `spri solve` work without a table
/// file on disk; a user's own `AEQUIVAL.dat` always wins when one is loaded.
pub fn default_equivalent_table() -> EquivalentLengthTable {
    crate::open_tables::open_default_table()
        .expect("the compiled-in default table parses")
        .table
}

/// Seamless inner diameter in **mm** for the exact nominal diameter `dn`:
/// the default table's bore, else the open pipe data for the same seamless
/// series outside the table's DN range (DIN 2440 medium up to DN 150, EN
/// 10220 seamless normal wall above). Lookups are exact, never interpolated;
/// `None` when no source publishes `dn`.
pub fn seamless_inner_diameter_mm(dn: i32) -> Option<f64> {
    static ROWS: std::sync::OnceLock<Vec<(i32, f64)>> = std::sync::OnceLock::new();
    ROWS.get_or_init(|| {
        default_equivalent_table()
            .rows()
            .iter()
            .map(|row| (row.dn, row.inner_diameter_mm))
            .collect()
    })
    .iter()
    .find(|(row_dn, _)| *row_dn == dn)
    .map(|(_, bore)| *bore)
    .or_else(|| {
        let (standard, series) = if dn <= 150 {
            ("DIN 2440", "medium")
        } else {
            ("EN 10220", "normal wall (DIN 2458, seamless)")
        };
        crate::open_pipes::inner_diameter_mm(standard, series, dn)
            .ok()
            .flatten()
    })
}

/// The built-in catalog: a single [`default_equivalent_table`] file
/// (`AequivalFile::version` = `"built-in"`).
pub fn default_table_file() -> AequivalFile {
    AequivalFile {
        version: "built-in".to_string(),
        active_index: 0,
        groups: vec!["VdS CEA 4001 / C 120".to_string()],
        tables: vec![default_equivalent_table()],
    }
}

// ---------------------------------------------------------------------------
// Pipe-size variants (Nennweiten-Varianten)
// ---------------------------------------------------------------------------

/// One DN row of a [`PipeVariant`]: inner diameter and fitting equivalent
/// lengths in metres (angle-independent base values, C = 120).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PipeVariantRow {
    /// Nominal diameter DN in mm.
    pub dn: i32,
    /// Pipe inner diameter in mm.
    pub inner_diameter_mm: f64,
    /// Tee, flow through the branch (m).
    pub tee_m: f64,
    /// 90° welded elbow/bend (m).
    pub elbow90_m: f64,
    /// 90° screwed elbow (Winkel, m); equals [`Self::elbow90_m`] when the
    /// source table has no separate screwed value.
    pub elbow90_screwed_m: f64,
    /// 45° elbow/bend (m); 0 = source has no separate value.
    pub elbow45_m: f64,
    /// Gate valve (m).
    pub gate_m: f64,
    /// Check valve (m).
    pub check_m: f64,
    /// Wet-pipe alarm valve (m).
    pub wet_alarm_m: f64,
    /// Dry-pipe alarm valve (m).
    pub dry_alarm_m: f64,
    /// Deluge valve (m).
    pub deluge_m: f64,
}

/// One selectable pipe-size variant of a pipe standard (`DN32G` threaded
/// medium vs `DN32` thin-wall grooved, `1¼" Sch40` vs `1¼" Sch10`).
#[derive(Debug, Clone, PartialEq)]
pub struct PipeVariant {
    /// Stable id stored in the pipe record/stamp (`en10255`, `en10217`,
    /// `sch40`, `sch10`).
    pub id: &'static str,
    /// Human label (standard, series, wall).
    pub label: &'static str,
    /// Rows in DN order.
    pub rows: Vec<PipeVariantRow>,
    /// `true` for a threaded (Gewinde) series, `false` for a grooved/welded one.
    pub threaded: bool,
    /// Short size label included in the DN choice (`DN32G`, `DN32`,
    /// `1¼" Sch40`, …).
    pub size_prefix: &'static str,
}

impl PipeVariant {
    /// Row for `dn`.
    pub fn row(&self, dn: i32) -> Option<&PipeVariantRow> {
        self.rows.iter().find(|row| row.dn == dn)
    }

    /// Inner diameter (mm) for `dn`.
    pub fn inner_diameter_mm(&self, dn: i32) -> Option<f64> {
        self.row(dn).map(|row| row.inner_diameter_mm)
    }

    /// Equivalent length (m) of `fitting` at `dn` from this variant's table.
    /// `None` = DN missing or no column for the kind.
    pub fn equivalent_length(&self, dn: i32, fitting: FittingKind) -> Option<Length> {
        let row = self.row(dn)?;
        let metres = match fitting {
            FittingKind::TStueck => row.tee_m,
            FittingKind::Bogen => row.elbow90_m,
            FittingKind::Bogen45 => row.elbow45_m,
            FittingKind::Winkel => row.elbow90_screwed_m,
            FittingKind::Schieber => row.gate_m,
            FittingKind::Klappe => row.check_m,
            FittingKind::Ventil => return None,
            // No reducer row in AEQUIVAL/the VdS table; NFPA (10) allows 0.
            FittingKind::Reducer => 0.0,
            FittingKind::Sonstiges | FittingKind::Other(_) => return None,
        };
        Some(Length::from_m(metres))
    }

    /// Equivalent length (m) of a valve priced with the column of `valve` at
    /// `dn`.
    ///
    /// As with [`EquivalentLengthTable::alarm_valve`], pass the project's
    /// **system** kind for a "Ventil" (globe/alarm valve); [`ValveKind::Globe`]
    /// returns `None` because it has no own AEQUIVAL column,
    /// and [`ValveKind::NoColumn`] (hydrant system) returns `None` as well.
    pub fn valve_length(&self, dn: i32, valve: ValveKind) -> Option<Length> {
        let row = self.row(dn)?;
        let metres = match valve {
            ValveKind::WetAlarm => row.wet_alarm_m,
            ValveKind::DryAlarm => row.dry_alarm_m,
            ValveKind::Deluge => row.deluge_m,
            ValveKind::Gate => row.gate_m,
            ValveKind::Butterfly | ValveKind::Check => row.check_m,
            ValveKind::Globe | ValveKind::NoColumn => return None,
        };
        Some(Length::from_m(metres))
    }

    /// Short series name for command-line messages (`Sch40`, `Sch30`,
    /// `EN 10255`, …); the stable id for a series without a short name.
    pub fn series_name(&self) -> &'static str {
        match self.id {
            "sch40" => "Sch40",
            "sch30" => "Sch30",
            "sch10" => "Sch10",
            "en10255" => "EN 10255",
            "en10217" => "EN 10217",
            _ => self.id,
        }
    }

    /// DN choice label (`DN32G`, `DN32`, `1¼" Sch40`, …).
    pub fn dn_label(&self, dn: i32) -> String {
        match self.id {
            "en10255" => format!("DN{dn}G"),
            "en10217" => format!("DN{dn}"),
            "sch40" => nps_for(dn)
                .map(|nps| format!("{nps} Sch40"))
                .unwrap_or_else(|| format!("DN{dn} Sch40")),
            "sch30" => nps_for(dn)
                .map(|nps| format!("{nps} Sch30"))
                .unwrap_or_else(|| format!("DN{dn} Sch30")),
            "sch10" => nps_for(dn)
                .map(|nps| format!("{nps} Sch10"))
                .unwrap_or_else(|| format!("DN{dn} Sch10")),
            _ => format!("{}{}", self.size_prefix, dn),
        }
    }
}

/// NPS label for a DN in the NFPA schedules (e.g. `1¼"`).
fn nps_for(dn: i32) -> Option<&'static str> {
    Some(match dn {
        15 => "1/2\"",
        20 => "3/4\"",
        25 => "1\"",
        32 => "1¼\"",
        40 => "1½\"",
        50 => "2\"",
        65 => "2½\"",
        80 => "3\"",
        90 => "3½\"",
        100 => "4\"",
        125 => "5\"",
        150 => "6\"",
        200 => "8\"",
        250 => "10\"",
        300 => "12\"",
        _ => return None,
    })
}
/// VdS CEA 4001 equivalent-length table (C 120), "45° Gewindebogen (Standard)" (45° threaded
/// elbow): the one fitting column the open table files do not carry.
const VDS_ELBOW45_M: [(i32, f64); 12] = [
    (20, 0.34),
    (25, 0.40),
    (32, 0.55),
    (40, 0.66),
    (50, 0.76),
    (65, 1.02),
    (80, 1.27),
    (100, 1.61),
    (125, 1.96),
    (150, 2.30),
    (200, 3.05),
    (250, 3.89),
];

/// The variant rows of the open table `id` (`data/equivalent_lengths/<id>.toml`)
/// with the VdS table's 45° column added.
fn open_variant_rows(id: i32) -> Vec<PipeVariantRow> {
    let table = crate::open_tables::open_equivalent_table(id)
        .expect("the compiled-in open tables parse")
        .table;
    variant_rows_of(&table)
}

/// [`PipeVariantRow`]s of one equivalent-length table (the VdS table's 45° column added).
fn variant_rows_of(table: &EquivalentLengthTable) -> Vec<PipeVariantRow> {
    table
        .rows()
        .iter()
        .map(|row| PipeVariantRow {
            dn: row.dn,
            inner_diameter_mm: row.inner_diameter_mm,
            tee_m: row.tee_m,
            elbow90_m: row.elbow_welded_m,
            elbow90_screwed_m: row.elbow_m,
            elbow45_m: VDS_ELBOW45_M
                .iter()
                .find(|(dn, _)| *dn == row.dn)
                .map_or(0.0, |(_, metres)| *metres),
            gate_m: row.gate_m,
            check_m: row.check_m,
            wet_alarm_m: row.wet_alarm_m,
            dry_alarm_m: row.dry_alarm_m,
            deluge_m: row.deluge_m,
        })
        .collect()
}

/// NFPA 13 Table 28.2.3.1.1 rows for Schedule 40 steel (`(DN, ID, tee,
/// elbow90, elbow45, gate, check)`); no alarm-valve columns in that table
/// (28.2.3.3: manufacturer data), so they are 0.
const NFPA_ROWS: [(i32, f64, f64, f64, f64, f64, f64); 15] = [
    (15, 15.8, 0.9, 0.3, 0.0, 0.0, 0.0),
    (20, 20.9, 1.2, 0.6, 0.3, 0.0, 0.0),
    (25, 26.6, 1.5, 0.6, 0.3, 0.0, 1.5),
    (32, 35.1, 1.8, 0.9, 0.3, 0.0, 2.1),
    (40, 40.9, 2.4, 1.2, 0.6, 0.0, 2.7),
    (50, 52.5, 3.0, 1.5, 0.6, 0.3, 3.3),
    (65, 62.7, 3.7, 1.8, 0.9, 0.3, 4.3),
    (80, 77.9, 4.6, 2.1, 0.9, 0.3, 4.9),
    (90, 90.1, 5.2, 2.4, 0.9, 0.3, 5.8),
    (100, 102.3, 6.1, 3.0, 1.2, 0.6, 6.7),
    (125, 128.2, 7.6, 3.7, 1.5, 0.6, 8.2),
    (150, 154.1, 9.1, 4.3, 2.1, 0.9, 10.0),
    (200, 202.7, 10.7, 5.5, 2.7, 1.2, 14.0),
    (250, 254.5, 15.2, 6.7, 3.3, 1.5, 17.0),
    (300, 303.2, 18.3, 8.2, 4.0, 1.8, 20.0),
];

/// Schedule 10 inner diameters for the same DNs (ASME B36.10M).
const SCH10_ID: [f64; 15] = [
    17.1, 22.5, 27.9, 36.6, 42.7, 54.8, 66.9, 82.8, 95.5, 108.2, 134.5, 161.5, 211.6, 264.6, 314.7,
];

/// Schedule 30 inner diameters, DN 200 and larger only.
///
/// ASME B36.10M: ID = OD − 2·wall; DN200 (8") OD 219.1 mm, wall 7.04 mm →
/// **205.0 mm**; DN250 (10") OD 273.0, wall 7.80 → **257.4 mm**; DN300 (12")
/// OD 323.8, wall 8.38 → **307.0 mm**. NFPA 13 Table 28.2.3.1.1 is the
/// Schedule 40 table; 28.2.3.1.3.1 allows Schedule 30 for 8 in./200 mm and
/// larger by scaling the table value with (ID/ID_sch40)^4.87. Smaller DNs
/// have no Schedule 30 row here (the series is not offered below DN 200),
/// so they never repeat the Schedule 40 diameter.
const SCH30_IDS: [(i32, f64); 3] = [(200, 205.0), (250, 257.4), (300, 307.0)];

/// One pipe standard with its selectable wall/size variants.
#[derive(Debug, Clone, PartialEq)]
pub struct PipeStandard {
    /// Stable id (`din-en`, `astm`).
    pub id: &'static str,
    /// Dialog label.
    pub label: &'static str,
    /// Variants of this standard, in dialog order.
    pub variants: Vec<PipeVariant>,
}

/// Pipe standards available for a project standard (`"VdS CEA 4001"`,
/// `"NFPA 13"`, `"FM DS 3-0"`). This is the only list the project dialog
/// offers; there is no free text and no blank entry.
pub fn pipe_standards(project_standard: &str) -> Vec<PipeStandard> {
    let variants = pipe_variants(project_standard);
    if project_standard.to_ascii_lowercase().contains("nfpa") {
        vec![PipeStandard {
            id: "astm",
            label: "ASTM A53/A135/A795 (Schedule pipe)",
            variants,
        }]
    } else {
        vec![PipeStandard {
            id: "din-en",
            label: "DIN EN 10255 / 10220 (DIN 2440/2448/2458)",
            variants,
        }]
    }
}

/// Variants of the selected pipe standard label/id; falls back to the first
/// standard when the stored label is unknown (old drawings).
pub fn pipe_standard_variants(project_standard: &str, pipe_standard: &str) -> Vec<PipeVariant> {
    let standards = pipe_standards(project_standard);
    standards
        .iter()
        .find(|standard| {
            standard.label.eq_ignore_ascii_case(pipe_standard.trim())
                || standard.id.eq_ignore_ascii_case(pipe_standard.trim())
        })
        .or_else(|| standards.first())
        .map(|standard| standard.variants.clone())
        .unwrap_or_default()
}

/// The pipe-size variants of `standard` (`"NFPA 13"` → Schedule 40/10,
/// otherwise EN 10255 medium / EN 10217-10220 thin-wall).
///
/// `standard` is matched case-insensitively (`NFPA`, `FM`, `VdS` are the
/// values stored in [`spri_model::ProjectHeader::standard`]).
pub fn pipe_variants(standard: &str) -> Vec<PipeVariant> {
    // The variants are built from compiled-in tables only, so they are built
    // once per family. Building them parses several tables; a calculation asks
    // for them once per pipe, which made a 800-pipe drawing take seconds.
    static NFPA: std::sync::OnceLock<Vec<PipeVariant>> = std::sync::OnceLock::new();
    static OTHER: std::sync::OnceLock<Vec<PipeVariant>> = std::sync::OnceLock::new();
    if standard.to_ascii_lowercase().contains("nfpa") {
        NFPA.get_or_init(|| build_pipe_variants(true)).clone()
    } else {
        OTHER.get_or_init(|| build_pipe_variants(false)).clone()
    }
}

/// Build the pipe variants of the NFPA 13 family (`nfpa`) or of the VdS/EN family.
fn build_pipe_variants(nfpa: bool) -> Vec<PipeVariant> {
    if nfpa {
        let make = |id: &'static str, label: &'static str, ids: &[f64]| PipeVariant {
            id,
            label,
            threaded: false,
            size_prefix: "",
            rows: NFPA_ROWS
                .iter()
                .zip(ids)
                .map(
                    |(&(dn, _id40, tee, e90, e45, gate, check), &id)| PipeVariantRow {
                        dn,
                        inner_diameter_mm: id,
                        tee_m: tee,
                        elbow90_m: e90,
                        // NFPA Table 28.2.3.1.1 has one 90° value; use it for
                        // the screwed elbow too.
                        elbow90_screwed_m: e90,
                        elbow45_m: e45,
                        gate_m: gate,
                        check_m: check,
                        wet_alarm_m: 0.0,
                        dry_alarm_m: 0.0,
                        deluge_m: 0.0,
                    },
                )
                .collect(),
        };
        // NFPA 13 28.2.3.1.3.1: for an internal diameter other than Schedule
        // 40, multiply the table value by (ID_actual / ID_sch40)^4.87.
        let sch40 = make(
            "sch40",
            "NFPA 13 Schedule 40 steel (equivalent Schedule 40 lengths)",
            &NFPA_ROWS.map(|row| row.1),
        );
        let mut sch10 = make(
            "sch10",
            "NFPA 13 Schedule 10 steel (ID^4.87-adjusted Schedule 40 lengths)",
            &SCH10_ID,
        );
        for row in &mut sch10.rows {
            if let Some(base) = sch40.row(row.dn) {
                let factor = (row.inner_diameter_mm / base.inner_diameter_mm).powf(4.87);
                row.tee_m = base.tee_m * factor;
                row.elbow90_m = base.elbow90_m * factor;
                row.elbow90_screwed_m = base.elbow90_screwed_m * factor;
                row.elbow45_m = base.elbow45_m * factor;
                row.gate_m = base.gate_m * factor;
                row.check_m = base.check_m * factor;
            }
        }
        // Schedule 30: DN 200 and larger only (NFPA 13 28.2.3.1.3.1 / ASME
        // B36.10M, see `SCH30_IDS`). Rows below DN 200 are deliberately absent
        // so the series is never offered with a Schedule 40 diameter.
        let sch30_rows: Vec<PipeVariantRow> = SCH30_IDS
            .iter()
            .filter_map(|&(dn, inner_diameter_mm)| {
                let base = sch40.row(dn)?;
                let factor = (inner_diameter_mm / base.inner_diameter_mm).powf(4.87);
                Some(PipeVariantRow {
                    dn,
                    inner_diameter_mm,
                    tee_m: base.tee_m * factor,
                    elbow90_m: base.elbow90_m * factor,
                    elbow90_screwed_m: base.elbow90_screwed_m * factor,
                    elbow45_m: base.elbow45_m * factor,
                    gate_m: base.gate_m * factor,
                    check_m: base.check_m * factor,
                    wet_alarm_m: 0.0,
                    dry_alarm_m: 0.0,
                    deluge_m: 0.0,
                })
            })
            .collect();
        let sch30 = PipeVariant {
            id: "sch30",
            label: "NFPA 13 Schedule 30 steel, DN 200 and larger (ID^4.87-adjusted Schedule 40 lengths)",
            threaded: false,
            size_prefix: "",
            rows: sch30_rows,
        };
        vec![sch40, sch30, sch10]
    } else {
        // Threaded: EN 10255 medium (open table 06, DN 20…150, the sizes the
        // standard covers); DN 15 and the larger sizes come from the seamless
        // default table. Grooved thin-wall: EN 10220 welded (open table 01),
        // continued above its largest size by the default table.
        let default_rows = variant_rows_of(&default_equivalent_table());
        let extend = |rows: &mut Vec<PipeVariantRow>, below: bool| {
            let smallest = rows.iter().map(|row| row.dn).min().unwrap_or(0);
            let largest = rows.iter().map(|row| row.dn).max().unwrap_or(0);
            rows.extend(
                default_rows
                    .iter()
                    .filter(|row| row.dn > largest || (below && row.dn < smallest))
                    .cloned(),
            );
            rows.sort_by_key(|row| row.dn);
        };
        let mut threaded = open_variant_rows(6);
        extend(&mut threaded, true);
        // The grooved series keeps EN 10220 normal-wall bores at every size
        // (table 01 lists EN 10255 below DN 32).
        let mut grooved = open_variant_rows(1);
        extend(&mut grooved, false);
        for row in &mut grooved {
            if let Ok(Some(bore)) =
                crate::open_pipes::inner_diameter_mm("EN 10220", "normal wall (DIN 2458)", row.dn)
            {
                row.inner_diameter_mm = bore;
            }
        }
        let rows = |thin: bool| {
            if thin {
                grooved.clone()
            } else {
                threaded.clone()
            }
        };
        vec![
            PipeVariant {
                id: "en10255",
                label: "EN 10255 medium, threaded (Gewinde)",
                threaded: true,
                size_prefix: "DN",
                rows: rows(false),
            },
            PipeVariant {
                id: "en10217",
                label: "EN 10217/10220 thin-wall, grooved",
                threaded: false,
                size_prefix: "DN",
                rows: rows(true),
            },
        ]
    }
}

/// The variant `id` of `standard`; `None` for an unknown id (a legacy pipe
/// series such as `DIN 2448` must keep the catalog fallback).
pub fn pipe_variant(standard: &str, id: &str) -> Option<PipeVariant> {
    pipe_variants(standard)
        .into_iter()
        .find(|variant| variant.id == id)
}

/// First variant of `standard` that has an inner-diameter row for `dn`, in
/// dialog order (`Sch40` for NFPA 13 at DN 50).
///
/// One source for the "choose a series that has this DN" hint when a stored
/// pipe series has no row (Sch 30 exists only from DN 200).
pub fn variant_with_dn(standard: &str, dn: i32) -> Option<PipeVariant> {
    pipe_variants(standard)
        .into_iter()
        .find(|variant| variant.inner_diameter_mm(dn).is_some())
}

/// Catalog variant id for a stored pipe `series` value.
///
/// The model stores the stable variant **id** (`sch40`, `en10255`), but old
/// drawings recorded the project dialog's human label (`US Schedule 40
/// (NPS)`, `Metric DIN 2448/2458 (DN)`) or the legacy `DIN` default. Both are
/// mapped here so loading an old drawing resolves the same numbers as the
/// current id. `None` = the value is not a variant of
/// `standard` (the caller must not silently substitute a different table).
pub fn canonical_series_id(standard: &str, series: &str) -> Option<&'static str> {
    let trimmed = series.trim();
    let variants = pipe_variants(standard);
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("DIN") {
        return variants.first().map(|variant| variant.id);
    }
    if let Some(variant) = variants
        .iter()
        .find(|variant| variant.id.eq_ignore_ascii_case(trimmed))
    {
        return Some(variant.id);
    }
    if let Some(variant) = variants
        .iter()
        .find(|variant| variant.label.eq_ignore_ascii_case(trimmed))
    {
        return Some(variant.id);
    }
    // Labels an older project setting stored. Match only ids that exist in
    // this standard.
    let legacy = match trimmed.to_ascii_lowercase().as_str() {
        "us schedule 40 (nps)" => "sch40",
        "us schedule 30 (nps)" => "sch30",
        "us schedule 10 (nps)" => "sch10",
        "metric din 2448/2458 (dn)" => "en10255",
        _ => return None,
    };
    variants
        .iter()
        .find(|variant| variant.id == legacy)
        .map(|variant| variant.id)
}

/// Inner diameter (mm) of a stored pipe-size variant (`series`/stamp value);
/// `None` for an unknown standard/series so the caller never silently uses a
/// different pipe table. A legacy label is accepted through
/// [`canonical_series_id`].
pub fn variant_inner_diameter_mm(standard: &str, series: &str, dn: i32) -> Option<f64> {
    let id = canonical_series_id(standard, series)?;
    pipe_variant(standard, id)?.inner_diameter_mm(dn)
}

// ---------------------------------------------------------------------------
// User library of equivalent-length tables (`SPRI_AEQUIVAL`)
// ---------------------------------------------------------------------------

/// Schema version of the native user-table library (`aequival.json`).
pub const USER_LIBRARY_SCHEMA_VERSION: u32 = 1;

/// First record id used for user tables. The built-in `AEQUIVAL.dat` ids are
/// small (1…99), so a user table never shadows a built-in table in the merged
/// lookup.
pub const USER_TABLE_ID_BASE: i32 = 1000;

/// A validation failure of one user table (grid or native-format import).
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum UserTableError {
    /// The table has no row.
    #[error("the table needs at least one row")]
    Empty,

    /// A DN is not positive.
    #[error("row {row}: DN {dn} must be positive")]
    NonPositiveDn {
        /// 1-based row number.
        row: usize,
        /// The offending DN.
        dn: i32,
    },

    /// A DN repeats an earlier row.
    #[error("row {row}: DN {dn} is used twice")]
    DuplicateDn {
        /// 1-based row number.
        row: usize,
        /// The duplicated DN.
        dn: i32,
    },

    /// DNs are not strictly ascending.
    #[error("row {row}: DN {dn} is not greater than the previous DN {previous}")]
    DnNotAscending {
        /// 1-based row number.
        row: usize,
        /// The offending DN.
        dn: i32,
        /// The DN of the row above.
        previous: i32,
    },

    /// An inner diameter is not positive.
    #[error("row {row}: inner diameter {value} mm must be positive")]
    NonPositiveDiameter {
        /// 1-based row number.
        row: usize,
        /// The offending value in mm.
        value: f64,
    },

    /// An equivalent length is negative.
    #[error("row {row}: {column} {value} m must not be negative")]
    NegativeLength {
        /// 1-based row number.
        row: usize,
        /// Column label (English, internal).
        column: &'static str,
        /// The offending value in metres.
        value: f64,
    },

    /// A native-format line is malformed.
    #[error("native table line {line}: {message}")]
    Parse {
        /// 1-based line number.
        line: usize,
        /// What is wrong.
        message: String,
    },

    /// A required native-format key is absent.
    #[error("native table: missing {what}")]
    Missing {
        /// Missing key.
        what: String,
    },
}

/// One table in the user library: the same ten columns as an `AEQUIVAL.dat`
/// record plus a user id, a name and a free group label for the list filter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserEquivalentTable {
    /// Stable user record id (≥ [`USER_TABLE_ID_BASE`]).
    pub id: i32,
    /// Table name (S6-03 name field).
    pub name: String,
    /// Filter group (S6-03 `Alle` + group). Empty = ungrouped.
    #[serde(default)]
    pub group: String,
    /// Rows in DN order.
    #[serde(default)]
    pub rows: Vec<TableRow>,
}

impl UserEquivalentTable {
    /// Empty user table with an id assigned by the caller.
    pub fn new(id: i32, name: impl Into<String>, group: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            group: group.into(),
            rows: Vec::new(),
        }
    }

    /// Copy an existing catalog/built-in table into the user-table shape.
    pub fn from_table(table: &EquivalentLengthTable, id: i32, group: impl Into<String>) -> Self {
        Self {
            id,
            name: table.name.clone(),
            group: group.into(),
            rows: table.rows().to_vec(),
        }
    }

    /// The catalog view of this table (the one the calculation and the
    /// project table list consume).
    pub fn to_table(&self) -> EquivalentLengthTable {
        EquivalentLengthTable::from_parts(self.id, self.name.clone(), None, 0, self.rows.clone())
    }

    /// Validate the editable grid: at least one row, DN positive, ascending
    /// and unique, inner diameter positive, equivalent lengths non-negative.
    ///
    /// # Errors
    /// The first [`UserTableError`] found, with its 1-based row number.
    pub fn validate(&self) -> std::result::Result<(), UserTableError> {
        if self.rows.is_empty() {
            return Err(UserTableError::Empty);
        }
        let mut previous: Option<i32> = None;
        let mut seen = std::collections::BTreeSet::new();
        for (index, row) in self.rows.iter().enumerate() {
            let number = index + 1;
            if row.dn <= 0 {
                return Err(UserTableError::NonPositiveDn {
                    row: number,
                    dn: row.dn,
                });
            }
            if !seen.insert(row.dn) {
                return Err(UserTableError::DuplicateDn {
                    row: number,
                    dn: row.dn,
                });
            }
            if let Some(previous) = previous {
                if row.dn <= previous {
                    return Err(UserTableError::DnNotAscending {
                        row: number,
                        dn: row.dn,
                        previous,
                    });
                }
            }
            previous = Some(row.dn);
            if !(row.inner_diameter_mm.is_finite() && row.inner_diameter_mm > 0.0) {
                return Err(UserTableError::NonPositiveDiameter {
                    row: number,
                    value: row.inner_diameter_mm,
                });
            }
            for (column, value) in [
                ("tee", row.tee_m),
                ("elbow", row.elbow_welded_m),
                ("threaded elbow", row.elbow_m),
                ("gate valve", row.gate_m),
                ("non-return valve", row.check_m),
                ("wet alarm valve", row.wet_alarm_m),
                ("dry alarm valve", row.dry_alarm_m),
                ("deluge valve", row.deluge_m),
            ] {
                if !(value.is_finite() && value >= 0.0) {
                    return Err(UserTableError::NegativeLength {
                        row: number,
                        column,
                        value,
                    });
                }
            }
        }
        Ok(())
    }

    /// Native text format of one user table (see [`export_native_table`]).
    pub fn to_native(&self) -> String {
        let mut text = String::from(
            "# OpenSprink equivalent-length table (native format 1)\n\
             # Columns: DN;inner diameter [mm];tee;elbow;threaded elbow;gate valve;\n\
             #          non-return valve;wet alarm valve;dry alarm valve;deluge valve [m]\n",
        );
        text.push_str(&format!("id = {}\n", self.id));
        text.push_str(&format!("name = {}\n", self.name));
        text.push_str(&format!("group = {}\n", self.group));
        for row in &self.rows {
            text.push_str(&format!(
                "{};{};{};{};{};{};{};{};{};{}\n",
                row.dn,
                row.inner_diameter_mm,
                row.tee_m,
                row.elbow_welded_m,
                row.elbow_m,
                row.gate_m,
                row.check_m,
                row.wet_alarm_m,
                row.dry_alarm_m,
                row.deluge_m
            ));
        }
        text
    }

    /// Parse the native text format written by [`Self::to_native`].
    ///
    /// # Errors
    /// [`UserTableError::Parse`]/[`UserTableError::Missing`] for malformed
    /// text; the table is **not** validated here (the caller validates the
    /// editable grid separately).
    pub fn from_native(text: &str) -> std::result::Result<Self, UserTableError> {
        let mut id: Option<i32> = None;
        let mut name: Option<String> = None;
        let mut group = String::new();
        let mut rows = Vec::new();
        for (index, raw_line) in text.lines().enumerate() {
            let line_no = index + 1;
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                match key.trim() {
                    "id" => {
                        id = Some(value.trim().parse::<i32>().map_err(|_| {
                            UserTableError::Parse {
                                line: line_no,
                                message: format!("`{}` is not an integer id", value.trim()),
                            }
                        })?);
                    }
                    "name" => name = Some(value.trim().to_string()),
                    "group" => group = value.trim().to_string(),
                    // The column header line is informational.
                    "columns" => {}
                    other => {
                        return Err(UserTableError::Parse {
                            line: line_no,
                            message: format!("unknown key `{other}`"),
                        })
                    }
                }
                continue;
            }
            let cells: Vec<&str> = line.split(';').map(str::trim).collect();
            if cells.len() < 10 {
                return Err(UserTableError::Parse {
                    line: line_no,
                    message: format!("expected 10 `;`-separated values, found {}", cells.len()),
                });
            }
            let number = |cell: &str| -> std::result::Result<f64, UserTableError> {
                cell.replace(',', ".")
                    .parse::<f64>()
                    .map_err(|_| UserTableError::Parse {
                        line: line_no,
                        message: format!("`{cell}` is not a number"),
                    })
            };
            let dn =
                cells[0]
                    .replace(',', ".")
                    .parse::<f64>()
                    .map_err(|_| UserTableError::Parse {
                        line: line_no,
                        message: format!("`{}` is not a DN", cells[0]),
                    })?;
            rows.push(TableRow {
                dn: dn.round() as i32,
                inner_diameter_mm: number(cells[1])?,
                tee_m: number(cells[2])?,
                elbow_welded_m: number(cells[3])?,
                elbow_m: number(cells[4])?,
                gate_m: number(cells[5])?,
                check_m: number(cells[6])?,
                wet_alarm_m: number(cells[7])?,
                dry_alarm_m: number(cells[8])?,
                deluge_m: number(cells[9])?,
            });
        }
        Ok(Self {
            id: id.ok_or_else(|| UserTableError::Missing {
                what: "key `id`".to_string(),
            })?,
            name: name.ok_or_else(|| UserTableError::Missing {
                what: "key `name`".to_string(),
            })?,
            group,
            rows,
        })
    }
}

/// Export writer for one user table in the native text format.
pub fn export_native_table(table: &UserEquivalentTable) -> String {
    table.to_native()
}

/// The user's equivalent-length library (`~/.config/OpenSprink/aequival.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserTableLibrary {
    /// Native schema version.
    #[serde(default = "default_user_schema_version")]
    pub schema_version: u32,
    /// Next free record id (≥ [`USER_TABLE_ID_BASE`]).
    #[serde(default = "default_user_next_id")]
    pub next_id: i32,
    /// Tables in list order.
    #[serde(default)]
    pub tables: Vec<UserEquivalentTable>,
}

fn default_user_schema_version() -> u32 {
    USER_LIBRARY_SCHEMA_VERSION
}

fn default_user_next_id() -> i32 {
    USER_TABLE_ID_BASE
}

impl Default for UserTableLibrary {
    fn default() -> Self {
        Self {
            schema_version: USER_LIBRARY_SCHEMA_VERSION,
            next_id: USER_TABLE_ID_BASE,
            tables: Vec::new(),
        }
    }
}

impl UserTableLibrary {
    /// Empty library.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pretty JSON, the storage format of `aequival.json`.
    pub fn to_json(&self) -> std::result::Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Parse native JSON; missing fields default, unknown fields are ignored.
    pub fn from_json(json: &str) -> std::result::Result<Self, serde_json::Error> {
        let mut library: Self = serde_json::from_str(json)?;
        library.next_id = library.next_id.max(USER_TABLE_ID_BASE);
        Ok(library)
    }

    /// Allocate the next free id (`next_id`, never below an existing id).
    pub fn allocate_id(&mut self) -> i32 {
        let highest = self
            .tables
            .iter()
            .map(|table| table.id)
            .max()
            .unwrap_or(USER_TABLE_ID_BASE - 1);
        let id = self.next_id.max(highest + 1).max(USER_TABLE_ID_BASE);
        self.next_id = id.saturating_add(1);
        id
    }

    /// Table at `index` in list order.
    pub fn get(&self, index: usize) -> Option<&UserEquivalentTable> {
        self.tables.get(index)
    }

    /// Table with `id`.
    pub fn get_by_id(&self, id: i32) -> Option<&UserEquivalentTable> {
        self.tables.iter().find(|table| table.id == id)
    }

    /// Insert or replace one table by id.
    pub fn upsert(&mut self, table: UserEquivalentTable) {
        match self.tables.iter_mut().find(|entry| entry.id == table.id) {
            Some(existing) => *existing = table,
            None => self.tables.push(table),
        }
    }

    /// Append `table` under a fresh id and return that id.
    pub fn add_copy(&mut self, mut table: UserEquivalentTable) -> i32 {
        let id = self.allocate_id();
        table.id = id;
        self.tables.push(table);
        id
    }

    /// Delete the table with `id`; returns the removed table.
    pub fn remove_by_id(&mut self, id: i32) -> Option<UserEquivalentTable> {
        let index = self.tables.iter().position(|table| table.id == id)?;
        Some(self.tables.remove(index))
    }

    /// Import every `[AEQUI_*]` table of a parsed `AEQUIVAL.dat` as a user
    /// table, tagged with `group`; returns the new ids.
    pub fn import_aequival(&mut self, file: &AequivalFile, group: &str) -> Vec<i32> {
        file.tables
            .iter()
            .map(|table| {
                let id = self.allocate_id();
                self.tables
                    .push(UserEquivalentTable::from_table(table, id, group));
                id
            })
            .collect()
    }

    /// The library as an [`AequivalFile`], so the project-table adoption
    /// (`SPRI_TABLES_UPDATE`) and the list find user tables by their id.
    pub fn to_aequival_file(&self) -> AequivalFile {
        let mut groups: Vec<String> = Vec::new();
        for table in &self.tables {
            if !table.group.is_empty() && !groups.contains(&table.group) {
                groups.push(table.group.clone());
            }
        }
        AequivalFile {
            version: "user library".to_string(),
            active_index: 0,
            groups,
            tables: self
                .tables
                .iter()
                .map(UserEquivalentTable::to_table)
                .collect(),
        }
    }
}

#[cfg(test)]
mod variant_tests {
    use super::*;

    #[test]
    fn vds_variants_are_threaded_medium_and_thin_wall_grooved() {
        let variants = pipe_variants("VdS CEA 4001");
        assert_eq!(variants.len(), 2);
        let threaded = &variants[0];
        let thin = &variants[1];
        assert_eq!(threaded.id, "en10255");
        assert!(threaded.threaded);
        assert_eq!(threaded.dn_label(32), "DN32G");
        assert_eq!(thin.id, "en10217");
        // EN 10255 medium DN32 ID 36.0 mm (42.4 − 2×3.2), DN100 105.3 mm; grooved
        // EN 10220 normal wall DN32 37.8 mm, DN25 29.7 mm (33.7 − 2×2.0).
        assert!((threaded.inner_diameter_mm(32).expect("DN32") - 36.0).abs() < 1e-9);
        assert!((threaded.inner_diameter_mm(100).expect("DN100") - 105.3).abs() < 1e-9);
        assert!((thin.inner_diameter_mm(25).expect("DN25") - 29.7).abs() < 1e-9);
        assert!((thin.inner_diameter_mm(32).expect("DN32") - 37.8).abs() < 1e-9);
        assert_eq!(thin.dn_label(32), "DN32");
        // 45° column comes from the VdS table (threaded 45° bend).
        let elbow45 = threaded
            .equivalent_length(50, FittingKind::Bogen45)
            .expect("45° DN50")
            .m();
        assert!((elbow45 - 0.76).abs() < 1e-12);
    }

    #[test]
    fn pipe_standards_expose_one_standard_with_wall_variants() {
        let din = pipe_standards("VdS CEA 4001");
        assert_eq!(din.len(), 1);
        assert_eq!(din[0].id, "din-en");
        assert_eq!(
            din[0]
                .variants
                .iter()
                .map(|variant| variant.id)
                .collect::<Vec<_>>(),
            ["en10255", "en10217"]
        );
        let astm = pipe_standards("NFPA 13");
        assert_eq!(astm.len(), 1);
        assert_eq!(astm[0].label, "ASTM A53/A135/A795 (Schedule pipe)");
        assert_eq!(
            astm[0]
                .variants
                .iter()
                .map(|variant| variant.id)
                .collect::<Vec<_>>(),
            ["sch40", "sch30", "sch10"]
        );
        let sch30 = astm[0]
            .variants
            .iter()
            .find(|variant| variant.id == "sch30")
            .expect("Sch 30");
        assert_eq!(
            sch30.rows.iter().map(|row| row.dn).collect::<Vec<_>>(),
            [200, 250, 300],
            "Schedule 30 is offered for DN 200 and larger only"
        );
        assert!((sch30.inner_diameter_mm(200).expect("8\"") - 205.0).abs() < 1e-9);
        assert!((sch30.inner_diameter_mm(250).expect("10\"") - 257.4).abs() < 1e-9);
        assert!((sch30.inner_diameter_mm(300).expect("12\"") - 307.0).abs() < 1e-9);
        assert!(
            sch30.inner_diameter_mm(50).is_none(),
            "no Schedule 30 size below DN 200"
        );
        assert_eq!(
            pipe_standard_variants("NFPA 13", "Sch 30")[1].label,
            "NFPA 13 Schedule 30 steel, DN 200 and larger (ID^4.87-adjusted Schedule 40 lengths)"
        );
    }

    #[test]
    fn nfpa_variants_have_schedule_40_and_schedule_10_diameters() {
        let variants = pipe_variants("NFPA 13");
        assert_eq!(variants.len(), 3);
        let sch40 = &variants[0];
        let sch30 = &variants[1];
        let sch10 = &variants[2];
        assert_eq!(sch40.id, "sch40");
        assert_eq!(sch30.id, "sch30");
        assert_eq!(sch10.id, "sch10");
        assert_eq!(sch40.dn_label(32), "1¼\" Sch40");
        assert_eq!(sch30.dn_label(200), "8\" Sch30");
        assert_eq!(sch10.dn_label(32), "1¼\" Sch10");
        assert!((sch40.inner_diameter_mm(50).expect("2\"") - 52.5).abs() < 1e-9);
        assert!((sch10.inner_diameter_mm(50).expect("2\"") - 54.8).abs() < 1e-9);
        // NFPA Table 28.2.3.1.1 has a 45° column separate from the 90° elbow.
        let elbow45 = sch40
            .equivalent_length(50, FittingKind::Bogen45)
            .expect("45° DN50")
            .m();
        let elbow90 = sch40
            .equivalent_length(50, FittingKind::Bogen)
            .expect("90° DN50")
            .m();
        assert!((elbow45 - 0.6).abs() < 1e-12, "{elbow45}");
        assert!((elbow90 - 1.5).abs() < 1e-12, "{elbow90}");
        assert!(elbow45 < elbow90, "45° must not be priced as a full bend");

        // NFPA 13 28.2.3.1.3.1: Sch 10 equivalent lengths are the Sch 40
        // table values × (ID_sch10 / ID_sch40)^4.87.
        let sch10_90 = sch10
            .equivalent_length(50, FittingKind::Bogen)
            .expect("90° DN50")
            .m();
        let ratio = (54.8_f64 / 52.5).powf(4.87);
        assert!((sch10_90 - 1.5 * ratio).abs() < 1e-9, "{sch10_90}");
        assert!(sch10_90 > 1.5);
    }

    #[test]
    fn threaded_elbow_uses_w_not_the_welded_bend() {
        // `W_` is a separate AEQUIVAL column from `B_`.
        let en = pipe_variant("", "en10255").expect("EN 10255 variant");
        let w = en
            .equivalent_length(32, FittingKind::Winkel)
            .expect("Winkel DN32")
            .m();
        let b = en
            .equivalent_length(32, FittingKind::Bogen)
            .expect("Bogen DN32")
            .m();
        assert!((w - 1.04).abs() < 1e-12, "Winkel = {w}, expected W_ 1.04");
        assert!((b - 0.49).abs() < 1e-12, "Bogen = {b}, expected B_ 0.49");
    }

    #[test]
    fn legacy_series_labels_migrate_to_variant_ids_and_unknown_is_none() {
        // Old drawings stored the dialog label, not the id.
        assert_eq!(
            canonical_series_id("NFPA 13", "US Schedule 40 (NPS)"),
            Some("sch40")
        );
        assert_eq!(
            canonical_series_id("NFPA 13", "US Schedule 30 (NPS)"),
            Some("sch30")
        );
        assert_eq!(
            canonical_series_id("VdS CEA 4001", "Metric DIN 2448/2458 (DN)"),
            Some("en10255")
        );
        // A label from the other standard is not silently mapped.
        assert_eq!(
            canonical_series_id("NFPA 13", "Metric DIN 2448/2458 (DN)"),
            None
        );
        assert_eq!(canonical_series_id("NFPA 13", "AQUA-01"), None);
        assert_eq!(
            variant_inner_diameter_mm("NFPA 13", "US Schedule 40 (NPS)", 50),
            Some(52.5)
        );
        assert_eq!(variant_inner_diameter_mm("NFPA 13", "AQUA-01", 50), None);
    }

    #[test]
    fn series_names_and_dn_suggestions() {
        assert_eq!(
            pipe_variant("NFPA 13", "sch30")
                .expect("Sch 30 variant")
                .series_name(),
            "Sch30"
        );
        // Sch 30 has no DN 50 row; the first variant with a row is Sch 40.
        let suggestion = variant_with_dn("NFPA 13", 50).expect("a series with DN 50");
        assert_eq!(suggestion.id, "sch40");
        assert_eq!(suggestion.series_name(), "Sch40");
        assert!(variant_with_dn("NFPA 13", 999).is_none());
        assert_eq!(
            variant_with_dn("VdS CEA 4001", 50)
                .expect("EN 10255 has DN 50")
                .id,
            "en10255"
        );
    }
}
