//! Command router and dialogs for the drawing module.
//!
//! Public user commands (`SPRI_PIPE`, `SPRI_SPRINKLER`, …) start an
//! [`ocs_plugin_api::host::InteractiveCommand`]. When the command was started
//! without arguments (normally from the ribbon), the interactive command owns
//! its modal settings dialog via [`InteractiveCommand::modal_dialog`]; the host
//! shows it and delivers the submitted values through
//! [`InteractiveCommand::on_dialog_response`], after which the command starts
//! picking. This is the only dialog path that works in OCS — `HostApi::show_dialog`
//! returns `Cancelled` immediately and never delivers values.
//!
//! The internal `SPRI_*_APPLY` commands are the second half: they own host
//! access and write the entities and XDATA stamps.

use crate::i18n::{t, tf};
use std::sync::Mutex;

use ocs_plugin_api::host::HostApi;
use spri_model::{PipeRole, ValveKind};

use super::area::apply_design_area;
use super::edit::{apply_edit_command, start_edit, start_edit_with_handles};
use super::pipes::{
    apply_convert, apply_pipe_run_with_fittings, decode_apply_full, decode_convert_apply,
    parse_handles, sanitize, ConvertCommand, PipeCommand, PipeParams,
};
use super::supply::{self, SupplyParams};
use super::symbols::{
    apply_sprinklers, apply_supply, apply_valve_params, decode_sprinkler_apply,
    decode_supply_apply, decode_valve_apply, parse_valve_kind, valve_kind_token,
    PointSymbolCommand, SprinklerCommand, SprinklerParams, SymbolSettings,
};
use super::DrawError;
use crate::setup::{bootstrap, current_state, Standard};

/// Handles this module's commands; returns `false` if `cmd` isn't one of them.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let decoded = crate::command_line::decode(cmd);
    let cmd = decoded.as_str();
    let (name, rest) = split_command(cmd);
    match name {
        "SPRI_PIPE" | "SPRI_ROHR" => {
            start_pipe(host, rest, None);
            true
        }
        "SPRI_BRANCH" | "SPRI_STRANGROHR" => {
            start_pipe(host, rest, Some(PipeRole::Strangrohr));
            true
        }
        "SPRI_DISTRIBUTION" | "SPRI_VERTEILER" => {
            start_pipe(host, rest, Some(PipeRole::Verteilerleitung));
            true
        }
        "SPRI_MAIN" | "SPRI_HAUPTVERTEILER" => {
            start_pipe(host, rest, Some(PipeRole::Hauptverteilerleitung));
            true
        }
        "SPRI_PIPE_APPLY" => {
            let result = apply_pipe(host, rest);
            report(host, result);
            true
        }
        "SPRI_PIPE_SEGMENT" => {
            let result = apply_segment(host, rest);
            report(host, result);
            true
        }
        "SPRI_PIPE_UNDO" => {
            let result = undo_segment(host);
            report(host, result);
            true
        }
        "SPRI_CONVERT" => {
            start_convert(host, rest);
            true
        }
        "SPRI_BLOCKS_TO_SPRINKLERS" => {
            if ensure_setup(host) {
                let selection = host.selection();
                let preselected = super::block_convert::block_inserts(host, &selection);
                crate::interactive::start(
                    host,
                    Box::new(super::block_convert::BlockConvertCommand::new(
                        last_sprinkler_params(),
                        preselected,
                    )),
                );
            }
            true
        }
        "SPRI_BLOCKS_TO_SPRINKLERS_APPLY" => {
            let result = super::block_convert::apply(host, rest);
            report(host, result);
            true
        }
        "SPRI_CONVERT_APPLY" => {
            let result = apply_convert_command(host, rest);
            report(host, result);
            true
        }
        "SPRI_SPRINKLER" | "SPRI_ISPRINKLER" => {
            start_sprinkler(host, rest);
            true
        }
        "SPRI_SPRINKLER_APPLY" => {
            let result = apply_sprinkler_command(host, rest);
            report(host, result);
            true
        }
        "SPRI_SUPPLY" => {
            start_supply(host, rest);
            true
        }
        "SPRI_SUPPLY_APPLY" => {
            let result = apply_supply_command(host, rest);
            report(host, result);
            true
        }
        "SPRI_VALVE" | "SPRI_VENTIL" => {
            start_valve(host, rest);
            true
        }
        "SPRI_VALVE_APPLY" => {
            let result = apply_valve_command(host, rest);
            report(host, result);
            true
        }
        "SPRI_DESIGNAREA_APPLY" => {
            let result = apply_design_area_command(host, rest);
            report(host, result);
            true
        }
        "SPRI_EDIT" => {
            start_edit(host, rest);
            true
        }
        "SPRI_EDIT_SELECT" => {
            let handles = parse_handles(rest);
            match handles {
                Ok(handles) => start_edit_with_handles(host, &handles),
                Err(error) => host.push_error(&format!("SPRI_EDIT: {error}")),
            }
            true
        }
        "SPRI_EDIT_APPLY" => {
            apply_edit_command(host);
            true
        }
        _ => false,
    }
}

