//! Plain, CAD-independent input data for the topology builder.
//!
//! The plugin reads native CAD entities (`LINE` / `INSERT`) and turns each one
//! into one of these records. No CAD type leaks into this crate.
//!
//! Units are SI throughout: coordinates and elevations in **metres**, nominal
//! diameters in **millimetres** (the CAD display unit), pressures in
//! **pascals** and the emitter K-factor in its SI storage form.

use serde::{Deserialize, Serialize};
use spri_model::{
    EmitterConnection, EmitterKind, KFactor, PipeRole, Pressure, SupplyKind, ValveKind,
};
use uuid::Uuid;

/// One drawn pipe segment (one `LINE`, or one exploded `LWPOLYLINE` piece).
///
/// Carries the per-entity XDATA fields:
/// `kind=pipe`, `id`, `role`, `dn`, `series`, `g`, plus the endpoint geometry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipeSegment {
    /// CAD entity handle of the source `LINE` (stable inside a drawing).
    pub entity: u64,
    /// Stable UUID from the entity XDATA, if it already has one. Kept as the
    /// id of the first hydraulic piece when the line is split.
    pub id: Option<Uuid>,
    /// Start point `[x, y, z]` in metres, as drawn (`from` end).
    pub a: [f64; 3],
    /// End point `[x, y, z]` in metres, as drawn (`to` end).
    pub b: [f64; 3],
    /// Pipe role (Rohrtyp) from XDATA (`network.rs` role letters R/V/H/F/Z).
    pub role: PipeRole,
    /// Nominal diameter DN in millimetres; `0` means "no DN" (`SPRI-E-TOP-007`).
    pub dn: i32,
    /// Material/series catalog id from XDATA (`series`), passed through to
    /// [`spri_model::Pipe::material`].
    pub series: Option<String>,
    /// Internal (hydraulic) diameter in millimetres, when known from the
    /// catalog/XDATA. `None` leaves it `0` for the catalog stage to resolve.
    pub inner_diameter_mm: Option<f64>,
    /// Explicit elevation in metres (XDATA `elev`), highest-precedence source
    /// (§3.2 step 5). Applies to both ends of this segment.
    pub elevation: Option<f64>,
    /// Presentation number from XDATA, kept unchanged when present.
    pub number: Option<String>,
    /// Optional human label.
    pub label: Option<String>,
}

impl PipeSegment {
    /// New segment with no optional data.
    pub fn new(entity: u64, a: [f64; 3], b: [f64; 3], role: PipeRole, dn: i32) -> Self {
        Self {
            entity,
            id: None,
            a,
            b,
            role,
            dn,
            series: None,
            inner_diameter_mm: None,
            elevation: None,
            number: None,
            label: None,
        }
    }

    /// Set the XDATA UUID.
    pub fn with_id(mut self, id: Uuid) -> Self {
        self.id = Some(id);
        self
    }

    /// Set the catalog series id.
    pub fn with_series(mut self, series: impl Into<String>) -> Self {
        self.series = Some(series.into());
        self
    }

    /// Set the internal diameter (mm).
    pub fn with_inner_diameter_mm(mut self, diameter_mm: f64) -> Self {
        self.inner_diameter_mm = Some(diameter_mm);
        self
    }

    /// Set the explicit elevation (m) — wins over the drawn Z.
    pub fn with_elevation(mut self, elevation_m: f64) -> Self {
        self.elevation = Some(elevation_m);
        self
    }

    /// Set the presentation number.
    pub fn with_number(mut self, number: impl Into<String>) -> Self {
        self.number = Some(number.into());
        self
    }

    /// Set the human label.
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// Which kind of symbol an [`Symbol`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SymbolKind {
    /// Sprinkler / emitter (Sprinkler) — becomes a model [`spri_model::Emitter`].
    Sprinkler,
    /// Water supply (Einspeisung) — becomes a model [`spri_model::Supply`].
    Supply,
    /// Valve/fitting (Ventil) — becomes a model [`spri_model::Valve`].
    Valve,
    /// Pump object on a pipe (Pumpe) — becomes a model
    /// [`spri_model::Pump`] in the plugin's gather hook; the topology builder
    /// only attaches it to its node.
    Pump,
}

