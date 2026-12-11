//! Cover an area with sprinklers (`SPRI_LAYOUT`, `autosprink`: "Fläche mit Sprinklern
//! belegen", laying-data dialog).
//!
//! The laying rules:
//!
//! * the boundary is a closed polyline without arcs; the laying direction (X/Y) is turned onto
//!   local +X and the boundary's bounding box moved to the origin;
//! * with the wall clearance `W`, the usable extent is `Wx = width − 2W`, `Wy = height − 2W`;
//!   `nX = ceil(Wx / Dmax)`, `nY = ceil(Wy / Smax)`; spacings `dX = Wx / nX` (along the branch)
//!   and `dY = Wy / nY` (between branches), so the spacing never exceeds the maximum;
//! * a spacing below its minimum is reported (the dialog asks OK/Cancel);
//! * "Square/rectangular": the grid `(W + i·dX, W + j·dY)`, `i = 0..=nX`, `j = 0..=nY`, kept when inside the
//!   boundary; "Staggered" adds the half-offset grid and four edge lines at `W/2` from the box;
//! * every row (same y) becomes one branch pipe from a feed point `W` outside the boundary,
//!   through the row's sprinklers in x order.
//!
//! The dialog shows the boundary, the sprinklers and the branch pipes as a preview, with the
//! resulting spacings; Apply draws them with the normal sprinkler and pipe commands' code.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;

use ocs_plugin_api::dialog::{
    DialogActionResponse, DialogControl, DialogDef, DialogEvent, DialogResponse, DialogRow,
    DialogValue, TextStyle,
};
use ocs_plugin_api::host::{CommandStep, EntityType, Handle, HostApi, InteractiveCommand};

use super::{Feature, Group, Tool};
use crate::calc::chart::SVG_FONTS;
use crate::draw::pipes::{
    apply_pipe_run_with_fittings, pipe_dialog, pipe_params_from_values, PipeFittings, PipeParams,
};
use crate::draw::symbols::{
    apply_sprinklers, sprinkler_dialog, sprinkler_params_from_values, SprinklerParams,
    SPRINKLER_TYPES,
};
use crate::i18n::{t, tf};

/// Feature registration (ribbon group Draw).
pub static FEATURE: Feature = Feature {
    name: "layout",
    commands: &["SPRI_LAYOUT", "SPRI_LAYOUT_DIALOG", "SPRI_LAYOUT_APPLY"],
    dispatch,
    tools: &[Tool {
        group: Group::Draw,
        command: "SPRI_LAYOUT",
        label: "ribbon.layout",
        icon: include_bytes!("../../icons/layout.svg"),
        large: false,
    }],
};

/// The laying data (Verlegedaten).
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutSettings {
    /// `false` = Normal, `true` = Shifted (Versetzt).
    pub shifted: bool,
    /// Wall clearance W, m.
    pub wall_m: f64,
    /// Spacing between branches S (min, max), m.
    pub s_m: (f64, f64),
    /// Spacing along a branch D (min, max), m.
    pub d_m: (f64, f64),
    /// Laying (branch pipe) direction in plan.
    pub direction: [f64; 2],
    /// Sprinkler K factor, l/min·bar^-0.5.
    pub k_factor: f64,
    /// Sprinkler type (index into [`SPRINKLER_TYPES`]).
    pub sprinkler_type: usize,
    /// Minimum sprinkler pressure, bar.
    pub min_pressure_bar: f64,
    /// Branch pipe DN, mm.
    pub dn_mm: i32,
}

impl Default for LayoutSettings {
    /// The defaults: Normal, W 1.5, S 2–4, D 2–3, direction +X.
    fn default() -> Self {
        Self {
            shifted: false,
            wall_m: 1.5,
            s_m: (2.0, 4.0),
            d_m: (2.0, 3.0),
            direction: [1.0, 0.0],
            k_factor: 80.0,
            sprinkler_type: 1,
            min_pressure_bar: 0.5,
            dn_mm: 25,
        }
    }
}

fn last_settings() -> &'static Mutex<LayoutSettings> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static LAST: &'static std::sync::Mutex<LayoutSettings> =
            Box::leak(Box::new(std::sync::Mutex::new(LayoutSettings::default())));
    }
    LAST.with(|cell| *cell)
}

/// The computed layout in drawing coordinates (plan).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    /// Sprinkler positions.
    pub sprinklers: Vec<[f64; 2]>,
    /// Branch pipes: feed point, then the row's sprinklers in order.
    pub rows: Vec<Vec<[f64; 2]>>,
    /// Actual spacing along the branch (dX) and between branches (dY), m.
    pub spacing: (f64, f64),
    /// Spacings below the minimum: (which, minimum, actual); "D" or "S".
    pub warnings: Vec<(&'static str, f64, f64)>,
}

