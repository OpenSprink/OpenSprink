//! Result display in the drawing: readable labels, a colour
//! overlay with legend, and a marker on the hydraulically critical sprinkler.
//!
//! Everything here is a regenerated, reference-only display entity stamped `kind=result`, so
//! [`remove_all`] can delete it before the next run. All numbers live in the NOD project record.

use crate::i18n::{t, tf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use ocs_plugin_api::host::acadrust::entities::{
    Circle, Line, LwPolyline, Text, TextHorizontalAlignment, TextVerticalAlignment,
};
use ocs_plugin_api::host::acadrust::types::{Color, LineWeight, Vector2, Vector3};
use ocs_plugin_api::host::{EntityType, HostApi};
use spri_geom::EntityMap;
use spri_model::{EmitterId, NodeId, Project, Results};

use crate::persist::{self, EntityStamp, ResultStamp};
use crate::setup::{command::settings_of, PluginSettings};
use crate::units::{Quantity, Units};

use super::{LABEL_HEIGHT_M, RESULT_LAYER};

/// Spray/coverage circle layer (`SPRUEHRADIUS`).
pub(crate) const COVERAGE_LAYER: &str = "SPRI-COVERAGE";
/// Below this absolute flow no flow-direction arrow is drawn (PIP-08/DIS-18).
const MIN_ARROW_FLOW_LPM: f64 = 0.01;
/// Arrow length in metres at 1:100 (`k × 0.3 × m/100`).
const ARROW_LENGTH_AT_100_M: f64 = 0.3;

// Whether labels are switched on (process state, not file state).
thread_local! {
    // Per thread: the plugin runs on one thread; parallel tests must not share it.
    static ENABLED_CELL: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(true)));
}

#[allow(non_snake_case)]
fn ENABLED() -> &'static AtomicBool {
    ENABLED_CELL.with(|cell| *cell)
}
// Colour overlay mode, see [`ColourMode`].
thread_local! {
    // Per thread: the plugin runs on one thread; parallel tests must not share it.
    static COLOUR_MODE_CELL: &'static AtomicU8 = Box::leak(Box::new(AtomicU8::new(ColourMode::Velocity as u8)));
}

#[allow(non_snake_case)]
fn COLOUR_MODE() -> &'static AtomicU8 {
    COLOUR_MODE_CELL.with(|cell| *cell)
}

/// What the colour overlay shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ColourMode {
    /// No overlay.
    Off = 0,
    /// Flow velocity in fixed classes (< 2, 2–5, 5–10, ≥ 10 m/s).
    Velocity = 1,
    /// Node pressure relative to the result range (start of each pipe).
    Pressure = 2,
    /// Pipe flow relative to the result range.
    Flow = 3,
    /// Pipe pressure loss relative to the result range (DIS-08).
    PressureLoss = 4,
    /// Water supplied / not supplied (display mode `A`).
    Supply = 5,
}

impl ColourMode {
    /// Parse a command argument: the `darstellung` letters
    /// `S`/`W`/`D`/`F`/`A` (standard, water flow, pressure loss, velocity,
    /// supplied water) plus the long names and `OFF`/`VELOCITY`/`PRESSURE`/
    /// `FLOW`/`LOSS`.
    pub fn parse(token: &str) -> Option<Self> {
        match token.to_ascii_uppercase().as_str() {
            "OFF" | "0" | "S" | "STANDARD" => Some(Self::Off),
            "VELOCITY" | "V" | "F" => Some(Self::Velocity),
            "PRESSURE" | "P" => Some(Self::Pressure),
            "FLOW" | "Q" | "W" | "WATER" => Some(Self::Flow),
            "LOSS" | "DP" | "D" | "PRESSURE_LOSS" => Some(Self::PressureLoss),
            "A" | "SUPPLY" | "SUPPLIED" => Some(Self::Supply),
            _ => None,
        }
    }

    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Velocity,
            2 => Self::Pressure,
            3 => Self::Flow,
            4 => Self::PressureLoss,
            5 => Self::Supply,
            _ => Self::Off,
        }
    }

    /// Human-readable name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => t("common.off"),
            Self::Velocity => t("labels.mode.velocity"),
            Self::Pressure => t("labels.mode.pressure"),
            Self::Flow => t("labels.mode.flow"),
            Self::PressureLoss => t("labels.pressure_loss"),
            Self::Supply => t("labels.mode.supply"),
        }
    }

    /// Command token accepted by [`ColourMode::parse`] (no spaces).
    pub fn token(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Velocity => "VELOCITY",
            Self::Pressure => "PRESSURE",
            Self::Flow => "FLOW",
            Self::PressureLoss => "LOSS",
            Self::Supply => "SUPPLY",
        }
    }
}

/// Current colour mode.
pub fn colour_mode() -> ColourMode {
    ColourMode::from_u8(COLOUR_MODE().load(Ordering::Relaxed))
}

/// Set the colour mode.
pub fn set_colour_mode(mode: ColourMode) {
    COLOUR_MODE().store(mode as u8, Ordering::Relaxed);
}

/// Current label toggle state.
pub fn enabled() -> bool {
    ENABLED().load(Ordering::Relaxed)
}

/// Reset the display state for tests (it is process state).
#[cfg(test)]
pub fn reset_for_test() {
    ENABLED().store(true, Ordering::Relaxed);
    set_colour_mode(ColourMode::Velocity);
}

/// Flip the label toggle and return the new state.
pub fn toggle() -> bool {
    !ENABLED().fetch_xor(true, Ordering::Relaxed)
}

/// Label/display settings stored in the drawing's plugin-settings record.
///
/// Old drawings simply lack the key or the newer fields; serde defaults fill
/// them in. Falling back to [`PluginSettings::default`] (not the process
/// session) keeps a drawing's display reproducible from its own record.
fn display_settings(project: &Project) -> PluginSettings {
    settings_of(project)
}

/// Model text height, falling back to the historical constant if a drawing
/// stores an unusable scale/height pair.
fn effective_label_height(settings: &PluginSettings) -> f64 {
    let height = settings.label_height_m();
    if height.is_finite() && height > 0.0 {
        height
    } else {
        LABEL_HEIGHT_M
    }
}

/// Colour-blind-safe four-step scale: blue, teal, amber, red.
const SCALE: [(u8, u8, u8); 4] = [
    (0x3B, 0x82, 0xF6),
    (0x14, 0xB8, 0xA6),
    (0xF5, 0x9E, 0x0B),
    (0xEF, 0x44, 0x44),
];
/// Overlay line weight (1/100 mm).
const OVERLAY_WEIGHT: i16 = 50;
/// Velocity class limits in m/s.
const VELOCITY_CLASSES: [f64; 3] = [2.0, 5.0, 10.0];

/// Delete every previously generated result entity.
pub fn remove_all(host: &mut dyn HostApi) -> Result<(), persist::PersistError> {
    remove_where(host, |_| true)
}