/// Payload of a sprinkler symbol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SprinklerData {
    /// Emitter kind (sprinkler, nozzle, hydrant, external).
    pub kind: EmitterKind,
    /// Discharge coefficient K (SI storage; default K = 80 l/min·bar⁰·⁵).
    pub k_factor: KFactor,
    /// Minimum operating pressure, `None` = the design standard's default.
    pub min_pressure: Option<Pressure>,
    /// Coverage/protection area per emitter in m².
    pub coverage_area_m2: Option<f64>,
    /// Catalog reference.
    pub catalog_ref: Option<String>,
    /// Type name from the drawing/XDATA.
    pub type_name: Option<String>,
    /// Undrawn arm-over connection (Anschlussrohr) from the entity stamp;
    /// `None` = the emitter sits directly on its tee node.
    ///
    /// A zero equivalent length is a real zero-length connection (the solver
    /// auto-fills it); project files that store the connection on the emitter
    /// keep it there.
    /// See [`spri_model::EmitterConnection`].
    #[serde(default)]
    pub connection: Option<EmitterConnection>,
}

impl Default for SprinklerData {
    fn default() -> Self {
        Self {
            kind: EmitterKind::Sprinkler,
            k_factor: KFactor::default(),
            min_pressure: None,
            coverage_area_m2: None,
            catalog_ref: None,
            type_name: None,
            connection: None,
        }
    }
}

/// Payload of a supply symbol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SupplyData {
    /// How the supply is characterized (fixed pressure, curve or tank).
    pub kind: SupplyKind,
    /// Whether the user entered the supply explicitly.
    #[serde(default = "default_supply_defined")]
    pub defined: bool,
}

fn default_supply_defined() -> bool {
    true
}

/// Payload of a valve symbol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValveData {
    /// Valve kind (wet/dry/deluge alarm valve or check valve).
    pub kind: ValveKind,
}

/// Payload of a pump symbol.
///
/// The characteristic curve, catalog reference and speed live in the plugin's
/// project record; the topology builder only needs the node it sits on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PumpData {}

/// Kind-specific symbol payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SymbolData {
    /// Sprinkler/emitter payload.
    Sprinkler(SprinklerData),
    /// Supply payload.
    Supply(SupplyData),
    /// Valve payload.
    Valve(ValveData),
    /// Pump payload.
    Pump(PumpData),
}

/// One placed symbol (an `INSERT` at a node).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Symbol {
    /// CAD entity handle of the `INSERT`.
    pub entity: u64,
    /// Stable UUID from the entity XDATA, if present.
    pub id: Option<Uuid>,
    /// What the symbol is.
    pub kind: SymbolKind,
    /// Insert point `[x, y, z]` in metres.
    pub at: [f64; 3],
    /// Explicit elevation in metres (XDATA `elev`); wins over the insert Z.
    pub elevation: Option<f64>,
    /// Presentation number from XDATA, kept when present.
    pub number: Option<String>,
    /// Optional human label.
    pub label: Option<String>,
    /// Kind-specific hydraulic payload; must match [`Symbol::kind`].
    pub data: SymbolData,
}

impl Symbol {
    /// A sprinkler symbol with default hydraulic data (K = 80, n = 0.5).
    pub fn sprinkler(entity: u64, at: [f64; 3]) -> Self {
        Self {
            entity,
            id: None,
            kind: SymbolKind::Sprinkler,
            at,
            elevation: None,
            number: None,
            label: None,
            data: SymbolData::Sprinkler(SprinklerData::default()),
        }
    }

