//! Drawing bootstrap: the Sprinkler layer scheme, the label text style, the
//! symbol linetypes and the symbol block definitions.
//!
//! Everything here is **idempotent**: running [`bootstrap`] again on an already
//! prepared drawing only reports what exists and creates nothing.
//!
//! # Symbols
//! The real symbols come from the embedded `spri-symbols` library
//! (`data/standard/*.json` and `data/nfpa/*.json`). Each role the
//! plugin places gets one block **per library**, named
//! `SPRI_SYM_<LIB>_<ROLE>` (for example `SPRI_SYM_VDS_SPRINKLER_PENDENT`).
//! Blocks keep the library's nominal symbol space (pipe along +x, upright
//! sprinkler circle = 1 unit) and use the symbol's attachment point as their
//! base point; inserts carry the position, rotation and scale.
//!
//! # Sprinkler view split
//! A sprinkler block carries **two** representations: the flat plan symbol on
//! [`SPRINKLER_PLAN_LAYER`] and a real-size 3-D head body (`Face3D` triangles,
//! see `spri_symbols::body3d`) on [`SPRINKLER_3D_LAYER`]. Freeze one layer per
//! sheet (plan: 3-D off; isometric: plan off); inserts stay on `SPRI-SPRINKLER`.
//! [`refresh_symbol_blocks`] rebuilds existing `SPRI_SYM_*` definitions in
//! place so old drawings gain the split.
//!
//! The three older blocks `SPRI_SPRINKLER` / `SPRI_SUPPLY` / `SPRI_VALVE` are
//! still created: existing drawings and the demo fixtures carry inserts of
//! them, and inserts are recognised by their `SPRINKLER_OCS` XDATA stamp, not
//! by block name (see `persist::stamp`). New placements use the new blocks.
//!
//! # Masks
//! JSON `mask: true` primitives are not emitted: OCS draws a `Wipeout` as a flat
//! XY polygon at elevation 0, so masks of symbols placed on elevated pipes
//! appeared at 0 m in isometric views. Only the visible outline/fill is built.
//!
//! # Linetypes
//! `TableOperation::LinetypeCreate` is available, so dashed/dash-dot/dotted
//! primitives use the drawing linetypes `SPRI_DASHED`, `SPRI_DASHDOT` and
//! `SPRI_DOTTED`.

use ocs_plugin_api::host::acadrust::entities::{
    Arc, BoundaryEdge, BoundaryPath, Circle, Face3D, Hatch, HatchPattern, HatchPatternType,
    HatchStyleType, Line, LwPolyline, PolylineEdge, Text, TextHorizontalAlignment,
    TextVerticalAlignment,
};
use ocs_plugin_api::host::acadrust::types::{Color, Vector2, Vector3};
use ocs_plugin_api::host::{
    EntityType, Handle, HostApi, LayerConfig, TableOperation, TextStyleConfig,
};
use spri_symbols::{
    body3d::{self, Orientation},
    insert_scale, symbol_for, Library, LinePattern, Primitive, PrimitiveStyle, Symbol, SymbolRole,
    TextHAlign, TextVAlign,
};

/// Sprinkler symbol block (Sprinkler-Symbol), older drawings.
pub const BLOCK_SPRINKLER: &str = "SPRI_SPRINKLER";
/// Water supply symbol block (Versorgung / Einspeisung), older drawings.
pub const BLOCK_SUPPLY: &str = "SPRI_SUPPLY";
/// Valve symbol block (Ventil / Armatur), older drawings.
pub const BLOCK_VALVE: &str = "SPRI_VALVE";
/// Text style for hydraulic labels (Beschriftung).
pub const TEXT_STYLE: &str = "SPRI-LABELS";

/// Layer of the flat sprinkler plan symbol (Draufsicht).
pub const SPRINKLER_PLAN_LAYER: &str = "SPRI-SPRINKLER-PLAN";
/// Layer of the 3-D sprinkler head body (isometric view / Isometrie).
pub const SPRINKLER_3D_LAYER: &str = "SPRI-SPRINKLER-3D";
/// Layer of the flat valve plan symbol (Draufsicht).
pub const VALVE_PLAN_LAYER: &str = "SPRI-VALVE-PLAN";
/// Layer of the 3-D valve body (isometric view / Isometrie).
pub const VALVE_3D_LAYER: &str = "SPRI-VALVE-3D";
/// Layer of the flat pump plan symbol (Draufsicht).
pub const PUMP_PLAN_LAYER: &str = "SPRI-PUMP-PLAN";
/// Layer of the 3-D pump body (isometric view / Isometrie).
pub const PUMP_3D_LAYER: &str = "SPRI-PUMP-3D";
/// Layer of the flat hydrant plan symbol (Draufsicht).
pub const HYDRANT_PLAN_LAYER: &str = "SPRI-HYDRANT-PLAN";
/// Layer of the 3-D hydrant body (isometric view / Isometrie).
pub const HYDRANT_3D_LAYER: &str = "SPRI-HYDRANT-3D";
/// Layer of the automatic fitting 3-D bodies (Formstücke).
pub const FITTING_3D_LAYER: &str = "SPRI-FITTING-3D";

/// Dashed outline linetype (`gestrichelt`).
pub const LINETYPE_DASHED: &str = "SPRI_DASHED";
/// Dash-dot outline linetype (`Strichpunkt`).
pub const LINETYPE_DASHDOT: &str = "SPRI_DASHDOT";
/// Dotted outline linetype (`gepunktet`).
pub const LINETYPE_DOTTED: &str = "SPRI_DOTTED";

/// Roles the plugin actually places, in bootstrap order.
pub const PLUGIN_ROLES: [SymbolRole; 11] = [
    SymbolRole::SprinklerUpright,
    SymbolRole::SprinklerPendent,
    SymbolRole::SprinklerSidewall,
    SymbolRole::Supply,
    SymbolRole::WetAlarmValve,
    SymbolRole::DryAlarmValve,
    SymbolRole::DelugeValve,
    SymbolRole::CheckValve,
    // Gate and butterfly valves are placed by `SPRI_VALVE`; their blocks were missing, so
    // those inserts drew nothing.
    SymbolRole::GateValve,
    SymbolRole::ButterflyValve,
    SymbolRole::Pump,
];

/// One layer of the drawing setup.
#[derive(Debug, Clone, Copy)]
pub struct LayerSpec {
    /// Layer name.
    pub name: &'static str,
    /// AutoCAD Color Index (1..=255); chosen to read well on dark and light
    /// backgrounds.
    pub aci: u8,
    /// Catalog key of the layer description. The text is looked up in the
    /// language active when the layer is created (once per drawing, see
    /// [`bootstrap`]); it is stored in the drawing and not translated later.
    pub description_key: &'static str,
}

/// The core layer scheme (role letters `R F V H Z` follow
/// the `RohrTyp` letter table `0 R F V H Z S`).
///
/// The two sprinkler view layers are in [`SPRINKLER_VIEW_LAYERS`] but are
/// created by the same [`bootstrap`] run.
pub const LAYERS: &[LayerSpec] = &[
    LayerSpec {
        name: "SPRI-COVERAGE",
        aci: 8,
        description_key: "setup.layer.coverage",
    },
    LayerSpec {
        name: "SPRI-PIPE-R",
        aci: 3,
        description_key: "setup.layer.pipe_r",
    },
    LayerSpec {
        name: "SPRI-PIPE-V",
        aci: 4,
        description_key: "setup.layer.pipe_v",
    },
    LayerSpec {
        name: "SPRI-PIPE-H",
        aci: 5,
        description_key: "setup.layer.pipe_h",
    },
    LayerSpec {
        name: "SPRI-PIPE-F",
        aci: 6,
        description_key: "setup.layer.pipe_f",
    },
    LayerSpec {
        name: "SPRI-PIPE-Z",
        aci: 1,
        description_key: "setup.layer.pipe_z",
    },
    LayerSpec {
        name: "SPRI-SPRINKLER",
        aci: 2,
        description_key: "setup.layer.sprinkler",
    },
    LayerSpec {
        name: "SPRI-SUPPLY",
        aci: 5,
        description_key: "setup.layer.supply",
    },
    LayerSpec {
        name: "SPRI-VALVE",
        aci: 6,
        description_key: "setup.layer.valve",
    },
    LayerSpec {
        name: "SPRI-AREA",
        aci: 8,
        description_key: "setup.layer.area",
    },
    LayerSpec {
        name: "SPRI-RESULT",
        aci: 7,
        description_key: "setup.layer.result",
    },
    LayerSpec {
        name: FITTING_3D_LAYER,
        aci: 7,
        description_key: "setup.layer.fitting_3d",
    },
];

/// View-split sprinkler layers, created in addition to [`LAYERS`].
///
/// Each sprinkler block carries both its flat plan symbol and its 3-D head.
/// Freeze [`SPRINKLER_3D_LAYER`] for plan sheets and
/// [`SPRINKLER_PLAN_LAYER`] for isometric views. Colours match
/// `SPRI-SPRINKLER`.
pub const SPRINKLER_VIEW_LAYERS: &[LayerSpec] = &[
    LayerSpec {
        name: SPRINKLER_PLAN_LAYER,
        aci: 2,
        description_key: "setup.layer.sprinkler_plan",
    },
    LayerSpec {
        name: SPRINKLER_3D_LAYER,
        aci: 2,
        description_key: "setup.layer.sprinkler_3d",
    },
];

