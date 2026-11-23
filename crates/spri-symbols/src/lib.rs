//! The two symbol libraries: our standard set (VdS/CEA projects) and the set
//! used for NFPA and FM projects (`Symbolbibliothek`).
//!
//! `data/standard/` is our own drawing set: plain geometry (circles, lines,
//! triangles, bow-ties, Y shapes) designed for this project. `data/nfpa/`
//! holds the conventional fire-protection plan symbols that NFPA and FM
//! drawings use, one file per role the program places.
//! [`build.rs`](https://doc.rust-lang.org/cargo/reference/build-scripts.html)
//! embeds every JSON file with `include_str!`, so the plugin needs no files at
//! runtime.
//!
//! # Coordinate convention
//! Every symbol is drawn in a nominal symbol space with the insertion point at
//! [`Symbol::attach`] and **the pipe along +x**. The libraries are normalised
//! so an upright sprinkler circle is one unit across; inserting at a scale
//! that fits the symbol into a one-unit box keeps the legacy block's on-screen
//! size.
//!
//! # Example
//! ```
//! use spri_symbols::{symbol_for, Library, SymbolRole};
//!
//! let symbol = symbol_for(SymbolRole::SprinklerPendent, Library::Standard);
//! assert!(!symbol.primitives.is_empty());
//! ```
#![forbid(unsafe_code)]

pub mod bodies;
pub mod body3d;
pub mod dims;

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Map, Value};
use thiserror::Error;

include!(concat!(env!("OUT_DIR"), "/symbols_generated.rs"));

/// One of the two embedded symbol libraries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Library {
    /// Our own VdS-style symbol set (`data/standard`), used for VdS and CEA
    /// projects. Every drawing is made for this project.
    Standard,
    /// Symbols for NFPA and FM projects (`data/nfpa`), also the fallback.
    Nfpa,
}

impl Library {
    /// Both libraries, in preference order for a VdS project (then the other).
    pub const ALL: [Library; 2] = [Library::Standard, Library::Nfpa];

    /// Lower-case library key as used in the JSON folder names.
    pub fn as_str(self) -> &'static str {
        match self {
            Library::Standard => "standard",
            Library::Nfpa => "nfpa",
        }
    }

    /// Short upper-case tag used in block names (`SPRI_SYM_<TAG>_<ROLE>`).
    ///
    /// The tag stays `VDS`: drawings made by earlier builds contain those block
    /// names, and keeping the name keeps their inserts resolving.
    pub fn tag(self) -> &'static str {
        match self {
            Library::Standard => "VDS",
            Library::Nfpa => "NFPA",
        }
    }

    /// The other library, used as fallback.
    pub fn other(self) -> Library {
        match self {
            Library::Standard => Library::Nfpa,
            Library::Nfpa => Library::Standard,
        }
    }
}

/// Pick the library for a project's stored standard label.
///
/// `ProjectHeader::standard` stores labels such as `VdS CEA 4001`,
/// `NFPA 13` and `FM DS 3-0`. VdS/CEA projects use the standard library; NFPA and
/// FM projects use the NFPA set. Matching is case-insensitive.
pub fn library_for_standard(standard: &str) -> Library {
    let lower = standard.to_lowercase();
    if lower.contains("vds") || lower.contains("cea") {
        Library::Standard
    } else {
        Library::Nfpa
    }
}

/// Dash pattern of a primitive's outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LinePattern {
    /// Solid line (`Continuous`).
    #[default]
    Continuous,
    /// Dashed (`gestrichelt`).
    Dashed,
    /// Dash-dot (`Strichpunkt`).
    DashDot,
    /// Dotted (`gepunktet`).
    Dotted,
}

/// Horizontal text alignment from the JSON (`h_align` / `align`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextHAlign {
    /// Left aligned.
    #[default]
    Left,
    /// Centred horizontally.
    Center,
    /// Right aligned.
    Right,
}

/// Vertical text alignment from the JSON (`v_align`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextVAlign {
    /// Baseline (AutoCAD default).
    #[default]
    Baseline,
    /// Bottom.
    Bottom,
    /// Middle.
    Middle,
    /// Top.
    Top,
}

/// Text stroke weight from the JSON (`weight`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextWeight {
    /// Regular stroke (`normal`).
    #[default]
    Regular,
    /// Bold stroke (`fett`).
    Bold,
}

/// Common style flags every primitive may carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PrimitiveStyle {
    /// Outline dash pattern; `Continuous` when the JSON says nothing.
    pub line_pattern: LinePattern,
    /// The primitive also masks what lies behind it (`mask: true`).
    pub mask: bool,
}

/// One drawing primitive of a symbol.
///
/// The JSON uses exactly these kinds; `filled` turns a circle/arc into a solid
/// area, and `closed` closes a polyline.
#[derive(Debug, Clone, PartialEq)]
pub enum Primitive {
    /// A line segment, `[x1, y1, x2, y2]` in symbol space.
    Line {
        /// Start point.
        start: [f64; 2],
        /// End point.
        end: [f64; 2],
        /// Stroke and mask flags.
        style: PrimitiveStyle,
    },
    /// A polyline through `points`.
    Polyline {
        /// Vertices in symbol space.
        points: Vec<[f64; 2]>,
        /// Whether the last vertex connects back to the first.
        closed: bool,
        /// Stroke and mask flags.
        style: PrimitiveStyle,
    },
    /// A circle (`Kreis`).
    Circle {
        /// Centre.
        center: [f64; 2],
        /// Radius in symbol units.
        radius: f64,
        /// Solid fill (`gefüllt`).
        filled: bool,
        /// Stroke and mask flags.
        style: PrimitiveStyle,
    },
    /// A counter-clockwise arc, angles in degrees (`Bogen`).
    Arc {
        /// Centre.
        center: [f64; 2],
        /// Radius in symbol units.
        radius: f64,
        /// Start angle in degrees, counter-clockwise from +x.
        start_deg: f64,
        /// End angle in degrees, counter-clockwise from +x.
        end_deg: f64,
        /// Solid circular segment (`gefüllter Bogen`).
        filled: bool,
        /// Stroke and mask flags.
        style: PrimitiveStyle,
    },
    /// A filled polygon of any point count (`Vollfläche`).
    Solid {
        /// Polygon vertices in symbol space.
        points: Vec<[f64; 2]>,
        /// Stroke and mask flags.
        style: PrimitiveStyle,
    },
    /// A single-line text label (`Text`).
    Text {
        /// Text content.
        text: String,
        /// Insertion point in symbol space.
        at: [f64; 2],
        /// Text height in symbol units.
        height: f64,
        /// Rotation in degrees.
        rotation_deg: f64,
        /// Horizontal alignment.
        h_align: TextHAlign,
        /// Vertical alignment.
        v_align: TextVAlign,
        /// Width scale factor.
        width_factor: f64,
        /// Stroke weight.
        weight: TextWeight,
        /// Stroke and mask flags.
        style: PrimitiveStyle,
    },
}

