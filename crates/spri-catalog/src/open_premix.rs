//! Open foam-premix data transcribed from manufacturers' public datasheets.
//!
//! The built-in premix table is an open replacement. The open records come
//! from public product data in `data/premix/<manufacturer>.toml`; this module
//! parses that deliberately small TOML subset (in the style of
//! [`crate::open_tables`], no `toml` dependency) and converts every published
//! viscosity to the model's `(shear rate γ̇ [1/s], dynamic viscosity μ [Pa·s])`
//! pairs ([`spri_model::PremixPoint`]).
//!
//! # Conversions
//!
//! * **Dynamic viscosity** (`viscosity_basis = "dynamic"`, `viscosity_pa_s`):
//!   already Pa·s, copied unchanged.
//! * **Kinematic viscosity** (`viscosity_basis = "kinematic"`,
//!   `viscosity_mm2_s`): `μ [Pa·s] = ν [mm²/s] × 10⁻⁶ [m²/s per mm²/s] ×
//!   ρ [kg/m³]`, using the published density `density_kg_m3` (the density at
//!   `density_temperature_c`). Example: 15 mm²/s at ρ = 1020 kg/m³ →
//!   0.0153 Pa·s.
//! * **Printed range without points** (`kinematic_viscosity_mm2_s_min/max`,
//!   e.g. Solberg): the range is measurement spread of a Newtonian product,
//!   not shear dependence, so the model gets the midpoint
//!   `ν = (min + max) / 2`; both bounds stay in
//!   [`OpenPremix::kinematic_viscosity_mm2_s_range`].
//! * **Temperature**: the model has no temperature dimension. Only points
//!   measured at the published density temperature are converted; the other
//!   temperature rows stay in the TOML as published. (Fomtec prints 20 °C and
//!   5 °C; Angus prints 20 °C and 0 °C.)
//! * **Shear rate `0.0`** means "not stated" in the data files. For a
//!   Newtonian product (`viscosity_newtonian = true`) the viscosity does not
//!   depend on shear, so it is anchored at fixed numeric bounds, [`MODEL_MIN_SHEAR_RATE_1_S`] and
//!   [`MODEL_MAX_SHEAR_RATE_1_S`]. These are fit anchors, not invented
//!   measurements; the raw row keeps `0.0`. A non-Newtonian product without a
//!   printed shear rate cannot be fitted and is rejected.
//!
//! The record ids start at [`OPEN_PREMIX_ID_BASE`]; they are a **separate**
//! namespace from the `PREMIX.DAT` ids, so an open record can be
//! selected beside the shipped table without colliding with it.
//!
//! German: *Vormischung* (premix), *Schaummittel* (foam concentrate),
//! *Schergeschwindigkeit* (shear rate), *dynamische Viskosität* (dynamic
//! viscosity), *kinematische Viskosität* (kinematic viscosity).

use std::collections::BTreeMap;

use spri_model::{PremixFluid, PremixPoint};

/// First id assigned to an open premix record. Ids are per manufacturer block
/// (1101, 1201, …) plus the product index inside the file.
pub const OPEN_PREMIX_ID_BASE: u32 = 1000;

/// Lower fit anchor used when a Newtonian viscosity is published without a
/// shear rate (same bound as the water rows).
pub const MODEL_MIN_SHEAR_RATE_1_S: f64 = 0.0001;

/// Upper fit anchor used when a Newtonian viscosity is published without a
/// shear rate (same bound as the water rows).
pub const MODEL_MAX_SHEAR_RATE_1_S: f64 = 10000.0;

/// Published viscosity basis of a premix record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViscosityBasis {
    /// Dynamic viscosity in Pa·s (`viscosity_pa_s`).
    Dynamic,
    /// Kinematic viscosity in mm²/s (`viscosity_mm2_s`); converted with the
    /// published density.
    Kinematic,
}