/// View-split layers for the other 3-D symbols, created in addition to
/// [`LAYERS`] and [`SPRINKLER_VIEW_LAYERS`].
///
/// Valves, pumps and hydrants use the same plan/3-D split as sprinklers:
/// freeze the `*-3D` layer for plan sheets and the `*-PLAN` layer for
/// isometric views. Colours match their plan-symbol layers.
pub const SYMBOL_VIEW_LAYERS: &[LayerSpec] = &[
    LayerSpec {
        name: VALVE_PLAN_LAYER,
        aci: 6,
        description_key: "setup.layer.valve_plan",
    },
    LayerSpec {
        name: VALVE_3D_LAYER,
        aci: 6,
        description_key: "setup.layer.valve_3d",
    },
    LayerSpec {
        name: PUMP_PLAN_LAYER,
        aci: 6,
        description_key: "setup.layer.pump_plan",
    },
    LayerSpec {
        name: PUMP_3D_LAYER,
        aci: 6,
        description_key: "setup.layer.pump_3d",
    },
    LayerSpec {
        name: HYDRANT_PLAN_LAYER,
        aci: 6,
        description_key: "setup.layer.hydrant_plan",
    },
    LayerSpec {
        name: HYDRANT_3D_LAYER,
        aci: 6,
        description_key: "setup.layer.hydrant_3d",
    },
];

/// Layers frozen for a plan view (the 3-D bodies).
pub const VIEW_3D_LAYERS: &[&str] = &[
    SPRINKLER_3D_LAYER,
    VALVE_3D_LAYER,
    PUMP_3D_LAYER,
    HYDRANT_3D_LAYER,
    FITTING_3D_LAYER,
];

/// The 3-D symbol bodies without the fittings (the fittings have their own switch, because they
/// cover the pipe ends).
pub const SYMBOL_3D_LAYERS: &[&str] = &[
    SPRINKLER_3D_LAYER,
    VALVE_3D_LAYER,
    PUMP_3D_LAYER,
    HYDRANT_3D_LAYER,
];

/// Layers frozen for an isometric view (the flat plan symbols).
pub const VIEW_PLAN_LAYERS: &[&str] = &[
    SPRINKLER_PLAN_LAYER,
    VALVE_PLAN_LAYER,
    PUMP_PLAN_LAYER,
    HYDRANT_PLAN_LAYER,
];

/// A simple linetype the symbol outlines may use.
struct LinetypeSpec {
    name: &'static str,
    /// Catalog key of the description (language at creation time).
    description_key: &'static str,
    /// Signed dash lengths in drawing units (positive dash, negative gap,
    /// zero dot).
    pattern: &'static [f64],
}

const LINETYPES: &[LinetypeSpec] = &[
    LinetypeSpec {
        name: LINETYPE_DASHED,
        description_key: "setup.linetype.dashed",
        pattern: &[0.4, -0.2],
    },
    LinetypeSpec {
        name: LINETYPE_DASHDOT,
        description_key: "setup.linetype.dashdot",
        pattern: &[0.4, -0.2, 0.0, -0.2],
    },
    LinetypeSpec {
        name: LINETYPE_DOTTED,
        description_key: "setup.linetype.dotted",
        pattern: &[0.0, -0.2],
    },
];

/// What a [`bootstrap`] run created.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BootstrapReport {
    /// Layer names created by this run.
    pub created_layers: Vec<String>,
    /// Text style names created by this run.
    pub created_text_styles: Vec<String>,
    /// Linetype names created by this run.
    pub created_linetypes: Vec<String>,
    /// Block names created by this run.
    pub created_blocks: Vec<String>,
    /// Block names rebuilt in place by [`refresh_symbol_blocks`].
    pub refreshed_blocks: Vec<String>,
    /// Number of objects that already existed and were left untouched.
    pub already_present: usize,
}

impl BootstrapReport {
    /// True when the drawing was already fully set up.
    pub fn is_noop(&self) -> bool {
        self.created_layers.is_empty()
            && self.created_text_styles.is_empty()
            && self.created_linetypes.is_empty()
            && self.created_blocks.is_empty()
            && self.refreshed_blocks.is_empty()
    }
}

/// Errors raised while preparing the drawing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SetupError {
    /// A host table operation was refused.
    #[error("could not create {what}: {message}")]
    Table {
        /// Object being created (layer, style or block name).
        what: String,
        /// Host error text.
        message: String,
    },
    /// Adding geometry for a block symbol failed.
    #[error("could not add symbol geometry for block {block}")]
    SymbolGeometry {
        /// Block name.
        block: String,
    },
    /// Replacing a block's contents failed.
    #[error("could not replace the contents of block {block}")]
    RefreshedBlock {
        /// Block name.
        block: String,
    },
}

/// Block name of `role` for `library`, e.g. `SPRI_SYM_VDS_SPRINKLER_PENDENT`.
///
/// The name is keyed by the project's preferred library. If that library has no
/// symbol for the role, the block content comes from the fallback library but
/// keeps the preferred library's block name, so placement stays deterministic.
pub fn block_name(library: Library, role: SymbolRole) -> String {
    format!("SPRI_SYM_{}_{}", library.tag(), role.name())
}

/// Current block name for an older library-tag block name.
///
/// The library key spelling `SPRI_SYM_STANDARD_WET_ALARM_VALVE` maps to
/// `SPRI_SYM_VDS_WET_ALARM_VALVE`. Per-DN body suffixes (`_DN…_V_B…`) are kept,
/// so the whole block family resolves. Returns `None` when the name is already
/// current or is not one of our symbol blocks.
pub fn canonical_block_name(name: &str) -> Option<String> {
    let upper = name.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix("SPRI_SYM_STANDARD_") {
        return Some(format!("SPRI_SYM_VDS_{rest}"));
    }
    None
}

/// Layer that receives `role`'s plan-symbol geometry.
///
/// Sprinkler roles put their flat plan symbol on [`SPRINKLER_PLAN_LAYER`]; the
/// block still carries the 3-D body on [`SPRINKLER_3D_LAYER`] and inserts stay
/// on `SPRI-SPRINKLER`.
pub fn layer_for_role(role: SymbolRole) -> &'static str {
    match role {
        SymbolRole::SprinklerUpright
        | SymbolRole::SprinklerPendent
        | SymbolRole::SprinklerSidewall => SPRINKLER_PLAN_LAYER,
        // On the valve plan layer, so the 2-D/3-D switch hides it with the other plan symbols.
        SymbolRole::Supply => VALVE_PLAN_LAYER,
        SymbolRole::Pump => PUMP_PLAN_LAYER,
        SymbolRole::Riser => "SPRI-PIPE-F",
        SymbolRole::WetAlarmValve
        | SymbolRole::DryAlarmValve
        | SymbolRole::DelugeValve
        | SymbolRole::CheckValve
        | SymbolRole::GateValve
        | SymbolRole::ButterflyValve
        | SymbolRole::Strainer
        | SymbolRole::PressureReducingValve
        | SymbolRole::FireDepartmentConnection => VALVE_PLAN_LAYER,
    }
}

/// 3-D orientation of a sprinkler role; `None` for non-sprinkler roles.
pub fn sprinkler_orientation(role: SymbolRole) -> Option<Orientation> {
    match role {
        SymbolRole::SprinklerUpright => Some(Orientation::Upright),
        SymbolRole::SprinklerPendent => Some(Orientation::Pendent),
        SymbolRole::SprinklerSidewall => Some(Orientation::Sidewall),
        _ => None,
    }
}

/// Create the Sprinkler layer scheme, the label text style, the symbol
/// linetypes and the symbol blocks, skipping everything that already exists.
///
/// Layer, linetype and block descriptions come from the message catalog in
/// the language active **when they are created**. They are created once per
/// drawing and stored in it, so a later language change does not rewrite them
/// (drawings stay language neutral; layer, linetype and block *names* never
/// change).
///
/// # Errors
/// [`SetupError`] when the host refuses a table operation or fails to add the
/// symbol geometry.
/// Names already in the drawing's tables, read **once** before setup creates anything.
///
/// Out of process every table write makes the host drop the plugin's document copy, so a
/// `host.document()` check before each create re-transferred the whole drawing per layer and
/// block — minutes on a large real drawing. Setup reads the tables once and tracks its own
/// additions here.
struct ExistingNames {
    layers: std::collections::HashSet<String>,
    text_styles: std::collections::HashSet<String>,
    line_types: std::collections::HashSet<String>,
    blocks: std::collections::HashSet<String>,
}

impl ExistingNames {
    fn read(host: &dyn HostApi) -> Self {
        let document = host.document();
        let key = |name: &str| name.to_ascii_uppercase();
        Self {
            layers: document
                .layers
                .iter()
                .map(|layer| key(&layer.name))
                .collect(),
            text_styles: document
                .text_styles
                .iter()
                .map(|style| key(&style.name))
                .collect(),
            line_types: document
                .line_types
                .iter()
                .map(|line_type| key(&line_type.name))
                .collect(),
            blocks: document
                .block_records
                .iter()
                .map(|record| key(&record.name))
                .collect(),
        }
    }

    /// `true` when `name` already exists; otherwise records it as created now.
    fn has_or_add(set: &mut std::collections::HashSet<String>, name: &str) -> bool {
        !set.insert(name.to_ascii_uppercase())
    }
}

/// Lineweights of the pipe layers (1/100 mm): mains are drawn heavier than branch lines.
/// Pipes draw ByLayer, so the layer decides; turn on lineweight display
/// (LWDISPLAY) to see it on screen.
pub const PIPE_LINEWEIGHTS: [(&str, i16); 5] = [
    ("SPRI-PIPE-R", 25),
    ("SPRI-PIPE-F", 35),
    ("SPRI-PIPE-V", 50),
    ("SPRI-PIPE-H", 70),
    ("SPRI-PIPE-Z", 70),
];