impl Primitive {
    /// Style flags shared by all variants.
    pub fn style(&self) -> &PrimitiveStyle {
        match self {
            Primitive::Line { style, .. }
            | Primitive::Polyline { style, .. }
            | Primitive::Circle { style, .. }
            | Primitive::Arc { style, .. }
            | Primitive::Solid { style, .. }
            | Primitive::Text { style, .. } => style,
        }
    }

    /// Whether this primitive masks the drawing behind it.
    pub fn mask(&self) -> bool {
        self.style().mask
    }

    fn extend_extents(&self, extents: &mut Extents) {
        match self {
            Primitive::Line { start, end, .. } => {
                extents.add(*start);
                extents.add(*end);
            }
            Primitive::Polyline { points, .. } | Primitive::Solid { points, .. } => {
                for point in points {
                    extents.add(*point);
                }
            }
            Primitive::Circle { center, radius, .. } => {
                extents.add([center[0] - radius, center[1] - radius]);
                extents.add([center[0] + radius, center[1] + radius]);
            }
            Primitive::Arc {
                center,
                radius,
                start_deg,
                end_deg,
                ..
            } => {
                let start = start_deg.rem_euclid(360.0);
                let end = end_deg.rem_euclid(360.0);
                // A start equal to the end is a full circle (the JSON never
                // uses it, but zero sweep would otherwise have no extent).
                let span = if (end - start).abs() < 1e-9 {
                    360.0
                } else {
                    (end - start).rem_euclid(360.0)
                };
                extents.add(arc_point(*center, *radius, start));
                extents.add(arc_point(*center, *radius, end));
                for cardinal in [0.0_f64, 90.0, 180.0, 270.0] {
                    if (cardinal - start).rem_euclid(360.0) <= span + 1e-9 {
                        extents.add(arc_point(*center, *radius, cardinal));
                    }
                }
            }
            Primitive::Text {
                text,
                at,
                height,
                h_align,
                v_align,
                width_factor,
                ..
            } => {
                // Approximate: a monospace-style factor 0.6 per character.
                // Rotation is ignored; symbol labels are short and horizontal
                // except for the ASCII rotation field, which is 0 in both
                // libraries today.
                let width = text.chars().count() as f64 * height * 0.6 * width_factor;
                let (x0, x1) = match h_align {
                    TextHAlign::Left => (at[0], at[0] + width),
                    TextHAlign::Center => (at[0] - width / 2.0, at[0] + width / 2.0),
                    TextHAlign::Right => (at[0] - width, at[0]),
                };
                let (y0, y1) = match v_align {
                    TextVAlign::Baseline | TextVAlign::Bottom => (at[1], at[1] + height),
                    TextVAlign::Middle => (at[1] - height / 2.0, at[1] + height / 2.0),
                    TextVAlign::Top => (at[1] - height, at[1]),
                };
                extents.add([x0, y0]);
                extents.add([x1, y1]);
            }
        }
    }
}

/// A point on an arc given in degrees.
fn arc_point(center: [f64; 2], radius: f64, angle_deg: f64) -> [f64; 2] {
    let angle = angle_deg.to_radians();
    [
        center[0] + radius * angle.cos(),
        center[1] + radius * angle.sin(),
    ]
}

/// One symbol from a library.
#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    /// Stable id (the JSON file stem, e.g. `std_02_sprinkler_pendent`).
    pub id: String,
    /// Library the symbol comes from.
    pub library: Library,
    /// Human description (English).
    pub description: String,
    /// Attachment context (`on_branch`, `on_main`, `on_riser`, `is_line`,
    /// `none`).
    pub context: String,
    /// Insertion point in symbol space; the pipe runs along +x from here.
    pub attach: [f64; 2],
    /// Drawing primitives in paint order.
    pub primitives: Vec<Primitive>,
}

impl Symbol {
    /// Axis-aligned bounding box in symbol space: `([min_x, min_y],
    /// [max_x, max_y])`.
    ///
    /// Used by the plugin to pick an insert scale. Arcs include the cardinal
    /// points they actually sweep; text extents are an approximation (see
    /// [`Primitive::extend_extents`]).
    pub fn extents(&self) -> ([f64; 2], [f64; 2]) {
        let mut extents = Extents::default();
        for primitive in &self.primitives {
            primitive.extend_extents(&mut extents);
        }
        extents.finish()
    }
}

/// Accumulator for [`Symbol::extents`].
#[derive(Debug, Clone, Copy)]
struct Extents {
    min: [f64; 2],
    max: [f64; 2],
    empty: bool,
}

impl Default for Extents {
    fn default() -> Self {
        Self {
            min: [f64::INFINITY; 2],
            max: [f64::NEG_INFINITY; 2],
            empty: true,
        }
    }
}

impl Extents {
    fn add(&mut self, point: [f64; 2]) {
        if !point[0].is_finite() || !point[1].is_finite() {
            return;
        }
        self.empty = false;
        self.min[0] = self.min[0].min(point[0]);
        self.min[1] = self.min[1].min(point[1]);
        self.max[0] = self.max[0].max(point[0]);
        self.max[1] = self.max[1].max(point[1]);
    }

