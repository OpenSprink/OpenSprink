//! Isometric delivery: view switching, risers and sprinkler drops (Isometrie).
//!
//! Plan ↔ 3-D view switch, pipe elevations visible in 3-D (risers/drops at
//! nodes), and the sprinkler orientation / drop length driving the 3-D
//! geometry and the hydraulic elevation.
//!
//! # Commands
//! * `SPRI_VIEW plan|iso` — freezes the `*-PLAN` or `*-3D` symbol layers and
//!   asks the host for a top/isometric view (`-VIEW TOP` / `-VIEW SWISO`).
//!   Without an argument it opens a small dialog.
//! * `SPRI_RISER [height] [dn]` — picks a pipe end/node and draws a vertical
//!   stamped pipe of `height` metres (positive up, negative down) from it.
//! * `SPRI_SPRINKLER_DROP` — sprinkler placement with a **drop length**
//!   (`Ablasslänge`, negative = pendent below the branch). The head insert goes
//!   at the branch elevation plus the drop and a vertical stamped pipe of that
//!   length connects it, so the hydraulic node elevation follows the geometry.
//!
//! The existing `SPRI_SPRINKLER` dialog lives in `draw/symbols.rs`; the drop
//! field is provided by this separate command; wiring the same field into the
//! main sprinkler dialog is a possible later change.
//!
//! # Units
//! Heights, drops and coordinates are metres; DN is millimetres.

use crate::dialog_values::number_si;
use crate::i18n::{t, tf};
use crate::units::{number_control as unit_number_control, unit_label, Quantity};
use std::collections::BTreeMap;
use std::sync::Mutex;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{
    CommandRequest, CommandStep, EntityType, HostApi, InteractiveCommand, LayerConfig,
    TableOperation,
};
use spri_model::{EmitterId, GeometrySource, PipeId, PipeRole};

use crate::draw::pipes::{add_stamped_pipe_line, encode_point, parse_point, sanitize};
use crate::draw::symbols::{
    encode_sprinkler_apply, find_pipe_at, insert_scale, new_insert, project_library,
    snap_onto_pipe, sprinkler_dialog, sprinkler_params_from_values, sprinkler_role,
    SprinklerParams, SPRINKLER_TYPES,
};
use crate::features::{Feature, Group, Tool};
use crate::persist::{write_stamp, EmitterStamp, EntityStamp, PipeStamp};
use crate::setup::block_name;
use crate::setup::bootstrap::{SYMBOL_3D_LAYERS, VIEW_PLAN_LAYERS};

/// Default riser height (m), positive = up.
pub const DEFAULT_RISER_HEIGHT_M: f64 = 1.0;
/// Default riser nominal diameter (mm).
pub const DEFAULT_RISER_DN_MM: i32 = 50;
/// Default sprinkler drop (m): 300 mm below the branch for a pendent head.
pub const DEFAULT_DROP_M: f64 = -0.3;
/// Default drop-pipe nominal diameter (mm).
pub const DEFAULT_DROP_DN_MM: i32 = 25;

/// The four fixed isometric corners (`SPRI_VIEW iso_left`/`iso_right`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsoCorner {
    /// Looking from the south-west (`SWISO`, the default).
    SouthWest,
    /// Looking from the south-east (`SEISO`).
    SouthEast,
    /// Looking from the north-east (`NEISO`).
    NorthEast,
    /// Looking from the north-west (`NWISO`).
    NorthWest,
}

impl IsoCorner {
    /// Cycle order used by the ribbon buttons.
    pub const ALL: [IsoCorner; 4] = [
        IsoCorner::SouthWest,
        IsoCorner::SouthEast,
        IsoCorner::NorthEast,
        IsoCorner::NorthWest,
    ];

    /// AutoCAD/OCS view command token.
    pub fn view_token(self) -> &'static str {
        match self {
            IsoCorner::SouthWest => "-VIEW SWISO",
            IsoCorner::SouthEast => "-VIEW SEISO",
            IsoCorner::NorthEast => "-VIEW NEISO",
            IsoCorner::NorthWest => "-VIEW NWISO",
        }
    }

    /// Label rotation in radians for this corner.
    ///
    /// Assumption (the exact text matrix is not specified):
    /// each corner turns the plan labels by 0°, −90°, 180° and 90° so pipe/
    /// node labels read along the projected branch line while facing the
    /// viewer.
    pub fn label_rotation_rad(self) -> f64 {
        match self {
            IsoCorner::SouthWest => 0.0,
            IsoCorner::SouthEast => -std::f64::consts::FRAC_PI_2,
            IsoCorner::NorthEast => std::f64::consts::PI,
            IsoCorner::NorthWest => std::f64::consts::FRAC_PI_2,
        }
    }

    /// Next corner in `direction` (`+1` = `iso_right`, `-1` = `iso_left`).
    pub fn cycle(self, direction: i32) -> Self {
        let index = Self::ALL
            .iter()
            .position(|corner| *corner == self)
            .unwrap_or(0);
        let next = (index as i32 + direction).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[next]
    }

    /// Short token for messages.
    pub fn token(self) -> &'static str {
        match self {
            IsoCorner::SouthWest => "SW",
            IsoCorner::SouthEast => "SE",
            IsoCorner::NorthEast => "NE",
            IsoCorner::NorthWest => "NW",
        }
    }
}

// Current iso corner (process state; `SPRI_VIEW plan` restores plan).
thread_local! {
    // Per thread: the plugin runs on one thread; parallel tests must not share it.
    static ISO_CORNER_CELL: &'static std::sync::atomic::AtomicU8 = Box::leak(Box::new(std::sync::atomic::AtomicU8::new(0)));
}

#[allow(non_snake_case)]
fn ISO_CORNER() -> &'static std::sync::atomic::AtomicU8 {
    ISO_CORNER_CELL.with(|cell| *cell)
}
// Whether the drawing is currently in isometric mode.
thread_local! {
    // Per thread: the plugin runs on one thread; parallel tests must not share it.
    static ISO_ACTIVE_CELL: &'static std::sync::atomic::AtomicBool = Box::leak(Box::new(std::sync::atomic::AtomicBool::new(false)));
}

#[allow(non_snake_case)]
fn ISO_ACTIVE() -> &'static std::sync::atomic::AtomicBool {
    ISO_ACTIVE_CELL.with(|cell| *cell)
}

/// Original plan rotation of each 2-D symbol insert, keyed by handle value, so
/// `SPRI_VIEW plan` restores it exactly.
/// Insert layers of the plugin symbols whose plan orientation follows the iso
/// corner (their block geometry carries the `*-PLAN` / `*-3D` members).
const SYMBOL_INSERT_LAYERS: &[&str] = &[
    "SPRI-SPRINKLER",
    "SPRI-SUPPLY",
    "SPRI-VALVE",
    "SPRI-PUMP",
    "SPRI-HYDRANT",
];

fn original_rotations() -> &'static Mutex<BTreeMap<u64, f64>> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static ROTATIONS: &'static std::sync::Mutex<BTreeMap<u64, f64>> =
            Box::leak(Box::new(std::sync::Mutex::new(BTreeMap::new())));
    }
    ROTATIONS.with(|cell| *cell)
}

/// Rotate the 2-D symbol inserts by the current iso corner offset (or restore
/// the plan rotation). Needs mutable host access, so it is called after
/// [`apply_view`] from the command handlers.
fn orient_plan_symbols(host: &mut dyn HostApi) {
    let Some(corner) = ISO_ACTIVE()
        .load(std::sync::atomic::Ordering::Relaxed)
        .then(current_corner)
    else {
        // Back to plan: restore every recorded original rotation.
        let originals = original_rotations()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        for (handle, rotation) in originals {
            let handle = ocs_plugin_api::host::Handle::new(handle);
            let Some(EntityType::Insert(mut insert)) = host.document().get_entity(handle).cloned()
            else {
                continue;
            };
            insert.rotation = rotation;
            host.update_entity(EntityType::Insert(insert));
        }
        return;
    };
    let offset = corner.label_rotation_rad();
    let mut handles = Vec::new();
    for entity in host.document().entities() {
        if let EntityType::Insert(insert) = entity {
            let layer = insert.common.layer.as_str();
            if SYMBOL_INSERT_LAYERS.contains(&layer) {
                handles.push((insert.common.handle.value(), insert.rotation));
            }
        }
    }
    let mut originals = original_rotations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for (handle_value, current) in handles {
        let original = *originals.entry(handle_value).or_insert(current);
        let handle = ocs_plugin_api::host::Handle::new(handle_value);
        let Some(EntityType::Insert(mut insert)) = host.document().get_entity(handle).cloned()
        else {
            continue;
        };
        insert.rotation = original + offset;
        host.update_entity(EntityType::Insert(insert));
    }
}