/// Remove the result display of elements erased from the drawing (`gone`:
/// ids of calculated elements no longer present). Labels of the remaining
/// elements and the node numbers stay, so the last results remain readable
/// while editing.
pub fn remove_orphans(
    host: &mut dyn HostApi,
    gone: &std::collections::BTreeSet<String>,
) -> Result<(), persist::PersistError> {
    if gone.is_empty() {
        return Ok(());
    }
    remove_where(host, |id| {
        id.is_some_and(|id| gone.contains(&id.to_string()))
    })
}

/// Remove the calculation display entities whose owner id passes `remove`,
/// in one bulk erase (a 95k-entity plan carries ~40k labels).
fn remove_where(
    host: &mut dyn HostApi,
    remove: impl Fn(Option<uuid::Uuid>) -> bool,
) -> Result<(), persist::PersistError> {
    let found = persist::find_stamped_entities(host)?;
    let mut handles = Vec::new();
    for item in found {
        if let EntityStamp::Result(stamp) = &item.stamp {
            // The fitting bodies and the drafting pipe labels are Result-stamped too but
            // owned by their features.
            if matches!(
                stamp.extra.get("display_kind").map(String::as_str),
                Some("fitting3d" | "pipe_label")
            ) {
                continue;
            }
            if remove(stamp.id) {
                handles.push(item.handle);
            }
        }
    }
    persist::remove_entities(host, &handles);
    Ok(())
}

/// One pipe as it appears in the drawing, with its result.
struct DrawnPipe {
    /// Model pipe id (the display entities carry it, so an erased pipe's
    /// labels can be removed alone).
    id: uuid::Uuid,
    a: [f64; 3],
    b: [f64; 3],
    dn: i32,
    /// Signed flow through the pipe in l/min (negative = `b` → `a`).
    flow_signed_lpm: f64,
    /// Absolute flow for the label/legend, l/min.
    flow_lpm: f64,
    velocity: f64,
    p_start_bar: f64,
    /// Total pressure loss along the pipe, bar.
    total_loss_bar: f64,
    /// Pipe length from the model (fallback: geometric length), m.
    length_m: f64,
    /// Pipe number (`R1.2`, …) as in the report; empty when unnumbered.
    number: String,
    /// `false` = the pipe lies on a floating island with no result: the
    /// overlay and flow labels stay blank.
    connected: bool,
}

/// Delete the old display and draw a fresh one.
///
/// The colour overlay, pipe labels and the critical-sprinkler ring need stored
/// results. Node numbers (`N12`) and sprinkler numbers (`S7`) only need the
/// topology, so they are drawn even before a calculation — after `SPRI_CHECK`
/// the topology comes from `gather`, and `SPRI_LABELS` still shows the numbers.
pub fn regenerate(
    host: &mut dyn HostApi,
    project: &Project,
    entity_map: &EntityMap,
) -> Result<(), persist::PersistError> {
    PENDING_REFERENCE_ONLY.with(|pending| pending.borrow_mut().clear());
    let result = regenerate_display(host, project, entity_map);
    let handles = PENDING_REFERENCE_ONLY.with(|pending| std::mem::take(&mut *pending.borrow_mut()));
    persist::mark_reference_only(host, &handles);
    result
}

fn regenerate_display(
    host: &mut dyn HostApi,
    project: &Project,
    entity_map: &EntityMap,
) -> Result<(), persist::PersistError> {
    remove_all(host)?;
    let mode = colour_mode();
    if !enabled() && mode == ColourMode::Off {
        return Ok(());
    }
    host.push_undo(t("labels.result_display"));

    let settings = display_settings(project);
    let height = effective_label_height(&settings);
    let results = project.results.as_ref();
    let pipes = results
        .map(|results| drawn_pipes(project, results, entity_map))
        .unwrap_or_default();
    let mut placed: Vec<[f64; 4]> = Vec::new(); // label boxes (x0, y0, x1, y1)

    // 1. Colour overlay + legend (results only).
    if mode != ColourMode::Off && !pipes.is_empty() {
        let (lo, hi) = value_range(&pipes, mode);
        for pipe in &pipes {
            if !pipe.connected {
                continue; // no result: no colour class
            }
            let class = colour_class(mode, pipe, lo, hi);
            let (r, g, b) = SCALE[class];
            let mut line = Line::from_points(
                Vector3::new(pipe.a[0], pipe.a[1], pipe.a[2]),
                Vector3::new(pipe.b[0], pipe.b[1], pipe.b[2]),
            );
            line.common.layer = RESULT_LAYER.to_string();
            line.common.color = Color::Rgb { r, g, b };
            line.common.line_weight = LineWeight::Value(OVERLAY_WEIGHT);
            add_display(host, EntityType::Line(line), Some(pipe.id))?;
        }
        draw_legend(host, project, &pipes, mode, lo, hi, height)?;
    }

    // 2. Flow-direction arrows (PIP-08/DIS-18), small and centred on the pipe.
    if !pipes.is_empty() {
        draw_flow_arrows(host, &pipes, settings.plot_scale)?;
    }

    // 3. Labels. Node numbers go first: they have priority over pipe labels in
    //    the collision test. Sprinkler numbers follow before any pipe label.
    if enabled() {
        if settings.label_node_numbers {
            draw_node_numbers(host, project, &mut placed, height)?;
        }
        if settings.label_sprinkler_numbers {
            draw_emitter_numbers(host, project, &mut placed, height)?;
        }
        if settings.label_node_numbers {
            draw_equipment_numbers(host, project, &mut placed, height)?;
        }

        for pipe in &pipes {
            // With the drafting pipe labels on (number, length, DN along every pipe) the
            // result label adds only the results.
            let text = if crate::features::pipe_labels::enabled(project) {
                let mut results_only = settings.clone();
                results_only.label_node_numbers = false;
                results_only.label_pipe_dn = false;
                results_only.label_pipe_length = false;
                pipe_label_text(pipe, &results_only)
            } else {
                pipe_label_text(pipe, &settings)
            };
            if text.is_empty() {
                continue;
            }
            let dx = pipe.b[0] - pipe.a[0];
            let dy = pipe.b[1] - pipe.a[1];
            let length = dx.hypot(dy);
            let text_length = text_width(&text, height);
            if length < text_length * 1.1 {
                continue; // too short to carry a readable label
            }
            // Keep text upright: flip the direction for pipes drawn right-to-left.
            let mut angle = dy.atan2(dx);
            if angle > std::f64::consts::FRAC_PI_2 || angle <= -std::f64::consts::FRAC_PI_2 {
                angle += std::f64::consts::PI;
            }
            let (s, c) = angle.sin_cos();
            // Above the pipe; with the drafting pipe labels on (label above, DN below) the
            // results go one line further below, under the DN.
            let offset = if crate::features::pipe_labels::enabled(project) {
                -height * 2.2
            } else {
                height * 0.9
            };
            let centre = [
                (pipe.a[0] + pipe.b[0]) * 0.5 - s * offset,
                (pipe.a[1] + pipe.b[1]) * 0.5 + c * offset,
                (pipe.a[2] + pipe.b[2]) * 0.5,
            ];
            let bbox = label_box(centre, text_length, height, angle);
            if overlaps_too_much(&bbox, &placed) {
                continue;
            }
            placed.push(bbox);
            add_text(
                host,
                centre,
                &text,
                angle,
                TextHorizontalAlignment::Center,
                Some(pipe.id),
                height,
            )?;
        }

        if settings.label_sprinkler_pressure {
            if let Some(results) = results {
                for (id, result) in &results.emitter {
                    let Some(position) = emitter_position(project, *id) else {
                        continue;
                    };
                    // A sprinkler on a floating island has no result:
                    // label it "not connected" instead of
                    // painting 0.00 bar · 0.0.
                    let connected = project
                        .network
                        .emitters
                        .get(id)
                        .and_then(|emitter| results.node.get(&emitter.node))
                        .is_some_and(|node| node.connected);
                    let text = if connected {
                        format!(
                            "{} · {}",
                            settings
                                .units
                                .format(Quantity::Pressure, result.pressure.bar(), 2),
                            settings
                                .units
                                .format(Quantity::Flow, result.flow.l_min(), 1)
                        )
                    } else {
                        t("status.not_connected").to_string()
                    };
                    let at = [
                        position[0] + height * 1.5,
                        position[1] - height * 1.5,
                        position[2],
                    ];
                    let width = text_width(&text, height);
                    let bbox = [
                        at[0],
                        at[1] - height * 0.5,
                        at[0] + width,
                        at[1] + height * 0.5,
                    ];
                    if overlaps_too_much(&bbox, &placed) {
                        continue;
                    }
                    placed.push(bbox);
                    add_text(
                        host,
                        at,
                        &text,
                        0.0,
                        TextHorizontalAlignment::Left,
                        Some(id.as_uuid()),
                        height,
                    )?;
                }
            }
        }
    }

    // 4. Spray/coverage circle per sprinkler.
    if enabled() && settings.label_coverage {
        draw_coverage_circles(host, project)?;
    }

    // 5. Critical sprinkler: the smallest relative flow deficit.
    if let Some(results) = results {
        if let Some((id, position)) = critical_sprinkler(project, results) {
            let mut ring = Circle::from_center_radius(
                Vector3::new(position[0], position[1], position[2]),
                height * 2.5,
            );
            ring.common.layer = RESULT_LAYER.to_string();
            let (r, g, b) = SCALE[3];
            ring.common.color = Color::Rgb { r, g, b };
            ring.common.line_weight = LineWeight::Value(OVERLAY_WEIGHT);
            add_display(host, EntityType::Circle(ring), Some(id.as_uuid()))?;
        }
    }
    Ok(())
}