/// Ray-casting point-in-polygon test (`pointInPoly`), boundary inclusive within
/// `tolerance`.
fn inside(polygon: &[[f64; 2]], point: [f64; 2]) -> bool {
    const TOLERANCE: f64 = 1e-6;
    let n = polygon.len();
    // On an edge counts as inside.
    for i in 0..n {
        let a = polygon[i];
        let b = polygon[(i + 1) % n];
        let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
        let length = ex.hypot(ey);
        if length > 0.0 {
            let cross = (ex * (point[1] - a[1]) - ey * (point[0] - a[0])).abs() / length;
            let dot = (point[0] - a[0]) * ex + (point[1] - a[1]) * ey;
            if cross < TOLERANCE && dot >= -TOLERANCE && dot <= length * length + TOLERANCE {
                return true;
            }
        }
    }
    let mut result = false;
    let mut j = n - 1;
    for i in 0..n {
        let (pi, pj) = (polygon[i], polygon[j]);
        if (pi[1] > point[1]) != (pj[1] > point[1])
            && point[0] < (pj[0] - pi[0]) * (point[1] - pi[1]) / (pj[1] - pi[1]) + pi[0]
        {
            result = !result;
        }
        j = i;
    }
    result
}

/// Compute the layout of `settings` inside `boundary` (closed, at least three vertices).
pub fn compute(boundary: &[[f64; 2]], settings: &LayoutSettings) -> Result<Layout, String> {
    if boundary.len() < 3 {
        return Err(t("layout.boundary_points").to_string());
    }
    let [dx0, dy0] = settings.direction;
    let length = dx0.hypot(dy0);
    if !(length.is_finite() && length > 0.0) {
        return Err(t("layout.direction_zero").to_string());
    }
    let (s_min, s_max) = settings.s_m;
    let (d_min, d_max) = settings.d_m;
    let wall = settings.wall_m;
    if !(s_max > 0.0 && d_max > 0.0 && wall >= 0.0) {
        return Err(t("layout.spacing_positive").to_string());
    }
    // Turn the laying direction onto +X, then move the box minimum to the origin.
    let (cos, sin) = (dx0 / length, dy0 / length);
    let to_local = |p: [f64; 2]| [p[0] * cos + p[1] * sin, -p[0] * sin + p[1] * cos];
    let to_world = |p: [f64; 2]| [p[0] * cos - p[1] * sin, p[0] * sin + p[1] * cos];
    let local: Vec<[f64; 2]> = boundary.iter().copied().map(to_local).collect();
    let min_x = local.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let min_y = local.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let polygon: Vec<[f64; 2]> = local.iter().map(|p| [p[0] - min_x, p[1] - min_y]).collect();
    let max_x = polygon.iter().map(|p| p[0]).fold(0.0, f64::max);
    let max_y = polygon.iter().map(|p| p[1]).fold(0.0, f64::max);
    let wx = max_x - 2.0 * wall;
    let wy = max_y - 2.0 * wall;
    if wx < 0.0 || wy < 0.0 {
        return Err(t("layout.too_small").to_string());
    }
    let nx = ((wx / d_max).ceil() as usize).max(1);
    let ny = ((wy / s_max).ceil() as usize).max(1);
    let (dx, dy) = (wx / nx as f64, wy / ny as f64);
    let mut warnings = Vec::new();
    const TOLERANCE: f64 = 1e-9;
    if wy > 0.0 && dy < s_min - TOLERANCE {
        warnings.push(("S", s_min, dy));
    }
    if wx > 0.0 && dx < d_min - TOLERANCE {
        warnings.push(("D", d_min, dx));
    }
    let mut points = Vec::new();
    let mut push = |point: [f64; 2]| {
        if inside(&polygon, point)
            && !points
                .iter()
                .any(|other: &[f64; 2]| (other[0] - point[0]).hypot(other[1] - point[1]) < 1e-6)
        {
            points.push(point);
        }
    };
    for i in 0..=nx {
        for j in 0..=ny {
            push([wall + i as f64 * dx, wall + j as f64 * dy]);
        }
    }
    if settings.shifted {
        for i in 0..nx {
            for j in 0..ny {
                push([
                    wall + dx / 2.0 + i as f64 * dx,
                    wall + dy / 2.0 + j as f64 * dy,
                ]);
            }
        }
        for i in 0..nx {
            let x = wall + dx / 2.0 + i as f64 * dx;
            push([x, wall / 2.0]);
            push([x, max_y - wall / 2.0]);
        }
        for j in 0..ny {
            let y = wall + dy / 2.0 + j as f64 * dy;
            push([wall / 2.0, y]);
            push([max_x - wall / 2.0, y]);
        }
    }
    // Rows by y: feed point W left of the boundary, then the sprinklers by x.
    let mut rows: BTreeMap<i64, Vec<[f64; 2]>> = BTreeMap::new();
    for point in &points {
        rows.entry((point[1] * 1e6).round() as i64)
            .or_default()
            .push(*point);
    }
    let back = |p: [f64; 2]| to_world([p[0] + min_x, p[1] + min_y]);
    let rows = rows
        .into_values()
        .map(|mut row| {
            row.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let y = row[0][1];
            std::iter::once([-wall, y])
                .chain(row)
                .map(back)
                .collect::<Vec<_>>()
        })
        .collect();
    Ok(Layout {
        sprinklers: points.into_iter().map(back).collect(),
        rows,
        spacing: (dx, dy),
        warnings,
    })
}