    fn finish(self) -> ([f64; 2], [f64; 2]) {
        if self.empty {
            ([0.0, 0.0], [0.0, 0.0])
        } else {
            (self.min, self.max)
        }
    }
}

/// Symbol roles used by the plugin (`Symbolrolle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolRole {
    /// Upright sprinkler (`Sprinkler stehend`).
    SprinklerUpright,
    /// Pendent sprinkler (`Sprinkler hängend`).
    SprinklerPendent,
    /// Sidewall sprinkler (`Sprinkler Seitenwand`).
    SprinklerSidewall,
    /// Supply / feed point (`Einspeisepunkt`).
    Supply,
    /// Fire department connection (`Feuerwehreinspeisung`).
    FireDepartmentConnection,
    /// Wet alarm valve (`Nassalarmventil`).
    WetAlarmValve,
    /// Dry alarm valve (`Trockenalarmventil`).
    DryAlarmValve,
    /// Deluge valve (`Sprühflutventil`).
    DelugeValve,
    /// Check valve (`Rückschlagklappe`).
    CheckValve,
    /// Gate valve (`Schieber`).
    GateValve,
    /// Butterfly valve (`Absperrklappe`).
    ButterflyValve,
    /// Fire pump (`Pumpe`).
    Pump,
    /// Riser / vertical pipe (`Steigleitung`).
    Riser,
    /// Strainer (`Schmutzfänger`).
    Strainer,
    /// Pressure reducing valve (`Druckminderer`).
    PressureReducingValve,
}

impl SymbolRole {
    /// Every role, for completeness tests.
    pub const ALL: [SymbolRole; 15] = [
        SymbolRole::SprinklerUpright,
        SymbolRole::SprinklerPendent,
        SymbolRole::SprinklerSidewall,
        SymbolRole::Supply,
        SymbolRole::FireDepartmentConnection,
        SymbolRole::WetAlarmValve,
        SymbolRole::DryAlarmValve,
        SymbolRole::DelugeValve,
        SymbolRole::CheckValve,
        SymbolRole::GateValve,
        SymbolRole::ButterflyValve,
        SymbolRole::Pump,
        SymbolRole::Riser,
        SymbolRole::Strainer,
        SymbolRole::PressureReducingValve,
    ];

    /// Upper-case role token used in block names (`SPRI_SYM_<LIB>_<ROLE>`).
    pub fn name(self) -> &'static str {
        match self {
            SymbolRole::SprinklerUpright => "SPRINKLER_UPRIGHT",
            SymbolRole::SprinklerPendent => "SPRINKLER_PENDENT",
            SymbolRole::SprinklerSidewall => "SPRINKLER_SIDEWALL",
            SymbolRole::Supply => "SUPPLY",
            SymbolRole::FireDepartmentConnection => "FIRE_DEPARTMENT_CONNECTION",
            SymbolRole::WetAlarmValve => "WET_ALARM_VALVE",
            SymbolRole::DryAlarmValve => "DRY_ALARM_VALVE",
            SymbolRole::DelugeValve => "DELUGE_VALVE",
            SymbolRole::CheckValve => "CHECK_VALVE",
            SymbolRole::GateValve => "GATE_VALVE",
            SymbolRole::ButterflyValve => "BUTTERFLY_VALVE",
            SymbolRole::Pump => "PUMP",
            SymbolRole::Riser => "RISER",
            SymbolRole::Strainer => "STRAINER",
            SymbolRole::PressureReducingValve => "PRESSURE_REDUCING_VALVE",
        }
    }

    /// Preferred symbol id in `library`, if that library has the role.
    ///
    /// `None` means the role does not exist in that library. Today every role
    /// has a symbol in the standard library; the NFPA set has no
    /// water-source symbol, so [`resolve`] falls back for [`SymbolRole::Supply`].
    pub fn id(self, library: Library) -> Option<&'static str> {
        match library {
            Library::Standard => self.standard_id(),
            Library::Nfpa => self.nfpa_id(),
        }
    }

    /// Id of the role in our own standard library (`data/standard`).
    fn standard_id(self) -> Option<&'static str> {
        match self {
            SymbolRole::SprinklerUpright => Some("std_01_sprinkler_upright"),
            SymbolRole::SprinklerPendent => Some("std_02_sprinkler_pendent"),
            SymbolRole::SprinklerSidewall => Some("std_03_sprinkler_sidewall"),
            SymbolRole::Supply => Some("std_06_supply_point"),
            SymbolRole::FireDepartmentConnection => Some("std_15_fire_department_connection"),
            SymbolRole::WetAlarmValve => Some("std_07_wet_alarm_valve"),
            SymbolRole::DryAlarmValve => Some("std_08_dry_alarm_valve"),
            SymbolRole::DelugeValve => Some("std_09_deluge_valve"),
            SymbolRole::CheckValve => Some("std_10_check_valve"),
            SymbolRole::GateValve => Some("std_11_gate_valve"),
            SymbolRole::ButterflyValve => Some("std_12_butterfly_valve"),
            SymbolRole::Pump => Some("std_05_pump"),
            SymbolRole::Riser => Some("std_04_riser_vertical_pipe"),
            SymbolRole::Strainer => Some("std_13_strainer"),
            SymbolRole::PressureReducingValve => Some("std_14_pressure_reducing_valve"),
        }
    }

    fn nfpa_id(self) -> Option<&'static str> {
        match self {
            SymbolRole::SprinklerUpright => Some("nfpa_01_sprinkler_upright"),
            SymbolRole::SprinklerPendent => Some("nfpa_02_sprinkler_pendent"),
            SymbolRole::SprinklerSidewall => Some("nfpa_03_sprinkler_sidewall"),
            // A water source in the NFPA set would be a bare circle,
            // which reads as nothing on a plan; the supply uses the
            // standard feed-point arrow in both libraries (fallback).
            SymbolRole::Supply => None,
            SymbolRole::FireDepartmentConnection => Some("nfpa_15_fire_department_connection"),
            SymbolRole::WetAlarmValve => Some("nfpa_07_wet_alarm_valve"),
            SymbolRole::DryAlarmValve => Some("nfpa_08_dry_pipe_valve"),
            SymbolRole::DelugeValve => Some("nfpa_09_deluge_valve"),
            SymbolRole::CheckValve => Some("nfpa_10_check_valve"),
            SymbolRole::GateValve => Some("nfpa_11_gate_valve_os_y"),
            SymbolRole::ButterflyValve => Some("nfpa_12_butterfly_valve"),
            // The pump sits on one node of a straight pipe: the vertical in-line pump has
            // its flanges on both ends of that pipe. The horizontal split case symbol had
            // its nozzles on the casing and the insertion point in the motor.
            SymbolRole::Pump => Some("nfpa_05_pump"),
            SymbolRole::Riser => Some("nfpa_04_riser"),
            SymbolRole::Strainer => Some("nfpa_13_strainer"),
            // US drawings call the same device a "pressure-regulating
            // valve"; there is no separate "pressure reducing" symbol.
            SymbolRole::PressureReducingValve => Some("nfpa_14_pressure_regulating_valve"),
        }
    }
}