/// Pipe label text from the enabled parts, in the drawing's grammar
/// `V41-2 DN 100 L=42.0m`, followed by the results `Q=… v=…` (LBL-03/LBL-04).
///
/// The pipe number leads the label when node numbers are shown: both are the identifiers that
/// tie the drawing to the calculation tables.
fn pipe_label_text(pipe: &DrawnPipe, settings: &PluginSettings) -> String {
    let units = settings.units;
    let tight = |quantity: Quantity, value: f64, decimals: usize| {
        format!(
            "{}{}",
            units.format_value(quantity, value, decimals),
            units.unit(quantity)
        )
    };
    let mut parts = Vec::new();
    if settings.label_node_numbers && !pipe.number.trim().is_empty() {
        parts.push(pipe.number.trim().to_string());
    }
    if settings.label_pipe_dn {
        parts.push(match units {
            Units::Metric => format!("DN {}", pipe.dn),
            Units::Us => units.format(Quantity::Diameter, f64::from(pipe.dn), 2),
        });
    }
    if settings.label_pipe_length {
        parts.push(format!("L={}", tight(Quantity::Length, pipe.length_m, 1)));
    }
    if settings.label_pipe_flow && pipe.connected {
        parts.push(format!(
            "Q={}",
            units.format(Quantity::Flow, pipe.flow_lpm, 0)
        ));
    }
    if settings.label_pipe_velocity && pipe.connected {
        parts.push(format!(
            "v={}",
            units.format(Quantity::Velocity, pipe.velocity, 1)
        ));
    }
    parts.join(" ")
}

/// The three arrow points (tip, wing 1, wing 2) in model space.
///
/// Tip at the pipe centre, tail `arrowLen` behind it,
/// wings `0.25 × arrowLen` either side; a negative result flow reverses the
/// direction. `None` when the flow is below [`MIN_ARROW_FLOW_LPM`] or the pipe
/// has no length.
fn arrow_points(pipe: &DrawnPipe, plot_scale: u32) -> Option<[[f64; 3]; 3]> {
    if pipe.flow_signed_lpm.abs() < MIN_ARROW_FLOW_LPM {
        return None;
    }
    let dx = pipe.b[0] - pipe.a[0];
    let dy = pipe.b[1] - pipe.a[1];
    let length = dx.hypot(dy);
    if length <= 1e-9 {
        return None;
    }
    let mut direction = [dx / length, dy / length];
    if pipe.flow_signed_lpm < 0.0 {
        direction = [-direction[0], -direction[1]];
    }
    let arrow_len = ARROW_LENGTH_AT_100_M * f64::from(plot_scale.max(1)) / 100.0;
    let wing = arrow_len * 0.25;
    let perpendicular = [-direction[1], direction[0]];
    let tip = [
        (pipe.a[0] + pipe.b[0]) * 0.5,
        (pipe.a[1] + pipe.b[1]) * 0.5,
        (pipe.a[2] + pipe.b[2]) * 0.5,
    ];
    let tail = [
        tip[0] - direction[0] * arrow_len,
        tip[1] - direction[1] * arrow_len,
        tip[2],
    ];
    Some([
        tip,
        [
            tail[0] + perpendicular[0] * wing,
            tail[1] + perpendicular[1] * wing,
            tail[2],
        ],
        [
            tail[0] - perpendicular[0] * wing,
            tail[1] - perpendicular[1] * wing,
            tail[2],
        ],
    ])
}

/// Draw one small open arrow per flowing pipe (PIP-08/DIS-18).
fn draw_flow_arrows(
    host: &mut dyn HostApi,
    pipes: &[DrawnPipe],
    plot_scale: u32,
) -> Result<(), persist::PersistError> {
    for pipe in pipes {
        let Some(points) = arrow_points(pipe, plot_scale) else {
            continue;
        };
        let mut arrow = LwPolyline::from_points(vec![
            Vector2::new(points[0][0], points[0][1]),
            Vector2::new(points[1][0], points[1][1]),
            Vector2::new(points[2][0], points[2][1]),
        ]);
        arrow.elevation = points[0][2];
        arrow.common.layer = RESULT_LAYER.to_string();
        let (r, g, b) = SCALE[2];
        arrow.common.color = Color::Rgb { r, g, b };
        arrow.common.line_weight = LineWeight::Value(OVERLAY_WEIGHT);
        add_display(host, EntityType::LwPolyline(arrow), Some(pipe.id))?;
    }
    Ok(())
}