/// Published source of one open premix product.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPremixSource {
    /// Public URL of the manufacturer document.
    pub url: String,
    /// Retrieval date (`YYYY-MM-DD`).
    pub retrieved: String,
    /// Document title.
    pub document: String,
    /// Document revision / edition.
    pub revision: String,
    /// How the values were obtained (`table` or `digitised`).
    pub method: String,
    /// Printed table name, if given.
    pub table: Option<String>,
    /// Printed page number, if given.
    pub page: Option<String>,
    /// How the values were read / any transcription caveat.
    pub notes: Option<String>,
}

/// One open premix product: published metadata, converted model points and
/// the citation.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenPremix {
    /// File name inside `data/premix/` (e.g. `sthamer.toml`).
    pub file: &'static str,
    /// Stable open id (not a `PREMIX.DAT` id).
    pub id: u32,
    /// Manufacturer as printed in the data file.
    pub manufacturer: String,
    /// Product / table name.
    pub name: String,
    /// Foam concentrate type as published.
    pub concentrate_type: String,
    /// Mixing ratio in percent (e.g. `3.0`).
    pub mixing_ratio_percent: f64,
    /// Published note on the mixing ratio.
    pub mixing_ratio_note: String,
    /// Density ρ in kg/m³.
    pub density_kg_m3: f64,
    /// Lower bound when the sheet prints a density range.
    pub density_min_kg_m3: Option<f64>,
    /// Upper bound when the sheet prints a density range.
    pub density_max_kg_m3: Option<f64>,
    /// Temperature of the published density in °C.
    pub density_temperature_c: f64,
    /// Published note on the density.
    pub density_note: String,
    /// Published viscosity basis.
    pub viscosity_basis: ViscosityBasis,
    /// Whether the product is Newtonian as published.
    pub viscosity_newtonian: bool,
    /// Published note on the viscosity.
    pub viscosity_note: String,
    /// Converted model points: shear rate 1/s, dynamic viscosity Pa·s.
    pub points: Vec<PremixPoint>,
    /// Printed kinematic-viscosity range in mm²/s, when the sheet gives only
    /// a range (the model uses the midpoint, see the module docs).
    pub kinematic_viscosity_mm2_s_range: Option<(f64, f64)>,
    /// Published source metadata.
    pub source: OpenPremixSource,
}

impl OpenPremix {
    /// The model record (id, name, density, converted points) for this
    /// product. The clone is cheap and leaves the source metadata here.
    pub fn fluid(&self) -> PremixFluid {
        PremixFluid {
            id: self.id,
            name: self.name.clone(),
            density_kg_m3: self.density_kg_m3,
            points: self.points.clone(),
        }
    }
}

/// Errors produced while reading the open premix files.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum OpenPremixError {
    /// A structural problem in the TOML subset.
    #[error("{file}: line {line}: {message}")]
    Syntax {
        /// File name (`sthamer.toml` …).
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

    /// A product record cannot be converted to model data.
    #[error("{file}: product `{product}`: {message}")]
    Product {
        /// File name.
        file: &'static str,
        /// Product name.
        product: String,
        /// What is wrong.
        message: String,
    },
}

/// The compiled-in premix files, `(file, id base, text)`, in registry order.
const FILES: [(&str, u32, &str); 7] = [
    (
        "angus.toml",
        1100,
        include_str!("../data/premix/angus.toml"),
    ),
    (
        "auxquimia.toml",
        1200,
        include_str!("../data/premix/auxquimia.toml"),
    ),
    (
        "chemguard.toml",
        1300,
        include_str!("../data/premix/chemguard.toml"),
    ),
    (
        "fomtec.toml",
        1400,
        include_str!("../data/premix/fomtec.toml"),
    ),
    ("skum.toml", 1500, include_str!("../data/premix/skum.toml")),
    (
        "solberg.toml",
        1600,
        include_str!("../data/premix/solberg.toml"),
    ),
    (
        "sthamer.toml",
        1700,
        include_str!("../data/premix/sthamer.toml"),
    ),
];