fn pipe_lineweight(layer: &str) -> Option<ocs_plugin_api::host::acadrust::types::LineWeight> {
    PIPE_LINEWEIGHTS
        .iter()
        .find(|(name, _)| *name == layer)
        .map(|(_, weight)| ocs_plugin_api::host::acadrust::types::LineWeight::Value(*weight))
}

/// Give existing pipe layers that still carry the default lineweight the pipe weights
/// (drawings set up before the weights existed). A weight the user chose stays.
fn upgrade_pipe_lineweights(host: &mut dyn HostApi) {
    use ocs_plugin_api::host::acadrust::types::LineWeight;
    let pending: Vec<(&str, LineWeight)> = PIPE_LINEWEIGHTS
        .iter()
        .filter_map(|(name, weight)| {
            let layer = host.document().layers.get(name)?;
            matches!(
                layer.line_weight,
                LineWeight::Default | LineWeight::ByLayer | LineWeight::ByBlock
            )
            .then_some((*name, LineWeight::Value(*weight)))
        })
        .collect();
    for (name, weight) in pending {
        let _ = host.table_operation(TableOperation::LayerModify {
            config: LayerConfig {
                name: name.to_string(),
                lineweight: Some(weight),
                ..LayerConfig::default()
            },
        });
    }
}

pub fn bootstrap(host: &mut dyn HostApi) -> Result<BootstrapReport, SetupError> {
    let mut report = BootstrapReport::default();
    let mut existing = ExistingNames::read(host);

    for layer in LAYERS
        .iter()
        .chain(SPRINKLER_VIEW_LAYERS)
        .chain(SYMBOL_VIEW_LAYERS)
    {
        if ExistingNames::has_or_add(&mut existing.layers, layer.name) {
            report.already_present += 1;
            continue;
        }
        // A new drawing shows the 2-D symbols only: the 3-D bodies and fittings start frozen
        // (switch with `SPRI_SYMBOLS_3D` / `SPRI_FITTINGS3D`).
        let config = LayerConfig {
            name: layer.name.to_string(),
            color: Some(Color::Index(layer.aci)),
            linetype: Some("Continuous".to_string()),
            description: Some(crate::i18n::t(layer.description_key).to_string()),
            frozen: VIEW_3D_LAYERS.contains(&layer.name).then_some(true),
            lineweight: pipe_lineweight(layer.name),
            ..LayerConfig::default()
        };
        host.table_operation(TableOperation::LayerCreate { config })
            .map_err(|message| SetupError::Table {
                what: format!("layer {}", layer.name),
                message,
            })?;
        report.created_layers.push(layer.name.to_string());
    }

    upgrade_pipe_lineweights(host);

    if ExistingNames::has_or_add(&mut existing.text_styles, TEXT_STYLE) {
        report.already_present += 1;
    } else {
        let config = TextStyleConfig {
            name: TEXT_STYLE.to_string(),
            height: Some(0.0),
            width_factor: Some(1.0),
            font_file: Some("txt".to_string()),
            ..TextStyleConfig::default()
        };
        host.table_operation(TableOperation::TextStyleCreate { config })
            .map_err(|message| SetupError::Table {
                what: format!("text style {TEXT_STYLE}"),
                message,
            })?;
        report.created_text_styles.push(TEXT_STYLE.to_string());
    }

    for linetype in LINETYPES {
        if ExistingNames::has_or_add(&mut existing.line_types, linetype.name) {
            report.already_present += 1;
            continue;
        }
        host.table_operation(TableOperation::LinetypeCreate {
            name: linetype.name.to_string(),
            description: crate::i18n::t(linetype.description_key).to_string(),
            pattern: linetype.pattern.to_vec(),
        })
        .map_err(|message| SetupError::Table {
            what: format!("linetype {}", linetype.name),
            message,
        })?;
        report.created_linetypes.push(linetype.name.to_string());
    }

    // Older blocks: kept for drawings and fixtures that already contain
    // inserts of them. Inserts are found by XDATA, not by name.
    for (name, entities) in [
        (BLOCK_SPRINKLER, sprinkler_symbol()),
        (BLOCK_SUPPLY, supply_symbol()),
        (BLOCK_VALVE, valve_symbol()),
    ] {
        if ExistingNames::has_or_add(&mut existing.blocks, name) {
            report.already_present += 1;
            continue;
        }
        create_block(
            host,
            name,
            entities,
            [0.0, 0.0, 0.0],
            crate::i18n::t("setup.block.legacy"),
        )?;
        report.created_blocks.push(name.to_string());
    }

    // Real symbol blocks: one per role the plugin places, for both libraries.
    for library in Library::ALL {
        for role in PLUGIN_ROLES {
            let name = block_name(library, role);
            if ExistingNames::has_or_add(&mut existing.blocks, &name) {
                report.already_present += 1;
                continue;
            }
            let symbol = symbol_for(role, library);
            let entities = block_entities(library, role, symbol);
            let base_point = [symbol.attach[0], symbol.attach[1], 0.0];
            // Tag the new block with the signature `refresh_symbol_blocks` compares, so the
            // next setup does not rebuild it.
            let signature =
                geometry_signature(&block_entities_local(library, role, symbol, base_point));
            let description = tagged_description(
                &format!("{} ({})", symbol.description, role.name()),
                &signature,
            );
            create_block(host, &name, entities, base_point, &description)?;
            report.created_blocks.push(name);
        }
    }

    // The hydrant block is owned by `features::hydrant` (it builds it on
    // demand for old drawings), but setup creates it too so new drawings get
    // the plan/3-D split and the 3-D body without placing a hydrant first.
    if ExistingNames::has_or_add(
        &mut existing.blocks,
        crate::features::hydrant::HYDRANT_BLOCK,
    ) {
        report.already_present += 1;
    } else {
        create_hydrant_block(host, &mut report)?;
    }

    Ok(report)
}

/// Create the NFPA hydrant block if the drawing lacks it.
fn create_hydrant_block(
    host: &mut dyn HostApi,
    report: &mut BootstrapReport,
) -> Result<(), SetupError> {
    let name = crate::features::hydrant::HYDRANT_BLOCK;
    if host.document().block_records.contains(name) {
        report.already_present += 1;
        return Ok(());
    }
    let Some(symbol) =
        spri_symbols::get(Library::Nfpa, crate::features::hydrant::NFPA_HYDRANT_SYMBOL)
    else {
        // The embedded NFPA library always has the hydrant symbol; a damaged
        // build must not stop the rest of the setup.
        return Ok(());
    };
    let entities = hydrant_block_entities(symbol);
    let base_point = [symbol.attach[0], symbol.attach[1], 0.0];
    let signature = geometry_signature(&hydrant_block_entities_local(symbol, base_point));
    create_block(
        host,
        name,
        entities,
        base_point,
        &tagged_description(&format!("{} (Hydrant)", symbol.description), &signature),
    )?;
    report.created_blocks.push(name.to_string());
    Ok(())
}

/// All CAD entities that make up `role`'s block for `library`, in symbol
/// space: the plan symbol on the plan layer plus the 3-D body on the 3-D
/// layer (sprinklers, valves and pumps).
fn block_entities(library: Library, role: SymbolRole, symbol: &Symbol) -> Vec<EntityType> {
    let mut entities = symbol_entities(symbol, layer_for_role(role));
    colour_by_block(role, &mut entities);
    if let Some((mesh, layer)) = body_mesh_for_role(role) {
        entities.extend(mesh_entities(
            mesh,
            layer,
            [symbol.attach[0], symbol.attach[1], 0.0],
            insert_scale(library),
        ));
    }
    entities
}

/// Block-local entities for refreshing an existing definition.
///
/// `BlockCreate` shifts new members by `-base_point`, but
/// `TableOperation::BlockEntityAdd` does not, so a refresh has to build the
/// geometry in block-local coordinates itself.
fn block_entities_local(
    library: Library,
    role: SymbolRole,
    symbol: &Symbol,
    base_point: [f64; 3],
) -> Vec<EntityType> {
    let mut entities = symbol_entities_translated(
        symbol,
        layer_for_role(role),
        [-base_point[0], -base_point[1]],
    );
    colour_by_block(role, &mut entities);
    if let Some((mesh, layer)) = body_mesh_for_role(role) {
        entities.extend(mesh_entities(
            mesh,
            layer,
            [
                symbol.attach[0] - base_point[0],
                symbol.attach[1] - base_point[1],
                -base_point[2],
            ],
            insert_scale(library),
        ));
    }
    entities
}

/// Sprinkler symbol outlines take the colour of their insert (ByBlock): an insert left ByLayer
/// looks exactly as before (its layer colour), and the design-area display colours the current
/// area's sprinklers through the insert (`features::design_area::show`). Other roles keep their
/// layer colours.
fn colour_by_block(role: SymbolRole, entities: &mut [EntityType]) {
    if sprinkler_orientation(role).is_none() {
        return;
    }
    for entity in entities {
        entity.common_mut().color = Color::ByBlock;
    }
}

/// The 3-D body of a role and the layer it belongs on; `None` for roles that
/// have no 3-D body yet.
fn body_mesh_for_role(role: SymbolRole) -> Option<(body3d::Mesh, &'static str)> {
    if let Some(orientation) = sprinkler_orientation(role) {
        return Some((body3d::head_mesh(orientation), SPRINKLER_3D_LAYER));
    }
    // A block without a pipe size carries the nominal-size body; placement on a pipe uses the
    // per-DN block ([`ensure_body_block`]).
    let kind = inline_kind(role)?;
    Some((
        spri_symbols::bodies::inline_body(kind, body3d::NOMINAL_DN_MM),
        body_layer(role),
    ))
}