/// Split `cmd` into the command name and the trimmed remainder.
fn split_command(cmd: &str) -> (&str, &str) {
    let trimmed = cmd.trim();
    match trimmed.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (trimmed, ""),
    }
}

/// Report a failed command on the OCS command line.
fn report<T>(host: &mut dyn HostApi, result: Result<T, DrawError>) {
    if let Err(error) = result {
        host.push_error(&format!("SPRI: {error}"));
    }
}

/// Ensure layers/blocks exist before drawing (idempotent).
fn ensure_setup(host: &mut dyn HostApi) -> bool {
    match bootstrap(host) {
        Ok(_) => true,
        Err(error) => {
            host.push_error(&format!("SPRI_SETUP: {error}"));
            false
        }
    }
}

// ---------------------------------------------------------------------------
// Last-used values (plugin state, the dialog defaults on repeat use)
// ---------------------------------------------------------------------------

fn pipe_state() -> &'static Mutex<PipeParams> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static PIPE: &'static Mutex<PipeParams> = Box::leak(Box::new({
            let (header, _settings) = current_state();
            Mutex::new(PipeParams {
                role: PipeRole::Strangrohr,
                dn_mm: 50,
                series: crate::setup::default_pipe_series_id(&header).unwrap_or_default(),
                roughness_mm: None,
                ..PipeParams::default()
            })
        }));
    }
    PIPE.with(|cell| *cell)
}

fn last_pipe_params() -> PipeParams {
    pipe_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn remember_pipe_params(params: &PipeParams) {
    *pipe_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = params.clone();
}

/// Standard minimum operating pressure (Mindestdruck) in bar.
///
/// The model stores `None` as "use the standard default" (`spri-model`'s
/// `Emitter::min_pressure`). VdS CEA 4001 and NFPA 13 both use 0.5 bar
/// (7 psi) as the common sprinkler minimum; the dialog lets the user override
/// it. Policy only — not a solver input.
fn standard_min_pressure_bar(_standard: Standard) -> f64 {
    0.5
}

fn sprinkler_state() -> &'static Mutex<SprinklerParams> {
    thread_local! {
        static SPRINKLER: &'static Mutex<SprinklerParams> = Box::leak(Box::new({
            let (_, settings) = current_state();
            Mutex::new(SprinklerParams {
                min_pressure_bar: standard_min_pressure_bar(settings.standard),
                ..SprinklerParams::default()
            })
        }));
    }
    SPRINKLER.with(|cell| *cell)
}

fn last_sprinkler_params() -> SprinklerParams {
    sprinkler_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn remember_sprinkler_params(params: &SprinklerParams) {
    *sprinkler_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = params.clone();
}

fn supply_state() -> &'static Mutex<SupplyParams> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static SUPPLY: &'static std::sync::Mutex<SupplyParams> =
            Box::leak(Box::new(std::sync::Mutex::new(SupplyParams::default())));
    }
    SUPPLY.with(|cell| *cell)
}

fn last_supply_params() -> SupplyParams {
    supply_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn remember_supply_params(params: &SupplyParams) {
    *supply_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = params.clone();
}

fn valve_state() -> &'static Mutex<ValveKind> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static VALVE: &'static std::sync::Mutex<ValveKind> =
            Box::leak(Box::new(std::sync::Mutex::new(ValveKind::Gate)));
    }
    VALVE.with(|cell| *cell)
}