/// Loads every compiled-in open premix product, in registry/file order.
///
/// # Errors
/// [`OpenPremixError`] when a file or product is malformed, a viscosity
/// cannot be converted, or the converted points cannot be fitted. The files
/// are part of the crate, so this is a build-time data bug.
pub fn open_premix() -> Result<Vec<OpenPremix>, OpenPremixError> {
    let mut products = Vec::new();
    for (file, id_base, text) in FILES {
        let document = parse_document(file, text)?;
        let schema = required_num(&document.top, file, "schema")?;
        if schema != 1.0 {
            return Err(OpenPremixError::Syntax {
                file,
                line: 1,
                message: format!("unsupported schema {schema} (expected 1)"),
            });
        }
        for (index, raw) in document.products.iter().enumerate() {
            let product = parse_product(file, id_base, index, &document, raw)?;
            // The model must be able to fit every open record; catching it
            // here turns a bad data file into a loader error, not a surprise
            // in the solver.
            product
                .fluid()
                .power_law_fit()
                .map_err(|error| OpenPremixError::Product {
                    file,
                    product: product.name.clone(),
                    message: error.to_string(),
                })?;
            products.push(product);
        }
        if document.products.is_empty() {
            return Err(OpenPremixError::Product {
                file,
                product: String::new(),
                message: "no [[product]] records".to_string(),
            });
        }
    }
    Ok(products)
}

/// Looks up an open product by its published name.
pub fn open_premix_by_name(name: &str) -> Option<OpenPremix> {
    open_premix()
        .ok()?
        .into_iter()
        .find(|product| product.name == name)
}

/// One parsed value of the TOML subset.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    /// `"text"`
    Str(String),
    /// Integer or float.
    Num(f64),
    /// `true` / `false`
    Bool(bool),
    /// `[…, …]`
    Array(Vec<Value>),
}

impl Value {
    fn type_name(&self) -> &'static str {
        match self {
            Value::Str(_) => "string",
            Value::Num(_) => "number",
            Value::Bool(_) => "boolean",
            Value::Array(_) => "array",
        }
    }

    fn as_num(&self) -> Option<f64> {
        match self {
            Value::Num(value) => Some(*value),
            _ => None,
        }
    }

    fn as_numbers(&self) -> Option<Vec<f64>> {
        match self {
            Value::Array(items) => items.iter().map(Value::as_num).collect(),
            _ => None,
        }
    }
}

/// One raw `[[product]]` table of a file.
#[derive(Debug, Default)]
struct RawProduct {
    values: BTreeMap<String, Value>,
    source: BTreeMap<String, Value>,
}

/// A parsed data file.
#[derive(Debug, Default)]
struct Document {
    top: BTreeMap<String, Value>,
    products: Vec<RawProduct>,
}

/// Section of the line parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Top,
    Product,
    Source,
}

/// Removes a `#` comment, but not a `#` inside a double-quoted string
/// (`STHAMEX ... #2355` is a product name).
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