/// The real-size body kind of an in-line role; `None` for roles without one.
pub fn inline_kind(role: SymbolRole) -> Option<spri_symbols::bodies::InlineKind> {
    use spri_symbols::bodies::InlineKind;
    Some(match role {
        SymbolRole::GateValve => InlineKind::Gate,
        SymbolRole::ButterflyValve => InlineKind::Butterfly,
        SymbolRole::CheckValve => InlineKind::Check,
        SymbolRole::WetAlarmValve => InlineKind::WetAlarm,
        SymbolRole::DryAlarmValve => InlineKind::DryAlarm,
        SymbolRole::DelugeValve => InlineKind::Deluge,
        SymbolRole::Pump => InlineKind::Pump,
        SymbolRole::Supply => InlineKind::Supply,
        _ => return None,
    })
}

/// Layer of a role's 3-D body.
fn body_layer(role: SymbolRole) -> &'static str {
    match role {
        SymbolRole::Pump => PUMP_3D_LAYER,
        _ => VALVE_3D_LAYER,
    }
}

/// Generation of the body geometry; part of the block name, so a drawing made with older
/// bodies is upgraded by [`upgrade_body_blocks`] instead of reusing the stale block.
pub const BODY_VERSION: u32 = 2;

/// Name of the per-DN body block of `role`: `<role block>_DN<dn>[_V]_B<version>` (`_V` on a
/// vertical pipe).
pub fn body_block_name(library: Library, role: SymbolRole, dn: i32, vertical: bool) -> String {
    format!(
        "{}_DN{dn}{}_B{BODY_VERSION}",
        block_name(library, role),
        if vertical { "_V" } else { "" }
    )
}

/// `(base block, dn, vertical, version)` of a per-DN body block name; version 1 had no `_B`.
pub fn parse_body_block(name: &str) -> Option<(String, i32, bool, u32)> {
    let (rest, version) = match name.rsplit_once("_B") {
        Some((rest, version))
            if version.chars().all(|c| c.is_ascii_digit()) && !version.is_empty() =>
        {
            (rest, version.parse().ok()?)
        }
        _ => (name, 1),
    };
    let (rest, vertical) = match rest.strip_suffix("_V") {
        Some(rest) => (rest, true),
        None => (rest, false),
    };
    let (base, dn) = rest.rsplit_once("_DN")?;
    Some((base.to_string(), dn.parse().ok()?, vertical, version))
}

/// Point every insert of an older-generation body block at the current one (created on
/// demand). Returns the number of inserts upgraded.
pub fn upgrade_body_blocks(host: &mut dyn HostApi) -> usize {
    let old: Vec<(Handle, String, i32, bool)> = host
        .document()
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Insert(insert) => {
                let (base, dn, vertical, version) = parse_body_block(&insert.block_name)?;
                // A drawing may still spell the retired library tag; resolve it to the
                // current block family before matching the role.
                let base = canonical_block_name(&base).unwrap_or(base);
                (version < BODY_VERSION).then_some((insert.common.handle, base, dn, vertical))
            }
            _ => None,
        })
        .collect();
    let mut upgraded = 0usize;
    for (handle, base, dn, vertical) in old {
        let Some((library, role)) = Library::ALL.into_iter().find_map(|library| {
            PLUGIN_ROLES
                .into_iter()
                .find(|role| block_name(library, *role) == base)
                .map(|role| (library, role))
        }) else {
            continue;
        };
        let Ok(name) = ensure_body_block(host, library, role, dn, vertical) else {
            continue;
        };
        if let Some(EntityType::Insert(mut insert)) = host.document().get_entity(handle).cloned() {
            insert.block_name = name;
            if host.update_entity(EntityType::Insert(insert)) {
                upgraded += 1;
            }
        }
    }
    upgraded
}

/// Create (once) the block of `role` whose 3-D body is real size for `dn` and stands along
/// `z` when `vertical`; the plan symbol is the role's usual one. Returns the block name.
///
/// # Errors
/// [`SetupError`] when the host refuses the block.
pub fn ensure_body_block(
    host: &mut dyn HostApi,
    library: Library,
    role: SymbolRole,
    dn: i32,
    vertical: bool,
) -> Result<String, SetupError> {
    let Some(kind) = inline_kind(role) else {
        return Ok(block_name(library, role));
    };
    let name = body_block_name(library, role, dn, vertical);
    if host.document().block_records.contains(&name) {
        return Ok(name);
    }
    let symbol = symbol_for(role, library);
    let mut entities = symbol_entities(symbol, layer_for_role(role));
    colour_by_block(role, &mut entities);
    let mut mesh = spri_symbols::bodies::inline_body(kind, f64::from(dn));
    if vertical {
        mesh = spri_symbols::bodies::vertical(mesh);
    }
    entities.extend(mesh_entities(
        mesh,
        body_layer(role),
        [symbol.attach[0], symbol.attach[1], 0.0],
        insert_scale(library),
    ));
    let base_point = [symbol.attach[0], symbol.attach[1], 0.0];
    let description = format!(
        "{} ({}, DN {dn}{})",
        symbol.description,
        role.name(),
        if vertical { ", vertical" } else { "" }
    );
    create_block(host, &name, entities, base_point, &description)?;
    Ok(name)
}

/// All CAD entities of the hydrant block in symbol space.
fn hydrant_block_entities(symbol: &Symbol) -> Vec<EntityType> {
    let library = Library::Nfpa;
    let mut entities = symbol_entities(symbol, HYDRANT_PLAN_LAYER);
    entities.extend(mesh_entities(
        body3d::hydrant_mesh(body3d::NOMINAL_DN_MM),
        HYDRANT_3D_LAYER,
        [symbol.attach[0], symbol.attach[1], 0.0],
        insert_scale(library),
    ));
    entities
}

/// Block-local entities of the hydrant block for an in-place refresh.
fn hydrant_block_entities_local(symbol: &Symbol, base_point: [f64; 3]) -> Vec<EntityType> {
    let mut entities =
        symbol_entities_translated(symbol, HYDRANT_PLAN_LAYER, [-base_point[0], -base_point[1]]);
    entities.extend(mesh_entities(
        body3d::hydrant_mesh(body3d::NOMINAL_DN_MM),
        HYDRANT_3D_LAYER,
        [
            symbol.attach[0] - base_point[0],
            symbol.attach[1] - base_point[1],
            -base_point[2],
        ],
        insert_scale(Library::Nfpa),
    ));
    entities
}

/// `Face3D` triangles of `mesh` in block units, on `layer`.
///
/// The body is built at real size in metres, divided by the insert scale and
/// moved by `offset` (block units) so its insertion point lands on the block
/// insertion point.
pub(crate) fn mesh_entities(
    mesh: body3d::Mesh,
    layer: &str,
    offset: [f64; 3],
    scale: f64,
) -> Vec<EntityType> {
    let mesh = mesh.scaled(1.0 / scale).translated(offset);
    mesh.triangles
        .iter()
        .map(|triangle| {
            let corner = |index: usize| {
                let vertex = mesh.vertices[triangle[index]];
                Vector3::new(vertex[0], vertex[1], vertex[2])
            };
            let mut face = Face3D::triangle(corner(0), corner(1), corner(2));
            face.common.layer = layer.to_string();
            EntityType::Face3D(face)
        })
        .collect()
}

/// Rebuild every `SPRI_SYM_<LIB>_<ROLE>` block definition in place.
///
/// This upgrades drawings created before the plan/3-D layer split. The host API
/// cannot redefine a referenced block with a single call (`BlockCreate` refuses
/// an existing name and `BlockDelete` refuses a referenced block), but block
/// members can be deleted with the ordinary entity operation and re-added with
/// `TableOperation::BlockEntityAdd`, which keeps the block record, its handle
/// and every existing `INSERT` intact.
///
/// Missing layers, styles and blocks are created first with [`bootstrap`].
///
/// # Errors
/// [`SetupError`] when a table operation fails or a block member cannot be
/// removed.
pub fn refresh_symbol_blocks(host: &mut dyn HostApi) -> Result<BootstrapReport, SetupError> {
    let mut report = bootstrap(host)?;
    for library in Library::ALL {
        for role in PLUGIN_ROLES {
            let name = block_name(library, role);
            refresh_block(host, library, role, &name)?;
            report.refreshed_blocks.push(name);
        }
    }
    if let Some(symbol) =
        spri_symbols::get(Library::Nfpa, crate::features::hydrant::NFPA_HYDRANT_SYMBOL)
    {
        let name = crate::features::hydrant::HYDRANT_BLOCK;
        if host.document().block_records.contains(name) {
            refresh_hydrant_block(host, symbol, name)?;
            report.refreshed_blocks.push(name.to_string());
        }
    }
    Ok(report)
}

/// Replace one existing block's members with freshly built symbol geometry.
fn refresh_block(
    host: &mut dyn HostApi,
    library: Library,
    role: SymbolRole,
    name: &str,
) -> Result<(), SetupError> {
    let (members, base_point, description) = host
        .document()
        .block_records
        .get(name)
        .map(|record| {
            (
                record.entity_handles.clone(),
                record.base_point,
                record.description.clone(),
            )
        })
        .ok_or_else(|| SetupError::RefreshedBlock {
            block: name.to_string(),
        })?;
    let symbol = symbol_for(role, library);
    let entities = block_entities_local(
        library,
        role,
        symbol,
        [base_point.x, base_point.y, base_point.z],
    );
    refresh_if_changed(host, name, &members, entities, &description)
}