/// Draw the spray/coverage circle per sprinkler.
///
/// Radius = √(A/π) from the sprinkler's coverage area `A` in m². The circle
/// sits on its own layer so a plan sheet can freeze/unfreeze it.
fn draw_coverage_circles(
    host: &mut dyn HostApi,
    project: &Project,
) -> Result<(), persist::PersistError> {
    for (id, emitter) in &project.network.emitters {
        let Some(area_m2) = emitter.coverage_area_m2 else {
            continue;
        };
        if !area_m2.is_finite() || area_m2 <= 0.0 {
            continue;
        }
        let Some(position) = emitter_position(project, *id) else {
            continue;
        };
        let radius_m = (area_m2 / std::f64::consts::PI).sqrt();
        let mut circle = Circle::from_center_radius(
            Vector3::new(position[0], position[1], position[2]),
            radius_m,
        );
        circle.common.layer = COVERAGE_LAYER.to_string();
        let (r, g, b) = SCALE[1];
        circle.common.color = Color::Rgb { r, g, b };
        circle.common.line_weight = LineWeight::Value(OVERLAY_WEIGHT);
        add_display(host, EntityType::Circle(circle), Some(id.as_uuid()))?;
    }
    Ok(())
}

/// Draw every node's presentation number (`N1`, `N2`, …), offset off the pipe
/// line.
///
/// Uses the model's `Node::number`: the topology builder assigns it
/// (`spri-geom/src/build.rs` `assign_node_numbers`, position order) and the
/// report prints the same text (`calc/export.rs` `raw_node`).
fn draw_node_numbers(
    host: &mut dyn HostApi,
    project: &Project,
    placed: &mut Vec<[f64; 4]>,
    height: f64,
) -> Result<(), persist::PersistError> {
    for node in project.network.nodes.values() {
        if node.number.trim().is_empty() {
            continue;
        }
        let Some(position) = node.position else {
            continue;
        };
        let offset = node_label_offset(project, node.id, height);
        let at = [
            position[0] + offset[0],
            position[1] + offset[1],
            position[2],
        ];
        let width = text_width(&node.number, height);
        let bbox = label_box(at, width, height, 0.0);
        if overlaps_too_much(&bbox, placed) {
            continue;
        }
        placed.push(bbox);
        add_text(
            host,
            at,
            &node.number,
            0.0,
            TextHorizontalAlignment::Center,
            Some(node.id.as_uuid()),
            height,
        )?;
    }
    Ok(())
}

/// Offset of a node label from its node, perpendicular to the incident pipes.
///
/// A straight pipe through a node would put its perpendicular on the pipe; a
/// 45° turn then keeps the number clear of the line and above it where the
/// geometry allows.
fn node_label_offset(project: &Project, id: NodeId, height: f64) -> [f64; 2] {
    let default = [0.0, height * 1.4];
    let Some(origin) = project
        .network
        .nodes
        .get(&id)
        .and_then(|node| node.position)
    else {
        return default;
    };
    let mut direction = [0.0_f64, 0.0];
    let mut incident = Vec::new();
    for pipe in project.network.pipes.values() {
        let other = if pipe.from == id {
            pipe.to
        } else if pipe.to == id {
            pipe.from
        } else {
            continue;
        };
        let Some(end) = project
            .network
            .nodes
            .get(&other)
            .and_then(|node| node.position)
        else {
            continue;
        };
        let dx = end[0] - origin[0];
        let dy = end[1] - origin[1];
        let length = dx.hypot(dy);
        if length <= 1e-9 {
            continue;
        }
        let unit = [dx / length, dy / length];
        direction[0] += unit[0];
        direction[1] += unit[1];
        incident.push(unit);
    }
    let length = direction[0].hypot(direction[1]);
    let (ux, uy) = if length > 1e-9 {
        (direction[0] / length, direction[1] / length)
    } else {
        (0.0, 1.0)
    };
    let mut offset = [-uy, ux];
    if offset[1] < 0.0 {
        offset = [-offset[0], -offset[1]];
    }
    // Do not lie along an incident pipe (a straight run averages to zero and
    // the default perpendicular would be the pipe direction at a crossing).
    if incident
        .iter()
        .any(|direction| (offset[0] * direction[0] + offset[1] * direction[1]).abs() > 0.8)
    {
        let (sin, cos) = std::f64::consts::FRAC_PI_4.sin_cos();
        offset = [
            offset[0] * cos - offset[1] * sin,
            offset[0] * sin + offset[1] * cos,
        ];
        if offset[1] < 0.0 {
            offset = [-offset[0], -offset[1]];
        }
    }
    [offset[0] * height * 1.4, offset[1] * height * 1.4]
}

/// Draw every emitter's number (`S1`, `S2`, …) opposite its pressure/flow
/// label: the pressure label sits lower-right, so the number goes upper-left.
fn draw_emitter_numbers(
    host: &mut dyn HostApi,
    project: &Project,
    placed: &mut Vec<[f64; 4]>,
    height: f64,
) -> Result<(), persist::PersistError> {
    for (id, emitter) in &project.network.emitters {
        if emitter.number.trim().is_empty() {
            continue;
        }
        let Some(position) = emitter_position(project, *id) else {
            continue;
        };
        let width = text_width(&emitter.number, height);
        let at = [
            position[0] - height * 1.5,
            position[1] + height * 1.5,
            position[2],
        ];
        let bbox = [
            at[0] - width,
            at[1] - height * 0.5,
            at[0],
            at[1] + height * 0.5,
        ];
        if overlaps_too_much(&bbox, placed) {
            continue;
        }
        placed.push(bbox);
        add_text(
            host,
            at,
            &emitter.number,
            0.0,
            TextHorizontalAlignment::Right,
            Some(id.as_uuid()),
            height,
        )?;
    }
    Ok(())
}