// -------------------------------------------------------------------------------------------------
// Commands
// -------------------------------------------------------------------------------------------------

fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let (name, rest) = match cmd.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (cmd.trim(), ""),
    };
    match name {
        "SPRI_LAYOUT" => crate::interactive::start(host, Box::new(BoundaryPick)),
        "SPRI_LAYOUT_DIALOG" => match rest.parse::<u64>() {
            Ok(handle) => match boundary_of(host, Handle::new(handle)) {
                Ok(boundary) => {
                    let settings = last_settings()
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clone();
                    let (sprinkler, pipe) = layout_data()
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clone();
                    crate::interactive::start(
                        host,
                        Box::new(LayoutCommand {
                            handle,
                            boundary,
                            settings,
                            error: None,
                            open: true,
                            page: Page::Main,
                            sprinkler,
                            pipe,
                        }),
                    );
                }
                Err(error) => {
                    host.push_error(&format!("SPRI_LAYOUT: {error}"));
                    crate::interactive::start(host, Box::new(BoundaryPick));
                }
            },
            Err(_) => host.push_error(t("layout.pick_boundary")),
        },
        "SPRI_LAYOUT_APPLY" => {
            if let Err(error) = apply(host, rest) {
                host.push_error(&format!("SPRI_LAYOUT: {error}"));
            }
        }
        _ => return false,
    }
    true
}

/// The closed polyline's vertices in plan (metres), without the duplicated closing vertex.
fn boundary_of(host: &dyn HostApi, handle: Handle) -> Result<Vec<[f64; 2]>, String> {
    let mpu = crate::drawing_units::metres_per_unit(host);
    let Some(EntityType::LwPolyline(polyline)) = host.document().get_entity(handle) else {
        return Err(t("layout.not_a_polyline").to_string());
    };
    if polyline
        .vertices
        .iter()
        .any(|vertex| vertex.bulge.abs() > 1e-9)
    {
        return Err(t("layout.no_arcs").to_string());
    }
    let mut points: Vec<[f64; 2]> = polyline
        .vertices
        .iter()
        .map(|vertex| [vertex.location.x * mpu, vertex.location.y * mpu])
        .collect();
    if points.len() > 1 {
        let (first, last) = (points[0], points[points.len() - 1]);
        if (first[0] - last[0]).hypot(first[1] - last[1]) < 1e-6 {
            points.pop();
        }
    }
    if points.len() < 3 {
        return Err(t("layout.boundary_points").to_string());
    }
    if !polyline.is_closed {
        let (first, last) = (points[0], points[points.len() - 1]);
        if (first[0] - last[0]).hypot(first[1] - last[1]) > 1e-6 {
            return Err(t("layout.not_closed").to_string());
        }
    }
    Ok(points)
}

/// Pick the boundary polyline.
struct BoundaryPick;

impl InteractiveCommand for BoundaryPick {
    fn prompt(&self) -> String {
        t("layout.pick_boundary").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        match handles.first() {
            Some(handle) => {
                crate::command_line::dispatch(format!("SPRI_LAYOUT_DIALOG {}", handle.value()))
            }
            None => CommandStep::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }
}

/// The laying-data dialog over a picked boundary.
/// The full sprinkler and branch-pipe data of the next layout (set through the laying-data
/// shortcuts, i.e. the sprinkler and pipe dialogs). The layout dialog's K, type,
/// minimum pressure and DN override these.
fn layout_data() -> &'static Mutex<(SprinklerParams, PipeParams)> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static DATA: &'static Mutex<(SprinklerParams, PipeParams)> =
            Box::leak(Box::new(Mutex::new((SprinklerParams::default(), PipeParams::default()))));
    }
    DATA.with(|cell| *cell)
}