    /// A supply symbol.
    pub fn supply(entity: u64, at: [f64; 3], kind: SupplyKind) -> Self {
        Self {
            entity,
            id: None,
            kind: SymbolKind::Supply,
            at,
            elevation: None,
            number: None,
            label: None,
            data: SymbolData::Supply(SupplyData {
                kind,
                defined: true,
            }),
        }
    }

    /// A valve/fitting symbol.
    pub fn valve(entity: u64, at: [f64; 3], kind: ValveKind) -> Self {
        Self {
            entity,
            id: None,
            kind: SymbolKind::Valve,
            at,
            elevation: None,
            number: None,
            label: None,
            data: SymbolData::Valve(ValveData { kind }),
        }
    }

    /// A pump object symbol (its hydraulic data lives in the project record).
    pub fn pump(entity: u64, at: [f64; 3]) -> Self {
        Self {
            entity,
            id: None,
            kind: SymbolKind::Pump,
            at,
            elevation: None,
            number: None,
            label: None,
            data: SymbolData::Pump(PumpData {}),
        }
    }

    /// Set the XDATA UUID.
    pub fn with_id(mut self, id: Uuid) -> Self {
        self.id = Some(id);
        self
    }

    /// Set the explicit elevation (m) — wins over the insert Z.
    pub fn with_elevation(mut self, elevation_m: f64) -> Self {
        self.elevation = Some(elevation_m);
        self
    }

    /// Set the presentation number.
    pub fn with_number(mut self, number: impl Into<String>) -> Self {
        self.number = Some(number.into());
        self
    }

    /// Set the human label.
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// How node elevations are derived when no explicit elevation is present.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ZMode {
    /// Use the drawn 3-D Z coordinate (`LINE`/`INSERT` Z). An explicit
    /// elevation still wins (§3.2 step 5).
    FromGeometry,
    /// Flat-plan mode: ignore the drawn Z; use the explicit elevation per
    /// run, else the project default. This is how a user enters riser/floor
    /// heights on a plan drawn with Z = 0 (§3.2 step 5).
    ExplicitElevation,
}

/// Builder settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopologyOptions {
    /// Connection tolerance in metres (default 1 mm, §3.2 step 2).
    pub tolerance_m: f64,
    /// Elevation source when no explicit elevation is present.
    pub z_mode: ZMode,
    /// Project/floor default elevation in metres, used as the last fallback
    /// (§3.2 step 5).
    pub default_elevation_m: f64,
    /// Height-coordinate comparison tolerance in metres (the
    /// "Toleranz bei Vergleich der Höhenkoordinaten", 0.02 recommended). Two
    /// nodes at the same plan position whose heights
    /// differ by more than [`Self::tolerance_m`] but at most this, and that no pipe joins, are
    /// reported as [`crate::TopoCode::HeightNearMiss`]. 0 = no check. The connection itself
    /// still uses [`Self::tolerance_m`].
    #[serde(default)]
    pub height_tolerance_m: f64,
}

impl Default for TopologyOptions {
    fn default() -> Self {
        Self {
            tolerance_m: 0.001,
            z_mode: ZMode::FromGeometry,
            default_elevation_m: 0.0,
            height_tolerance_m: 0.0,
        }
    }
}

impl TopologyOptions {
    /// Options with a custom connection tolerance in metres.
    pub fn with_tolerance_m(mut self, tolerance_m: f64) -> Self {
        self.tolerance_m = tolerance_m;
        self
    }

    /// Options with a height-coordinate comparison tolerance in metres.
    pub fn with_height_tolerance_m(mut self, height_tolerance_m: f64) -> Self {
        self.height_tolerance_m = height_tolerance_m;
        self
    }

    /// Options with a custom elevation mode.
    pub fn with_z_mode(mut self, z_mode: ZMode) -> Self {
        self.z_mode = z_mode;
        self
    }

    /// Options with a custom default elevation in metres.
    pub fn with_default_elevation_m(mut self, elevation_m: f64) -> Self {
        self.default_elevation_m = elevation_m;
        self
    }
}