/// Marker in a symbol block's description: the signature of the geometry it was built from.
const SIGNATURE_TAG: &str = " [spri:";

/// Signature of a block's freshly built member geometry.
fn geometry_signature(entities: &[EntityType]) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for entity in entities {
        format!("{entity:?}").hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

/// `description` with its signature tag set to `signature`.
fn tagged_description(description: &str, signature: &str) -> String {
    let base = description
        .find(SIGNATURE_TAG)
        .map_or(description, |at| &description[..at]);
    format!("{base}{SIGNATURE_TAG}{signature}]")
}

/// Replace a block's members only when the symbol geometry changed since the block was last
/// built (its description carries the signature). Setup ran the full replacement every time:
/// thousands of host calls per run, minutes on a large drawing.
fn refresh_if_changed(
    host: &mut dyn HostApi,
    name: &str,
    members: &[Handle],
    entities: Vec<EntityType>,
    description: &str,
) -> Result<(), SetupError> {
    let signature = geometry_signature(&entities);
    let tagged = tagged_description(description, &signature);
    // Same geometry signature and the same member count: nothing to rebuild (a member added
    // or erased by hand changes the count and triggers the rebuild).
    if tagged == description && members.len() == entities.len() {
        return Ok(());
    }
    replace_block_members(host, name, members, entities)?;
    host.table_operation(TableOperation::BlockModify {
        name: name.to_string(),
        description: Some(tagged),
        explodable: None,
        scale_uniformly: None,
    })
    .map_err(|message| SetupError::Table {
        what: format!("block {name}"),
        message,
    })?;
    Ok(())
}

/// Replace the hydrant block's members in place.
fn refresh_hydrant_block(
    host: &mut dyn HostApi,
    symbol: &Symbol,
    name: &str,
) -> Result<(), SetupError> {
    let (members, base_point, description) = host
        .document()
        .block_records
        .get(name)
        .map(|record| {
            (
                record.entity_handles.clone(),
                record.base_point,
                record.description.clone(),
            )
        })
        .ok_or_else(|| SetupError::RefreshedBlock {
            block: name.to_string(),
        })?;
    let entities = hydrant_block_entities_local(symbol, [base_point.x, base_point.y, base_point.z]);
    refresh_if_changed(host, name, &members, entities, &description)
}

/// Remove `members` and add `entities` to the block `name`.
fn replace_block_members(
    host: &mut dyn HostApi,
    name: &str,
    members: &[Handle],
    entities: Vec<EntityType>,
) -> Result<(), SetupError> {
    for &handle in members {
        if !host.remove_entity(handle) {
            return Err(SetupError::RefreshedBlock {
                block: name.to_string(),
            });
        }
    }
    for entity in entities {
        host.table_operation(TableOperation::BlockEntityAdd {
            block: name.to_string(),
            entity,
        })
        .map_err(|message| SetupError::Table {
            what: format!("block {name}"),
            message,
        })?;
    }
    Ok(())
}

/// Add the symbol entities and turn them into a block definition.
pub(crate) fn create_block(
    host: &mut dyn HostApi,
    name: &str,
    entities: Vec<EntityType>,
    base_point: [f64; 3],
    description: &str,
) -> Result<(), SetupError> {
    // One batch call: out of process every single add is a round trip to the host.
    let count = entities.len();
    let handles = host.add_entities(entities);
    if handles.len() != count || handles.iter().any(|handle| handle.is_null()) {
        return Err(SetupError::SymbolGeometry {
            block: name.to_string(),
        });
    }
    host.table_operation(TableOperation::BlockCreate {
        name: name.to_string(),
        entities: handles,
        base_point,
        erase_originals: true,
        description: Some(description.to_string()),
    })
    .map_err(|message| SetupError::Table {
        what: format!("block {name}"),
        message,
    })?;
    Ok(())
}

/// Convert one library symbol into CAD entities on `layer`.
///
/// Masks come first so they sit behind the outline in the block definition.
pub(crate) fn symbol_entities(symbol: &Symbol, layer: &str) -> Vec<EntityType> {
    symbol_entities_translated(symbol, layer, [0.0, 0.0])
}

/// Like [`symbol_entities`], with every primitive shifted by `offset` in the
/// symbol plane (used to build block-local geometry for an in-place refresh).
fn symbol_entities_translated(symbol: &Symbol, layer: &str, offset: [f64; 2]) -> Vec<EntityType> {
    let mut entities = Vec::new();
    for primitive in &symbol.primitives {
        let primitive = translate_primitive(primitive, offset);
        // Masks are NOT emitted as `Wipeout`: OCS draws a wipeout as a flat
        // XY polygon at elevation 0 (`OpenCADStudio/src/scene/entity.rs`
        // `wipeout_boundary_2d`), ignoring the INSERT's z. A sprinkler on a
        // pipe at 4 m then showed its mask disc at 0 m in isometric views.
        // The masks are cosmetic only (they hide
        // the pipe line under a symbol), so they are dropped until the host
        // places wipeouts in 3-D.
        entities.extend(outline_entities(&primitive, layer));
    }
    entities
}

/// Return `primitive` shifted by `offset` in the symbol plane.
fn translate_primitive(primitive: &Primitive, offset: [f64; 2]) -> Primitive {
    let point = |value: [f64; 2]| [value[0] + offset[0], value[1] + offset[1]];
    let points = |values: &[[f64; 2]]| values.iter().map(|value| point(*value)).collect();
    match primitive {
        Primitive::Line { start, end, style } => Primitive::Line {
            start: point(*start),
            end: point(*end),
            style: *style,
        },
        Primitive::Polyline {
            points: vertices,
            closed,
            style,
        } => Primitive::Polyline {
            points: points(vertices),
            closed: *closed,
            style: *style,
        },
        Primitive::Circle {
            center,
            radius,
            filled,
            style,
        } => Primitive::Circle {
            center: point(*center),
            radius: *radius,
            filled: *filled,
            style: *style,
        },
        Primitive::Arc {
            center,
            radius,
            start_deg,
            end_deg,
            filled,
            style,
        } => Primitive::Arc {
            center: point(*center),
            radius: *radius,
            start_deg: *start_deg,
            end_deg: *end_deg,
            filled: *filled,
            style: *style,
        },
        Primitive::Solid {
            points: vertices,
            style,
        } => Primitive::Solid {
            points: points(vertices),
            style: *style,
        },
        Primitive::Text {
            text,
            at,
            height,
            rotation_deg,
            h_align,
            v_align,
            width_factor,
            weight,
            style,
        } => Primitive::Text {
            text: text.clone(),
            at: point(*at),
            height: *height,
            rotation_deg: *rotation_deg,
            h_align: *h_align,
            v_align: *v_align,
            width_factor: *width_factor,
            weight: *weight,
            style: *style,
        },
    }
}

/// CAD entities for a primitive's visible outline or fill.
fn outline_entities(primitive: &Primitive, layer: &str) -> Vec<EntityType> {
    match primitive {
        Primitive::Line { start, end, style } => {
            let mut line = Line::from_points(
                Vector3::new(start[0], start[1], 0.0),
                Vector3::new(end[0], end[1], 0.0),
            );
            apply_common(&mut line, layer, style);
            vec![EntityType::Line(line)]
        }
        Primitive::Polyline {
            points,
            closed,
            style,
        } => {
            let mut polyline = LwPolyline::from_points(points2(points));
            polyline.is_closed = *closed;
            apply_common(&mut polyline, layer, style);
            vec![EntityType::LwPolyline(polyline)]
        }
        Primitive::Circle {
            center,
            radius,
            filled,
            style,
        } => {
            if *filled {
                hatch(polygon_circle(*center, *radius), layer, style)
            } else {
                let mut circle =
                    Circle::from_center_radius(Vector3::new(center[0], center[1], 0.0), *radius);
                apply_common(&mut circle, layer, style);
                vec![EntityType::Circle(circle)]
            }
        }
        Primitive::Arc {
            center,
            radius,
            start_deg,
            end_deg,
            filled,
            style,
        } => {
            if *filled {
                hatch(
                    polygon_arc(*center, *radius, *start_deg, *end_deg),
                    layer,
                    style,
                )
            } else {
                let mut arc = Arc::from_center_radius_angles(
                    Vector3::new(center[0], center[1], 0.0),
                    *radius,
                    start_deg.to_radians(),
                    end_deg.to_radians(),
                );
                apply_common(&mut arc, layer, style);
                vec![EntityType::Arc(arc)]
            }
        }
        Primitive::Solid { points, style } => hatch(points.clone(), layer, style),
        Primitive::Text {
            text,
            at,
            height,
            rotation_deg,
            h_align,
            v_align,
            width_factor,
            style,
            ..
        } => {
            let mut entity = Text::with_value(text.clone(), Vector3::new(at[0], at[1], 0.0));
            entity.height = *height;
            entity.rotation = rotation_deg.to_radians();
            entity.width_factor = *width_factor;
            entity.style = TEXT_STYLE.to_string();
            entity.horizontal_alignment = match h_align {
                TextHAlign::Left => TextHorizontalAlignment::Left,
                TextHAlign::Center => TextHorizontalAlignment::Center,
                TextHAlign::Right => TextHorizontalAlignment::Right,
            };
            entity.vertical_alignment = match v_align {
                TextVAlign::Baseline => TextVerticalAlignment::Baseline,
                TextVAlign::Bottom => TextVerticalAlignment::Bottom,
                TextVAlign::Middle => TextVerticalAlignment::Middle,
                TextVAlign::Top => TextVerticalAlignment::Top,
            };
            apply_common(&mut entity, layer, style);
            vec![EntityType::Text(entity)]
        }
    }
}

/// A solid hatch whose single external boundary is the closed polygon
/// `points`.
fn hatch(points: Vec<[f64; 2]>, layer: &str, style: &PrimitiveStyle) -> Vec<EntityType> {
    if points.len() < 3 {
        return Vec::new();
    }
    let mut hatch = Hatch::new();
    hatch.is_solid = true;
    hatch.pattern = HatchPattern::solid();
    hatch.pattern_type = HatchPatternType::Predefined;
    hatch.style = HatchStyleType::Normal;
    let mut path = BoundaryPath::external();
    path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(
        points2(&points),
        true,
    )));
    hatch.paths.push(path);
    apply_common(&mut hatch, layer, style);
    vec![EntityType::Hatch(Box::new(hatch))]
}