fn last_valve_kind() -> ValveKind {
    *valve_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn remember_valve_kind(kind: ValveKind) {
    *valve_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = kind;
}

// ---------------------------------------------------------------------------
// Pipe
// ---------------------------------------------------------------------------

fn start_pipe(host: &mut dyn HostApi, rest: &str, forced_role: Option<PipeRole>) {
    if !ensure_setup(host) {
        return;
    }
    let had_args = !rest.is_empty();
    let mut params = if had_args {
        parse_pipe_args(rest, forced_role)
    } else {
        let mut current = last_pipe_params();
        if let Some(role) = forced_role {
            current.role = role;
        }
        current
    };
    if let Some(role) = forced_role {
        params.role = role;
    }
    let units_per_metre = crate::drawing_units::units_per_metre(host);
    if had_args {
        remember_pipe_params(&params);
        let project = crate::persist::load_project(host).ok().flatten();
        crate::interactive::start(
            host,
            Box::new(
                PipeCommand::new(params)
                    .with_project(project)
                    .with_units_per_metre(units_per_metre),
            ),
        );
    } else {
        let project = crate::persist::load_project(host).ok().flatten();
        crate::interactive::start(
            host,
            Box::new(
                PipeCommand::new_with_dialog(params, forced_role)
                    .with_project(project)
                    .with_units_per_metre(units_per_metre),
            ),
        );
    }
}

/// One committed segment of the pipe run being drawn: its data, its end points and the pipe
/// lines it created (for `SPRI_PIPE_UNDO`).
#[derive(Debug, Clone)]
struct DrawnSegment {
    params: PipeParams,
    fittings: super::pipes::PipeFittings,
    start: [f64; 3],
    lines: Vec<ocs_plugin_api::host::Handle>,
}

fn drawn_segments() -> &'static Mutex<Vec<DrawnSegment>> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static SEGMENTS: &'static Mutex<Vec<DrawnSegment>> =
            Box::leak(Box::new(Mutex::new(Vec::new())));
    }
    SEGMENTS.with(|cell| *cell)
}

/// `SPRI_PIPE_SEGMENT <apply payload with two points>`: draw one segment of the run and keep
/// drawing from its end.
fn apply_segment(host: &mut dyn HostApi, payload: &str) -> Result<(), DrawError> {
    let (params, fittings, points) = decode_apply_full(payload)?;
    let (Some(&start), Some(&end)) = (points.first(), points.last()) else {
        return Err(DrawError::NotEnoughPoints);
    };
    let before: std::collections::BTreeSet<u64> = host
        .document()
        .entities()
        .map(|entity| entity.common().handle.value())
        .collect();
    apply_pipe(host, payload)?;
    // The new lines of this segment (not the halves of another pipe it split at its ends).
    let on_segment = |p: &ocs_plugin_api::host::acadrust::types::Vector3| {
        let d = [end[0] - start[0], end[1] - start[1], end[2] - start[2]];
        let len2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        if len2 < 1e-18 {
            return false;
        }
        let v = [p.x - start[0], p.y - start[1], p.z - start[2]];
        let t = ((v[0] * d[0] + v[1] * d[1] + v[2] * d[2]) / len2).clamp(0.0, 1.0);
        let q = [
            start[0] + d[0] * t,
            start[1] + d[1] * t,
            start[2] + d[2] * t,
        ];
        (p.x - q[0]).hypot(p.y - q[1]).hypot(p.z - q[2]) < 1e-6
    };
    let lines: Vec<ocs_plugin_api::host::Handle> = host
        .document()
        .entities()
        .filter_map(|entity| match entity {
            ocs_plugin_api::host::EntityType::Line(line)
                if !before.contains(&line.common.handle.value())
                    && on_segment(&line.start)
                    && on_segment(&line.end) =>
            {
                Some(line.common.handle)
            }
            _ => None,
        })
        .collect();
    let mut segments = drawn_segments()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // A segment that does not start where the last one ended begins a new run.
    let continues = segments.last().is_some_and(|last| {
        last.lines
            .iter()
            .any(|handle| line_ends_at(host, *handle, start))
    });
    if !continues {
        segments.clear();
    }
    // The run goes on: its end fitting belongs to the new last segment, not the previous one.
    if let Some(previous) = segments.last() {
        for handle in &previous.lines {
            if let Ok(Some(crate::persist::EntityStamp::Pipe(mut stamp))) =
                crate::persist::read_stamp(host, *handle)
            {
                if stamp.extra.remove(super::pipes::EXTRA_END_KIND).is_some()
                    | stamp.extra.remove(super::pipes::EXTRA_END_COUNT).is_some()
                {
                    let _ = crate::persist::write_stamp(
                        host,
                        *handle,
                        &crate::persist::EntityStamp::Pipe(stamp),
                    );
                }
            }
        }
    }
    segments.push(DrawnSegment {
        params: params.clone(),
        fittings: fittings.clone(),
        start,
        lines,
    });
    drop(segments);
    // The start fitting and the special length belong to the first segment only.
    let next = super::pipes::PipeFittings {
        start: Default::default(),
        extra_equivalent_m: 0.0,
        ..fittings
    };
    let units_per_metre = crate::drawing_units::units_per_metre(host);
    crate::interactive::start(
        host,
        Box::new(PipeCommand::continuing(params, next, end).with_units_per_metre(units_per_metre)),
    );
    Ok(())
}