/// Resolve `role` in `preferred`, then the other library.
///
/// Returns `None` only when neither library has a symbol for the role and the
/// ids are missing from the embedded data.
pub fn resolve(role: SymbolRole, preferred: Library) -> Option<&'static Symbol> {
    if let Some(id) = role.id(preferred) {
        if let Some(symbol) = get(preferred, id) {
            return Some(symbol);
        }
    }
    let fallback = preferred.other();
    if let Some(id) = role.id(fallback) {
        if let Some(symbol) = get(fallback, id) {
            return Some(symbol);
        }
    }
    None
}

/// Symbol for `role`, falling back to the other library when needed.
///
/// If the embedded data is damaged and neither library has the role, the first
/// embedded symbol is returned so callers never panic. `parse_embedded()` and
/// the crate tests make that branch unreachable in a correct build.
pub fn symbol_for(role: SymbolRole, preferred: Library) -> &'static Symbol {
    if let Some(symbol) = resolve(role, preferred) {
        return symbol;
    }
    first(preferred)
}

/// First embedded symbol of a library (deterministic: file order).
pub fn first(library: Library) -> &'static Symbol {
    index()
        .as_ref()
        .ok()
        .and_then(|index| index.first(library))
        .unwrap_or(&FALLBACK_SYMBOL)
}

/// Drawing size of the reference symbol (the upright sprinkler circle's
/// diameter) in metres. The reference drawing stores that circle with radius 0.2, so plans
/// keep the size VdS users know.
pub const SYMBOL_SIZE_M: f64 = 0.4;

/// Insert scale for a symbol of `library`.
///
/// One scale per library (not per symbol) so the symbols keep their relative
/// sizes: the libraries are normalised so the upright sprinkler circle is
/// about one unit across, and the measured reference maps to
/// [`SYMBOL_SIZE_M`].
///
/// The 3-D head body is built at real size in metres and converted into block
/// units with `1 / insert_scale(library)`, so the same value must scale the
/// insert (`draw/symbols.rs` uses it for `Insert::set_x_scale`/`set_y_scale`).
pub fn insert_scale(library: Library) -> f64 {
    let reference = symbol_for(SymbolRole::SprinklerUpright, library);
    let (min, max) = reference.extents();
    let size = (max[0] - min[0]).max(max[1] - min[1]);
    if size.is_finite() && size > 1e-9 {
        SYMBOL_SIZE_M / size
    } else {
        SYMBOL_SIZE_M
    }
}

/// Look one symbol up by library and id, parsing the embedded data once.
pub fn get(library: Library, id: &str) -> Option<&'static Symbol> {
    index().as_ref().ok()?.find(library, id)
}

/// Parse every embedded JSON file afresh (used by tests and by the cache).
///
/// # Errors
/// [`SymbolError`] naming the offending symbol file and field.
pub fn parse_embedded() -> Result<Vec<Symbol>, SymbolError> {
    let mut symbols = Vec::with_capacity(EMBEDDED_COUNT);
    for (library, id, json) in EMBEDDED {
        let library = match *library {
            "standard" => Library::Standard,
            "nfpa" => Library::Nfpa,
            other => {
                return Err(SymbolError::UnknownLibrary {
                    library: other.to_string(),
                })
            }
        };
        symbols.push(parse_symbol(library, id, json)?);
    }
    Ok(symbols)
}

/// Parse one library file. `expected_id` is the file stem.
fn parse_symbol(library: Library, expected_id: &str, json: &str) -> Result<Symbol, SymbolError> {
    let raw: RawSymbol = serde_json::from_str(json).map_err(|source| SymbolError::Json {
        symbol: expected_id.to_string(),
        source,
    })?;
    let mut primitives = Vec::with_capacity(raw.primitives.len());
    for (number, value) in raw.primitives.iter().enumerate() {
        primitives.push(parse_primitive(value, expected_id, number)?);
    }
    Ok(Symbol {
        id: expected_id.to_string(),
        library,
        description: raw.description.unwrap_or_default(),
        context: raw.context.unwrap_or_default(),
        attach: raw.attach.unwrap_or([0.0, 0.0]),
        primitives,
    })
}

/// Top-level JSON shape; unknown keys are ignored by serde.
#[derive(Debug, Deserialize)]
struct RawSymbol {
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    attach: Option<[f64; 2]>,
    #[serde(default)]
    primitives: Vec<Value>,
}

/// Keys that modify a primitive but are not its kind.
const MODIFIER_KEYS: [&str; 17] = [
    "filled",
    "closed",
    "mask",
    "dashed",
    "dashdot",
    "dotted",
    "linetype",
    "at",
    "height",
    "rotation",
    "width_factor",
    "h_align",
    "v_align",
    "align",
    "text",
    "weight",
    "style",
];