/// Valve and pump numbers, above-right of their node, with the same
/// collision skip as the other labels.
fn draw_equipment_numbers(
    host: &mut dyn HostApi,
    project: &Project,
    placed: &mut Vec<[f64; 4]>,
    height: f64,
) -> Result<(), persist::PersistError> {
    let network = &project.network;
    let valves = network.valves.values().filter_map(|valve| {
        let node = valve.from.or(valve.to)?;
        let label = if valve.label.trim().is_empty() {
            valve.number.clone()
        } else {
            format!("{} {}", valve.number, valve.label.trim())
        };
        Some((node, label, valve.id.as_uuid()))
    });
    let pumps = network.pumps.values().filter_map(|pump| {
        let node = pump.node?;
        let label = if pump.label.trim().is_empty() {
            pump.number.clone()
        } else {
            format!("{} {}", pump.number, pump.label.trim())
        };
        Some((node, label, pump.id.as_uuid()))
    });
    for (node, label, uuid) in valves.chain(pumps) {
        if label.trim().is_empty() {
            continue;
        }
        let Some(position) = network.nodes.get(&node).and_then(|node| node.position) else {
            continue;
        };
        let width = text_width(&label, height);
        let at = [
            position[0] + height * 1.5,
            position[1] + height * 1.5,
            position[2],
        ];
        let bbox = [
            at[0],
            at[1] - height * 0.5,
            at[0] + width,
            at[1] + height * 0.5,
        ];
        if overlaps_too_much(&bbox, placed) {
            continue;
        }
        placed.push(bbox);
        add_text(
            host,
            at,
            &label,
            0.0,
            TextHorizontalAlignment::Left,
            Some(uuid),
            height,
        )?;
    }
    Ok(())
}

/// The pipes with positions and results, in drawing order.
fn drawn_pipes(project: &Project, results: &Results, entity_map: &EntityMap) -> Vec<DrawnPipe> {
    let mut out = Vec::new();
    for (id, result) in &results.pipe {
        if !entity_map.pipe_entity.contains_key(id) {
            continue;
        }
        let Some(pipe) = project.network.pipes.get(id) else {
            continue;
        };
        let (Some(from), Some(to)) = (
            project.network.nodes.get(&pipe.from),
            project.network.nodes.get(&pipe.to),
        ) else {
            continue;
        };
        let (Some(a), Some(b)) = (from.position, to.position) else {
            continue;
        };
        let p_start_bar = results
            .node
            .get(&pipe.from)
            .filter(|node| node.connected)
            .map(|node| node.pressure.bar())
            .unwrap_or(0.0);
        let connected = results
            .node
            .get(&pipe.from)
            .is_some_and(|node| node.connected);
        let geometric_length_m = (b[0] - a[0]).hypot(b[1] - a[1]);
        let length_m = if pipe.length.m() > 0.0 {
            pipe.length.m()
        } else {
            geometric_length_m
        };
        out.push(DrawnPipe {
            id: id.as_uuid(),
            a,
            b,
            dn: pipe.nominal_dn,
            flow_signed_lpm: result.flow.l_min(),
            flow_lpm: super::export_formats::pipe_flow_l_min(result),
            velocity: result.velocity_m_s.abs(),
            p_start_bar,
            total_loss_bar: result.total_loss.bar(),
            length_m,
            number: pipe.number.clone(),
            connected,
        });
    }
    out
}

fn value(mode: ColourMode, pipe: &DrawnPipe) -> f64 {
    match mode {
        ColourMode::Velocity | ColourMode::Off => pipe.velocity,
        ColourMode::Pressure => pipe.p_start_bar,
        ColourMode::Flow => pipe.flow_lpm,
        ColourMode::PressureLoss => pipe.total_loss_bar,
        ColourMode::Supply => pipe.flow_lpm,
    }
}

fn value_range(pipes: &[DrawnPipe], mode: ColourMode) -> (f64, f64) {
    let lo = pipes
        .iter()
        .filter(|pipe| pipe.connected)
        .map(|p| value(mode, p))
        .fold(f64::INFINITY, f64::min);
    let hi = pipes
        .iter()
        .filter(|pipe| pipe.connected)
        .map(|p| value(mode, p))
        .fold(f64::NEG_INFINITY, f64::max);
    (lo, hi)
}

/// Colour class 0..=3: fixed classes for velocity, quartiles of the result range otherwise.
fn colour_class(mode: ColourMode, pipe: &DrawnPipe, lo: f64, hi: f64) -> usize {
    let v = value(mode, pipe);
    if mode == ColourMode::Supply {
        // Original `A`: supplied water vs. water-less pipe, from stored results.
        return if pipe.flow_lpm > 0.0 { 0 } else { 3 };
    }
    if mode == ColourMode::Velocity {
        return VELOCITY_CLASSES.iter().filter(|&&limit| v >= limit).count();
    }
    if hi - lo <= f64::EPSILON * hi.abs().max(1.0) {
        return 0;
    }
    (((v - lo) / (hi - lo) * 4.0).floor() as usize).min(3)
}

/// Legend: four colour swatches with their class text, placed below the drawing extents.
fn draw_legend(
    host: &mut dyn HostApi,
    project: &Project,
    pipes: &[DrawnPipe],
    mode: ColourMode,
    lo: f64,
    hi: f64,
    h: f64,
) -> Result<(), persist::PersistError> {
    let min_x = pipes
        .iter()
        .map(|p| p.a[0].min(p.b[0]))
        .fold(f64::INFINITY, f64::min);
    let min_y = pipes
        .iter()
        .map(|p| p.a[1].min(p.b[1]))
        .fold(f64::INFINITY, f64::min);
    let origin = [min_x, min_y - h * 6.0];
    let units = crate::units::current();
    let quantity = match mode {
        ColourMode::Velocity | ColourMode::Off => Quantity::Velocity,
        ColourMode::Pressure | ColourMode::PressureLoss => Quantity::Pressure,
        ColourMode::Flow | ColourMode::Supply => Quantity::Flow,
    };
    let unit = units.unit(quantity);
    let shown = |si: f64| units.format_compact(quantity, si, 2);
    let supplied = pipes.iter().filter(|p| p.flow_lpm > 0.0).count();
    let (labels, classes): (Vec<String>, Vec<usize>) = if mode == ColourMode::Velocity {
        (
            vec![
                format!("< {} {unit}", shown(VELOCITY_CLASSES[0])),
                format!(
                    "{}–{} {unit}",
                    shown(VELOCITY_CLASSES[0]),
                    shown(VELOCITY_CLASSES[1])
                ),
                format!(
                    "{}–{} {unit}",
                    shown(VELOCITY_CLASSES[1]),
                    shown(VELOCITY_CLASSES[2])
                ),
                format!("≥ {} {unit}", shown(VELOCITY_CLASSES[2])),
            ],
            (0..4).collect(),
        )
    } else if mode == ColourMode::Supply {
        (
            vec![
                format!("{} ({supplied})", t("labels.supplied")),
                format!("{} ({})", t("labels.not_supplied"), pipes.len() - supplied),
            ],
            vec![0, 3],
        )
    } else {
        let step = (hi - lo) / 4.0;
        (
            (0..4)
                .map(|i| {
                    format!(
                        "{:.2}–{:.2} {unit}",
                        units.to_display(quantity, lo + step * i as f64),
                        units.to_display(quantity, lo + step * (i + 1) as f64)
                    )
                })
                .collect(),
            (0..4).collect(),
        )
    };
    let _ = project;
    add_text(
        host,
        [origin[0], origin[1] + h * 1.8, 0.0],
        &tf("labels.colour", &[("name", &mode.name())]),
        0.0,
        TextHorizontalAlignment::Left,
        None,
        h,
    )?;
    for (position, (label, class)) in labels.iter().zip(classes).enumerate() {
        let x = origin[0] + position as f64 * h * 14.0;
        let (r, g, b) = SCALE[class];
        let mut swatch = Line::from_points(
            Vector3::new(x, origin[1], 0.0),
            Vector3::new(x + h * 3.0, origin[1], 0.0),
        );
        swatch.common.layer = RESULT_LAYER.to_string();
        swatch.common.color = Color::Rgb { r, g, b };
        swatch.common.line_weight = LineWeight::Value(OVERLAY_WEIGHT * 2);
        add_display(host, EntityType::Line(swatch), None)?;
        add_text(
            host,
            [x + h * 3.6, origin[1], 0.0],
            label,
            0.0,
            TextHorizontalAlignment::Left,
            None,
            h,
        )?;
    }
    Ok(())
}