/// Which page the laying-data window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Main,
    Sprinkler,
    Pipe,
}

pub struct LayoutCommand {
    handle: u64,
    boundary: Vec<[f64; 2]>,
    settings: LayoutSettings,
    error: Option<String>,
    open: bool,
    page: Page,
    sprinkler: SprinklerParams,
    pipe: PipeParams,
}

impl LayoutCommand {
    /// The sprinkler data with the layout dialog's K, type and minimum pressure.
    fn sprinkler_now(&self) -> SprinklerParams {
        SprinklerParams {
            k_factor_lpm_bar_n: self.settings.k_factor,
            min_pressure_bar: self.settings.min_pressure_bar,
            type_name: SPRINKLER_TYPES
                .get(self.settings.sprinkler_type)
                .copied()
                .unwrap_or("pendant")
                .to_string(),
            ..self.sprinkler.clone()
        }
    }

    /// The branch-pipe data with the layout dialog's DN.
    fn pipe_now(&self) -> PipeParams {
        PipeParams {
            dn_mm: self.settings.dn_mm,
            ..self.pipe.clone()
        }
    }

    /// Leave a data page: take its values (`None` = cancelled) and return to the main page.
    fn close_page(&mut self, values: Option<&std::collections::HashMap<String, DialogValue>>) {
        match (self.page, values) {
            (Page::Sprinkler, Some(values)) => {
                match sprinkler_params_from_values(values, &self.sprinkler_now()) {
                    Ok(params) => {
                        self.settings.k_factor = params.k_factor_lpm_bar_n;
                        self.settings.min_pressure_bar = params.min_pressure_bar;
                        if let Some(index) = SPRINKLER_TYPES
                            .iter()
                            .position(|name| *name == params.type_name)
                        {
                            self.settings.sprinkler_type = index;
                        }
                        self.sprinkler = params;
                    }
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
            (Page::Pipe, Some(values)) => {
                let params = pipe_params_from_values(values, &self.pipe_now());
                self.settings.dn_mm = params.dn_mm;
                self.pipe = params;
            }
            _ => {}
        }
        self.page = Page::Main;
    }

    fn read(&mut self, values: &std::collections::HashMap<String, DialogValue>) {
        let number = |id: &str| match values.get(id) {
            Some(DialogValue::Number(value)) if value.is_finite() => Some(*value),
            _ => None,
        };
        let s = &mut self.settings;
        if let Some(DialogValue::Choice { index, .. }) = values.get("laying") {
            s.shifted = *index == 1;
        }
        if let Some(value) = number("wall") {
            s.wall_m = value;
        }
        if let Some(value) = number("s_min") {
            s.s_m.0 = value;
        }
        if let Some(value) = number("s_max") {
            s.s_m.1 = value;
        }
        if let Some(value) = number("d_min") {
            s.d_m.0 = value;
        }
        if let Some(value) = number("d_max") {
            s.d_m.1 = value;
        }
        if let Some(value) = number("dir_x") {
            s.direction[0] = value;
        }
        if let Some(value) = number("dir_y") {
            s.direction[1] = value;
        }
        if let Some(value) = number("k") {
            s.k_factor = value;
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("sprinkler_type") {
            s.sprinkler_type = *index;
        }
        if let Some(value) = number("p_min") {
            s.min_pressure_bar = value;
        }
        if let Some(dn) = crate::dialog_values::dn_value(values, "dn", crate::units::current()) {
            s.dn_mm = dn;
        }
    }

    fn dialog(&self) -> DialogDef {
        match self.page {
            Page::Sprinkler => {
                let mut dialog = sprinkler_dialog(&self.sprinkler_now());
                dialog.title = t("layout.sprinkler_data").to_string();
                return dialog
                    .submit_label(t("layout.back"))
                    .cancel_label(t("common.cancel"));
            }
            Page::Pipe => {
                let mut dialog = pipe_dialog(&self.pipe_now());
                dialog.title = t("layout.pipe_data").to_string();
                return dialog
                    .submit_label(t("layout.back"))
                    .cancel_label(t("common.cancel"));
            }
            Page::Main => {}
        }
        let s = &self.settings;
        let layout = compute(&self.boundary, s);
        let number = |id: &str, key: &'static str, value: f64, step: f64| DialogControl::Number {
            id: id.to_string(),
            label: t(key).to_string(),
            default: value,
            min: Some(0.0),
            max: None,
            step: Some(step),
        };
        let mut dialog = DialogDef::new(t("layout.title"))
            .width(760.0)
            .submit_label(t("layout.apply"))
            .cancel_label(t("common.cancel"));
        if let Some(error) = &self.error {
            dialog = dialog.with_control(DialogControl::StyledText {
                text: error.clone(),
                style: TextStyle::Danger,
                align_h: None,
            });
        }
        dialog = dialog
            .with_control(DialogControl::Choice {
                id: "laying".to_string(),
                label: t("layout.laying_type").to_string(),
                options: vec![
                    t("layout.normal").to_string(),
                    t("layout.shifted").to_string(),
                ],
                default_index: usize::from(s.shifted),
            })
            .with_row(DialogRow::new(vec![
                number("wall", "layout.wall", s.wall_m, 0.1),
                number("s_min", "layout.s_min", s.s_m.0, 0.1),
                number("s_max", "layout.s_max", s.s_m.1, 0.1),
                number("d_min", "layout.d_min", s.d_m.0, 0.1),
                number("d_max", "layout.d_max", s.d_m.1, 0.1),
            ]))
            .with_row(DialogRow::new(vec![
                DialogControl::Number {
                    id: "dir_x".to_string(),
                    label: t("layout.dir_x").to_string(),
                    default: s.direction[0],
                    min: None,
                    max: None,
                    step: Some(1.0),
                },
                DialogControl::Number {
                    id: "dir_y".to_string(),
                    label: t("layout.dir_y").to_string(),
                    default: s.direction[1],
                    min: None,
                    max: None,
                    step: Some(1.0),
                },
            ]))
            .with_row(DialogRow::new(vec![
                number("k", "layout.k", s.k_factor, 1.0),
                DialogControl::Choice {
                    id: "sprinkler_type".to_string(),
                    label: t("layout.sprinkler_type").to_string(),
                    options: SPRINKLER_TYPES
                        .iter()
                        .map(|name| {
                            match *name {
                                "upright" => t("symbols.type.upright"),
                                "sidewall" => t("symbols.type.sidewall"),
                                _ => t("symbols.type.pendant"),
                            }
                            .to_string()
                        })
                        .collect(),
                    default_index: s.sprinkler_type.min(SPRINKLER_TYPES.len() - 1),
                },
                number("p_min", "layout.p_min", s.min_pressure_bar, 0.1),
                crate::dialog_values::dn_choice(
                    "dn",
                    t("layout.dn").to_string(),
                    crate::units::current(),
                    s.dn_mm,
                ),
            ]));
        match &layout {
            Ok(layout) => {
                dialog = dialog.with_control(DialogControl::InfoText {
                    text: tf(
                        "layout.summary",
                        &[
                            ("count", &layout.sprinklers.len()),
                            ("rows", &layout.rows.len()),
                            ("dx", &format!("{:.2}", layout.spacing.0)),
                            ("dy", &format!("{:.2}", layout.spacing.1)),
                            (
                                "area",
                                &format!("{:.1}", layout.spacing.0 * layout.spacing.1),
                            ),
                        ],
                    ),
                    align_h: None,
                });
                for (which, min, actual) in &layout.warnings {
                    dialog = dialog.with_control(DialogControl::StyledText {
                        text: tf(
                            "layout.below_min",
                            &[
                                ("which", which),
                                ("min", &format!("{min:.2}")),
                                ("actual", &format!("{actual:.2}")),
                            ],
                        ),
                        style: TextStyle::Warning,
                        align_h: None,
                    });
                }
            }
            Err(error) => {
                dialog = dialog.with_control(DialogControl::StyledText {
                    text: error.clone(),
                    style: TextStyle::Danger,
                    align_h: None,
                });
            }
        }
        dialog
            .with_control(DialogControl::Svg {
                id: "preview".to_string(),
                svg: preview_svg(&self.boundary, layout.as_ref().ok()),
                height: Some(300.0),
            })
            .with_row(DialogRow::new(
                [
                    ("preview_update", "layout.update_preview"),
                    ("sprinkler_data", "layout.sprinkler_data_button"),
                    ("pipe_data", "layout.pipe_data_button"),
                ]
                .into_iter()
                .map(|(id, key)| DialogControl::Button {
                    id: id.to_string(),
                    label: t(key).to_string(),
                    action: None,
                    align_h: None,
                    width: None,
                })
                .collect(),
            ))
    }
}

impl InteractiveCommand for LayoutCommand {
    fn prompt(&self) -> String {
        t("layout.title").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        // The dialog closes the command; an Enter from the command line (OCS presses one after
        // a line with arguments) must not end it.
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.open.then(|| self.dialog())
    }

    fn on_dialog_action(&mut self, event: DialogEvent) -> DialogActionResponse {
        if self.page != Page::Main {
            return DialogActionResponse::None;
        }
        let page = match event.control_id.as_str() {
            "preview_update" | "laying" | "sprinkler_type" => Page::Main,
            "sprinkler_data" => Page::Sprinkler,
            "pipe_data" => Page::Pipe,
            _ => return DialogActionResponse::None,
        };
        self.read(&event.current_values);
        self.error = None;
        self.page = page;
        DialogActionResponse::ReplaceDialog(Box::new(self.dialog()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        if self.page != Page::Main {
            // A data page: OK (Back) takes its values, Cancel drops them; both return to the
            // laying data.
            match &response {
                DialogResponse::Submitted(values) => self.close_page(Some(values)),
                DialogResponse::Cancelled => self.close_page(None),
            }
            return CommandStep::NeedPoint;
        }
        let DialogResponse::Submitted(values) = response else {
            self.open = false;
            return CommandStep::Cancel;
        };
        self.read(&values);
        if let Err(error) = compute(&self.boundary, &self.settings) {
            self.error = Some(error);
            return CommandStep::NeedPoint;
        }
        if !(self.settings.k_factor > 0.0 && self.settings.dn_mm > 0) {
            self.error = Some(t("layout.k_dn_positive").to_string());
            return CommandStep::NeedPoint;
        }
        *last_settings()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = self.settings.clone();
        *layout_data()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            (self.sprinkler_now(), self.pipe_now());
        self.open = false;
        crate::command_line::dispatch(format!(
            "SPRI_LAYOUT_APPLY {}|{}",
            self.handle,
            encode(&self.settings)
        ))
    }
}

/// `shifted|W|Smin|Smax|Dmin|Dmax|dirX|dirY|K|type|pmin|DN` (machine payload, `.` decimals).
fn encode(s: &LayoutSettings) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
        u8::from(s.shifted),
        s.wall_m,
        s.s_m.0,
        s.s_m.1,
        s.d_m.0,
        s.d_m.1,
        s.direction[0],
        s.direction[1],
        s.k_factor,
        s.sprinkler_type,
        s.min_pressure_bar,
        s.dn_mm
    )
}

fn decode(fields: &[&str]) -> Option<LayoutSettings> {
    let f = |index: usize| fields.get(index)?.trim().parse::<f64>().ok();
    Some(LayoutSettings {
        shifted: f(0)? != 0.0,
        wall_m: f(1)?,
        s_m: (f(2)?, f(3)?),
        d_m: (f(4)?, f(5)?),
        direction: [f(6)?, f(7)?],
        k_factor: f(8)?,
        sprinkler_type: f(9)? as usize,
        min_pressure_bar: f(10)?,
        dn_mm: f(11)? as i32,
    })
}

/// `SPRI_LAYOUT_APPLY handle|settings`: draw the branch pipes, then the sprinklers on them.
fn apply(host: &mut dyn HostApi, payload: &str) -> Result<(), String> {
    let fields: Vec<&str> = payload.split('|').collect();
    let handle = fields
        .first()
        .and_then(|token| token.trim().parse::<u64>().ok())
        .ok_or_else(|| t("layout.pick_boundary").to_string())?;
    let settings = decode(&fields[1..]).ok_or_else(|| t("layout.bad_payload").to_string())?;
    let boundary = boundary_of(host, Handle::new(handle))?;
    let layout = compute(&boundary, &settings)?;
    let z = match host.document().get_entity(Handle::new(handle)) {
        Some(EntityType::LwPolyline(polyline)) => polyline.elevation,
        _ => 0.0,
    };
    let (sprinkler_data, pipe_data) = layout_data()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let pipe = PipeParams {
        dn_mm: settings.dn_mm,
        ..pipe_data
    };
    crate::undo::begin(host, t("layout.title"));
    // The layout is in metres; the drawing may be in millimetres.
    let upm = crate::drawing_units::units_per_metre(host);
    let result = (|| -> Result<(usize, usize), String> {
        let mut pipes = 0usize;
        for row in &layout.rows {
            let points: Vec<[f64; 3]> = row.iter().map(|p| [p[0] * upm, p[1] * upm, z]).collect();
            pipes += apply_pipe_run_with_fittings(host, &pipe, &PipeFittings::default(), &points)
                .map_err(|error| error.to_string())?;
        }
        let sprinkler = SprinklerParams {
            k_factor_lpm_bar_n: settings.k_factor,
            min_pressure_bar: settings.min_pressure_bar,
            type_name: SPRINKLER_TYPES
                .get(settings.sprinkler_type)
                .copied()
                .unwrap_or("pendant")
                .to_string(),
            coverage_area_m2: Some(layout.spacing.0 * layout.spacing.1).filter(|area| *area > 0.0),
            ..sprinkler_data.clone()
        };
        let points: Vec<[f64; 3]> = layout
            .sprinklers
            .iter()
            .map(|p| [p[0] * upm, p[1] * upm, z])
            .collect();
        let placed =
            apply_sprinklers(host, &sprinkler, &points).map_err(|error| error.to_string())?;
        Ok((pipes, placed))
    })();
    crate::undo::end(host);
    let (pipes, placed) = result?;
    host.push_info(&tf(
        "layout.done",
        &[
            ("count", &placed),
            ("pipes", &pipes),
            ("rows", &layout.rows.len()),
        ],
    ));
    Ok(())
}

/// The preview: boundary, branch pipes and sprinklers, scaled into the box.
fn preview_svg(boundary: &[[f64; 2]], layout: Option<&Layout>) -> String {
    const W: f64 = 640.0;
    const H: f64 = 300.0;
    const PAD: f64 = 16.0;
    let mut all: Vec<[f64; 2]> = boundary.to_vec();
    if let Some(layout) = layout {
        all.extend(layout.rows.iter().flatten().copied());
    }
    let min_x = all.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let max_x = all.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
    let min_y = all.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let max_y = all.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
    let scale = ((W - 2.0 * PAD) / (max_x - min_x).max(1e-9))
        .min((H - 2.0 * PAD) / (max_y - min_y).max(1e-9));
    let x = |p: [f64; 2]| PAD + (p[0] - min_x) * scale;
    let y = |p: [f64; 2]| H - PAD - (p[1] - min_y) * scale;
    let mut svg = String::with_capacity(8_000);
    let _ = write!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {W:.0} {H:.0}\" \
         font-family=\"{SVG_FONTS}\" font-size=\"10\"><rect width=\"{W:.0}\" height=\"{H:.0}\" \
         fill=\"#fff\"/>"
    );
    let outline: Vec<String> = boundary
        .iter()
        .map(|p| format!("{:.1},{:.1}", x(*p), y(*p)))
        .collect();
    let _ = write!(
        svg,
        "<polygon points=\"{}\" fill=\"#f3f6fa\" stroke=\"#5a5f66\" stroke-width=\"1.5\"/>",
        outline.join(" ")
    );
    if let Some(layout) = layout {
        for row in &layout.rows {
            let line: Vec<String> = row
                .iter()
                .map(|p| format!("{:.1},{:.1}", x(*p), y(*p)))
                .collect();
            let _ = write!(
                svg,
                "<polyline points=\"{}\" fill=\"none\" stroke=\"#2e9d4e\" stroke-width=\"1.5\"/>",
                line.join(" ")
            );
        }
        let radius = (scale * 0.15).clamp(2.0, 6.0);
        for point in &layout.sprinklers {
            let _ = write!(
                svg,
                "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{radius:.1}\" fill=\"#fff\" \
                 stroke=\"#c4372c\" stroke-width=\"1.5\"/>",
                x(*point),
                y(*point)
            );
        }
    }
    svg.push_str("</svg>");
    svg
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(w: f64, h: f64) -> Vec<[f64; 2]> {
        vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]
    }