fn parse_document(file: &'static str, text: &str) -> Result<Document, OpenPremixError> {
    let mut document = Document::default();
    let mut section = Section::Top;
    for (index, raw) in text.lines().enumerate() {
        let line_number = index + 1;
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[product]]" {
            document.products.push(RawProduct::default());
            section = Section::Product;
            continue;
        }
        if line == "[product.source]" {
            if document.products.is_empty() {
                return Err(OpenPremixError::Syntax {
                    file,
                    line: line_number,
                    message: "`[product.source]` before any `[[product]]`".to_string(),
                });
            }
            section = Section::Source;
            continue;
        }
        if line.starts_with('[') {
            return Err(OpenPremixError::Syntax {
                file,
                line: line_number,
                message: format!("unsupported TOML table `{line}`"),
            });
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| OpenPremixError::Syntax {
                file,
                line: line_number,
                message: "expected `key = value`".to_string(),
            })?;
        let key = key.trim();
        if key.is_empty() {
            return Err(OpenPremixError::Syntax {
                file,
                line: line_number,
                message: "empty key".to_string(),
            });
        }
        let value = parse_scalar(value).ok_or_else(|| OpenPremixError::Syntax {
            file,
            line: line_number,
            message: format!("invalid value `{}`", value.trim()),
        })?;
        let map = match section {
            Section::Top => &mut document.top,
            Section::Product => {
                &mut document
                    .products
                    .last_mut()
                    .ok_or_else(|| OpenPremixError::Syntax {
                        file,
                        line: line_number,
                        message: "key before any `[[product]]`".to_string(),
                    })?
                    .values
            }
            Section::Source => {
                &mut document
                    .products
                    .last_mut()
                    .ok_or_else(|| OpenPremixError::Syntax {
                        file,
                        line: line_number,
                        message: "source key before any `[[product]]`".to_string(),
                    })?
                    .source
            }
        };
        if map.insert(key.to_string(), value).is_some() {
            return Err(OpenPremixError::Syntax {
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
) -> Result<&'a Value, OpenPremixError> {
    map.get(key).ok_or_else(|| OpenPremixError::Missing {
        file,
        key: key.to_string(),
    })
}

fn required_str(
    map: &BTreeMap<String, Value>,
    file: &'static str,
    key: &str,
) -> Result<String, OpenPremixError> {
    match required(map, file, key)? {
        Value::Str(value) => Ok(value.clone()),
        other => Err(OpenPremixError::Type {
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
) -> Result<f64, OpenPremixError> {
    match required(map, file, key)? {
        Value::Num(value) => Ok(*value),
        other => Err(OpenPremixError::Type {
            file,
            key: key.to_string(),
            found: other.type_name(),
        }),
    }
}

fn required_bool(
    map: &BTreeMap<String, Value>,
    file: &'static str,
    key: &str,
) -> Result<bool, OpenPremixError> {
    match required(map, file, key)? {
        Value::Bool(value) => Ok(*value),
        other => Err(OpenPremixError::Type {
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
) -> Result<Option<f64>, OpenPremixError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Num(value)) => Ok(Some(*value)),
        Some(other) => Err(OpenPremixError::Type {
            file,
            key: key.to_string(),
            found: other.type_name(),
        }),
    }
}

fn optional_str(
    map: &BTreeMap<String, Value>,
    file: &'static str,
    key: &str,
) -> Result<Option<String>, OpenPremixError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Str(value)) => Ok(Some(value.clone())),
        Some(other) => Err(OpenPremixError::Type {
            file,
            key: key.to_string(),
            found: other.type_name(),
        }),
    }
}

fn required_numbers(
    map: &BTreeMap<String, Value>,
    file: &'static str,
    key: &str,
) -> Result<Vec<f64>, OpenPremixError> {
    match required(map, file, key)? {
        Value::Array(_) => {
            required(map, file, key)?
                .as_numbers()
                .ok_or_else(|| OpenPremixError::Type {
                    file,
                    key: key.to_string(),
                    found: "array with non-numeric items",
                })
        }
        other => Err(OpenPremixError::Type {
            file,
            key: key.to_string(),
            found: other.type_name(),
        }),
    }
}

fn parse_product(
    file: &'static str,
    id_base: u32,
    index: usize,
    document: &Document,
    raw: &RawProduct,
) -> Result<OpenPremix, OpenPremixError> {
    let name = required_str(&raw.values, file, "name")?;
    let product_error = |message: String| OpenPremixError::Product {
        file,
        product: name.clone(),
        message,
    };

    // The registry id is stable per manufacturer block and product position.
    let id = id_base
        + u32::try_from(index + 1)
            .map_err(|_| product_error("product index does not fit an id".to_string()))?;

    let viscosity_basis = match required_str(&raw.values, file, "viscosity_basis")?.as_str() {
        "dynamic" => ViscosityBasis::Dynamic,
        "kinematic" => ViscosityBasis::Kinematic,
        other => {
            return Err(product_error(format!(
                "unknown viscosity basis `{other}` (expected `dynamic` or `kinematic`)"
            )))
        }
    };
    let viscosity_newtonian = required_bool(&raw.values, file, "viscosity_newtonian")?;
    let density_kg_m3 = required_num(&raw.values, file, "density_kg_m3")?;
    if !(density_kg_m3.is_finite() && density_kg_m3 > 0.0) {
        return Err(product_error(format!(
            "density {density_kg_m3} kg/m³ is not positive"
        )));
    }
    let density_temperature_c = required_num(&raw.values, file, "density_temperature_c")?;

    let (points, kinematic_viscosity_mm2_s_range) = convert_viscosity(
        file,
        raw,
        &name,
        density_kg_m3,
        density_temperature_c,
        viscosity_basis,
        viscosity_newtonian,
    )?;

    let source = OpenPremixSource {
        url: required_str(&raw.source, file, "url")?,
        retrieved: required_str(&raw.source, file, "retrieved")?,
        document: required_str(&raw.source, file, "document")?,
        revision: required_str(&raw.source, file, "revision")?,
        method: required_str(&raw.source, file, "method")?,
        table: optional_str(&raw.source, file, "table")?,
        page: optional_str(&raw.source, file, "page")?,
        notes: optional_str(&raw.source, file, "notes")?,
    };
    if source.url.trim().is_empty() {
        return Err(product_error("empty source URL".to_string()));
    }
    if !source.url.starts_with("https://") {
        return Err(product_error(format!(
            "source URL is not public https: {}",
            source.url
        )));
    }

    let manufacturer = required_str(&document.top, file, "manufacturer")?;
    Ok(OpenPremix {
        file,
        id,
        manufacturer,
        name,
        concentrate_type: required_str(&raw.values, file, "concentrate_type")?,
        mixing_ratio_percent: required_num(&raw.values, file, "mixing_ratio_percent")?,
        mixing_ratio_note: required_str(&raw.values, file, "mixing_ratio_note")?,
        density_kg_m3,
        density_min_kg_m3: optional_num(&raw.values, file, "density_min_kg_m3")?,
        density_max_kg_m3: optional_num(&raw.values, file, "density_max_kg_m3")?,
        density_temperature_c,
        density_note: required_str(&raw.values, file, "density_note")?,
        viscosity_basis,
        viscosity_newtonian,
        viscosity_note: required_str(&raw.values, file, "viscosity_note")?,
        points,
        kinematic_viscosity_mm2_s_range,
        source,
    })
}

/// Converted model points plus the printed kinematic range, when the sheet
/// gives only a range.
type ConvertedViscosity = (Vec<PremixPoint>, Option<(f64, f64)>);

/// Converts the published viscosity rows to model points (see module docs).
fn convert_viscosity(
    file: &'static str,
    raw: &RawProduct,
    product: &str,
    density_kg_m3: f64,
    density_temperature_c: f64,
    basis: ViscosityBasis,
    newtonian: bool,
) -> Result<ConvertedViscosity, OpenPremixError> {
    let error = |message: String| OpenPremixError::Product {
        file,
        product: product.to_string(),
        message,
    };
    let array_key = match basis {
        ViscosityBasis::Dynamic => "viscosity_pa_s",
        ViscosityBasis::Kinematic => "viscosity_mm2_s",
    };
    let mut points = Vec::new();
    let mut range = None;

    if let Some(values) = raw.values.get(array_key) {
        let values = values.as_numbers().ok_or_else(|| OpenPremixError::Type {
            file,
            key: array_key.to_string(),
            found: values.type_name(),
        })?;
        let temperatures = required_numbers(&raw.values, file, "viscosity_temperature_c")?;
        let shear_rates = required_numbers(&raw.values, file, "viscosity_shear_rate_1_s")?;
        if values.len() != temperatures.len() || values.len() != shear_rates.len() {
            return Err(error(format!(
                "viscosity arrays differ in length: {} values, {} temperatures, {} shear rates",
                values.len(),
                temperatures.len(),
                shear_rates.len()
            )));
        }
        for index in 0..values.len() {
            // The model is isothermal. Keep the rows measured at the
            // temperature the published density belongs to.
            if (temperatures[index] - density_temperature_c).abs() > 1e-9 {
                continue;
            }
            let published = values[index];
            if !(published.is_finite() && published > 0.0) {
                return Err(error(format!(
                    "viscosity {published} at shear rate {} is not positive",
                    shear_rates[index]
                )));
            }
            let dynamic_viscosity_pa_s = match basis {
                ViscosityBasis::Dynamic => published,
                // μ [Pa·s] = ν [mm²/s] × 10⁻⁶ × ρ [kg/m³].
                ViscosityBasis::Kinematic => published * 1e-6 * density_kg_m3,
            };
            points.push(PremixPoint::new(shear_rates[index], dynamic_viscosity_pa_s));
        }
        if points.is_empty() {
            return Err(error(format!(
                "no viscosity row at the density temperature {density_temperature_c} °C"
            )));
        }
    } else if basis == ViscosityBasis::Kinematic {
        // A printed range (no individual points) is measurement spread of a
        // Newtonian product; use the midpoint viscosity and keep both bounds.
        let min = required_num(&raw.values, file, "kinematic_viscosity_mm2_s_min")?;
        let max = required_num(&raw.values, file, "kinematic_viscosity_mm2_s_max")?;
        if !(min.is_finite() && min > 0.0 && max.is_finite() && max >= min) {
            return Err(error(format!(
                "kinematic viscosity range {min}..{max} mm²/s is invalid"
            )));
        }
        let midpoint = (min + max) / 2.0;
        points.push(PremixPoint::new(0.0, midpoint * 1e-6 * density_kg_m3));
        range = Some((min, max));
    } else {
        return Err(OpenPremixError::Missing {
            file,
            key: array_key.to_string(),
        });
    }

    // Separate measured shear rates from the "not stated" marker (0.0).
    let mut converted = Vec::new();
    let mut unspecified: Option<f64> = None;
    for point in points {
        if point.shear_rate_1_s > 0.0 {
            converted.push(point);
        } else if point.shear_rate_1_s == 0.0 {
            if !newtonian {
                return Err(error(
                    "non-Newtonian product has a viscosity row without a shear rate".to_string(),
                ));
            }
            if let Some(previous) = unspecified {
                if (previous - point.dynamic_viscosity_pa_s).abs() > 1e-12 {
                    return Err(error(
                        "Newtonian rows without a shear rate disagree in viscosity".to_string(),
                    ));
                }
            } else {
                unspecified = Some(point.dynamic_viscosity_pa_s);
            }
        } else {
            return Err(error(format!(
                "negative shear rate {} 1/s",
                point.shear_rate_1_s
            )));
        }
    }
    if let Some(viscosity) = unspecified {
        // Newtonian: shear-independent, so anchor the same value at the
        // model's numeric shear-rate bounds (documented above).
        converted.push(PremixPoint::new(MODEL_MIN_SHEAR_RATE_1_S, viscosity));
        converted.push(PremixPoint::new(MODEL_MAX_SHEAR_RATE_1_S, viscosity));
    }
    if converted.is_empty() {
        return Err(error("no usable viscosity points".to_string()));
    }
    converted.sort_by(|left, right| left.shear_rate_1_s.total_cmp(&right.shear_rate_1_s));
    if converted.len() == 1 {
        if !newtonian {
            return Err(error(
                "a non-Newtonian product needs at least two (shear rate, viscosity) points"
                    .to_string(),
            ));
        }
        // A single shear-independent value: add the upper model anchor.
        let viscosity = converted[0].dynamic_viscosity_pa_s;
        if converted[0].shear_rate_1_s != MODEL_MAX_SHEAR_RATE_1_S {
            converted.push(PremixPoint::new(MODEL_MAX_SHEAR_RATE_1_S, viscosity));
        }
    }
    for pair in converted.windows(2) {
        if (pair[1].shear_rate_1_s - pair[0].shear_rate_1_s).abs() < 1e-12 {
            return Err(error(format!(
                "duplicate shear rate {} 1/s",
                pair[0].shear_rate_1_s
            )));
        }
    }
    Ok((converted, range))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_compiled_files() {
        let products = open_premix().expect("open premix data");
        assert_eq!(products.len(), 7);
        for product in &products {
            assert!(product.source.url.starts_with("https://"));
            assert!(!product.points.is_empty());
            product.fluid().power_law_fit().expect("fitted model");
        }
    }

    #[test]
    fn kinematic_conversion_uses_the_published_density() {
        let sthamer = open_premix_by_name("STHAMEX FXS IAF 3% F-10 #2355").expect("STHAMEX");
        // 15 mm²/s × 10⁻⁶ × 1020 kg/m³ = 0.0153 Pa·s.
        assert_eq!(sthamer.viscosity_basis, ViscosityBasis::Kinematic);
        for point in &sthamer.points {
            assert!((point.dynamic_viscosity_pa_s - 0.0153).abs() < 1e-15);
        }
        assert_eq!(sthamer.points.len(), 2);
    }

    #[test]
    fn printed_range_uses_the_midpoint() {
        let solberg = open_premix_by_name("ARCTIC 3% AFFF Foam Concentrate").expect("ARCTIC");
        assert_eq!(solberg.kinematic_viscosity_mm2_s_range, Some((2.0, 6.0)));
        // 4 mm²/s × 10⁻⁶ × 1024.5 kg/m³ = 0.004098 Pa·s.
        for point in &solberg.points {
            assert!((point.dynamic_viscosity_pa_s - 0.004098).abs() < 1e-15);
        }
    }

    #[test]
    fn only_the_density_temperature_rows_become_model_points() {
        let fomtec = open_premix_by_name("Fomtec Enviro USP").expect("Fomtec");
        assert_eq!(fomtec.points.len(), 11, "20 °C flow curve only");
        assert!((fomtec.points[0].shear_rate_1_s - 10.7).abs() < 1e-12);
        assert!((fomtec.points[0].dynamic_viscosity_pa_s - 3.728).abs() < 1e-12);
        let last = fomtec.points.last().expect("point");
        assert!((last.shear_rate_1_s - 2792.2).abs() < 1e-12);
    }

    #[test]
    fn shear_rate_zero_is_anchored_for_newtonian_products() {
        let angus = open_premix_by_name("Tridol S 3 Synthetic AFFF Concentrate").expect("Tridol");
        // Angus prints 3 mm²/s at 20 °C and 6 mm²/s at 0 °C; density is at
        // 20 °C, so only that row is converted: 3 × 1017 × 10⁻⁶ = 0.003051.
        assert_eq!(angus.points.len(), 2);
        assert_eq!(
            angus
                .points
                .iter()
                .map(|point| point.shear_rate_1_s)
                .collect::<Vec<_>>(),
            vec![MODEL_MIN_SHEAR_RATE_1_S, MODEL_MAX_SHEAR_RATE_1_S]
        );
        for point in &angus.points {
            assert!((point.dynamic_viscosity_pa_s - 0.003051).abs() < 1e-15);
        }
    }

    #[test]
    fn rejects_a_table_in_the_wrong_place() {
        let text = "schema = 1\n[[product]]\nname = \"x\"\n[wrong]\n";
        assert!(parse_document("test.toml", text).is_err());
    }
}