/// Project min/max range echo of the quantity a colour mode shows, from the
/// stored results only (no re-solve). `None` without results or for modes
/// without a range (standard).
pub fn range_echo(project: &Project, mode: ColourMode) -> Option<String> {
    let results = project.results.as_ref()?;
    let units = crate::units::current();
    match mode {
        ColourMode::Off => None,
        ColourMode::Supply => {
            let supplied = results
                .pipe
                .values()
                .filter(|result| super::export_formats::pipe_flow_l_min(result) > 0.0)
                .count();
            Some(tf(
                "labels.range.supply",
                &[
                    ("supplied", &supplied),
                    ("dry", &(results.pipe.len() - supplied)),
                ],
            ))
        }
        ColourMode::Flow => range_line(
            "labels.range.flow",
            Quantity::Flow,
            results
                .pipe
                .values()
                .map(super::export_formats::pipe_flow_l_min),
            &units,
        ),
        ColourMode::PressureLoss => range_line(
            "labels.range.loss",
            Quantity::Pressure,
            results.pipe.values().map(|result| result.total_loss.bar()),
            &units,
        ),
        ColourMode::Velocity => range_line(
            "labels.range.velocity",
            Quantity::Velocity,
            results
                .pipe
                .values()
                .map(|result| result.velocity_m_s.abs()),
            &units,
        ),
        ColourMode::Pressure => range_line(
            "labels.range.pressure",
            Quantity::Pressure,
            results
                .node
                .values()
                .filter(|result| result.connected)
                .map(|result| result.pressure.bar()),
            &units,
        ),
    }
}

fn range_line(
    key: &'static str,
    quantity: Quantity,
    values: impl Iterator<Item = f64>,
    units: &Units,
) -> Option<String> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut count = 0usize;
    for value in values {
        if !value.is_finite() {
            continue;
        }
        lo = lo.min(value);
        hi = hi.max(value);
        count += 1;
    }
    if count == 0 {
        return None;
    }
    Some(tf(
        key,
        &[
            ("min", &units.format(quantity, lo, 2)),
            ("max", &units.format(quantity, hi, 2)),
        ],
    ))
}

/// Position of an emitter's node.
fn emitter_position(project: &Project, id: EmitterId) -> Option<[f64; 3]> {
    let emitter = project.network.emitters.get(&id)?;
    project.network.nodes.get(&emitter.node)?.position
}

/// The sprinkler with the smallest relative flow deficit.
pub(crate) fn critical_sprinkler(
    project: &Project,
    results: &Results,
) -> Option<(EmitterId, [f64; 3])> {
    let (id, _) = sprinkler_margins(project, results)
        .filter(|(id, _)| {
            project.network.emitters.get(id).is_some_and(|emitter| {
                matches!(
                    emitter.kind,
                    spri_model::EmitterKind::Sprinkler | spri_model::EmitterKind::Nozzle
                )
            })
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    emitter_position(project, id).map(|p| (id, p))
}

/// Relative flow deficit `(q_actual − q_required)/q_required` of every solved
/// emitter (dimensionless, negative = shortfall): the **one** ranking for the
/// governing ("least favourable") and most favourable sprinkler in labels,
/// panel, report and PDF.
///
/// The metric and the required flow (`max(K·p_min^n, |q_input|)`) come from
/// [`spri_calc::scenario::emitter_relative_deficit`]; this function must not
/// compute a second criterion.
pub(crate) fn sprinkler_margins<'a>(
    project: &'a Project,
    results: &'a Results,
) -> impl Iterator<Item = (EmitterId, f64)> + 'a {
    results.emitter.iter().filter_map(|(id, result)| {
        let emitter = project.network.emitters.get(id)?;
        Some((
            *id,
            spri_calc::scenario::emitter_relative_deficit(project, emitter, result)?,
        ))
    })
}

/// Approximate text width for a proportional font (0.6 × height per character).
fn text_width(text: &str, height: f64) -> f64 {
    text.chars().count() as f64 * height * 0.6
}

/// Axis-aligned bounding box of a centred, rotated label.
fn label_box(centre: [f64; 3], width: f64, height: f64, angle: f64) -> [f64; 4] {
    let (s, c) = angle.sin_cos();
    let hw = width * 0.5;
    let hh = height * 0.5;
    let ex = (hw * c).abs() + (hh * s).abs();
    let ey = (hw * s).abs() + (hh * c).abs();
    [
        centre[0] - ex,
        centre[1] - ey,
        centre[0] + ex,
        centre[1] + ey,
    ]
}

/// True if `bbox` covers more than 30 % of its area with any already placed label.
fn overlaps_too_much(bbox: &[f64; 4], placed: &[[f64; 4]]) -> bool {
    let area = (bbox[2] - bbox[0]) * (bbox[3] - bbox[1]);
    placed.iter().any(|other| {
        let w = (bbox[2].min(other[2]) - bbox[0].max(other[0])).max(0.0);
        let h = (bbox[3].min(other[3]) - bbox[1].max(other[1])).max(0.0);
        w * h > 0.3 * area
    })
}

/// Add one label `TEXT` with model text height `height_m` (DIS-12).
fn add_text(
    host: &mut dyn HostApi,
    at: [f64; 3],
    text: &str,
    rotation_rad: f64,
    align: TextHorizontalAlignment,
    id: Option<uuid::Uuid>,
    height_m: f64,
) -> Result<(), persist::PersistError> {
    let mut label = Text::with_value(text, Vector3::new(at[0], at[1], at[2]));
    label.common.layer = RESULT_LAYER.to_string();
    label.height = height_m;
    // Plan rotation. `SPRI_VIEW` re-orients the existing texts in place
    // (`iso::orient_label_texts`), so a label created later in iso is rotated
    // on the next view change; never add the corner offset here (it would be
    // applied twice).
    label.rotation = rotation_rad;
    label.style = crate::setup::TEXT_STYLE.to_string();
    label.horizontal_alignment = align;
    label.vertical_alignment = TextVerticalAlignment::Middle;
    add_display(host, EntityType::Text(label), id)
}