    #[test]
    fn normal_grid_follows_the_traced_rules() {
        // 12 × 9 m room, W 1.5: Wx = 9, Wy = 6; D max 3 → nX = 3, dX = 3; S max 4 → nY = 2, dY = 3.
        let layout = compute(&rectangle(12.0, 9.0), &LayoutSettings::default()).expect("layout");
        assert_eq!(layout.spacing, (3.0, 3.0));
        assert_eq!(layout.sprinklers.len(), 4 * 3);
        assert_eq!(layout.rows.len(), 3);
        // Each row starts W outside the boundary and runs through its 4 sprinklers.
        assert_eq!(layout.rows[0][0], [-1.5, 1.5]);
        assert_eq!(layout.rows[0].len(), 5);
        assert!(layout.warnings.is_empty());
        assert!(layout
            .sprinklers
            .iter()
            .all(|p| p[0] >= 1.5 - 1e-9 && p[0] <= 10.5 + 1e-9));
    }

    #[test]
    fn spacing_below_the_minimum_is_reported() {
        let settings = LayoutSettings {
            d_m: (2.9, 3.0),
            ..LayoutSettings::default()
        };
        // Wx = 7 → nX = 3, dX = 2.33 < 2.9.
        let layout = compute(&rectangle(10.0, 9.0), &settings).expect("layout");
        assert!(layout.warnings.iter().any(|(which, _, _)| *which == "D"));
    }