fn parse_primitive(value: &Value, symbol: &str, number: usize) -> Result<Primitive, SymbolError> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid(symbol, number, "primitive is not an object"))?;
    let kind = ["line", "polyline", "circle", "arc", "solid", "text"]
        .into_iter()
        .find(|key| object.contains_key(*key))
        .ok_or_else(|| {
            let unknown = object
                .keys()
                .find(|key| !MODIFIER_KEYS.contains(&key.as_str()))
                .cloned()
                .unwrap_or_else(|| "unknown".to_string());
            SymbolError::UnknownPrimitiveKind {
                symbol: symbol.to_string(),
                primitive: number,
                kind: unknown,
            }
        })?;
    let style = parse_style(object, symbol, number)?;

    match kind {
        "line" => {
            let raw = object.get("line").unwrap_or(&Value::Null);
            let [x1, y1, x2, y2] = numbers::<4>(raw, symbol, number, "line")?;
            Ok(Primitive::Line {
                start: [x1, y1],
                end: [x2, y2],
                style,
            })
        }
        "polyline" => {
            let raw = object.get("polyline").unwrap_or(&Value::Null);
            Ok(Primitive::Polyline {
                points: points(raw, symbol, number, "polyline")?,
                closed: flag(object, "closed", symbol, number)?.unwrap_or(false),
                style,
            })
        }
        "circle" => {
            let raw = object.get("circle").unwrap_or(&Value::Null);
            let [cx, cy, radius] = numbers::<3>(raw, symbol, number, "circle")?;
            Ok(Primitive::Circle {
                center: [cx, cy],
                radius,
                filled: flag(object, "filled", symbol, number)?.unwrap_or(false),
                style,
            })
        }
        "arc" => {
            let raw = object.get("arc").unwrap_or(&Value::Null);
            let [cx, cy, radius, start_deg, end_deg] = numbers::<5>(raw, symbol, number, "arc")?;
            Ok(Primitive::Arc {
                center: [cx, cy],
                radius,
                start_deg,
                end_deg,
                filled: flag(object, "filled", symbol, number)?.unwrap_or(false),
                style,
            })
        }
        "solid" => {
            let raw = object.get("solid").unwrap_or(&Value::Null);
            Ok(Primitive::Solid {
                points: points(raw, symbol, number, "solid")?,
                style,
            })
        }
        "text" => parse_text(object, symbol, number, style),
        other => Err(SymbolError::UnknownPrimitiveKind {
            symbol: symbol.to_string(),
            primitive: number,
            kind: other.to_string(),
        }),
    }
}

fn parse_text(
    object: &Map<String, Value>,
    symbol: &str,
    number: usize,
    style: PrimitiveStyle,
) -> Result<Primitive, SymbolError> {
    let text = match object.get("text") {
        Some(Value::String(text)) => text.clone(),
        _ => {
            return Err(invalid(
                symbol,
                number,
                "text primitive has no string \"text\"",
            ))
        }
    };
    let at = match object.get("at") {
        Some(value) => {
            let [x, y] = numbers::<2>(value, symbol, number, "at")?;
            [x, y]
        }
        None => [0.0, 0.0],
    };
    let height = match object.get("height") {
        Some(value) => read_number(value, symbol, number, "height")?,
        None => 1.0,
    };
    let rotation_deg = match object.get("rotation") {
        Some(value) => read_number(value, symbol, number, "rotation")?,
        None => 0.0,
    };
    let width_factor = match object.get("width_factor") {
        Some(value) => read_number(value, symbol, number, "width_factor")?,
        None => 1.0,
    };
    let mut h_align = TextHAlign::Left;
    let mut v_align = TextVAlign::Baseline;
    if let Some(value) = object.get("align") {
        let value = as_str(value, symbol, number, "align")?;
        match value.to_ascii_lowercase().as_str() {
            "left" => h_align = TextHAlign::Left,
            "center" | "centre" | "middle" => {
                h_align = TextHAlign::Center;
                v_align = TextVAlign::Middle;
            }
            "right" => h_align = TextHAlign::Right,
            "top" => {
                h_align = TextHAlign::Center;
                v_align = TextVAlign::Top;
            }
            "bottom" => {
                h_align = TextHAlign::Center;
                v_align = TextVAlign::Bottom;
            }
            other => {
                return Err(SymbolError::UnknownAlignment {
                    symbol: symbol.to_string(),
                    primitive: number,
                    field: "align",
                    value: other.to_string(),
                })
            }
        }
    }
    if let Some(value) = object.get("h_align") {
        h_align = match as_str(value, symbol, number, "h_align")?
            .to_ascii_lowercase()
            .as_str()
        {
            "left" => TextHAlign::Left,
            "center" | "centre" | "middle" => TextHAlign::Center,
            "right" => TextHAlign::Right,
            other => {
                return Err(SymbolError::UnknownAlignment {
                    symbol: symbol.to_string(),
                    primitive: number,
                    field: "h_align",
                    value: other.to_string(),
                })
            }
        };
    }
    if let Some(value) = object.get("v_align") {
        v_align = match as_str(value, symbol, number, "v_align")?
            .to_ascii_lowercase()
            .as_str()
        {
            "baseline" => TextVAlign::Baseline,
            "bottom" => TextVAlign::Bottom,
            "middle" | "center" | "centre" => TextVAlign::Middle,
            "top" => TextVAlign::Top,
            other => {
                return Err(SymbolError::UnknownAlignment {
                    symbol: symbol.to_string(),
                    primitive: number,
                    field: "v_align",
                    value: other.to_string(),
                })
            }
        };
    }
    let weight = match object.get("weight") {
        Some(value) => match as_str(value, symbol, number, "weight")?
            .to_ascii_lowercase()
            .as_str()
        {
            "bold" => TextWeight::Bold,
            _ => TextWeight::Regular,
        },
        None => TextWeight::Regular,
    };
    Ok(Primitive::Text {
        text,
        at,
        height,
        rotation_deg,
        h_align,
        v_align,
        width_factor,
        weight,
        style,
    })
}