/// Apply layer and linetype to any entity with common data.
fn apply_common<T: EntityCommonFields>(entity: &mut T, layer: &str, style: &PrimitiveStyle) {
    entity.common_mut().layer = layer.to_string();
    if let Some(linetype) = linetype_name(style.line_pattern) {
        entity.common_mut().linetype = linetype.to_string();
    }
}

/// Linetype name for a dash pattern; `None` is `Continuous` (ByLayer).
fn linetype_name(pattern: LinePattern) -> Option<&'static str> {
    match pattern {
        LinePattern::Continuous => None,
        LinePattern::Dashed => Some(LINETYPE_DASHED),
        LinePattern::DashDot => Some(LINETYPE_DASHDOT),
        LinePattern::Dotted => Some(LINETYPE_DOTTED),
    }
}

/// Minimal common-field access for the entity structs used above.
trait EntityCommonFields {
    fn common_mut(&mut self) -> &mut ocs_plugin_api::host::acadrust::entities::EntityCommon;
}

macro_rules! impl_common_fields {
    ($($entity:ty),+ $(,)?) => {
        $(
            impl EntityCommonFields for $entity {
                fn common_mut(
                    &mut self,
                ) -> &mut ocs_plugin_api::host::acadrust::entities::EntityCommon {
                    &mut self.common
                }
            }
        )+
    };
}

impl_common_fields!(Line, Circle, Arc, LwPolyline, Hatch, Text);

/// Convert `[f64; 2]` points to OCS 2D vectors.
fn points2(points: &[[f64; 2]]) -> Vec<Vector2> {
    points
        .iter()
        .map(|point| Vector2::new(point[0], point[1]))
        .collect()
}

/// Counter-clockwise sweep from `start_deg` to `end_deg`, in degrees.
fn sweep_deg(start_deg: f64, end_deg: f64) -> f64 {
    let start = start_deg.rem_euclid(360.0);
    let end = end_deg.rem_euclid(360.0);
    if (end - start).abs() < 1e-9 {
        360.0
    } else {
        (end - start).rem_euclid(360.0)
    }
}

/// Closed polygon approximating a circle.
fn polygon_circle(center: [f64; 2], radius: f64) -> Vec<[f64; 2]> {
    const SEGMENTS: usize = 64;
    (0..SEGMENTS)
        .map(|index| {
            let angle = std::f64::consts::TAU * index as f64 / SEGMENTS as f64;
            [
                center[0] + radius * angle.cos(),
                center[1] + radius * angle.sin(),
            ]
        })
        .collect()
}

/// Closed polygon of a circular segment (arc + chord).
fn polygon_arc(center: [f64; 2], radius: f64, start_deg: f64, end_deg: f64) -> Vec<[f64; 2]> {
    let start = start_deg.rem_euclid(360.0);
    let span = sweep_deg(start_deg, end_deg);
    let steps = ((span / 5.0).ceil() as usize).clamp(2, 72);
    (0..=steps)
        .map(|index| {
            let angle = (start + span * index as f64 / steps as f64).to_radians();
            [
                center[0] + radius * angle.cos(),
                center[1] + radius * angle.sin(),
            ]
        })
        .collect()
}

/// A line on `layer` between two symbol-space points.
fn line(layer: &str, start: [f64; 2], end: [f64; 2]) -> EntityType {
    let mut line = Line::from_points(
        Vector3::new(start[0], start[1], 0.0),
        Vector3::new(end[0], end[1], 0.0),
    );
    line.common.layer = layer.to_string();
    EntityType::Line(line)
}

/// A circle on `layer` in symbol space.
fn circle(layer: &str, center: [f64; 2], radius: f64) -> EntityType {
    let mut circle = Circle::from_center_radius(Vector3::new(center[0], center[1], 0.0), radius);
    circle.common.layer = layer.to_string();
    EntityType::Circle(circle)
}

/// Older sprinkler symbol: circle with a cross through it.
fn sprinkler_symbol() -> Vec<EntityType> {
    vec![
        circle("SPRI-SPRINKLER", [0.0, 0.0], 0.5),
        line("SPRI-SPRINKLER", [-0.5, 0.0], [0.5, 0.0]),
        line("SPRI-SPRINKLER", [0.0, -0.5], [0.0, 0.5]),
    ]
}

/// Older supply symbol: circle with a capital "S" (Versorgung / Einspeisung).
fn supply_symbol() -> Vec<EntityType> {
    let mut text = Text::with_value("S", Vector3::ZERO);
    text.common.layer = "SPRI-SUPPLY".to_string();
    text.height = 0.6;
    text.style = TEXT_STYLE.to_string();
    text.horizontal_alignment = TextHorizontalAlignment::Center;
    text.vertical_alignment = TextVerticalAlignment::Middle;
    vec![
        circle("SPRI-SUPPLY", [0.0, 0.0], 0.5),
        EntityType::Text(text),
    ]
}