    #[test]
    fn the_direction_turns_the_branches() {
        let settings = LayoutSettings {
            direction: [0.0, 1.0],
            ..LayoutSettings::default()
        };
        let layout = compute(&rectangle(12.0, 9.0), &settings).expect("layout");
        // Branches now run along +Y: the points of one row share x.
        let row = &layout.rows[0];
        assert!(row[1..]
            .windows(2)
            .all(|pair| (pair[0][0] - pair[1][0]).abs() < 1e-9));
        assert!(row[1..].windows(2).all(|pair| pair[1][1] > pair[0][1]));
    }

    #[test]
    fn shifted_adds_the_offset_grid_and_an_l_shape_clips() {
        let normal = compute(&rectangle(12.0, 9.0), &LayoutSettings::default()).expect("normal");
        let shifted = compute(
            &rectangle(12.0, 9.0),
            &LayoutSettings {
                shifted: true,
                ..LayoutSettings::default()
            },
        )
        .expect("shifted");
        assert!(shifted.sprinklers.len() > normal.sprinklers.len());
        let l_shape = vec![
            [0.0, 0.0],
            [12.0, 0.0],
            [12.0, 4.0],
            [6.0, 4.0],
            [6.0, 9.0],
            [0.0, 9.0],
        ];
        let clipped = compute(&l_shape, &LayoutSettings::default()).expect("l");
        assert!(clipped.sprinklers.len() < normal.sprinklers.len());
        assert!(clipped.sprinklers.iter().all(|p| inside(&l_shape, *p)));
    }