fn line_ends_at(host: &dyn HostApi, handle: ocs_plugin_api::host::Handle, point: [f64; 3]) -> bool {
    match host.document().get_entity(handle) {
        Some(ocs_plugin_api::host::EntityType::Line(line)) => {
            [line.start, line.end].iter().any(|p| {
                (p.x - point[0]).abs() < 1e-6
                    && (p.y - point[1]).abs() < 1e-6
                    && (p.z - point[2]).abs() < 1e-6
            })
        }
        _ => false,
    }
}

/// `SPRI_PIPE_UNDO`: remove the last drawn segment and keep drawing from its start point.
fn undo_segment(host: &mut dyn HostApi) -> Result<(), DrawError> {
    let last = drawn_segments()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .pop();
    let Some(segment) = last else {
        host.push_info(t("pipes.nothing_to_undo"));
        return Ok(());
    };
    crate::undo::begin(host, t("pipes.undo_point"));
    for handle in &segment.lines {
        host.remove_entity(*handle);
    }
    crate::undo::end(host);
    host.push_info(t("pipes.point_undone"));
    let units_per_metre = crate::drawing_units::units_per_metre(host);
    crate::interactive::start(
        host,
        Box::new(
            PipeCommand::continuing(segment.params, segment.fittings, segment.start)
                .with_units_per_metre(units_per_metre),
        ),
    );
    Ok(())
}

fn parse_pipe_args(rest: &str, forced_role: Option<PipeRole>) -> PipeParams {
    let base = last_pipe_params();
    let mut tokens = rest.split_whitespace();
    let role = forced_role
        .or_else(|| tokens.next().and_then(PipeParams::parse_role))
        .unwrap_or(base.role);
    let dn_mm = tokens
        .next()
        .and_then(|token| token.parse::<i32>().ok())
        .unwrap_or(base.dn_mm);
    let series = tokens.next().map(sanitize).unwrap_or(base.series);
    PipeParams {
        role,
        dn_mm,
        series,
        roughness_mm: base.roughness_mm,
        c_factor: base.c_factor,
        number: base.number,
        sub_number: base.sub_number,
        remark: base.remark,
    }
}

// ---------------------------------------------------------------------------
// Convert
// ---------------------------------------------------------------------------

fn start_convert(host: &mut dyn HostApi, rest: &str) {
    if !ensure_setup(host) {
        return;
    }
    let had_args = !rest.is_empty();
    let params = if had_args {
        let params = parse_pipe_args(rest, None);
        remember_pipe_params(&params);
        params
    } else {
        last_pipe_params()
    };
    // Lines selected before the command are converted without picking them again.
    let selection = host.selection();
    let preselected = super::pipes::convertible_lines(host, &selection);
    if had_args {
        if preselected.is_empty() {
            crate::interactive::start(host, Box::new(ConvertCommand::new(params)));
        } else if let Err(error) = apply_convert(host, &params, &preselected) {
            host.push_error(&format!("SPRI: {error}"));
        }
    } else {
        crate::interactive::start(
            host,
            Box::new(ConvertCommand::new_with_dialog(params).with_preselection(preselected)),
        );
    }
}