/// Label rotation for the current view (0 in plan; corner offset in iso).
pub fn label_rotation_rad() -> f64 {
    if !ISO_ACTIVE().load(std::sync::atomic::Ordering::Relaxed) {
        return 0.0;
    }
    IsoCorner::ALL[(ISO_CORNER().load(std::sync::atomic::Ordering::Relaxed) as usize)
        .min(IsoCorner::ALL.len() - 1)]
    .label_rotation_rad()
}

/// Set the corner state (used by `SPRI_VIEW` and the cycle commands).
fn set_iso_corner(corner: IsoCorner) {
    ISO_ACTIVE().store(true, std::sync::atomic::Ordering::Relaxed);
    ISO_CORNER().store(corner as u8, std::sync::atomic::Ordering::Relaxed);
}

/// Reset to plan orientation.
fn set_plan_view() {
    ISO_ACTIVE().store(false, std::sync::atomic::Ordering::Relaxed);
    ISO_CORNER().store(0, std::sync::atomic::Ordering::Relaxed);
}

/// Current corner (for tests/messages).
pub fn current_corner() -> IsoCorner {
    IsoCorner::ALL[(ISO_CORNER().load(std::sync::atomic::Ordering::Relaxed) as usize)
        .min(IsoCorner::ALL.len() - 1)]
}

/// View mode switched by `SPRI_VIEW`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    /// Plan/top view: flat plan symbols visible, 3-D bodies frozen.
    Plan,
    /// Isometric view: 3-D bodies visible, flat plan symbols frozen.
    Iso,
}

impl ViewMode {
    /// Parse the command argument (`plan`, `2d`, `draufsicht`, `iso`, `3d`).
    pub fn parse(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "plan" | "2d" | "draufsicht" | "top" => Some(Self::Plan),
            "iso" | "isometric" | "isometrie" | "3d" => Some(Self::Iso),
            _ => None,
        }
    }

    /// Command token (`plan` / `iso`).
    pub fn token(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Iso => "iso",
        }
    }

    /// Human label for dialogs and messages.
    pub fn label(self) -> &'static str {
        match self {
            Self::Plan => t("iso.plan"),
            Self::Iso => t("iso.isometric"),
        }
    }
}

/// Values of the riser dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct RiserParams {
    /// Riser height in metres; positive = up, negative = down.
    pub height_m: f64,
    /// Riser nominal diameter in millimetres.
    pub dn_mm: i32,
}

impl Default for RiserParams {
    fn default() -> Self {
        Self {
            height_m: DEFAULT_RISER_HEIGHT_M,
            dn_mm: DEFAULT_RISER_DN_MM,
        }
    }
}

/// Values of the sprinkler-drop dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct DropParams {
    /// Discharge coefficient K in l/min·bar⁻ⁿ.
    pub k_factor_lpm_bar_n: f64,
    /// Exponent n of `Q = K·pⁿ`.
    pub exponent: f64,
    /// Minimum operating pressure in bar.
    pub min_pressure_bar: f64,
    /// Sprinkler type/orientation (`upright`, `pendant`, `sidewall`).
    pub type_name: String,
    /// Active in the current calculation.
    pub active: bool,
    /// Drop length in metres; negative = pendent below the branch.
    pub drop_m: f64,
    /// Nominal diameter of the vertical drop pipe in millimetres.
    pub drop_dn_mm: i32,
    /// Undrawn arm-over equivalent length in metres.
    pub arm_over_length_m: f64,
    /// Undrawn arm-over nominal diameter in millimetres.
    pub arm_over_dn_mm: i32,
    /// Discharge density of this sprinkler in mm/min (Wasserbeaufschlagung);
    /// `None` = inherit the design-area/project density.
    pub density_mm_min: Option<f64>,
}

impl Default for DropParams {
    fn default() -> Self {
        Self {
            k_factor_lpm_bar_n: 80.0,
            exponent: 0.5,
            min_pressure_bar: 0.5,
            type_name: "pendant".to_string(),
            active: true,
            drop_m: DEFAULT_DROP_M,
            drop_dn_mm: DEFAULT_DROP_DN_MM,
            arm_over_length_m: 0.0,
            arm_over_dn_mm: 25,
            density_mm_min: None,
        }
    }
}

/// Validation error of a submitted dialog.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ParamError {
    /// Riser height is missing, non-finite or zero.
    #[error("{}", crate::i18n::tf("iso.height_must_be_a_finite", &[]))]
    Height,
    /// A nominal diameter is not a positive integer.
    #[error("{}", crate::i18n::tf("iso.nominal_diameter_must_be_a", &[]))]
    Dn,
    /// Drop length is not finite.
    #[error("{}", crate::i18n::tf("iso.drop_length_must_be_a", &[]))]
    Drop,
    /// K-factor or minimum pressure is invalid.
    #[error("{}", crate::i18n::tf("iso.k_factor_and_minimum_pressure", &[]))]
    Sprinkler,
}