    #[test]
    fn payload_round_trips() {
        let settings = LayoutSettings {
            shifted: true,
            dn_mm: 32,
            ..LayoutSettings::default()
        };
        let encoded = encode(&settings);
        let fields: Vec<&str> = encoded.split('|').collect();
        assert_eq!(decode(&fields), Some(settings));
    }
}

#[cfg(test)]
mod event_tests {
    use super::*;

    fn command() -> LayoutCommand {
        LayoutCommand {
            handle: 1,
            boundary: vec![[0.0, 0.0], [12.0, 0.0], [12.0, 9.0], [0.0, 9.0]],
            settings: LayoutSettings::default(),
            error: None,
            open: true,
            page: Page::Main,
            sprinkler: SprinklerParams::default(),
            pipe: PipeParams::default(),
        }
    }

    fn click(command: &mut LayoutCommand, id: &str) -> DialogActionResponse {
        let values = crate::setup::default_values(&command.dialog());
        command.on_dialog_action(DialogEvent {
            control_id: id.to_string(),
            action: "click".to_string(),
            value: None,
            current_values: values,
        })
    }

    #[test]
    fn the_sprinkler_and_pipe_shortcuts_edit_the_full_data_and_return() {
        let mut command = command();
        // Sprinkler data...: the full sprinkler dialog with Back.
        let DialogActionResponse::ReplaceDialog(page) = click(&mut command, "sprinkler_data")
        else {
            panic!("sprinkler page");
        };
        let text = format!("{page:?}");
        assert!(
            text.contains("\"arm\"") && text.contains("\"comment\""),
            "{text}"
        );
        let mut values = crate::setup::default_values(&page);
        values.insert("k".to_string(), DialogValue::Number(115.0));
        values.insert("arm".to_string(), DialogValue::Number(0.6));
        values.insert(
            "comment".to_string(),
            DialogValue::Text("Halle".to_string()),
        );
        assert!(matches!(
            command.on_dialog_response(DialogResponse::Submitted(values)),
            CommandStep::NeedPoint
        ));
        assert_eq!(command.page, Page::Main);
        assert_eq!(
            command.settings.k_factor, 115.0,
            "the main page shows the new K"
        );
        assert_eq!(command.sprinkler.arm_over_length_m, 0.6);
        assert!(format!("{:?}", command.modal_dialog()).contains("preview"));

        // Branch pipe data...: Cancel keeps the old values.
        click(&mut command, "pipe_data");
        assert_eq!(command.page, Page::Pipe);
        command.on_dialog_response(DialogResponse::Cancelled);
        assert_eq!(command.page, Page::Main);
        assert_eq!(command.settings.dn_mm, 25);
        assert!(
            command.open,
            "cancelling a data page does not end the layout"
        );
    }

    #[test]
    fn choosing_shifted_redraws_the_preview() {
        let mut command = command();
        let mut values = crate::setup::default_values(&command.dialog());
        values.insert(
            "laying".to_string(),
            DialogValue::Choice {
                index: 1,
                text: String::new(),
            },
        );
        let response = command.on_dialog_action(DialogEvent {
            control_id: "laying".to_string(),
            action: "change".to_string(),
            value: None,
            current_values: values,
        });
        let DialogActionResponse::ReplaceDialog(dialog) = response else {
            panic!("rebuilt");
        };
        let text = format!("{dialog:?}");
        assert!(!text.contains("12 sprinklers"), "{text}");
    }
}