/// Older valve symbol: the classic bow-tie (two triangles meeting at centre).
fn valve_symbol() -> Vec<EntityType> {
    let layer = "SPRI-VALVE";
    vec![
        line(layer, [-0.5, -0.5], [-0.5, 0.5]),
        line(layer, [-0.5, 0.5], [0.0, 0.0]),
        line(layer, [0.0, 0.0], [-0.5, -0.5]),
        line(layer, [0.5, -0.5], [0.5, 0.5]),
        line(layer, [0.5, 0.5], [0.0, 0.0]),
        line(layer, [0.0, 0.0], [0.5, -0.5]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_block_names_round_trip_and_old_names_are_version_one() {
        let name = body_block_name(Library::Nfpa, SymbolRole::CheckValve, 150, true);
        assert_eq!(
            parse_body_block(&name),
            Some((
                block_name(Library::Nfpa, SymbolRole::CheckValve),
                150,
                true,
                BODY_VERSION
            ))
        );
        assert_eq!(
            parse_body_block("SPRI_SYM_NFPA_WET_ALARM_VALVE_DN200_V"),
            Some(("SPRI_SYM_NFPA_WET_ALARM_VALVE".to_string(), 200, true, 1))
        );
        assert_eq!(parse_body_block("SPRI_SYM_NFPA_PUMP"), None);
    }
    use ocs_plugin_api::host::{
        Document, DocumentReader, ExtendedDataRecord, Handle, InteractiveCommand, ReaderEntity,
    };

    /// Minimal host that actually applies layers/styles/linetypes/blocks to a
    /// document, so bootstrap's existence checks are exercised end to end.
    struct TestHost {
        doc: Document,
        table_calls: usize,
    }

    impl TestHost {
        fn new() -> Self {
            Self {
                doc: Document::new(),
                table_calls: 0,
            }
        }

        /// Layers used by the block's members, in document order.
        fn block_layers(&self, name: &str) -> Vec<String> {
            self.doc
                .entities_in_block(name)
                .map(|entity| entity.common().layer.clone())
                .collect()
        }
    }

    impl HostApi for TestHost {
        fn tab_index(&self) -> usize {
            0
        }

        fn document(&self) -> &Document {
            &self.doc
        }

        fn document_mut(&mut self) -> &mut Document {
            &mut self.doc
        }

        fn add_entity(&mut self, entity: EntityType) -> Handle {
            self.doc.add_entity(entity).unwrap_or_default()
        }

        fn remove_entity(&mut self, handle: Handle) -> bool {
            let removed = self.doc.remove_entity(handle).is_some();
            if removed {
                for record in self.doc.block_records.iter_mut() {
                    record.entity_handles.retain(|member| *member != handle);
                }
            }
            removed
        }

        fn bump_geometry(&mut self) {}

        fn read_record(&self, _handle: Handle, _app_name: &str) -> Option<&ExtendedDataRecord> {
            None
        }

        fn write_record(&mut self, _handle: Handle, _record: ExtendedDataRecord) -> bool {
            false
        }

        fn remove_record(&mut self, _handle: Handle, _app_name: &str) -> bool {
            false
        }

        fn push_undo(&mut self, _label: &str) {}

        fn set_dirty(&mut self) {}

        fn push_info(&mut self, _msg: &str) {}

        fn push_output(&mut self, _msg: &str) {}

        fn push_error(&mut self, _msg: &str) {}

        fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {}

        fn plugin_state_any(&self, _plugin_id: &str) -> Option<&(dyn std::any::Any + Send + Sync)> {
            None
        }

        fn plugin_state_any_mut(
            &mut self,
            _plugin_id: &str,
        ) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }

        fn ensure_plugin_state_any(
            &mut self,
            _plugin_id: &'static str,
            _init: &mut dyn FnMut() -> Box<dyn std::any::Any + Send + Sync>,
        ) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }

        fn document_reader(&self) -> Box<dyn DocumentReader + '_> {
            Box::new(EmptyReader)
        }

        fn table_operation(&mut self, operation: TableOperation) -> Result<Handle, String> {
            self.table_calls += 1;
            match operation {
                TableOperation::LayerCreate { config } => {
                    let mut layer = ocs_plugin_api::host::acadrust::Layer::new(config.name);
                    if let Some(color) = config.color {
                        layer.color = color;
                    }
                    if let Some(weight) = config.lineweight {
                        layer.line_weight = weight;
                    }
                    self.doc
                        .layers
                        .add(layer)
                        .map_err(|error| error.to_string())?;
                }
                TableOperation::LayerModify { config } => {
                    let layer = self
                        .doc
                        .layers
                        .get_mut(&config.name)
                        .ok_or_else(|| format!("no layer {}", config.name))?;
                    if let Some(weight) = config.lineweight {
                        layer.line_weight = weight;
                    }
                }
                TableOperation::TextStyleCreate { config } => {
                    let mut style = ocs_plugin_api::host::acadrust::TextStyle::new(config.name);
                    if let Some(height) = config.height {
                        style.height = height;
                    }
                    self.doc
                        .text_styles
                        .add(style)
                        .map_err(|error| error.to_string())?;
                }
                TableOperation::LinetypeCreate {
                    name, description, ..
                } => {
                    let mut linetype = ocs_plugin_api::host::acadrust::LineType::new(name);
                    linetype.description = description;
                    self.doc
                        .line_types
                        .add(linetype)
                        .map_err(|error| error.to_string())?;
                }
                TableOperation::BlockCreate {
                    name,
                    entities,
                    base_point: _,
                    erase_originals: _,
                    description,
                } => {
                    // The real host copies the source entities into the
                    // definition (shifted by -base_point). The tests only need
                    // membership and layers, so reuse the source entities and
                    // move them under the new block record.
                    let handle = self.doc.allocate_handle();
                    let mut record = ocs_plugin_api::host::acadrust::BlockRecord::new(name.clone());
                    record.handle = handle;
                    record.description = description.unwrap_or_default();
                    self.doc
                        .block_records
                        .add(record)
                        .map_err(|error| error.to_string())?;
                    for source in entities {
                        if let Some(entity) = self.doc.get_entity_mut(source) {
                            entity.common_mut().owner_handle = handle;
                        }
                        for existing in self.doc.block_records.iter_mut() {
                            existing.entity_handles.retain(|member| *member != source);
                        }
                        if let Some(record) = self.doc.block_records.get_mut(&name) {
                            record.entity_handles.push(source);
                        }
                    }
                    return Ok(handle);
                }
                TableOperation::BlockEntityAdd { block, mut entity } => {
                    let handle = self
                        .doc
                        .block_records
                        .get(&block)
                        .map(|record| record.handle)
                        .ok_or_else(|| format!("block {block:?} does not exist"))?;
                    entity.common_mut().owner_handle = handle;
                    return self
                        .doc
                        .add_entity(entity)
                        .map_err(|error| error.to_string());
                }
                TableOperation::BlockModify {
                    name, description, ..
                } => {
                    let record = self
                        .doc
                        .block_records
                        .get_mut(&name)
                        .ok_or_else(|| format!("block {name:?} does not exist"))?;
                    let handle = record.handle;
                    if let Some(description) = description {
                        record.description = description;
                    }
                    return Ok(handle);
                }
                TableOperation::BlockDelete { name } => {
                    let (handle, members) = {
                        let record = self
                            .doc
                            .block_records
                            .get(&name)
                            .ok_or_else(|| format!("block {name:?} does not exist"))?;
                        (record.handle, record.entity_handles.clone())
                    };
                    for member in members {
                        self.remove_entity(member);
                    }
                    self.doc.block_records.remove(&name);
                    return Ok(handle);
                }
                _ => {}
            }
            Ok(Handle::NULL)
        }
    }

    struct EmptyReader;

    impl DocumentReader for EmptyReader {
        fn entity_count(&self) -> usize {
            0
        }

        fn for_each_entity(&self, _f: &mut dyn FnMut(ReaderEntity<'_>)) {}

        fn layer_name(&self, _handle: Handle) -> Option<&str> {
            None
        }

        fn app_id_name(&self, _handle: Handle) -> Option<&str> {
            None
        }
    }

    #[test]
    fn bootstrap_creates_the_full_scheme() {
        let mut host = TestHost::new();
        let report = bootstrap(&mut host).expect("bootstrap");
        assert_eq!(
            report.created_layers.len(),
            LAYERS.len() + SPRINKLER_VIEW_LAYERS.len() + SYMBOL_VIEW_LAYERS.len()
        );
        assert_eq!(report.created_text_styles, vec![TEXT_STYLE.to_string()]);
        assert_eq!(report.created_linetypes.len(), LINETYPES.len());
        assert_eq!(
            report.created_blocks.len(),
            3 + Library::ALL.len() * PLUGIN_ROLES.len() + 1
        );
        assert!(!report.is_noop());
        for layer in LAYERS
            .iter()
            .chain(SPRINKLER_VIEW_LAYERS)
            .chain(SYMBOL_VIEW_LAYERS)
        {
            assert!(host.doc.layers.contains(layer.name), "{}", layer.name);
        }
        for linetype in LINETYPES {
            assert!(
                host.doc.line_types.contains(linetype.name),
                "{}",
                linetype.name
            );
        }
        for block in [BLOCK_SPRINKLER, BLOCK_SUPPLY, BLOCK_VALVE] {
            assert!(host.doc.block_records.contains(block), "{block}");
        }
        assert!(host.doc.text_styles.contains(TEXT_STYLE));
    }

    #[test]
    fn descriptions_come_from_the_catalog_not_from_bilingual_literals() {
        let specs = LAYERS
            .iter()
            .chain(SPRINKLER_VIEW_LAYERS)
            .chain(SYMBOL_VIEW_LAYERS);
        for spec in specs {
            let english = crate::i18n::t_in("en", spec.description_key);
            let german = crate::i18n::t_in("de", spec.description_key);
            assert_ne!(english, spec.description_key, "en text for {}", spec.name);
            assert_ne!(german, spec.description_key, "de text for {}", spec.name);
            assert_ne!(english, german, "{} must be translated", spec.name);
        }
        for linetype in LINETYPES {
            assert_ne!(
                crate::i18n::t_in("en", linetype.description_key),
                crate::i18n::t_in("de", linetype.description_key)
            );
        }
        // Created with the language active at creation time (English in tests).
        let mut host = TestHost::new();
        bootstrap(&mut host).expect("bootstrap");
        let linetype = host
            .doc
            .line_types
            .get(LINETYPE_DASHED)
            .expect("dashed linetype exists");
        assert_eq!(linetype.description, "Spri symbol dashed");
        let block = host
            .doc
            .block_records
            .get(BLOCK_SPRINKLER)
            .expect("legacy block exists");
        assert_eq!(block.description, "Legacy symbol");
        assert!(!block.description.contains('('), "no bilingual text");
    }

    #[test]
    fn bootstrap_creates_the_role_blocks_for_both_libraries() {
        let mut host = TestHost::new();
        bootstrap(&mut host).expect("bootstrap");
        for library in Library::ALL {
            for role in PLUGIN_ROLES {
                let name = block_name(library, role);
                assert!(
                    host.doc.block_records.contains(&name),
                    "missing symbol block {name}"
                );
            }
        }
        assert!(host
            .doc
            .block_records
            .contains("SPRI_SYM_VDS_SPRINKLER_PENDENT"));
        assert!(host
            .doc
            .block_records
            .contains("SPRI_SYM_NFPA_SPRINKLER_PENDENT"));
    }

    #[test]
    fn bootstrap_is_idempotent() {
        let mut host = TestHost::new();
        bootstrap(&mut host).expect("first bootstrap");
        let calls_after_first = host.table_calls;
        let report = bootstrap(&mut host).expect("second bootstrap");
        assert!(report.is_noop(), "second run created {report:?}");
        assert_eq!(host.table_calls, calls_after_first);
        for layer in LAYERS
            .iter()
            .chain(SPRINKLER_VIEW_LAYERS)
            .chain(SYMBOL_VIEW_LAYERS)
        {
            assert!(host.doc.layers.contains(layer.name), "{}", layer.name);
        }
        for library in Library::ALL {
            for role in PLUGIN_ROLES {
                assert!(host.doc.block_records.contains(&block_name(library, role)));
            }
        }
    }

    #[test]
    fn sprinkler_blocks_carry_the_plan_and_3d_layers() {
        let mut host = TestHost::new();
        bootstrap(&mut host).expect("bootstrap");
        for library in Library::ALL {
            for role in [
                SymbolRole::SprinklerUpright,
                SymbolRole::SprinklerPendent,
                SymbolRole::SprinklerSidewall,
            ] {
                let name = block_name(library, role);
                let layers = host.block_layers(&name);
                assert!(
                    layers.iter().any(|layer| layer == SPRINKLER_PLAN_LAYER),
                    "{name} has no {SPRINKLER_PLAN_LAYER}: {layers:?}"
                );
                assert!(
                    layers.iter().any(|layer| layer == SPRINKLER_3D_LAYER),
                    "{name} has no {SPRINKLER_3D_LAYER}: {layers:?}"
                );
                assert!(
                    layers.iter().all(|layer| layer != "SPRI-SPRINKLER"),
                    "{name} still draws the insert layer: {layers:?}"
                );
                assert!(
                    host.doc
                        .entities_in_block(&name)
                        .any(|entity| matches!(entity, EntityType::Face3D(_))),
                    "{name} has no 3-D face geometry"
                );
            }
        }
    }

    #[test]
    fn non_sprinkler_blocks_carry_the_expected_plan_and_3d_layers() {
        let mut host = TestHost::new();
        bootstrap(&mut host).expect("bootstrap");
        for library in Library::ALL {
            for role in PLUGIN_ROLES {
                if sprinkler_orientation(role).is_some() {
                    continue;
                }
                let name = block_name(library, role);
                let plan = layer_for_role(role);
                let layers = host.block_layers(&name);
                assert!(
                    layers.iter().any(|layer| layer == plan),
                    "{name} has no plan layer {plan}: {layers:?}"
                );
                let body = inline_kind(role).map(|_| body_layer(role));
                match body {
                    Some(body) => {
                        assert!(
                            layers.iter().any(|layer| layer == body),
                            "{name} has no 3-D layer {body}: {layers:?}"
                        );
                        assert!(
                            host.doc
                                .entities_in_block(&name)
                                .any(|entity| matches!(entity, EntityType::Face3D(_))),
                            "{name} has no 3-D face geometry"
                        );
                    }
                    None => {
                        for layer in layers {
                            assert_eq!(layer, plan, "{name}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn hydrant_block_carries_the_plan_and_3d_layers() {
        let mut host = TestHost::new();
        bootstrap(&mut host).expect("bootstrap");
        let name = crate::features::hydrant::HYDRANT_BLOCK;
        let layers = host.block_layers(name);
        assert!(
            layers.iter().any(|layer| layer == HYDRANT_PLAN_LAYER),
            "{name} has no {HYDRANT_PLAN_LAYER}: {layers:?}"
        );
        assert!(
            layers.iter().any(|layer| layer == HYDRANT_3D_LAYER),
            "{name} has no {HYDRANT_3D_LAYER}: {layers:?}"
        );
        assert!(
            host.doc
                .entities_in_block(name)
                .any(|entity| matches!(entity, EntityType::Face3D(_))),
            "{name} has no 3-D face geometry"
        );
    }

    #[test]
    fn refreshable_symbol_blocks_have_zero_base_points() {
        // `refresh_block` uses `BlockEntityAdd`, which does not apply the
        // `-base_point` shift that `BlockCreate` performs.
        for library in Library::ALL {
            for role in PLUGIN_ROLES {
                let symbol = symbol_for(role, library);
                assert_eq!(
                    symbol.attach,
                    [0.0, 0.0],
                    "{} attach point",
                    block_name(library, role)
                );
            }
        }
    }

    #[test]
    fn three_d_body_scales_back_to_real_size() {
        let mut host = TestHost::new();
        bootstrap(&mut host).expect("bootstrap");
        for library in Library::ALL {
            let name = block_name(library, SymbolRole::SprinklerUpright);
            let mut min_z = f64::INFINITY;
            let mut max_z = f64::NEG_INFINITY;
            for entity in host.doc.entities_in_block(&name) {
                let EntityType::Face3D(face) = entity else {
                    continue;
                };
                for corner in face.corners() {
                    min_z = min_z.min(corner.z);
                    max_z = max_z.max(corner.z);
                }
            }
            let height = (max_z - min_z) * insert_scale(library);
            assert!(
                (height - spri_symbols::body3d::TOTAL_HEIGHT_M).abs() < 1e-9,
                "{library:?}: head height {height} m"
            );
        }
    }

    #[test]
    fn refresh_symbol_blocks_replaces_stale_members_in_place() {
        let mut host = TestHost::new();
        bootstrap(&mut host).expect("bootstrap");
        let name = block_name(Library::Standard, SymbolRole::SprinklerPendent);
        let mut stale = Circle::from_center_radius(Vector3::ZERO, 0.1);
        stale.common.layer = "STALE".to_string();
        host.table_operation(TableOperation::BlockEntityAdd {
            block: name.clone(),
            entity: EntityType::Circle(stale),
        })
        .expect("add stale member");
        assert!(host
            .block_layers(&name)
            .iter()
            .any(|layer| layer == "STALE"));

        let report = refresh_symbol_blocks(&mut host).expect("refresh");
        assert_eq!(
            report.refreshed_blocks.len(),
            Library::ALL.len() * PLUGIN_ROLES.len() + 1
        );
        assert!(report.refreshed_blocks.contains(&name));
        let layers = host.block_layers(&name);
        assert!(
            layers.iter().all(|layer| layer != "STALE"),
            "stale member survived: {layers:?}"
        );
        assert!(layers.iter().any(|layer| layer == SPRINKLER_PLAN_LAYER));
        assert!(layers.iter().any(|layer| layer == SPRINKLER_3D_LAYER));
        // Existing inserts keep pointing at the same block record.
        assert!(host.doc.block_records.contains(&name));

        // The hydrant block (nonzero base point) is refreshed too.
        let hydrant = crate::features::hydrant::HYDRANT_BLOCK;
        assert!(report.refreshed_blocks.contains(&hydrant.to_string()));
        let hydrant_layers = host.block_layers(hydrant);
        assert!(hydrant_layers
            .iter()
            .any(|layer| layer == HYDRANT_PLAN_LAYER));
        assert!(hydrant_layers.iter().any(|layer| layer == HYDRANT_3D_LAYER));
    }

    #[test]
    fn symbols_are_simple_and_self_contained() {
        // The older symbols still have geometry, and none of it lives on
        // layer 0.
        for entities in [sprinkler_symbol(), supply_symbol(), valve_symbol()] {
            assert!(!entities.is_empty());
            for entity in entities {
                assert_ne!(entity.common().layer, "0");
            }
        }
        let sprinkler = sprinkler_symbol();
        assert!(matches!(sprinkler[0], EntityType::Circle(_)));
        assert_eq!(
            sprinkler
                .iter()
                .filter(|entity| matches!(entity, EntityType::Line(_)))
                .count(),
            2
        );
        assert!(matches!(supply_symbol()[1], EntityType::Text(_)));
        assert_eq!(
            valve_symbol()
                .iter()
                .filter(|entity| matches!(entity, EntityType::Line(_)))
                .count(),
            6
        );
    }

    #[test]
    fn a_symbol_with_an_arc_and_a_fill_produces_arc_and_hatch() {
        let symbol = Symbol {
            id: "test".to_string(),
            library: Library::Nfpa,
            description: "test".to_string(),
            context: "none".to_string(),
            attach: [0.0, 0.0],
            primitives: vec![
                Primitive::Arc {
                    center: [0.0, 0.0],
                    radius: 1.0,
                    start_deg: 0.0,
                    end_deg: 180.0,
                    filled: false,
                    style: PrimitiveStyle::default(),
                },
                Primitive::Solid {
                    points: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
                    style: PrimitiveStyle::default(),
                },
            ],
        };
        let entities = symbol_entities(&symbol, "SPRI-VALVE");
        assert!(entities
            .iter()
            .any(|entity| matches!(entity, EntityType::Arc(_))));
        assert!(entities
            .iter()
            .any(|entity| matches!(entity, EntityType::Hatch(_))));
    }

    #[test]
    fn a_mask_emits_no_wipeout_only_the_fill() {
        let symbol = Symbol {
            id: "test".to_string(),
            library: Library::Nfpa,
            description: "test".to_string(),
            context: "none".to_string(),
            attach: [0.0, 0.0],
            primitives: vec![Primitive::Solid {
                points: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                style: PrimitiveStyle {
                    line_pattern: LinePattern::Continuous,
                    mask: true,
                },
            }],
        };
        let entities = symbol_entities(&symbol, "SPRI-SUPPLY");
        // A wipeout would be drawn flat at elevation 0 by OCS.
        assert!(!entities
            .iter()
            .any(|entity| matches!(entity, EntityType::Wipeout(_))));
        assert!(matches!(entities.first(), Some(EntityType::Hatch(_))));
    }

    #[test]
    fn dashed_primitives_use_the_dashed_linetype() {
        let symbol = Symbol {
            id: "test".to_string(),
            library: Library::Standard,
            description: "test".to_string(),
            context: "none".to_string(),
            attach: [0.0, 0.0],
            primitives: vec![Primitive::Line {
                start: [0.0, 0.0],
                end: [1.0, 0.0],
                style: PrimitiveStyle {
                    line_pattern: LinePattern::Dashed,
                    mask: false,
                },
            }],
        };
        let entities = symbol_entities(&symbol, "SPRI-VALVE");
        assert_eq!(entities[0].common().linetype, LINETYPE_DASHED);
    }

    #[test]
    fn block_names_follow_the_required_pattern() {
        assert_eq!(
            block_name(Library::Standard, SymbolRole::SprinklerPendent),
            "SPRI_SYM_VDS_SPRINKLER_PENDENT"
        );
        assert_eq!(
            block_name(Library::Nfpa, SymbolRole::SprinklerPendent),
            "SPRI_SYM_NFPA_SPRINKLER_PENDENT"
        );
    }

    #[test]
    fn legacy_block_names_resolve_to_the_standard_blocks() {
        assert_eq!(
            canonical_block_name("spri_sym_standard_wet_alarm_valve_dn80_v_b2").as_deref(),
            Some("SPRI_SYM_VDS_WET_ALARM_VALVE_DN80_V_B2")
        );
        assert_eq!(
            canonical_block_name("SPRI_SYM_STANDARD_PUMP").as_deref(),
            Some("SPRI_SYM_VDS_PUMP")
        );
        // Current names and foreign blocks are left alone.
        assert_eq!(canonical_block_name("SPRI_SYM_VDS_PUMP"), None);
        assert_eq!(canonical_block_name("NFPA_VALVE"), None);
    }
}