/// Error of an isometric command.
#[derive(Debug, thiserror::Error)]
pub enum IsoError {
    /// Drawing setup failed.
    #[error("{}", crate::i18n::tf("iso.drawing_setup_failed", &[("v0", &.0)]))]
    Setup(#[from] crate::setup::SetupError),
    /// A drawing operation failed.
    #[error("{}", crate::i18n::tf("iso.drawing_command_failed", &[("v0", &.0)]))]
    Draw(#[from] crate::draw::DrawError),
    /// An XDATA/record write failed.
    #[error("{}", crate::i18n::tf("iso.drawing_record_error", &[("v0", &.0)]))]
    Persist(#[from] crate::persist::PersistError),
}

/// Feature registration consumed by [`crate::features::FEATURES`].
pub static FEATURE: Feature = Feature {
    name: "iso",
    commands: &[
        "SPRI_VIEW",
        "SPRI_VIEW_APPLY",
        "SPRI_VIEW_ISO_LEFT",
        "SPRI_VIEW_ISO_RIGHT",
        "SPRI_RISER",
        "SPRI_RISER_APPLY",
        // The main sprinkler command is extended with the drop field; its
        // `SPRI_SPRINKLER_APPLY` stays in `draw/symbols.rs`.
        "SPRI_SPRINKLER",
        "SPRI_SPRINKLER_DROP",
        "SPRI_SPRINKLER_DROP_APPLY",
        "SPRI_SPRINKLER_PLACE",
        "SPRI_SYMBOLS_2D",
        "SPRI_SYMBOLS_3D",
        "SPRI_SYMBOLS_TOGGLE",
    ],
    dispatch,
    tools: &[
        Tool {
            group: Group::Draw,
            command: "SPRI_RISER",
            label: "ribbon.riser",
            icon: include_bytes!("../../icons/pipe.svg"),
            large: false,
        },
        // One button toggles between the plan symbols and the 3-D bodies;
        // SPRI_SYMBOLS_2D / SPRI_SYMBOLS_3D stay as typed commands.
        Tool {
            group: Group::Draw,
            command: "SPRI_SYMBOLS_TOGGLE",
            label: "ribbon.symbols_toggle",
            icon: include_bytes!("../../icons/symbols3d.svg"),
            large: false,
        },
        // `SPRI_SPRINKLER_DROP` has no tool of its own: the sprinkler dialog sets the drop or
        // rise. The command stays for typed use.
        // SPRI_VIEW / SPRI_VIEW_ISO_LEFT / SPRI_VIEW_ISO_RIGHT keep working as typed commands;
        // their ribbon buttons are hidden until the view switch works.
    ],
};

/// Dispatch the isometric commands; returns `false` for unrelated commands.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let trimmed = cmd.trim();
    let (name, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (trimmed, ""),
    };
    match name {
        "SPRI_VIEW_ISO_LEFT" | "SPRI_VIEW_ISO_RIGHT" => {
            let direction = if name.ends_with("LEFT") { -1 } else { 1 };
            let corner = if ISO_ACTIVE().load(std::sync::atomic::Ordering::Relaxed) {
                current_corner().cycle(direction)
            } else {
                IsoCorner::SouthWest.cycle(direction)
            };
            set_iso_corner(corner);
            if let Err(error) = apply_view(host, ViewMode::Iso) {
                host.push_error(&format!("{name}: {error}"));
            }
            orient_plan_symbols(host);
            orient_label_texts(host);
            true
        }
        "SPRI_VIEW" if matches!(rest.to_ascii_lowercase().as_str(), "iso_left" | "iso_right") => {
            let direction = if rest.to_ascii_lowercase().ends_with("left") {
                -1
            } else {
                1
            };
            let corner = if ISO_ACTIVE().load(std::sync::atomic::Ordering::Relaxed) {
                current_corner().cycle(direction)
            } else {
                IsoCorner::SouthWest.cycle(direction)
            };
            set_iso_corner(corner);
            if let Err(error) = apply_view(host, ViewMode::Iso) {
                host.push_error(&format!("SPRI_VIEW: {error}"));
            }
            orient_plan_symbols(host);
            orient_label_texts(host);
            true
        }
        "SPRI_VIEW" => {
            start_view(host, rest);
            true
        }
        "SPRI_VIEW_APPLY" => {
            match ViewMode::parse(rest) {
                Some(mode) => {
                    if let Err(error) = apply_view(host, mode) {
                        host.push_error(&format!("SPRI_VIEW: {error}"));
                    }
                    orient_plan_symbols(host);
                    orient_label_texts(host);
                }
                None => host.push_error(&tf(
                    "iso.unknown_mode_use_plan_or",
                    &[("rest", &format!("{:?}", rest))],
                )),
            }
            true
        }
        "SPRI_RISER" => {
            start_riser(host, rest);
            true
        }
        "SPRI_RISER_APPLY" => {
            match decode_riser_apply(rest) {
                Ok((params, point)) => {
                    if let Err(error) = apply_riser(host, &params, point) {
                        host.push_error(&format!("SPRI_RISER: {error}"));
                    }
                }
                Err(error) => host.push_error(&format!("SPRI_RISER: {error}")),
            }
            true
        }
        "SPRI_SPRINKLER" => {
            start_sprinkler(host, rest);
            true
        }
        "SPRI_SPRINKLER_DROP" => {
            start_drop(host, rest);
            true
        }
        "SPRI_SYMBOLS_2D" | "SPRI_SYMBOLS_3D" | "SPRI_SYMBOLS_TOGGLE" => {
            let three_d = if name_is(cmd, "SPRI_SYMBOLS_TOGGLE") {
                !symbols_3d_shown(host)
            } else {
                name_is(cmd, "SPRI_SYMBOLS_3D")
            };
            if let Err(error) = show_symbols(host, three_d) {
                host.push_error(&format!("SPRI_SYMBOLS: {error}"));
            }
            true
        }
        "SPRI_SPRINKLER_PLACE" => {
            if let Err(error) = place_and_continue(host, rest) {
                host.push_error(&format!("SPRI_SPRINKLER: {error}"));
            }
            true
        }
        "SPRI_SPRINKLER_DROP_APPLY" => {
            match decode_drop_apply(rest) {
                Ok((params, points)) => {
                    for point in points {
                        if let Err(error) = apply_sprinkler_drop(host, &params, point) {
                            host.push_error(&format!("SPRI_SPRINKLER_DROP: {error}"));
                        }
                    }
                }
                Err(error) => host.push_error(&format!("SPRI_SPRINKLER_DROP: {error}")),
            }
            true
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// View switching
// ---------------------------------------------------------------------------

/// Build the view-mode dialog.
pub fn view_dialog() -> DialogDef {
    DialogDef::new(t("iso.view")).with_control(DialogControl::Choice {
        id: "mode".to_string(),
        label: t("iso.display_mode").to_string(),
        options: vec![
            ViewMode::Plan.label().to_string(),
            ViewMode::Iso.label().to_string(),
        ],
        default_index: 0,
    })
}

/// Original plan rotation of each label TEXT entity, keyed by handle.
fn label_rotations() -> &'static Mutex<BTreeMap<u64, f64>> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static ROTATIONS: &'static std::sync::Mutex<BTreeMap<u64, f64>> =
            Box::leak(Box::new(std::sync::Mutex::new(BTreeMap::new())));
    }
    ROTATIONS.with(|cell| *cell)
}

/// Rotate the existing label TEXT entities in place (no delete/re-create).
///
/// This is deliberately not a `SPRI_LABELS` regeneration: in the real host the
/// label set is already in the drawing, and changing each entity's rotation is
/// what the user sees. Text created while an iso corner is active already
/// carries the offset in `labels::add_text`, so its recorded original is the
/// current rotation minus the offset (avoids double rotation).
fn orient_label_texts(host: &mut dyn HostApi) {
    let corner = ISO_ACTIVE()
        .load(std::sync::atomic::Ordering::Relaxed)
        .then(current_corner);
    let offset = corner.map_or(0.0, IsoCorner::label_rotation_rad);
    let mut handles = Vec::new();
    for entity in host.document().entities() {
        if let EntityType::Text(text) = entity {
            if text.common.layer == crate::calc::RESULT_LAYER {
                handles.push((text.common.handle.value(), text.rotation));
            }
        }
    }
    let mut originals = label_rotations()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for (handle_value, current) in handles {
        let original = *originals.entry(handle_value).or_insert(current);
        let handle = ocs_plugin_api::host::Handle::new(handle_value);
        let Some(EntityType::Text(mut text)) = host.document().get_entity(handle).cloned() else {
            continue;
        };
        text.rotation = original + offset;
        host.update_entity(EntityType::Text(text));
    }
    if corner.is_none() {
        originals.clear();
    }
}

fn name_is(cmd: &str, name: &str) -> bool {
    cmd.split_whitespace().next() == Some(name)
}

/// `SPRI_SYMBOLS_2D` / `SPRI_SYMBOLS_3D`: show the plan symbols or the 3-D bodies (one of the
/// two, never both); the view direction stays as it is.
pub fn show_symbols(host: &mut dyn HostApi, three_d: bool) -> Result<(), IsoError> {
    crate::setup::bootstrap(host)?;
    let (freeze, thaw) = if three_d {
        (VIEW_PLAN_LAYERS, SYMBOL_3D_LAYERS)
    } else {
        (SYMBOL_3D_LAYERS, VIEW_PLAN_LAYERS)
    };
    for name in thaw {
        set_layer_frozen(host, name, false);
    }
    for name in freeze {
        set_layer_frozen(host, name, true);
    }
    // Bodies drawn with an older generation of the 3-D geometry get the current one.
    if three_d {
        crate::setup::bootstrap::upgrade_body_blocks(host);
    }
    host.push_info(t(if three_d {
        "iso.symbols_3d_shown"
    } else {
        "iso.symbols_2d_shown"
    }));
    Ok(())
}

/// Whether the 3-D bodies are shown now (their first layer exists and is not frozen).
fn symbols_3d_shown(host: &dyn HostApi) -> bool {
    SYMBOL_3D_LAYERS.first().is_some_and(|name| {
        host.document()
            .layers
            .get(name)
            .is_some_and(|layer| !layer.flags.frozen)
    })
}

/// Freeze/thaw the symbol view layers and set the host view direction.
///
/// The layer split is the part every host supports; the view direction is a
/// best-effort `-VIEW TOP` / `-VIEW SWISO` command. A host without a command
/// runner keeps the layer change and reports that the direction was not set.
pub fn apply_view(host: &mut dyn HostApi, mode: ViewMode) -> Result<(), IsoError> {
    crate::setup::bootstrap(host)?;
    let (freeze, thaw) = match mode {
        // The 3-D fittings keep their own switch (`SPRI_FITTINGS3D`).
        ViewMode::Plan => (SYMBOL_3D_LAYERS, VIEW_PLAN_LAYERS),
        ViewMode::Iso => (VIEW_PLAN_LAYERS, SYMBOL_3D_LAYERS),
    };
    let mut changed = 0usize;
    for name in thaw {
        if set_layer_frozen(host, name, false) {
            changed += 1;
        }
    }
    for name in freeze {
        if set_layer_frozen(host, name, true) {
            changed += 1;
        }
    }

    let line = match mode {
        ViewMode::Plan => {
            set_plan_view();
            "-VIEW TOP"
        }
        ViewMode::Iso => {
            if !ISO_ACTIVE().load(std::sync::atomic::Ordering::Relaxed) {
                set_iso_corner(IsoCorner::SouthWest);
            }
            current_corner().view_token()
        }
    };
    match host.run_command(CommandRequest::RunQuiet {
        line: line.to_string(),
    }) {
        Ok(outcome) if outcome.status == "completed" => host.push_info(&tf(
            "iso.view_layer_s_changed_view",
            &[("token", &mode.token()), ("changed", &changed)],
        )),
        Ok(outcome) => host.push_info(&tf(
            "iso.view_layer_s_changed_view_2",
            &[
                ("token", &mode.token()),
                ("changed", &changed),
                ("status", &format!("{:?}", outcome.status)),
            ],
        )),
        Err(error) => host.push_info(&tf(
            "iso.view_layer_s_changed_host",
            &[
                ("token", &mode.token()),
                ("changed", &changed),
                ("error", &error),
            ],
        )),
    }
    host.bump_geometry();
    Ok(())
}

/// Freeze or thaw one layer; returns whether the state changed.
pub(crate) fn set_layer_frozen(host: &mut dyn HostApi, name: &str, frozen: bool) -> bool {
    let Some(layer) = host.document().layers.get(name) else {
        return false;
    };
    if layer.flags.frozen == frozen {
        return false;
    }
    match host.table_operation(TableOperation::LayerModify {
        config: LayerConfig {
            name: name.to_string(),
            frozen: Some(frozen),
            ..LayerConfig::default()
        },
    }) {
        Ok(_) => true,
        Err(message) => {
            host.push_info(&tf(
                "iso.layer_not",
                &[
                    ("name", &name),
                    ("value", &if frozen { "frozen" } else { "thawed" }),
                    ("message", &message),
                ],
            ));
            false
        }
    }
}

/// Interactive `SPRI_VIEW` without an argument.
pub struct ViewCommand {
    dialog_pending: bool,
}

impl ViewCommand {
    /// New command with the mode dialog pending.
    pub fn new() -> Self {
        Self {
            dialog_pending: true,
        }
    }
}

impl Default for ViewCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl InteractiveCommand for ViewCommand {
    fn prompt(&self) -> String {
        t("iso.display_mode_plan_or_iso").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.dialog_pending.then(view_dialog)
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => CommandStep::Cancel,
            DialogResponse::Submitted(values) => {
                let mode = match crate::dialog_values::choice_index(&values, "mode") {
                    Some(1) => ViewMode::Iso,
                    _ => ViewMode::Plan,
                };
                crate::command_line::dispatch(format!("SPRI_VIEW_APPLY {}", mode.token()))
            }
        }
    }
}

fn start_view(host: &mut dyn HostApi, rest: &str) {
    if rest.trim().is_empty() {
        crate::interactive::start(host, Box::new(ViewCommand::new()));
        return;
    }
    match ViewMode::parse(rest) {
        Some(mode) => {
            if let Err(error) = apply_view(host, mode) {
                host.push_error(&format!("SPRI_VIEW: {error}"));
            }
            orient_plan_symbols(host);
            orient_label_texts(host);
        }
        None => host.push_error(&tf(
            "iso.unknown_mode_use_plan_or",
            &[("rest", &format!("{:?}", rest))],
        )),
    }
}

// ---------------------------------------------------------------------------
// Riser / drop pipe
// ---------------------------------------------------------------------------

/// Build the riser dialog.
pub fn riser_dialog(current: &RiserParams, error: Option<&str>) -> DialogDef {
    let units = crate::units::current();
    let mut dialog = DialogDef::new(t("iso.riser")).width(440.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog
        .with_control(DialogControl::Number {
            id: "height".to_string(),
            label: unit_label("iso.height_m_up_down", units, Quantity::Length),
            default: units.to_display(Quantity::Length, current.height_m),
            min: units.to_display_opt(Quantity::Length, None),
            max: units.to_display_opt(Quantity::Length, None),
            step: Some(0.1),
        })
        .with_control(crate::dialog_values::dn_choice(
            "dn",
            t("pipes.nominal_diameter").to_string(),
            units,
            current.dn_mm,
        ))
        .with_control(DialogControl::InfoText {
            text: t("iso.the_riser_starts_at_the").to_string(),
            align_h: None,
        })
}

/// Apply a submitted riser dialog to `current`.
pub fn riser_params_from_values(
    values: &std::collections::HashMap<String, DialogValue>,
    current: &RiserParams,
) -> Result<RiserParams, ParamError> {
    let units = crate::units::current();
    let height_m = number_si(values, "height", units, Quantity::Length).unwrap_or(current.height_m);
    if !height_m.is_finite() || height_m.abs() < 1e-9 {
        return Err(ParamError::Height);
    }
    let dn_mm = crate::dialog_values::dn_value(values, "dn", units).unwrap_or(current.dn_mm);
    if dn_mm <= 0 {
        return Err(ParamError::Dn);
    }
    Ok(RiserParams { height_m, dn_mm })
}

/// Encode `SPRI_RISER_APPLY height|dn|x,y,z`.
pub fn encode_riser_apply(params: &RiserParams, point: [f64; 3]) -> String {
    format!(
        "SPRI_RISER_APPLY {}|{}|{}",
        params.height_m,
        params.dn_mm,
        encode_point(point)
    )
}

/// Decode `SPRI_RISER_APPLY`.
pub fn decode_riser_apply(
    payload: &str,
) -> Result<(RiserParams, [f64; 3]), crate::draw::DrawError> {
    let mut fields = payload.splitn(3, '|');
    let height_m = fields
        .next()
        .ok_or_else(|| crate::draw::DrawError::MalformedCommand(t("iso.riser_height").to_string()))?
        .parse::<f64>()
        .map_err(|_| crate::draw::DrawError::MalformedCommand(t("iso.riser_height").to_string()))?;
    let dn_mm = fields
        .next()
        .ok_or_else(|| crate::draw::DrawError::MalformedCommand(t("iso.riser_dn").to_string()))?
        .parse::<i32>()
        .map_err(|_| crate::draw::DrawError::MalformedCommand(t("iso.riser_dn").to_string()))?;
    let point = parse_point(fields.next().ok_or_else(|| {
        crate::draw::DrawError::MalformedCommand(t("iso.riser_point").to_string())
    })?)?;
    if !height_m.is_finite() || height_m.abs() < 1e-9 || dn_mm <= 0 {
        return Err(crate::draw::DrawError::MalformedCommand(
            t("iso.riser_height_dn").to_string(),
        ));
    }
    Ok((RiserParams { height_m, dn_mm }, point))
}

/// Interactive riser command: dialog (unless arguments were given), then a pick.
pub struct RiserCommand {
    params: RiserParams,
    dialog_pending: bool,
    error: Option<String>,
}

impl RiserCommand {
    /// New command.
    pub fn new(params: RiserParams, dialog_pending: bool) -> Self {
        Self {
            params,
            dialog_pending,
            error: None,
        }
    }
}

impl InteractiveCommand for RiserCommand {
    fn prompt(&self) -> String {
        t("iso.select_a_pipe_end_node").to_string()
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if let Some(step) = crate::draw::point_while_dialog(self.dialog_pending) {
            return step;
        }
        crate::command_line::dispatch(encode_riser_apply(&self.params, pt))
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.dialog_pending
            .then(|| riser_dialog(&self.params, self.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        match response {
            DialogResponse::Cancelled => {
                self.dialog_pending = false;
                CommandStep::Cancel
            }
            DialogResponse::Submitted(values) => {
                match riser_params_from_values(&values, &self.params) {
                    Ok(params) => {
                        self.params = params;
                        self.error = None;
                        self.dialog_pending = false;
                        CommandStep::NeedPoint
                    }
                    Err(error) => {
                        self.error = Some(error.to_string());
                        self.dialog_pending = true;
                        CommandStep::NeedPoint
                    }
                }
            }
        }
    }
}

fn riser_state() -> &'static Mutex<RiserParams> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static RISER: &'static std::sync::Mutex<RiserParams> =
            Box::leak(Box::new(std::sync::Mutex::new(RiserParams::default())));
    }
    RISER.with(|cell| *cell)
}

fn last_riser_params() -> RiserParams {
    riser_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn remember_riser_params(params: &RiserParams) {
    *riser_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = params.clone();
}

fn start_riser(host: &mut dyn HostApi, rest: &str) {
    if let Err(error) = crate::setup::bootstrap(host) {
        host.push_error(&tf("iso.setup_failed", &[("error", &error)]));
        return;
    }
    let (params, dialog_pending) = if rest.trim().is_empty() {
        (last_riser_params(), true)
    } else {
        match parse_riser_args(rest, &last_riser_params()) {
            Ok(params) => {
                remember_riser_params(&params);
                (params, false)
            }
            Err(error) => {
                host.push_error(&format!("SPRI_RISER: {error}"));
                return;
            }
        }
    };
    crate::interactive::start(host, Box::new(RiserCommand::new(params, dialog_pending)));
}

/// Parse `SPRI_RISER [height] [dn]`.
fn parse_riser_args(rest: &str, base: &RiserParams) -> Result<RiserParams, String> {
    let mut tokens = rest.split_whitespace();
    let mut params = base.clone();
    if let Some(token) = tokens.next() {
        params.height_m = token.parse::<f64>().map_err(|_| {
            tf(
                "iso.invalid_height_m",
                &[("token", &format!("{:?}", token))],
            )
        })?;
    }
    if let Some(token) = tokens.next() {
        params.dn_mm = token
            .parse::<i32>()
            .map_err(|_| tf("iso.invalid_dn_mm", &[("token", &format!("{:?}", token))]))?;
    }
    if !params.height_m.is_finite() || params.height_m.abs() < 1e-9 {
        return Err(t("iso.height_must_be_a_finite").to_string());
    }
    if params.dn_mm <= 0 {
        return Err(t("iso.dn_must_be_a_positive").to_string());
    }
    Ok(params)
}

/// Draw a vertical stamped pipe from the picked node.
pub fn apply_riser(
    host: &mut dyn HostApi,
    params: &RiserParams,
    point: [f64; 3],
) -> Result<(), IsoError> {
    let units = crate::units::current();
    if !params.height_m.is_finite() || params.height_m.abs() < 1e-9 {
        return Err(IsoError::Draw(crate::draw::DrawError::MalformedCommand(
            t("iso.riser_height").to_string(),
        )));
    }
    crate::setup::bootstrap(host)?;
    let inherited = find_pipe_at(host, point).map(|hit| hit.stamp);
    let (location, _rotation) = snap_onto_pipe(host, point, "SPRI_RISER")?;
    let end = [
        location[0],
        location[1],
        location[2] + params.height_m * crate::drawing_units::units_per_metre(host),
    ];
    let dn = inherited
        .as_ref()
        .and_then(|stamp| stamp.nominal_dn_mm)
        .filter(|dn| *dn > 0)
        .unwrap_or(params.dn_mm);
    let series = inherited
        .as_ref()
        .and_then(|stamp| stamp.series.clone())
        .unwrap_or_else(|| "DIN".to_string());
    let stamp = PipeStamp {
        id: PipeId::new(),
        role: Some(PipeRole::FallSteigrohr),
        nominal_dn_mm: Some(if params.dn_mm > 0 { params.dn_mm } else { dn }),
        series: Some(series),
        geometry: Some(GeometrySource::Stored),
        run: None,
        extra: BTreeMap::new(),
    };
    crate::undo::begin(host, t("iso.riser_2"));
    let result = add_stamped_pipe_line(host, location, end, stamp);
    crate::undo::end(host);
    result?;
    remember_riser_params(params);
    host.push_info(&tf(
        "iso.m_dn",
        &[
            (
                "height_m",
                &units.format(Quantity::Length, params.height_m, 2),
            ),
            (
                "value",
                &if params.height_m > 0.0 {
                    t("common.up")
                } else {
                    t("common.down")
                },
            ),
            ("dn_mm", &params.dn_mm),
        ],
    ));
    Ok(())
}

// ---------------------------------------------------------------------------
// Main sprinkler command with the drop field
// ---------------------------------------------------------------------------

/// `SPRI_SPRINKLER` with the standard dialog plus a drop-length field.
///
/// With a zero drop the command dispatches the unchanged
/// `SPRI_SPRINKLER_APPLY` payload handled by `draw/symbols.rs`; a non-zero
/// drop goes through [`encode_drop_apply`] and the drop placement below.
pub struct IsoSprinklerCommand {
    params: SprinklerParams,
    drop_m: f64,
    drop_dn_mm: i32,
    points: Vec<[f64; 3]>,
    dialog_pending: bool,
    error: Option<String>,
}

impl IsoSprinklerCommand {
    /// New command for `params` with a zero drop.
    pub fn new(params: SprinklerParams) -> Self {
        Self {
            params,
            drop_m: 0.0,
            drop_dn_mm: DEFAULT_DROP_DN_MM,
            points: Vec::new(),
            dialog_pending: true,
            error: None,
        }
    }
}

impl InteractiveCommand for IsoSprinklerCommand {
    fn prompt(&self) -> String {
        t("iso.specify_sprinkler_location_on_a").to_string()
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if let Some(step) = crate::draw::point_while_dialog(self.dialog_pending) {
            return step;
        }
        // Each pick places its sprinkler at once (the user sees it), then the command
        // continues with the same data (`SPRI_SPRINKLER_PLACE`).
        crate::command_line::dispatch(encode_place(&self.params, self.drop_m, self.drop_dn_mm, pt))
    }

    fn on_enter(&mut self) -> CommandStep {
        if self.points.is_empty() {
            return CommandStep::Done;
        }
        if self.drop_m.abs() < 1e-9 {
            return crate::command_line::dispatch(encode_sprinkler_apply(
                &self.params,
                &self.points,
            ));
        }
        let params = DropParams {
            k_factor_lpm_bar_n: self.params.k_factor_lpm_bar_n,
            exponent: self.params.exponent,
            min_pressure_bar: self.params.min_pressure_bar,
            type_name: self.params.type_name.clone(),
            active: self.params.active,
            drop_m: self.drop_m,
            drop_dn_mm: self.drop_dn_mm,
            arm_over_length_m: self.params.arm_over_length_m,
            arm_over_dn_mm: self.params.arm_over_dn_mm,
            density_mm_min: self.params.density_mm_min,
        };
        crate::command_line::dispatch(encode_drop_apply(&params, &self.points))
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<ocs_plugin_api::host::PreviewWire> {
        vec![ocs_plugin_api::host::PreviewWire::Circle {
            center: pt,
            radius: 0.3,
            color: None,
        }]
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        let units = crate::units::current();
        if !self.dialog_pending {
            return None;
        }
        let mut dialog = sprinkler_dialog(&self.params);
        if let Some(error) = &self.error {
            dialog = dialog.with_control(DialogControl::InfoText {
                text: format!("⚠ {error}"),
                align_h: None,
            });
        }
        Some(
            dialog
                .with_control(DialogControl::Number {
                    id: "drop".to_string(),
                    label: unit_label("iso.drop_length", units, Quantity::Length),
                    default: units.to_display(Quantity::Length, self.drop_m),
                    min: units.to_display_opt(Quantity::Length, None),
                    max: units.to_display_opt(Quantity::Length, None),
                    step: Some(0.05),
                })
                .with_control(crate::dialog_values::dn_choice(
                    "drop_dn",
                    t("iso.drop_pipe_size").to_string(),
                    units,
                    self.drop_dn_mm,
                ))
                .with_control(DialogControl::InfoText {
                    text: t("iso.a_non_zero_drop_places").to_string(),
                    align_h: None,
                }),
        )
    }

    /// A new hose model fills the length list at once (the drop fields keep their values).
    fn on_dialog_action(
        &mut self,
        event: ocs_plugin_api::dialog::DialogEvent,
    ) -> ocs_plugin_api::dialog::DialogActionResponse {
        use ocs_plugin_api::dialog::DialogActionResponse;
        let Some(next) = crate::draw::symbols::sprinkler_dialog_event(&event, &self.params) else {
            return DialogActionResponse::None;
        };
        let units = crate::units::current();
        self.params = next;
        if let Some(drop_m) = number_si(&event.current_values, "drop", units, Quantity::Length)
            .filter(|drop_m| drop_m.is_finite())
        {
            self.drop_m = drop_m;
        }
        if let Some(drop_dn_mm) =
            crate::dialog_values::dn_value(&event.current_values, "drop_dn", units)
                .filter(|dn| *dn > 0)
        {
            self.drop_dn_mm = drop_dn_mm;
        }
        self.error = None;
        match self.modal_dialog() {
            Some(dialog) => DialogActionResponse::ReplaceDialog(Box::new(dialog)),
            None => DialogActionResponse::None,
        }
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let units = crate::units::current();
        match response {
            DialogResponse::Cancelled => {
                self.dialog_pending = false;
                CommandStep::Cancel
            }
            DialogResponse::Submitted(values) => {
                let params = match sprinkler_params_from_values(&values, &self.params) {
                    Ok(params) => params,
                    Err(error) => {
                        self.error = Some(error.to_string());
                        return CommandStep::NeedPoint;
                    }
                };
                let drop_m =
                    number_si(&values, "drop", units, Quantity::Length).unwrap_or(self.drop_m);
                let drop_dn_mm = crate::dialog_values::dn_value(&values, "drop_dn", units)
                    .unwrap_or(self.drop_dn_mm);
                if !drop_m.is_finite() || drop_dn_mm <= 0 {
                    self.error = Some(t("iso.drop_length_must_be_finite").to_string());
                    self.dialog_pending = true;
                    return CommandStep::NeedPoint;
                }
                // A hose model without a length: show the dialog again with its lengths.
                self.error = crate::draw::symbols::flex_length_missing(&params);
                self.dialog_pending = self.error.is_some();
                self.params = params;
                self.drop_m = drop_m;
                self.drop_dn_mm = drop_dn_mm;
                CommandStep::NeedPoint
            }
        }
    }
}

fn start_sprinkler(host: &mut dyn HostApi, rest: &str) {
    if !rest.trim().is_empty() {
        // Scripted legacy invocations keep the existing handler.
        let command = format!("SPRI_SPRINKLER {rest}");
        crate::draw::dispatch(host, &command);
        return;
    }
    if let Err(error) = crate::setup::bootstrap(host) {
        host.push_error(&tf("iso.setup_failed_2", &[("error", &error)]));
        return;
    }
    crate::interactive::start(
        host,
        Box::new(IsoSprinklerCommand::new(SprinklerParams::default())),
    );
}

/// `SPRI_SPRINKLER_PLACE drop|drop_dn|<sprinkler apply payload with one point>`.
fn encode_place(params: &SprinklerParams, drop_m: f64, drop_dn_mm: i32, point: [f64; 3]) -> String {
    let apply = encode_sprinkler_apply(params, &[point]);
    let payload = apply
        .strip_prefix("SPRI_SPRINKLER_APPLY ")
        .unwrap_or(apply.as_str());
    format!("SPRI_SPRINKLER_PLACE {drop_m}|{drop_dn_mm}|{payload}")
}

/// Place one picked sprinkler (with its drop, if any) and continue picking with the same data.
fn place_and_continue(host: &mut dyn HostApi, payload: &str) -> Result<(), String> {
    let mut fields = payload.splitn(3, '|');
    let drop_m = fields
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(0.0);
    let drop_dn_mm = fields
        .next()
        .and_then(|value| value.parse::<i32>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_DROP_DN_MM);
    let rest = fields.next().unwrap_or_default();
    let (params, points) =
        crate::draw::symbols::decode_sprinkler_apply(rest).map_err(|error| error.to_string())?;
    let result = if drop_m.abs() < 1e-9 {
        crate::draw::symbols::apply_sprinklers(host, &params, &points)
            .map(|_| ())
            .map_err(|error| error.to_string())
    } else {
        let drop = DropParams {
            k_factor_lpm_bar_n: params.k_factor_lpm_bar_n,
            exponent: params.exponent,
            min_pressure_bar: params.min_pressure_bar,
            type_name: params.type_name.clone(),
            active: params.active,
            drop_m,
            drop_dn_mm,
            arm_over_length_m: params.arm_over_length_m,
            arm_over_dn_mm: params.arm_over_dn_mm,
            density_mm_min: params.density_mm_min,
        };
        points.iter().try_for_each(|point| {
            apply_sprinkler_drop(host, &drop, *point)
                .map(|_| ())
                .map_err(|error| error.to_string())
        })
    };
    // Keep picking even after a refused point (e.g. off any pipe): the error is shown.
    crate::interactive::start(
        host,
        Box::new(IsoSprinklerCommand {
            params,
            drop_m,
            drop_dn_mm,
            points: Vec::new(),
            dialog_pending: false,
            error: None,
        }),
    );
    result
}

// ---------------------------------------------------------------------------
// Sprinkler drop / sprig
// ---------------------------------------------------------------------------

/// Build the sprinkler-drop dialog.
pub fn drop_dialog(current: &DropParams, error: Option<&str>) -> DialogDef {
    let units = crate::units::current();
    let mut dialog = DialogDef::new(t("iso.sprinkler_drop")).width(480.0);
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog
        .with_control(DialogControl::Number {
            id: "k".to_string(),
            label: tf(
                "iso.k_factor_l_min_bar",
                &[("unit", &units.k_factor_unit())],
            ),
            default: units.k_factor_to_display(current.exponent, current.k_factor_lpm_bar_n),
            min: Some(0.0),
            max: None,
            step: Some(0.1),
        })
        .with_control(DialogControl::Number {
            id: "n".to_string(),
            label: t("iso.exponent_n_q_k_p").to_string(),
            default: current.exponent,
            min: Some(0.0),
            max: None,
            step: Some(0.05),
        })
        .with_control(DialogControl::Number {
            id: "pmin".to_string(),
            label: unit_label("iso.minimum_pressure_bar", units, Quantity::Pressure),
            default: units.to_display(Quantity::Pressure, current.min_pressure_bar),
            min: units.to_display_opt(Quantity::Pressure, Some(0.0)),
            max: units.to_display_opt(Quantity::Pressure, None),
            step: Some(0.1),
        })
        .with_control(DialogControl::Choice {
            id: "type".to_string(),
            label: t("iso.type").to_string(),
            options: SPRINKLER_TYPES
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            default_index: SPRINKLER_TYPES
                .iter()
                .position(|value| *value == current.type_name)
                .unwrap_or(1),
        })
        .with_control(DialogControl::Checkbox {
            id: "active".to_string(),
            label: t("iso.active_in_the_calculation").to_string(),
            default: current.active,
        })
        .with_control(DialogControl::Number {
            id: "drop".to_string(),
            label: unit_label("iso.drop_length", units, Quantity::Length),
            default: units.to_display(Quantity::Length, current.drop_m),
            min: units.to_display_opt(Quantity::Length, None),
            max: units.to_display_opt(Quantity::Length, None),
            step: Some(0.05),
        })
        .with_control(crate::dialog_values::dn_choice(
            "drop_dn",
            t("iso.drop_pipe_size").to_string(),
            units,
            current.drop_dn_mm,
        ))
        .with_control(DialogControl::Number {
            id: "arm".to_string(),
            label: unit_label("iso.arm_over_equivalent_length_m", units, Quantity::Length),
            default: units.to_display(Quantity::Length, current.arm_over_length_m),
            min: units.to_display_opt(Quantity::Length, Some(0.0)),
            max: units.to_display_opt(Quantity::Length, None),
            step: Some(0.1),
        })
        .with_control(crate::dialog_values::dn_choice(
            "arm_dn",
            t("symbols.armover_pipe_size").to_string(),
            units,
            current.arm_over_dn_mm,
        ))
        .with_control(unit_number_control(
            units,
            Quantity::Density,
            "density",
            unit_label("symbols.density_mm_min_0_inherit", units, Quantity::Density),
            current.density_mm_min.unwrap_or(0.0),
            Some(0.0),
        ))
        .with_control(DialogControl::InfoText {
            text: t("iso.negative_drop_pendent_head_below").to_string(),
            align_h: None,
        })
}

/// Apply a submitted drop dialog to `current`.
pub fn drop_params_from_values(
    values: &std::collections::HashMap<String, DialogValue>,
    current: &DropParams,
) -> Result<DropParams, ParamError> {
    let units = crate::units::current();
    let exponent = crate::dialog_values::number(values, "n").unwrap_or(current.exponent);
    let k_factor_lpm_bar_n = crate::dialog_values::number(values, "k")
        .map(|value| units.k_factor_from_display(exponent, value))
        .unwrap_or(current.k_factor_lpm_bar_n);
    let min_pressure_bar =
        number_si(values, "pmin", units, Quantity::Pressure).unwrap_or(current.min_pressure_bar);
    if !k_factor_lpm_bar_n.is_finite()
        || k_factor_lpm_bar_n < 0.0
        || !exponent.is_finite()
        || exponent <= 0.0
        || !min_pressure_bar.is_finite()
        || min_pressure_bar < 0.0
    {
        return Err(ParamError::Sprinkler);
    }
    let drop_m = number_si(values, "drop", units, Quantity::Length).unwrap_or(current.drop_m);
    if !drop_m.is_finite() {
        return Err(ParamError::Drop);
    }
    let drop_dn_mm =
        crate::dialog_values::dn_value(values, "drop_dn", units).unwrap_or(current.drop_dn_mm);
    if drop_dn_mm <= 0 {
        return Err(ParamError::Dn);
    }
    let type_name = crate::dialog_values::choice_index(values, "type")
        .and_then(|index| SPRINKLER_TYPES.get(index).copied())
        .unwrap_or(current.type_name.as_str())
        .to_string();
    let arm_over_length_m = number_si(values, "arm", units, Quantity::Length)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(current.arm_over_length_m);
    let arm_over_dn_mm = crate::dialog_values::dn_value(values, "arm_dn", units)
        .filter(|value| *value > 0)
        .unwrap_or(current.arm_over_dn_mm);
    let density_mm_min = match number_si(values, "density", units, Quantity::Density) {
        Some(value) if value.is_finite() && value > 0.0 => Some(value),
        Some(_) => None,
        None => current.density_mm_min,
    };
    Ok(DropParams {
        k_factor_lpm_bar_n,
        exponent,
        min_pressure_bar,
        type_name,
        active: crate::dialog_values::flag(values, "active").unwrap_or(current.active),
        drop_m,
        drop_dn_mm,
        arm_over_length_m,
        arm_over_dn_mm,
        density_mm_min,
    })
}

/// Encode `SPRI_SPRINKLER_DROP_APPLY`.
///
/// Format: `k|pmin|type|active|drop|drop_dn|n|arm|armdn|density|point|point…`
pub fn encode_drop_apply(params: &DropParams, points: &[[f64; 3]]) -> String {
    let mut text = format!(
        "SPRI_SPRINKLER_DROP_APPLY {}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
        params.k_factor_lpm_bar_n,
        params.min_pressure_bar,
        sanitize(&params.type_name),
        u8::from(params.active),
        params.drop_m,
        params.drop_dn_mm,
        params.exponent,
        params.arm_over_length_m,
        params.arm_over_dn_mm,
        params.density_mm_min.unwrap_or(0.0)
    );
    for point in points {
        text.push('|');
        text.push_str(&encode_point(*point));
    }
    text
}

/// Decode `SPRI_SPRINKLER_DROP_APPLY`.
pub fn decode_drop_apply(
    payload: &str,
) -> Result<(DropParams, Vec<[f64; 3]>), crate::draw::DrawError> {
    let mut fields = payload.split('|').peekable();
    let k_factor_lpm_bar_n = parse_drop_number(&mut fields, "K")?;
    let min_pressure_bar = parse_drop_number(&mut fields, t("iso.minimum_pressure"))?;
    let type_name = fields
        .next()
        .ok_or_else(|| crate::draw::DrawError::MalformedCommand(t("iso.drop_type").to_string()))?
        .to_string();
    let active = fields.next().ok_or_else(|| {
        crate::draw::DrawError::MalformedCommand(t("iso.drop_active").to_string())
    })? != "0";
    let drop_m = parse_drop_number(&mut fields, t("iso.drop_length_2"))?;
    let drop_dn_mm = parse_drop_i32(&mut fields, t("iso.drop_dn"))?;
    let exponent = parse_drop_number(&mut fields, "exponent")?;
    let arm_over_length_m = parse_drop_number(&mut fields, t("iso.arm_over_length"))?;
    let arm_over_dn_mm = parse_drop_i32(&mut fields, t("iso.arm_over_dn"))?;
    // An optional density was appended before the first point;
    // an old payload has the point here, which does not parse as a number.
    let density_mm_min = match fields
        .peek()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
    {
        Some(value) => {
            fields.next();
            (value > 0.0).then_some(value)
        }
        None => None,
    };
    let mut points = Vec::new();
    for field in fields {
        points.push(parse_point(field)?);
    }
    if points.is_empty() {
        return Err(crate::draw::DrawError::MalformedCommand(
            t("iso.no_drop_point").to_string(),
        ));
    }
    if !k_factor_lpm_bar_n.is_finite()
        || k_factor_lpm_bar_n < 0.0
        || !min_pressure_bar.is_finite()
        || min_pressure_bar < 0.0
        || !drop_m.is_finite()
        || drop_dn_mm <= 0
        || !exponent.is_finite()
        || exponent <= 0.0
        || !arm_over_length_m.is_finite()
        || arm_over_length_m < 0.0
        || arm_over_dn_mm <= 0
    {
        return Err(crate::draw::DrawError::MalformedCommand(
            t("iso.drop_parameters").to_string(),
        ));
    }
    Ok((
        DropParams {
            k_factor_lpm_bar_n,
            exponent,
            min_pressure_bar,
            type_name,
            active,
            drop_m,
            drop_dn_mm,
            arm_over_length_m,
            arm_over_dn_mm,
            density_mm_min,
        },
        points,
    ))
}

fn parse_drop_i32<'a>(
    fields: &mut impl Iterator<Item = &'a str>,
    name: &'static str,
) -> Result<i32, crate::draw::DrawError> {
    fields
        .next()
        .ok_or_else(|| crate::draw::DrawError::MalformedCommand(name.to_string()))?
        .parse::<i32>()
        .map_err(|_| crate::draw::DrawError::MalformedCommand(name.to_string()))
}

fn parse_drop_number<'a>(
    fields: &mut impl Iterator<Item = &'a str>,
    name: &'static str,
) -> Result<f64, crate::draw::DrawError> {
    fields
        .next()
        .ok_or_else(|| crate::draw::DrawError::MalformedCommand(name.to_string()))?
        .parse::<f64>()
        .map_err(|_| crate::draw::DrawError::MalformedCommand(name.to_string()))
}

/// Interactive sprinkler-drop command: dialog, then one pick.
pub struct DropCommand {
    params: DropParams,
    dialog_pending: bool,
    error: Option<String>,
}

impl DropCommand {
    /// New command.
    pub fn new(params: DropParams, dialog_pending: bool) -> Self {
        Self {
            params,
            dialog_pending,
            error: None,
        }
    }
}

impl InteractiveCommand for DropCommand {
    fn prompt(&self) -> String {
        t("iso.select_the_sprinkler_location_on").to_string()
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if let Some(step) = crate::draw::point_while_dialog(self.dialog_pending) {
            return step;
        }
        crate::command_line::dispatch(encode_drop_apply(&self.params, &[pt]))
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.dialog_pending
            .then(|| drop_dialog(&self.params, self.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        match response {
            DialogResponse::Cancelled => {
                self.dialog_pending = false;
                CommandStep::Cancel
            }
            DialogResponse::Submitted(values) => {
                match drop_params_from_values(&values, &self.params) {
                    Ok(params) => {
                        self.params = params;
                        self.error = None;
                        self.dialog_pending = false;
                        CommandStep::NeedPoint
                    }
                    Err(error) => {
                        self.error = Some(error.to_string());
                        self.dialog_pending = true;
                        CommandStep::NeedPoint
                    }
                }
            }
        }
    }
}

fn drop_state() -> &'static Mutex<DropParams> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static DROP: &'static std::sync::Mutex<DropParams> =
            Box::leak(Box::new(std::sync::Mutex::new(DropParams::default())));
    }
    DROP.with(|cell| *cell)
}

fn last_drop_params() -> DropParams {
    drop_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn remember_drop_params(params: &DropParams) {
    *drop_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = params.clone();
}

fn start_drop(host: &mut dyn HostApi, rest: &str) {
    if !rest.trim().is_empty() {
        host.push_error(t("iso.no_arguments_use_the_dialog"));
        return;
    }
    if let Err(error) = crate::setup::bootstrap(host) {
        host.push_error(&tf("iso.setup_failed_3", &[("error", &error)]));
        return;
    }
    crate::interactive::start(host, Box::new(DropCommand::new(last_drop_params(), true)));
}

/// Place a sprinkler at branch elevation + drop and connect it with a stamped
/// vertical pipe, so the hydraulic node elevation is the head elevation.
pub fn apply_sprinkler_drop(
    host: &mut dyn HostApi,
    params: &DropParams,
    point: [f64; 3],
) -> Result<(), IsoError> {
    let units = crate::units::current();
    if !params.drop_m.is_finite() || params.drop_dn_mm <= 0 {
        return Err(IsoError::Draw(crate::draw::DrawError::MalformedCommand(
            t("iso.drop_parameters").to_string(),
        )));
    }
    crate::setup::bootstrap(host)?;
    let library = project_library(host);
    let role = sprinkler_role(&params.type_name);
    let block = block_name(library, role);
    let scale = insert_scale(library) * crate::drawing_units::units_per_metre(host);
    let inherited = find_pipe_at(host, point).map(|hit| hit.stamp);
    let (branch, rotation) = snap_onto_pipe(host, point, "SPRI_SPRINKLER_DROP")?;
    let head = [
        branch[0],
        branch[1],
        branch[2] + params.drop_m * crate::drawing_units::units_per_metre(host),
    ];

    crate::undo::begin(host, t("iso.sprinkler_drop_2"));
    let result = (|| -> Result<(), IsoError> {
        let insert = new_insert(&block, "SPRI-SPRINKLER", head, rotation, scale);
        let handle = host.add_entity(EntityType::Insert(insert));
        if handle.is_null() {
            return Err(IsoError::Draw(crate::draw::DrawError::HostRefused {
                operation: "add_entity",
            }));
        }
        let mut extra = BTreeMap::new();
        extra.insert("n".to_string(), format!("{}", params.exponent));
        extra.insert("type".to_string(), sanitize(&params.type_name));
        extra.insert("arm".to_string(), format!("{}", params.arm_over_length_m));
        extra.insert("armdn".to_string(), params.arm_over_dn_mm.to_string());
        extra.insert("drop".to_string(), format!("{:.6}", params.drop_m));
        if let Some(density) = params
            .density_mm_min
            .filter(|value| value.is_finite() && *value > 0.0)
        {
            extra.insert("dens".to_string(), format!("{density}"));
        }
        let stamp = EmitterStamp {
            id: EmitterId::new(),
            k_factor_lpm_bar_n: Some(params.k_factor_lpm_bar_n),
            min_pressure_bar: Some(params.min_pressure_bar),
            active: Some(params.active),
            design_area_number: None,
            extra,
        };
        write_stamp(host, handle, &EntityStamp::Emitter(stamp))?;

        if params.drop_m.abs() > 1e-9 {
            let series = inherited
                .as_ref()
                .and_then(|stamp| stamp.series.clone())
                .unwrap_or_else(|| "DIN".to_string());
            let pipe_stamp = PipeStamp {
                id: PipeId::new(),
                role: Some(PipeRole::FallSteigrohr),
                nominal_dn_mm: Some(params.drop_dn_mm),
                series: Some(series),
                geometry: Some(GeometrySource::Stored),
                run: None,
                extra: BTreeMap::new(),
            };
            add_stamped_pipe_line(host, branch, head, pipe_stamp)?;
        }
        Ok(())
    })();
    crate::undo::end(host);
    result?;
    remember_drop_params(params);
    host.push_info(&tf(
        "iso.sprinkler_at_m_drop_dn",
        &[
            ("type_name", &params.type_name),
            ("drop_m", &units.format(Quantity::Length, params.drop_m, 3)),
            ("drop_dn_mm", &params.drop_dn_mm),
        ],
    ));
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn the_sprinkler_command_shows_a_hose_models_lengths_when_it_is_picked() {
        use ocs_plugin_api::dialog::{DialogActionResponse, DialogEvent};
        let model = &spri_catalog::flex_hoses::flex_hoses()[0];
        let mut command = IsoSprinklerCommand::new(SprinklerParams::default());
        let mut values = HashMap::new();
        values.insert("flex".to_string(), choice(1));
        values.insert("flex_len".to_string(), choice(0));
        values.insert("drop".to_string(), DialogValue::Number(0.3));
        let response = command.on_dialog_action(DialogEvent {
            control_id: "flex".to_string(),
            action: "change".to_string(),
            value: Some(choice(1)),
            current_values: values,
        });
        let DialogActionResponse::ReplaceDialog(dialog) = response else {
            panic!("expected the dialog with the lengths");
        };
        let lengths = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .find_map(|control| match control {
                DialogControl::Choice { id, options, .. } if id == "flex_len" => {
                    Some(options.clone())
                }
                _ => None,
            })
            .expect("length list");
        assert_eq!(lengths.len(), model.lengths.len());
        assert!(
            (command.drop_m - 0.3).abs() < 1e-9,
            "the drop typed so far stays"
        );
        // OK with a model but no length (an old dialog) asks again instead of placing.
        let mut submitted = HashMap::new();
        submitted.insert("flex".to_string(), choice(2));
        let mut fresh = IsoSprinklerCommand::new(SprinklerParams::default());
        fresh.on_dialog_response(DialogResponse::Submitted(submitted));
        assert!(fresh.modal_dialog().is_some());
    }

    fn choice(index: usize) -> DialogValue {
        DialogValue::Choice {
            index,
            text: String::new(),
        }
    }

    #[test]
    fn iso_corners_cycle_and_rotate_labels() {
        let sw = IsoCorner::SouthWest;
        assert_eq!(sw.cycle(1), IsoCorner::SouthEast);
        assert_eq!(sw.cycle(-1), IsoCorner::NorthWest);
        assert_eq!(sw.cycle(4), sw);
        assert_eq!(sw.view_token(), "-VIEW SWISO");
        assert_eq!(IsoCorner::NorthWest.view_token(), "-VIEW NWISO");
        // Four distinct fixed rotations, plan is zero.
        let rotations: Vec<f64> = IsoCorner::ALL
            .iter()
            .map(|corner| corner.label_rotation_rad())
            .collect();
        assert_eq!(rotations.len(), 4);
        assert!(rotations.iter().all(|value| value.is_finite()));
        set_plan_view();
        assert_eq!(label_rotation_rad(), 0.0);
        set_iso_corner(IsoCorner::SouthEast);
        assert!((label_rotation_rad() + std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        set_plan_view();
    }

    #[test]
    fn view_mode_tokens_round_trip() {
        assert_eq!(ViewMode::parse("plan"), Some(ViewMode::Plan));
        assert_eq!(ViewMode::parse("ISO"), Some(ViewMode::Iso));
        assert_eq!(ViewMode::parse("isometrie"), Some(ViewMode::Iso));
        assert_eq!(ViewMode::parse("nope"), None);
        assert_eq!(ViewMode::Plan.token(), "plan");
        assert_eq!(ViewMode::Iso.token(), "iso");
    }

    #[test]
    fn riser_payload_round_trips() {
        let params = RiserParams {
            height_m: -1.25,
            dn_mm: 80,
        };
        let text = encode_riser_apply(&params, [1.0, 2.0, 3.0]);
        let payload = text
            .strip_prefix("SPRI_RISER_APPLY ")
            .expect("command prefix");
        let (back, point) = decode_riser_apply(payload).expect("decode");
        assert_eq!(back, params);
        assert_eq!(point, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn riser_dialog_rejects_zero_height_and_bad_dn() {
        let mut values = HashMap::new();
        values.insert("height".to_string(), DialogValue::Number(0.0));
        assert_eq!(
            riser_params_from_values(&values, &RiserParams::default()),
            Err(ParamError::Height)
        );
        values.insert("height".to_string(), DialogValue::Number(1.0));
        values.insert("dn".to_string(), DialogValue::Number(0.0));
        assert_eq!(
            riser_params_from_values(&values, &RiserParams::default()),
            Err(ParamError::Dn)
        );
    }

    #[test]
    fn drop_payload_round_trips() {
        let params = DropParams {
            k_factor_lpm_bar_n: 80.0,
            exponent: 0.5,
            min_pressure_bar: 0.5,
            type_name: "pendant".to_string(),
            active: false,
            drop_m: -0.45,
            drop_dn_mm: 25,
            arm_over_length_m: 1.2,
            arm_over_dn_mm: 32,
            density_mm_min: Some(8.5),
        };
        let text = encode_drop_apply(&params, &[[4.0, 5.0, 2.7], [6.0, 5.0, 2.7]]);
        let payload = text
            .strip_prefix("SPRI_SPRINKLER_DROP_APPLY ")
            .expect("command prefix");
        let (back, points) = decode_drop_apply(payload).expect("decode");
        assert_eq!(back, params);
        assert_eq!(points, vec![[4.0, 5.0, 2.7], [6.0, 5.0, 2.7]]);
    }

    #[test]
    fn drop_dialog_reads_the_drop_and_type() {
        let mut values = HashMap::new();
        values.insert("k".to_string(), DialogValue::Number(115.0));
        values.insert("pmin".to_string(), DialogValue::Number(1.0));
        values.insert("type".to_string(), choice(0));
        values.insert("active".to_string(), DialogValue::Bool(false));
        values.insert("drop".to_string(), DialogValue::Number(-0.6));
        values.insert("drop_dn".to_string(), DialogValue::Number(32.0));
        let params = drop_params_from_values(&values, &DropParams::default()).expect("valid drop");
        assert_eq!(params.k_factor_lpm_bar_n, 115.0);
        assert_eq!(params.min_pressure_bar, 1.0);
        assert_eq!(params.type_name, "upright");
        assert!(!params.active);
        assert_eq!(params.drop_m, -0.6);
        assert_eq!(params.drop_dn_mm, 32);
    }

    #[test]
    fn drop_dialog_rejects_non_finite_values() {
        let mut values = HashMap::new();
        values.insert("drop".to_string(), DialogValue::Number(f64::NAN));
        assert_eq!(
            drop_params_from_values(&values, &DropParams::default()),
            Err(ParamError::Drop)
        );
    }

    fn dialog_has(dialog: &DialogDef, id: &str) -> bool {
        dialog.rows.iter().any(|row| {
            row.controls.iter().any(|control| match control {
                DialogControl::Choice { id: field, .. }
                | DialogControl::Number { id: field, .. }
                | DialogControl::Text { id: field, .. }
                | DialogControl::Checkbox { id: field, .. } => field == id,
                _ => false,
            })
        })
    }

    #[test]
    fn main_sprinkler_dialog_has_the_drop_field_and_zero_keeps_the_standard_apply() {
        let mut command = IsoSprinklerCommand::new(SprinklerParams::default());
        let dialog = command.modal_dialog().expect("sprinkler dialog");
        assert!(dialog_has(&dialog, "k"));
        assert!(dialog_has(&dialog, "drop"));
        assert!(dialog_has(&dialog, "drop_dn"));

        let mut values = HashMap::new();
        values.insert("drop".to_string(), DialogValue::Number(0.0));
        values.insert("drop_dn".to_string(), DialogValue::Number(25.0));
        assert!(matches!(
            command.on_dialog_response(DialogResponse::Submitted(values)),
            CommandStep::NeedPoint
        ));
        // A pick places its sprinkler at once and the command continues.
        match command.on_point([1.0, 2.0, 3.0]) {
            CommandStep::Dispatch(payload) => {
                let line = crate::command_line::decode(&payload);
                assert!(line.starts_with("SPRI_SPRINKLER_PLACE 0|25|"), "{line}");
                assert!(!payload.contains(' '), "one token: {payload}");
            }
            other => panic!("expected an immediate placement, got {other:?}"),
        }
        assert!(matches!(command.on_enter(), CommandStep::Done));
    }

    #[test]
    fn main_sprinkler_dialog_with_a_drop_dispatches_the_drop_command() {
        let mut command = IsoSprinklerCommand::new(SprinklerParams::default());
        let mut values = HashMap::new();
        values.insert("drop".to_string(), DialogValue::Number(-0.3));
        values.insert("drop_dn".to_string(), DialogValue::Number(25.0));
        assert!(matches!(
            command.on_dialog_response(DialogResponse::Submitted(values)),
            CommandStep::NeedPoint
        ));
        match command.on_point([1.0, 2.0, 3.0]) {
            CommandStep::Dispatch(payload) => {
                let line = crate::command_line::decode(&payload);
                assert!(line.starts_with("SPRI_SPRINKLER_PLACE -0.3|25|"), "{line}");
            }
            other => panic!("expected an immediate placement with the drop, got {other:?}"),
        }
    }
}