fn apply_convert_command(host: &mut dyn HostApi, payload: &str) -> Result<(), DrawError> {
    let (params, handles) = decode_convert_apply(payload)?;
    apply_convert(host, &params, &handles)?;
    remember_pipe_params(&params);
    Ok(())
}

fn apply_pipe(host: &mut dyn HostApi, payload: &str) -> Result<(), DrawError> {
    let (params, fittings, points) = decode_apply_full(payload)?;
    let (header, settings) = current_state();
    if spri_catalog::canonical_series_id(settings.standard.label(), &params.series).is_none() {
        // Never let a typo silently resolve to a different pipe table: the
        // gather falls back to the built-in seamless table only for values the
        // catalog does not know.
        host.push_info(&tf(
            "pipes.series_not_in_catalog",
            &[
                ("series", &params.series),
                ("standard", &settings.standard.label()),
                ("pipe_standard", &header.pipe_standard),
            ],
        ));
    }
    apply_pipe_run_with_fittings(host, &params, &fittings, &points)?;
    remember_pipe_params(&params);
    Ok(())
}

// ---------------------------------------------------------------------------
// Sprinkler
// ---------------------------------------------------------------------------

fn start_sprinkler(host: &mut dyn HostApi, rest: &str) {
    if !ensure_setup(host) {
        return;
    }
    let had_args = !rest.is_empty();
    let params = if had_args {
        let params = parse_sprinkler_args(rest, &last_sprinkler_params());
        remember_sprinkler_params(&params);
        params
    } else {
        last_sprinkler_params()
    };
    if had_args {
        crate::interactive::start(host, Box::new(SprinklerCommand::new(params)));
    } else {
        crate::interactive::start(host, Box::new(SprinklerCommand::new_with_dialog(params)));
    }
}

fn parse_sprinkler_args(rest: &str, base: &SprinklerParams) -> SprinklerParams {
    let mut tokens = rest.split_whitespace();
    let mut params = base.clone();
    if let Some(value) = tokens.next().and_then(|token| token.parse::<f64>().ok()) {
        params.k_factor_lpm_bar_n = value;
    }
    if let Some(value) = tokens.next().and_then(|token| token.parse::<f64>().ok()) {
        params.min_pressure_bar = value;
    }
    if let Some(value) = tokens.next() {
        params.type_name = sanitize(value);
    }
    params
}

fn apply_sprinkler_command(host: &mut dyn HostApi, payload: &str) -> Result<(), DrawError> {
    let (params, points) = decode_sprinkler_apply(payload)?;
    apply_sprinklers(host, &params, &points)?;
    remember_sprinkler_params(&params);
    Ok(())
}

// ---------------------------------------------------------------------------
// Supply
// ---------------------------------------------------------------------------

fn start_supply(host: &mut dyn HostApi, rest: &str) {
    if !ensure_setup(host) {
        return;
    }
    let had_args = !rest.trim().is_empty();
    let params = if had_args {
        match parse_supply_args(rest) {
            Ok(params) => {
                remember_supply_params(&params);
                params
            }
            Err(error) => {
                host.push_error(&format!("SPRI_SUPPLY: {error}"));
                return;
            }
        }
    } else {
        last_supply_params()
    };
    let mut command = PointSymbolCommand::new(
        "SPRI_SUPPLY_APPLY",
        supply::encode_supply_params(&params),
        t("dcmd.select_pipe_end_or_supply"),
    );
    if !had_args {
        command = command.with_settings(SymbolSettings::Supply {
            params,
            pumps: supply::load_pump_choices(Some(host)),
        });
    }
    crate::interactive::start(host, Box::new(command));
}