/// Add a reference-only display entity and stamp it as a result entity.
fn add_display(
    host: &mut dyn HostApi,
    entity: EntityType,
    id: Option<uuid::Uuid>,
) -> Result<(), persist::PersistError> {
    // Built from the model (metres); a millimetre drawing needs it in mm.
    let mut entity = entity;
    crate::drawing_units::entity_from_metres(
        &mut entity,
        crate::drawing_units::units_per_metre(host),
    );
    let handle = host.add_entity(entity);
    if handle.is_null() {
        return Err(persist::PersistError::HostRefused {
            operation: "add result display entity",
        });
    }
    // Best effort: hosts without the overlay flag still show the entity. Marked at the
    // end of `regenerate` (see `persist::mark_reference_only`).
    PENDING_REFERENCE_ONLY.with(|pending| pending.borrow_mut().push(handle));
    let stamp = EntityStamp::Result(ResultStamp {
        id,
        extra: Default::default(),
    });
    persist::write_stamp(host, handle, &stamp)
}

thread_local! {
    /// Display entities added by the running `regenerate`, marked reference-only at its end.
    static PENDING_REFERENCE_ONLY: std::cell::RefCell<Vec<ocs_plugin_api::host::Handle>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
mod display_tests {
    use super::*;

    fn drawn(velocity: f64, loss_bar: f64, flow_lpm: f64) -> DrawnPipe {
        DrawnPipe {
            id: uuid::Uuid::nil(),
            a: [0.0; 3],
            b: [10.0, 0.0, 0.0],
            dn: 50,
            flow_signed_lpm: flow_lpm,
            flow_lpm: flow_lpm.abs(),
            velocity,
            p_start_bar: 0.0,
            total_loss_bar: loss_bar,
            length_m: 10.0,
            number: "R1.2".to_string(),
            connected: true,
        }
    }

    #[test]
    fn velocity_classes_follow_fixed_limits() {
        let classes: Vec<usize> = [0.5, 2.0, 4.9, 5.0, 9.9, 10.0, 25.0]
            .iter()
            .map(|&v| colour_class(ColourMode::Velocity, &drawn(v, 0.0, 0.0), 0.0, 0.0))
            .collect();
        assert_eq!(classes, vec![0, 1, 1, 2, 2, 3, 3]);
    }

    #[test]
    fn pressure_loss_classes_use_the_loss_range() {
        let pipes = [
            drawn(1.0, 0.10, 100.0),
            drawn(1.0, 0.20, 100.0),
            drawn(1.0, 0.30, 100.0),
            drawn(1.0, 0.40, 100.0),
        ];
        let (lo, hi) = value_range(&pipes, ColourMode::PressureLoss);
        assert!((lo - 0.10).abs() < 1e-12);
        assert!((hi - 0.40).abs() < 1e-12);
        let classes: Vec<usize> = pipes
            .iter()
            .map(|pipe| colour_class(ColourMode::PressureLoss, pipe, lo, hi))
            .collect();
        assert_eq!(classes, vec![0, 1, 2, 3]);
    }

    #[test]
    fn a_floating_pipe_has_no_colour_value_and_no_flow_label() {
        // A disconnected pipe must not enter the colour range
        // and its label must not print the held 0 flow/velocity.
        let connected = drawn(1.0, 0.40, 100.0);
        let mut floating = drawn(9.9, 100.0, 900.0);
        floating.connected = false;
        let pipes = [connected, floating];
        let (lo, hi) = value_range(&pipes, ColourMode::PressureLoss);
        assert!((lo - 0.40).abs() < 1e-12, "lo {lo}");
        assert!((hi - 0.40).abs() < 1e-12, "hi {hi}");

        let settings = PluginSettings {
            label_pipe_flow: true,
            label_pipe_velocity: true,
            ..PluginSettings::default()
        };
        let text = pipe_label_text(&pipes[1], &settings);
        assert!(!text.contains("l/min"), "{text}");
        assert!(!text.contains("m/s"), "{text}");
    }

    #[test]
    fn worst_sprinkler_ranks_by_relative_flow_deficit_not_pressure() {
        // S1 is short by 20 % at 1.0 bar; S2 delivers 25 % more at 0.5 bar.
        // The old pressure margin picked S2 (lower pressure); the deficit
        // criterion picks S1.
        let mut project = Project::new();
        let mut s1 = spri_model::Emitter::new(
            spri_model::EmitterId::new(),
            "S1",
            spri_model::EmitterKind::Sprinkler,
            spri_model::NodeId::new(),
        );
        s1.min_pressure = Some(spri_model::Pressure::from_bar(1.0));
        let mut s2 = s1.clone();
        s2.id = spri_model::EmitterId::new();
        s2.number = "S2".to_string();
        s2.min_pressure = Some(spri_model::Pressure::from_bar(1.0));
        let (id1, id2) = (s1.id, s2.id);
        project.network.insert_emitter(s1);
        project.network.insert_emitter(s2);

        let mut results = Results::new("relative-deficit-test");
        results.emitter.insert(
            id1,
            spri_model::results::EmitterResult {
                flow: spri_model::Flow::from_l_min(64.0),
                pressure: spri_model::Pressure::from_bar(1.0),
                connected: true,
            },
        );
        results.emitter.insert(
            id2,
            spri_model::results::EmitterResult {
                flow: spri_model::Flow::from_l_min(100.0),
                pressure: spri_model::Pressure::from_bar(0.5),
                connected: true,
            },
        );

        let margins: Vec<(EmitterId, f64)> = sprinkler_margins(&project, &results).collect();
        let worst = margins
            .iter()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .copied()
            .expect("two ranked emitters");
        assert_eq!(worst.0, id1, "S1 has the largest relative shortfall");
        // K = 80 l/min·bar^0.5 at p_min = 1 bar → q_req = 80 l/min.
        assert!((worst.1 - (64.0 - 80.0) / 80.0).abs() < 1e-12);
    }

    #[test]
    fn flow_arrow_follows_the_result_sign() {
        let positive = arrow_points(&drawn(1.0, 0.0, 100.0), 100).expect("arrow");
        let negative = arrow_points(&drawn(1.0, 0.0, -100.0), 100).expect("arrow");
        // Tip at the pipe centre, tail towards a for positive flow.
        assert!((positive[0][0] - 5.0).abs() < 1e-12);
        assert!(positive[1][0] < positive[0][0], "tail behind the tip");
        assert!(negative[1][0] > negative[0][0], "reversed flow");
        assert!(arrow_points(&drawn(1.0, 0.0, 0.005), 100).is_none());
    }

    #[test]
    fn arrow_length_scales_with_the_plot_scale() {
        let at_100 = arrow_points(&drawn(1.0, 0.0, 100.0), 100).expect("arrow");
        let at_50 = arrow_points(&drawn(1.0, 0.0, 100.0), 50).expect("arrow");
        let len_100 = at_100[0][0] - at_100[1][0];
        let len_50 = at_50[0][0] - at_50[1][0];
        assert!((len_100 - 0.3).abs() < 1e-12);
        assert!((len_50 - 0.15).abs() < 1e-12);
    }

    #[test]
    fn label_text_height_follows_the_plot_scale() {
        let at_50 = PluginSettings {
            plot_scale: 50,
            ..PluginSettings::default()
        };
        assert!((at_50.label_height_m() - 0.1).abs() < 1e-12);
        let at_100 = PluginSettings {
            plot_scale: 100,
            ..PluginSettings::default()
        };
        assert!((at_100.label_height_m() - 0.2).abs() < 1e-12);
    }

    #[test]
    fn pipe_label_parts_follow_the_toggles() {
        let mut settings = PluginSettings::default();
        let pipe = drawn(1.5, 0.2, 120.0);
        let all = pipe_label_text(&pipe, &settings);
        assert_eq!(all, "R1.2 DN 50 L=10.0m Q=120 l/min v=1.5 m/s");
        settings.label_node_numbers = false;
        settings.label_pipe_dn = false;
        settings.label_pipe_flow = false;
        settings.label_pipe_velocity = false;
        assert_eq!(pipe_label_text(&pipe, &settings), "L=10.0m");
        settings.label_pipe_length = false;
        assert!(pipe_label_text(&pipe, &settings).is_empty());
    }

    #[test]
    fn rotated_label_boxes_and_overlap() {
        let horizontal = label_box([0.0, 0.0, 0.0], 4.0, 0.2, 0.0);
        assert!((horizontal[2] - horizontal[0] - 4.0).abs() < 1e-12);
        let vertical = label_box([0.0, 0.0, 0.0], 4.0, 0.2, std::f64::consts::FRAC_PI_2);
        assert!((vertical[3] - vertical[1] - 4.0).abs() < 1e-9);
        assert!(overlaps_too_much(&horizontal, &[horizontal]));
        assert!(!overlaps_too_much(&horizontal, &[[10.0, 10.0, 12.0, 11.0]]));
    }

    #[test]
    fn colour_mode_parses_command_arguments() {
        assert_eq!(ColourMode::parse("v"), Some(ColourMode::Velocity));
        assert_eq!(ColourMode::parse("PRESSURE"), Some(ColourMode::Pressure));
        assert_eq!(ColourMode::parse("off"), Some(ColourMode::Off));
        assert_eq!(ColourMode::parse("LOSS"), Some(ColourMode::PressureLoss));
        assert_eq!(ColourMode::parse("x"), None);
    }

    #[test]
    fn display_mode_letters_map_to_the_five_modes() {
        assert_eq!(ColourMode::parse("S"), Some(ColourMode::Off));
        assert_eq!(ColourMode::parse("W"), Some(ColourMode::Flow));
        assert_eq!(ColourMode::parse("D"), Some(ColourMode::PressureLoss));
        assert_eq!(ColourMode::parse("F"), Some(ColourMode::Velocity));
        assert_eq!(ColourMode::parse("A"), Some(ColourMode::Supply));
        // The stored mode round-trips through the command token.
        for mode in [
            ColourMode::Off,
            ColourMode::Flow,
            ColourMode::PressureLoss,
            ColourMode::Velocity,
            ColourMode::Supply,
        ] {
            assert_eq!(ColourMode::parse(mode.token()), Some(mode));
        }
    }

    #[test]
    fn range_echo_reads_the_stored_results_only() {
        use spri_model::{Flow, PipeId, PipeResult, Pressure, Project, Results};
        let mut project = Project::new();
        let mut results = Results::default();
        results.pipe.insert(
            PipeId::new(),
            PipeResult {
                flow: Flow::from_l_min(120.0),
                velocity_m_s: 1.5,
                friction_loss: Pressure::from_bar(0.1),
                static_loss: Pressure::zero(),
                total_loss: Pressure::from_bar(0.25),
            },
        );
        results.pipe.insert(
            PipeId::new(),
            PipeResult {
                flow: Flow::from_l_min(0.0),
                velocity_m_s: 0.5,
                friction_loss: Pressure::from_bar(0.02),
                static_loss: Pressure::zero(),
                total_loss: Pressure::from_bar(0.05),
            },
        );
        project.results = Some(results);

        let flow = range_echo(&project, ColourMode::Flow).expect("flow range");
        assert!(flow.contains("Minimum/maximum water flow"), "{flow}");
        assert!(flow.contains("0.00 l/min"), "{flow}");
        assert!(flow.contains("120"), "{flow}");
        let supply = range_echo(&project, ColourMode::Supply).expect("supply echo");
        assert!(
            supply.contains("Supplied pipes: 1, not supplied: 1"),
            "{supply}"
        );
        assert!(range_echo(&project, ColourMode::Off).is_none());
        assert!(range_echo(&Project::new(), ColourMode::Flow).is_none());
    }

    fn node(network: &mut spri_model::Network, number: &str, at: [f64; 3]) -> NodeId {
        let id = NodeId::new();
        let mut value = spri_model::Node::new(id, number);
        value.position = Some(at);
        network.insert_node(value);
        id
    }

    fn pipe(network: &mut spri_model::Network, from: NodeId, to: NodeId) {
        let mut value = spri_model::Pipe::new(
            spri_model::PipeId::new(),
            "R1",
            from,
            to,
            spri_model::PipeRole::Strangrohr,
        );
        value.length = spri_model::Length::from_m(10.0);
        network.insert_pipe(value);
    }

    #[test]
    fn node_label_offset_keeps_the_number_off_the_pipe() {
        let mut project = Project::new();
        let a = node(&mut project.network, "N1", [0.0, 0.0, 0.0]);
        let b = node(&mut project.network, "N2", [10.0, 0.0, 0.0]);
        pipe(&mut project.network, a, b);
        let offset = node_label_offset(&project, a, 0.2);
        assert!(
            offset[0].abs() < 1e-9,
            "no shift along the pipe: {offset:?}"
        );
        assert!(offset[1] > 0.0, "label above the pipe: {offset:?}");

        // A straight run split at the node: perpendicular to the pipe would be
        // along the second segment, so it turns 45°.
        let c = node(&mut project.network, "N3", [-10.0, 0.0, 0.0]);
        pipe(&mut project.network, c, a);
        let offset = node_label_offset(&project, a, 0.2);
        assert!(offset[1] > 0.0, "above the run: {offset:?}");
        assert!((offset[0].abs() - offset[1].abs()).abs() < 1e-9);
    }
}