fn parse_style(
    object: &Map<String, Value>,
    symbol: &str,
    number: usize,
) -> Result<PrimitiveStyle, SymbolError> {
    let mask = flag(object, "mask", symbol, number)?.unwrap_or(false);
    let line_pattern = if let Some(value) = object.get("linetype") {
        match as_str(value, symbol, number, "linetype")?
            .to_ascii_lowercase()
            .as_str()
        {
            "continuous" | "solid" | "none" => LinePattern::Continuous,
            "dashed" | "dash" => LinePattern::Dashed,
            "dashdot" | "dash-dot" | "dash_dot" => LinePattern::DashDot,
            "dotted" | "dot" => LinePattern::Dotted,
            other => {
                return Err(SymbolError::UnknownLinetype {
                    symbol: symbol.to_string(),
                    primitive: number,
                    value: other.to_string(),
                })
            }
        }
    } else if flag(object, "dotted", symbol, number)?.unwrap_or(false) {
        LinePattern::Dotted
    } else if flag(object, "dashdot", symbol, number)?.unwrap_or(false) {
        LinePattern::DashDot
    } else if flag(object, "dashed", symbol, number)?.unwrap_or(false) {
        LinePattern::Dashed
    } else {
        LinePattern::Continuous
    };
    Ok(PrimitiveStyle { line_pattern, mask })
}

fn numbers<const N: usize>(
    value: &Value,
    symbol: &str,
    primitive: usize,
    field: &'static str,
) -> Result<[f64; N], SymbolError> {
    let array = value
        .as_array()
        .ok_or_else(|| invalid(symbol, primitive, format!("\"{field}\" is not an array")))?;
    if array.len() != N {
        return Err(invalid(
            symbol,
            primitive,
            format!("\"{field}\" has {} values, expected {N}", array.len()),
        ));
    }
    let mut out = [0.0; N];
    for (index, item) in array.iter().enumerate() {
        out[index] = read_number(item, symbol, primitive, field)?;
    }
    Ok(out)
}

fn points(
    value: &Value,
    symbol: &str,
    primitive: usize,
    field: &'static str,
) -> Result<Vec<[f64; 2]>, SymbolError> {
    let array = value
        .as_array()
        .ok_or_else(|| invalid(symbol, primitive, format!("\"{field}\" is not an array")))?;
    array
        .iter()
        .map(|item| numbers::<2>(item, symbol, primitive, field))
        .collect()
}

fn read_number(
    value: &Value,
    symbol: &str,
    primitive: usize,
    field: &'static str,
) -> Result<f64, SymbolError> {
    value
        .as_f64()
        .filter(|number| number.is_finite())
        .ok_or_else(|| {
            invalid(
                symbol,
                primitive,
                format!("\"{field}\" is not a finite number"),
            )
        })
}

fn flag(
    object: &Map<String, Value>,
    key: &'static str,
    symbol: &str,
    primitive: usize,
) -> Result<Option<bool>, SymbolError> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(invalid(
            symbol,
            primitive,
            format!("\"{key}\" is not a boolean"),
        )),
    }
}

fn as_str<'a>(
    value: &'a Value,
    symbol: &str,
    primitive: usize,
    field: &'static str,
) -> Result<&'a str, SymbolError> {
    value
        .as_str()
        .ok_or_else(|| invalid(symbol, primitive, format!("\"{field}\" is not a string")))
}

fn invalid(symbol: &str, primitive: usize, message: impl Into<String>) -> SymbolError {
    SymbolError::InvalidPrimitive {
        symbol: symbol.to_string(),
        primitive,
        message: message.into(),
    }
}

/// Errors from parsing the embedded symbol JSON.
#[derive(Debug, Error)]
pub enum SymbolError {
    /// A file is not valid JSON for the expected top-level shape.
    #[error("symbol {symbol:?}: malformed JSON: {source}")]
    Json {
        /// Symbol id (file stem).
        symbol: String,
        /// Parser error.
        #[source]
        source: serde_json::Error,
    },

    /// Build script emitted a folder name outside the two known libraries.
    #[error("unknown symbol library {library:?}")]
    UnknownLibrary {
        /// Folder name.
        library: String,
    },

    /// Two files in one library share an id.
    #[error("duplicate symbol id {id:?} in library {library}")]
    DuplicateSymbol {
        /// Library key.
        library: &'static str,
        /// Duplicated id.
        id: String,
    },

    /// A primitive object has no kind this build understands.
    #[error("symbol {symbol:?}, primitive {primitive}: unknown primitive kind {kind:?}")]
    UnknownPrimitiveKind {
        /// Symbol id (file stem).
        symbol: String,
        /// Zero-based primitive index.
        primitive: usize,
        /// Offending key.
        kind: String,
    },

    /// A known primitive field has the wrong shape or value.
    #[error("symbol {symbol:?}, primitive {primitive}: {message}")]
    InvalidPrimitive {
        /// Symbol id (file stem).
        symbol: String,
        /// Zero-based primitive index.
        primitive: usize,
        /// What is wrong.
        message: String,
    },

    /// `linetype` named a pattern this build does not know.
    #[error("symbol {symbol:?}, primitive {primitive}: unknown linetype {value:?}")]
    UnknownLinetype {
        /// Symbol id (file stem).
        symbol: String,
        /// Zero-based primitive index.
        primitive: usize,
        /// Offending value.
        value: String,
    },

    /// A text alignment value is not understood.
    #[error("symbol {symbol:?}, primitive {primitive}: unknown alignment {value:?} in {field:?}")]
    UnknownAlignment {
        /// Symbol id (file stem).
        symbol: String,
        /// Zero-based primitive index.
        primitive: usize,
        /// Field name (`align`, `h_align`, `v_align`).
        field: &'static str,
        /// Offending value.
        value: String,
    },
}

/// Parsed index, built once per process.
struct SymbolIndex {
    symbols: Vec<Symbol>,
    by_library: HashMap<Library, HashMap<String, usize>>,
    first_by_library: HashMap<Library, usize>,
}

impl SymbolIndex {
    fn build() -> Result<Self, SymbolError> {
        let symbols = parse_embedded()?;
        let mut by_library: HashMap<Library, HashMap<String, usize>> = HashMap::new();
        let mut first_by_library: HashMap<Library, usize> = HashMap::new();
        for (index, symbol) in symbols.iter().enumerate() {
            let entries = by_library.entry(symbol.library).or_default();
            if entries.insert(symbol.id.clone(), index).is_some() {
                return Err(SymbolError::DuplicateSymbol {
                    library: symbol.library.as_str(),
                    id: symbol.id.clone(),
                });
            }
            first_by_library.entry(symbol.library).or_insert(index);
        }
        Ok(Self {
            symbols,
            by_library,
            first_by_library,
        })
    }