/// Parse `SPRI_SUPPLY [fixed] <p>` or `SPRI_SUPPLY main <ps> <pr> <Qr> [Δz]`.
fn parse_supply_args(rest: &str) -> Result<SupplyParams, String> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let Some(first) = tokens.first().copied() else {
        return Ok(SupplyParams::default());
    };
    if let Ok(pressure_bar) = first.parse::<f64>() {
        return Ok(SupplyParams::Fixed { pressure_bar });
    }
    match first.to_ascii_lowercase().as_str() {
        "fixed" => {
            let pressure_bar = tokens
                .get(1)
                .ok_or_else(|| t("dcmd.fixed_pressure_missing_bar").to_string())?
                .parse::<f64>()
                .map_err(|_| t("dcmd.invalid_fixed_pressure_bar").to_string())?;
            Ok(SupplyParams::Fixed { pressure_bar })
        }
        "main" | "test" => {
            let parse = |index: usize, name: &str| {
                tokens
                    .get(index)
                    .ok_or_else(|| tf("dcmd.missing", &[("name", &name)]))?
                    .parse::<f64>()
                    .map_err(|_| tf("dcmd.invalid", &[("name", &name)]))
            };
            let static_bar = parse(1, "ps")?;
            let residual_bar = parse(2, "pr")?;
            let test_flow_lpm = parse(3, "Qr")?;
            let elevation_m = tokens
                .get(4)
                .map(|value| value.parse::<f64>())
                .transpose()
                .map_err(|_| t("dcmd.invalid_z").to_string())?
                .unwrap_or(0.0);
            if !(static_bar > residual_bar && residual_bar > 0.0) {
                return Err(t("dcmd.ps_must_be_greater_than").to_string());
            }
            if test_flow_lpm <= 0.0 {
                return Err(t("dcmd.qr_must_be_greater_than").to_string());
            }
            Ok(SupplyParams::MainTest {
                static_bar,
                residual_bar,
                test_flow_lpm,
                elevation_m,
            })
        }
        "pump" => Err(t("dcmd.pump_supplies_need_the_dialog").to_string()),
        other => Err(tf(
            "dcmd.unknown_supply_argument",
            &[("other", &format!("{:?}", other))],
        )),
    }
}

fn apply_supply_command(host: &mut dyn HostApi, payload: &str) -> Result<(), DrawError> {
    let (params, point) = decode_supply_apply(payload)?;
    apply_supply(host, &params, point)?;
    remember_supply_params(&params);
    Ok(())
}

// ---------------------------------------------------------------------------
// Valve
// ---------------------------------------------------------------------------

fn start_valve(host: &mut dyn HostApi, rest: &str) {
    if !ensure_setup(host) {
        return;
    }
    let (kind, settings) = match rest.split_whitespace().next() {
        Some(token) => match parse_valve_kind(token) {
            Some(kind) => {
                remember_valve_kind(kind);
                (kind, None)
            }
            None => {
                host.push_error(&tf(
                    "dcmd.unknown_valve_kind",
                    &[("token", &format!("{:?}", token))],
                ));
                return;
            }
        },
        None => (last_valve_kind(), Some(SymbolSettings::Valve)),
    };
    let mut command = PointSymbolCommand::new(
        "SPRI_VALVE_APPLY",
        valve_kind_token(kind).to_string(),
        t("dcmd.select_valve_location"),
    );
    if let Some(settings) = settings {
        command = command.with_settings(settings);
    }
    crate::interactive::start(host, Box::new(command));
}

/// Place one valve, then keep placing the same valve at further picks until Enter or Esc.
fn apply_valve_command(host: &mut dyn HostApi, payload: &str) -> Result<(), DrawError> {
    let (params, point) = decode_valve_apply(payload)?;
    let result = apply_valve_params(host, &params, point);
    if result.is_ok() {
        remember_valve_kind(params.kind);
    }
    // A pick that missed a pipe reports why and still waits for the next one.
    crate::interactive::start(
        host,
        Box::new(PointSymbolCommand::new(
            "SPRI_VALVE_APPLY",
            crate::draw::symbols::encode_valve_params(&params),
            t("dcmd.select_valve_location"),
        )),
    );
    result
}

// ---------------------------------------------------------------------------
// Design area
// ---------------------------------------------------------------------------

fn apply_design_area_command(host: &mut dyn HostApi, payload: &str) -> Result<(), DrawError> {
    let (number, list) = payload
        .split_once('|')
        .ok_or_else(|| DrawError::MalformedCommand(payload.to_string()))?;
    let handles = parse_handles(list)?;
    apply_design_area(host, number, &handles)?;
    Ok(())
}