    fn find(&self, library: Library, id: &str) -> Option<&Symbol> {
        let index = *self.by_library.get(&library)?.get(id)?;
        self.symbols.get(index)
    }

    fn first(&self, library: Library) -> Option<&Symbol> {
        self.symbols.get(*self.first_by_library.get(&library)?)
    }
}

fn index() -> &'static Result<SymbolIndex, SymbolError> {
    static INDEX: OnceLock<Result<SymbolIndex, SymbolError>> = OnceLock::new();
    INDEX.get_or_init(SymbolIndex::build)
}

/// Returned only if the embedded data is broken; never in a correct build.
static FALLBACK_SYMBOL: Symbol = Symbol {
    id: String::new(),
    library: Library::Nfpa,
    description: String::new(),
    context: String::new(),
    attach: [0.0, 0.0],
    primitives: Vec::new(),
};

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_one(json: &str) -> Result<Symbol, SymbolError> {
        parse_symbol(Library::Nfpa, "test_symbol", json)
    }

    #[test]
    fn every_embedded_json_parses() {
        let symbols = parse_embedded().expect("embedded symbol JSON must parse");
        assert_eq!(symbols.len(), EMBEDDED_COUNT);
        assert!(symbols.iter().any(|s| s.library == Library::Standard));
        assert!(symbols.iter().any(|s| s.library == Library::Nfpa));
        for symbol in &symbols {
            assert!(!symbol.primitives.is_empty(), "{} is empty", symbol.id);
            assert!(
                !symbol.description.is_empty(),
                "{} has no description",
                symbol.id
            );
        }
    }

    #[test]
    fn every_role_resolves_in_at_least_one_library() {
        let mut missing = Vec::new();
        for role in SymbolRole::ALL {
            let standard = resolve(role, Library::Standard);
            let nfpa = resolve(role, Library::Nfpa);
            if standard.is_none() && nfpa.is_none() {
                missing.push(role.name());
            }
        }
        assert!(
            missing.is_empty(),
            "roles resolving to nothing: {missing:?}"
        );
    }

    #[test]
    fn preferred_library_is_used_and_missing_roles_fall_back() {
        let pendent = symbol_for(SymbolRole::SprinklerPendent, Library::Standard);
        assert_eq!(pendent.id, "std_02_sprinkler_pendent");
        assert_eq!(pendent.library, Library::Standard);

        // Both roles that the retired vendor set lacked now have our own drawings.
        let sidewall = symbol_for(SymbolRole::SprinklerSidewall, Library::Standard);
        assert_eq!(sidewall.id, "std_03_sprinkler_sidewall");
        assert_eq!(sidewall.library, Library::Standard);

        let deluge = symbol_for(SymbolRole::DelugeValve, Library::Standard);
        assert_eq!(deluge.id, "std_09_deluge_valve");
        assert_eq!(deluge.library, Library::Standard);

        // The NFPA set has no water-source symbol, so that role falls back.
        let supply = symbol_for(SymbolRole::Supply, Library::Nfpa);
        assert_eq!(supply.id, "std_06_supply_point");
        assert_eq!(supply.library, Library::Standard);
    }

    #[test]
    fn get_returns_symbols_by_library_and_id() {
        let symbol = get(Library::Standard, "std_01_sprinkler_upright").expect("symbol");
        assert_eq!(symbol.library, Library::Standard);
        assert!(get(Library::Standard, "nfpa_01_sprinkler_upright").is_none());
        assert!(get(Library::Nfpa, "does_not_exist").is_none());
    }

    #[test]
    fn every_standard_symbol_follows_the_naming_and_size_rules() {
        let symbols = parse_embedded().expect("parse");
        let standard: Vec<&Symbol> = symbols
            .iter()
            .filter(|symbol| symbol.library == Library::Standard)
            .collect();
        assert!(!standard.is_empty());
        for symbol in standard {
            let rest = symbol
                .id
                .strip_prefix("std_")
                .unwrap_or_else(|| panic!("{}: id must start with std_", symbol.id));
            let (number, name) = rest.split_once('_').expect("std_<nn>_<name>");
            assert_eq!(number.len(), 2, "{}: two-digit number", symbol.id);
            assert!(
                number.chars().all(|c| c.is_ascii_digit()),
                "{}: number",
                symbol.id
            );
            assert!(!name.is_empty(), "{}: empty name", symbol.id);
            assert_eq!(symbol.attach, [0.0, 0.0], "{}: attach point", symbol.id);
            let (min, max) = symbol.extents();
            for value in [min[0], min[1], max[0], max[1]] {
                assert!(
                    (-1.0..=1.0).contains(&value),
                    "{}: {value} outside the unit box (extents {min:?}..{max:?})",
                    symbol.id
                );
            }
        }
    }

    #[test]
    fn library_for_standard_matches_case_insensitively() {
        assert_eq!(library_for_standard("VdS CEA 4001"), Library::Standard);
        assert_eq!(library_for_standard("vds 2092"), Library::Standard);
        assert_eq!(library_for_standard("CEA 4001"), Library::Standard);
        assert_eq!(library_for_standard("NFPA 13"), Library::Nfpa);
        assert_eq!(library_for_standard("FM DS 3-0"), Library::Nfpa);
        assert_eq!(library_for_standard(""), Library::Nfpa);
    }

    #[test]
    fn insert_scale_maps_the_upright_reference_to_symbol_size() {
        for library in Library::ALL {
            let scale = insert_scale(library);
            assert!(scale.is_finite() && scale > 0.0, "{library:?}: {scale}");
            let reference = symbol_for(SymbolRole::SprinklerUpright, library);
            let (min, max) = reference.extents();
            let size = (max[0] - min[0]).max(max[1] - min[1]);
            let drawn = size * scale;
            assert!(
                (drawn - SYMBOL_SIZE_M).abs() < 1e-9,
                "{library:?}: {size} * {scale} = {drawn}"
            );
        }
    }

    #[test]
    fn arc_and_text_fields_round_trip() {
        let symbol = parse_one(
            r#"{
                "description": "test",
                "context": "on_main",
                "attach": [0.25, -0.5],
                "primitives": [
                    {"arc": [1.0, 2.0, 3.0, 292.619865, 67.380135], "filled": true},
                    {"text": "ZC", "at": [4.0, 5.0], "height": 0.5, "rotation": 15.0,
                     "width_factor": 0.8, "h_align": "center", "v_align": "middle",
                     "weight": "bold"}
                ]
            }"#,
        )
        .expect("parse");
        assert_eq!(symbol.attach, [0.25, -0.5]);
        assert_eq!(symbol.context, "on_main");
        match &symbol.primitives[0] {
            Primitive::Arc {
                center,
                radius,
                start_deg,
                end_deg,
                filled,
                ..
            } => {
                assert_eq!(*center, [1.0, 2.0]);
                assert_eq!(*radius, 3.0);
                assert_eq!(*start_deg, 292.619865);
                assert_eq!(*end_deg, 67.380135);
                assert!(*filled);
            }
            other => panic!("expected arc, got {other:?}"),
        }
        match &symbol.primitives[1] {
            Primitive::Text {
                text,
                at,
                height,
                rotation_deg,
                h_align,
                v_align,
                width_factor,
                weight,
                ..
            } => {
                assert_eq!(text, "ZC");
                assert_eq!(*at, [4.0, 5.0]);
                assert_eq!(*height, 0.5);
                assert_eq!(*rotation_deg, 15.0);
                assert_eq!(*h_align, TextHAlign::Center);
                assert_eq!(*v_align, TextVAlign::Middle);
                assert_eq!(*width_factor, 0.8);
                assert_eq!(*weight, TextWeight::Bold);
            }
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[test]
    fn nfpa_align_and_linetype_are_covered() {
        let symbol = parse_one(
            r#"{
                "description": "test",
                "primitives": [
                    {"line": [0.0, 0.0, 1.0, 1.0], "linetype": "dashed"},
                    {"circle": [0.0, 0.0, 0.5], "filled": true, "mask": true},
                    {"text": "W", "at": [0.0, 0.0], "height": 0.5, "align": "center"}
                ]
            }"#,
        )
        .expect("parse");
        assert_eq!(
            symbol.primitives[0].style().line_pattern,
            LinePattern::Dashed
        );
        assert!(symbol.primitives[1].mask());
        assert!(matches!(
            symbol.primitives[2],
            Primitive::Text {
                h_align: TextHAlign::Center,
                v_align: TextVAlign::Middle,
                ..
            }
        ));
    }

    #[test]
    fn unknown_primitive_kind_names_the_symbol() {
        let error =
            parse_one(r#"{"description": "broken", "primitives": [{"rectangle": [0, 0, 1, 1]}]}"#)
                .expect_err("must reject unknown kind");
        let message = error.to_string();
        assert!(message.contains("test_symbol"), "{message}");
        assert!(message.contains("rectangle"), "{message}");
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let symbol = parse_one(
            r#"{
                "description": "test",
                "future_top_level_key": 42,
                "primitives": [{"line": [0.0, 0.0, 1.0, 0.0], "future_key": "x"}]
            }"#,
        )
        .expect("unknown keys are ignored");
        assert_eq!(symbol.primitives.len(), 1);
    }

    #[test]
    fn extents_of_a_circle_are_exact() {
        let symbol =
            parse_one(r#"{"description": "circle", "primitives": [{"circle": [2.0, 3.0, 1.5]}]}"#)
                .expect("parse");
        let (min, max) = symbol.extents();
        assert!((min[0] - 0.5).abs() < 1e-12, "min={min:?}");
        assert!((min[1] - 1.5).abs() < 1e-12, "min={min:?}");
        assert!((max[0] - 3.5).abs() < 1e-12, "max={max:?}");
        assert!((max[1] - 4.5).abs() < 1e-12, "max={max:?}");
    }

    #[test]
    fn extents_of_an_arc_use_only_the_swept_quadrant() {
        let symbol = parse_one(
            r#"{"description": "arc", "primitives": [{"arc": [0.0, 0.0, 2.0, 0.0, 90.0]}]}"#,
        )
        .expect("parse");
        let (min, max) = symbol.extents();
        assert!((min[0] - 0.0).abs() < 1e-12, "min={min:?}");
        assert!((min[1] - 0.0).abs() < 1e-12, "min={min:?}");
        assert!((max[0] - 2.0).abs() < 1e-12, "max={max:?}");
        assert!((max[1] - 2.0).abs() < 1e-12, "max={max:?}");

        let upper_left = parse_one(
            r#"{"description": "arc", "primitives": [{"arc": [0.0, 0.0, 2.0, 90.0, 180.0]}]}"#,
        )
        .expect("parse");
        let (min, max) = upper_left.extents();
        assert!((min[0] + 2.0).abs() < 1e-12, "min={min:?}");
        assert!((min[1] - 0.0).abs() < 1e-12, "min={min:?}");
        assert!((max[0] - 0.0).abs() < 1e-12, "max={max:?}");
        assert!((max[1] - 2.0).abs() < 1e-12, "max={max:?}");
    }

    #[test]
    fn extents_span_crossing_arcs() {
        let symbol = parse_one(
            r#"{"description": "arc", "primitives": [{"arc": [0.0, 0.0, 1.0, 292.619865, 67.380135]}]}"#,
        )
        .expect("parse");
        let (min, max) = symbol.extents();
        // Sweep 292.62°..67.38° covers +x, so max_x is 1 and max_y > 0.
        assert!((max[0] - 1.0).abs() < 1e-9, "max={max:?}");
        assert!(max[1] > 0.0, "max={max:?}");
        assert!(min[0] > -1.0, "min={min:?}");
    }

    #[test]
    fn extents_of_empty_symbol_are_zero() {
        let symbol = parse_one(r#"{"description": "empty", "primitives": []}"#).expect("parse");
        assert_eq!(symbol.extents(), ([0.0, 0.0], [0.0, 0.0]));
    }
}
