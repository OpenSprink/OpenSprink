//! Label configuration (`SPRI_LABELS_SETUP`) and the display switches
//! shared by labels, flow arrows and coverage circles.
//!
//! The dialog matches the `Beschriftung` dialog: every label group can be switched on/off
//! and "all on"/"all off" set the whole block. Values live in
//! [`PluginSettings`] inside the drawing's project record, so they travel with
//! the drawing.
//!
//! The command is dialog-driven (`InteractiveCommand::modal_dialog`): OCS's
//! `HostApi::show_dialog` is non-blocking. Accepting the dialog dispatches the
//! internal `SPRI_LABELS_SETUP_APPLY` command, which owns host access.
//!
//! Requirements: per-group label switches, all on/off, plot
//! scale 1:n with paper text height, and the coverage-circle toggle.

use crate::i18n::{t, tf};
use std::sync::Mutex;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};
use spri_model::Project;

use crate::dialog_values::{choice_index, flag, number};
use crate::features::{Feature, Group, Tool};
use crate::persist;
use crate::setup::{self, PluginSettings, SETTINGS_KEY};

/// The feature registration consumed by [`crate::features::FEATURES`].
pub static FEATURE: Feature = Feature {
    name: "display",
    commands: &["SPRI_LABELS_SETUP", "SPRI_LABELS_SETUP_APPLY"],
    dispatch,
    tools: &[Tool {
        group: Group::Calculate,
        command: "SPRI_LABELS_SETUP",
        label: "ribbon.labels_setup",
        icon: include_bytes!("../../icons/labels.svg"),
        large: false,
    }],
};

/// Checkbox of the pipe labels (their own switch, `SPRI_PIPE_LABELS`).
const PIPE_LABELS_ID: &str = "pipe_labels";

thread_local! {
    /// The pipe-label switch submitted with the dialog, for `…_APPLY`.
    static PENDING_PIPE_LABELS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Index of the "keep current values" choice in the all-on/off selector.
const KEEP: usize = 0;
/// Index of "all on".
const ALL_ON: usize = 1;
/// Index of "all off".
const ALL_OFF: usize = 2;

/// Settings waiting between the dialog response and `…_APPLY` (the dialog
/// callback has no host access).
fn pending() -> &'static Mutex<Option<PluginSettings>> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static PENDING: &'static std::sync::Mutex<Option<PluginSettings>> =
            Box::leak(Box::new(std::sync::Mutex::new(None)));
    }
    PENDING.with(|cell| *cell)
}

fn store_pending(settings: PluginSettings) {
    *pending()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(settings);
}

fn take_pending() -> Option<PluginSettings> {
    pending()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
}

/// Build the `SPRI_LABELS_SETUP` dialog for the current values.
/// `pipe_labels`: the drawing's pipe labels (number, length, DN while drawing) are on.
pub fn labels_setup_dialog(
    settings: &PluginSettings,
    pipe_labels: bool,
    error: Option<&str>,
) -> DialogDef {
    let mut dialog = DialogDef::new(t("display.labels"))
        .width(620.0)
        .submit_label("OK")
        .cancel_label(t("common.cancel"));
    if let Some(error) = error {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("⚠ {error}"),
            align_h: None,
        });
    }
    dialog
        .with_control(section(t("display.labels_in_the_drawing")))
        .with_control(checkbox(
            PIPE_LABELS_ID,
            t("display.pipe_labels"),
            pipe_labels,
        ))
        .with_row(pair(
            checkbox(
                "node_numbers",
                t("display.node_numbers"),
                settings.label_node_numbers,
            ),
            checkbox(
                "sprinkler_numbers",
                t("display.sprinkler_numbers"),
                settings.label_sprinkler_numbers,
            ),
        ))
        .with_row(pair(
            checkbox("pipe_dn", t("display.pipe_dn"), settings.label_pipe_dn),
            checkbox(
                "pipe_flow",
                t("display.pipe_flow"),
                settings.label_pipe_flow,
            ),
        ))
        .with_row(pair(
            checkbox(
                "pipe_velocity",
                t("display.pipe_velocity"),
                settings.label_pipe_velocity,
            ),
            checkbox(
                "pipe_length",
                t("display.pipe_length"),
                settings.label_pipe_length,
            ),
        ))
        .with_row(pair(
            checkbox(
                "sprinkler_pressure",
                t("display.pressure_at_sprinklers"),
                settings.label_sprinkler_pressure,
            ),
            checkbox(
                "coverage",
                t("display.coverage_circles"),
                settings.label_coverage,
            ),
        ))
        .with_control(section(t("display.scale_and_text")))
        .with_row(pair(
            number_control(
                "plot_scale",
                t("display.plot_scale_1_n"),
                f64::from(settings.plot_scale),
                Some(1.0),
            ),
            number_control(
                "text_height_mm",
                t("display.text_height_on_paper_mm"),
                settings.text_height_mm,
                Some(0.01),
            ),
        ))
        .with_row(pair(
            choice_control(
                "label_all",
                t("display.all_labels"),
                vec![
                    t("display.keep_current").to_string(),
                    t("display.all_on").to_string(),
                    t("display.all_off").to_string(),
                ],
                KEEP,
            ),
            DialogControl::InfoText {
                text: tf(
                    "display.model_text_height_m_at",
                    &[
                        (
                            "label_height_m",
                            &format!("{:.3}", settings.label_height_m()),
                        ),
                        ("plot_scale", &settings.plot_scale),
                    ],
                ),
                align_h: None,
            },
        ))
}

/// Merge a submitted dialog map into a copy of the current settings.
///
/// Missing controls keep their current value (the host only sends controls it
/// rendered). Pure, so tests drive every branch without a host.
///
/// # Errors
/// A message when the plot scale or text height is not usable.
pub fn parse_dialog(
    values: &std::collections::HashMap<String, ocs_plugin_api::dialog::DialogValue>,
    current: &PluginSettings,
) -> Result<PluginSettings, String> {
    let mut next = current.clone();
    if let Some(value) = flag(values, "node_numbers") {
        next.label_node_numbers = value;
    }
    if let Some(value) = flag(values, "sprinkler_numbers") {
        next.label_sprinkler_numbers = value;
    }
    if let Some(value) = flag(values, "pipe_dn") {
        next.label_pipe_dn = value;
    }
    if let Some(value) = flag(values, "pipe_flow") {
        next.label_pipe_flow = value;
    }
    if let Some(value) = flag(values, "pipe_velocity") {
        next.label_pipe_velocity = value;
    }
    if let Some(value) = flag(values, "pipe_length") {
        next.label_pipe_length = value;
    }
    if let Some(value) = flag(values, "sprinkler_pressure") {
        next.label_sprinkler_pressure = value;
    }
    if let Some(value) = flag(values, "coverage") {
        next.label_coverage = value;
    }
    if let Some(value) = number(values, "plot_scale") {
        next.plot_scale = parse_plot_scale(value)?;
    }
    if let Some(value) = number(values, "text_height_mm") {
        next.text_height_mm = parse_text_height(value)?;
    }
    match choice_index(values, "label_all") {
        Some(ALL_ON) => next.set_all_labels(true),
        Some(ALL_OFF) => next.set_all_labels(false),
        _ => {}
    }
    Ok(next)
}

/// Parse the compact command payload of `SPRI_LABELS_SETUP[_APPLY]`.
///
/// Tokens are `key=value`: `all`, `node`, `sprinkler`, `dn`, `flow`,
/// `velocity`, `length`, `pressure`, `coverage` (on/off/1/0), `scale` and
/// `height`. Used by the command line and the tests.
///
/// # Errors
/// Unknown keys or values, or an unusable scale/height.
pub fn parse_payload(payload: &str, current: &PluginSettings) -> Result<PluginSettings, String> {
    let mut next = current.clone();
    for token in payload.split_whitespace() {
        let (key, value) = token.split_once('=').ok_or_else(|| {
            tf(
                "display.expected_key_value_got",
                &[("token", &format!("{:?}", token))],
            )
        })?;
        match key.to_ascii_lowercase().as_str() {
            "all" => next.set_all_labels(parse_switch(value)?),
            "node" => next.label_node_numbers = parse_switch(value)?,
            "sprinkler" => next.label_sprinkler_numbers = parse_switch(value)?,
            "dn" => next.label_pipe_dn = parse_switch(value)?,
            "flow" => next.label_pipe_flow = parse_switch(value)?,
            "velocity" => next.label_pipe_velocity = parse_switch(value)?,
            "length" => next.label_pipe_length = parse_switch(value)?,
            "pressure" => next.label_sprinkler_pressure = parse_switch(value)?,
            "coverage" => next.label_coverage = parse_switch(value)?,
            "scale" => {
                next.plot_scale = parse_plot_scale(value.parse::<f64>().map_err(|_| {
                    tf(
                        "display.invalid_plot_scale",
                        &[("value", &format!("{:?}", value))],
                    )
                })?)?;
            }
            "height" => {
                next.text_height_mm = parse_text_height(value.parse::<f64>().map_err(|_| {
                    tf(
                        "display.invalid_text_height",
                        &[("value", &format!("{:?}", value))],
                    )
                })?)?;
            }
            other => {
                return Err(tf(
                    "display.unknown_setting",
                    &[("other", &format!("{:?}", other))],
                ))
            }
        }
    }
    Ok(next)
}

fn parse_switch(value: &str) -> Result<bool, String> {
    match value.to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" => Ok(true),
        "off" | "0" | "false" | "no" => Ok(false),
        other => Err(tf(
            "display.expected_on_off_got",
            &[("other", &format!("{:?}", other))],
        )),
    }
}

fn parse_plot_scale(value: f64) -> Result<u32, String> {
    if !value.is_finite() || value < 1.0 || value > 10_000.0 || value.fract() != 0.0 {
        return Err(tf("display.plot_scale_1_n_must", &[("value", &value)]));
    }
    Ok(value as u32)
}

fn parse_text_height(value: f64) -> Result<f64, String> {
    if !value.is_finite() || value <= 0.0 || value > 1000.0 {
        return Err(tf(
            "display.text_height_must_be_greater",
            &[("value", &value)],
        ));
    }
    Ok(value)
}

/// Dispatch this feature's commands.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let (name, rest) = match cmd.trim().split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (cmd.trim(), ""),
    };
    match name {
        "SPRI_LABELS_SETUP" if rest.is_empty() => {
            let settings = drawing_settings(host);
            let pipe_labels = persist::load_project(host)
                .ok()
                .flatten()
                .map_or(true, |project| {
                    crate::features::pipe_labels::enabled(&project)
                });
            crate::interactive::start(
                host,
                Box::new(LabelsSetupCommand::new(settings, pipe_labels)),
            );
            true
        }
        "SPRI_LABELS_SETUP" | "SPRI_LABELS_SETUP_APPLY" => {
            if let Err(error) = apply(host, rest) {
                host.push_error(&tf("display.text", &[("error", &error)]));
            }
            true
        }
        _ => false,
    }
}

/// Read the label settings from the drawing record (fallback: session state).
fn drawing_settings(host: &dyn HostApi) -> PluginSettings {
    load_settings(host).unwrap_or_else(|| setup::current_state().1)
}

fn load_settings(host: &dyn HostApi) -> Option<PluginSettings> {
    let project = persist::load_project(host).ok().flatten()?;
    Some(crate::setup::command::settings_of(&project))
}

/// Save the settings in the drawing and redraw the display.
fn apply(host: &mut dyn HostApi, payload: &str) -> Result<(), String> {
    let current = drawing_settings(host);
    let settings = if payload.is_empty() {
        take_pending().unwrap_or(current)
    } else {
        parse_payload(payload, &current)?
    };

    let mut project = persist::load_project(host)
        .map_err(|error| error.to_string())?
        .unwrap_or_else(Project::new);
    let header = project.header.clone();
    let value = serde_json::to_value(&settings).map_err(|error| error.to_string())?;
    project.legacy.insert(SETTINGS_KEY.to_string(), value);
    crate::undo::begin(host, t("display.label_settings"));
    let saved = persist::save_project(host, &project).map_err(|error| error.to_string());
    crate::undo::end(host);
    saved?;
    setup::set_current_state(header, settings.clone());

    host.push_info(&tf(
        "display.plot_scale_1_text_mm",
        &[
            ("plot_scale", &settings.plot_scale),
            ("text_height_mm", &format!("{:.2}", settings.text_height_mm)),
            (
                "label_height_m",
                &format!("{:.3}", settings.label_height_m()),
            ),
            ("value", &label_summary(&settings)),
        ],
    ));
    redraw(host);
    if let Some(on) = PENDING_PIPE_LABELS.with(std::cell::Cell::take) {
        crate::features::pipe_labels::switch(host, Some(on));
    }
    Ok(())
}

/// Human-readable summary of the active label groups.
fn label_summary(settings: &PluginSettings) -> String {
    let mut on = Vec::new();
    for (enabled, name) in [
        (settings.label_node_numbers, "nodes"),
        (settings.label_sprinkler_numbers, "sprinklers"),
        (settings.label_pipe_dn, "DN"),
        (settings.label_pipe_flow, "flow"),
        (settings.label_pipe_velocity, "velocity"),
        (settings.label_pipe_length, "length"),
        (settings.label_sprinkler_pressure, "pressure"),
        (settings.label_coverage, "coverage"),
    ] {
        if enabled {
            on.push(name);
        }
    }
    if on.is_empty() {
        t("common.off").to_string()
    } else {
        on.join(", ")
    }
}

/// Redraw labels/arrows/coverage from the stored results through the existing
/// `SPRI_COLOR` display path (`calc` keeps its display module private).
fn redraw(host: &mut dyn HostApi) {
    let mode = crate::calc::colour_mode();
    crate::calc::dispatch(host, &format!("SPRI_COLOR {}", mode.token()));
}

/// Interactive command that owns the label dialog.
struct LabelsSetupCommand {
    settings: PluginSettings,
    pipe_labels: bool,
    dialog_pending: bool,
    error: Option<String>,
}

impl LabelsSetupCommand {
    fn new(settings: PluginSettings, pipe_labels: bool) -> Self {
        Self {
            settings,
            pipe_labels,
            dialog_pending: true,
            error: None,
        }
    }
}

impl InteractiveCommand for LabelsSetupCommand {
    fn prompt(&self) -> String {
        t("display.configure_the_drawing_labels_and").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.dialog_pending
            .then(|| labels_setup_dialog(&self.settings, self.pipe_labels, self.error.as_deref()))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        match response {
            DialogResponse::Cancelled => {
                self.dialog_pending = false;
                CommandStep::Cancel
            }
            DialogResponse::Submitted(values) => match parse_dialog(&values, &self.settings) {
                Ok(settings) => {
                    self.settings = settings.clone();
                    store_pending(settings);
                    let pipe_labels = flag(&values, PIPE_LABELS_ID).unwrap_or(self.pipe_labels);
                    PENDING_PIPE_LABELS.with(|cell| {
                        cell.set((pipe_labels != self.pipe_labels).then_some(pipe_labels))
                    });
                    self.dialog_pending = false;
                    crate::command_line::dispatch("SPRI_LABELS_SETUP_APPLY")
                }
                Err(error) => {
                    self.error = Some(error);
                    // Keep the dialog pending so the host reopens it with the
                    // validation line (same pattern as SPRI_PUMP).
                    self.dialog_pending = true;
                    CommandStep::NeedPoint
                }
            },
        }
    }
}

/// A static section heading (`InfoText`).
fn section(text: &str) -> DialogControl {
    DialogControl::InfoText {
        text: text.to_string(),
        align_h: None,
    }
}

fn checkbox(id: &str, label: &str, default: bool) -> DialogControl {
    DialogControl::Checkbox {
        id: id.to_string(),
        label: label.to_string(),
        default,
    }
}

fn number_control(id: &str, label: &str, default: f64, min: Option<f64>) -> DialogControl {
    DialogControl::Number {
        id: id.to_string(),
        label: label.to_string(),
        default,
        min,
        max: None,
        step: None,
    }
}

fn choice_control(
    id: &str,
    label: &str,
    options: Vec<String>,
    default_index: usize,
) -> DialogControl {
    DialogControl::Choice {
        id: id.to_string(),
        label: label.to_string(),
        options,
        default_index,
    }
}

fn pair(left: DialogControl, right: DialogControl) -> ocs_plugin_api::dialog::DialogRow {
    ocs_plugin_api::dialog::DialogRow::new(vec![left, right])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::dialog::DialogValue;
    use std::collections::HashMap;

    #[test]
    fn dialog_toggles_change_the_settings() {
        let current = PluginSettings::default();
        let mut values = HashMap::new();
        values.insert("node_numbers".to_string(), DialogValue::Bool(false));
        values.insert("pipe_length".to_string(), DialogValue::Bool(false));
        values.insert("coverage".to_string(), DialogValue::Bool(true));
        let next = parse_dialog(&values, &current).expect("valid");
        assert!(!next.label_node_numbers);
        assert!(!next.label_pipe_length);
        assert!(next.label_coverage);
        assert!(next.label_pipe_dn, "unmentioned toggles keep their value");
    }

    #[test]
    fn all_on_and_all_off_cover_every_switch() {
        let current = PluginSettings::default();
        let mut values = HashMap::new();
        values.insert(
            "label_all".to_string(),
            DialogValue::Choice {
                index: ALL_OFF,
                text: "All off".to_string(),
            },
        );
        let off = parse_dialog(&values, &current).expect("valid");
        assert!(!off.label_node_numbers);
        assert!(!off.label_sprinkler_numbers);
        assert!(!off.label_pipe_dn);
        assert!(!off.label_pipe_flow);
        assert!(!off.label_pipe_velocity);
        assert!(!off.label_pipe_length);
        assert!(!off.label_sprinkler_pressure);
        assert!(!off.label_coverage);

        values.insert(
            "label_all".to_string(),
            DialogValue::Choice {
                index: ALL_ON,
                text: "All on".to_string(),
            },
        );
        let on = parse_dialog(&values, &off).expect("valid");
        assert!(on.label_node_numbers);
        assert!(on.label_pipe_dn);
        assert!(on.label_pipe_flow);
        assert!(on.label_pipe_velocity);
        assert!(on.label_pipe_length);
        assert!(on.label_sprinkler_pressure);
        assert!(on.label_coverage);
    }

    #[test]
    fn payload_sets_scale_and_text_height() {
        let current = PluginSettings::default();
        let next = parse_payload("scale=50 height=3.0 all=off", &current).expect("valid");
        assert_eq!(next.plot_scale, 50);
        assert!((next.text_height_mm - 3.0).abs() < 1e-12);
        assert!(!next.label_pipe_dn);
        assert!(parse_payload("scale=0", &current).is_err());
        assert!(parse_payload("height=-1", &current).is_err());
        assert!(parse_payload("unknown=on", &current).is_err());
    }

    #[test]
    fn dialog_is_host_renderable() {
        let dialog = labels_setup_dialog(&PluginSettings::default(), true, None);
        assert!(dialog.width.is_some_and(|width| width <= 760.0));
        assert!(dialog.rows.len() <= 10);
        let mut ids = std::collections::BTreeSet::new();
        for row in &dialog.rows {
            assert!((1..=2).contains(&row.controls.len()));
            for control in &row.controls {
                if let Some(id) = control.id() {
                    assert!(ids.insert(id.to_string()), "duplicate id {id}");
                }
            }
        }
        for required in [
            "node_numbers",
            "sprinkler_numbers",
            "pipe_dn",
            "pipe_flow",
            "pipe_velocity",
            "pipe_length",
            "sprinkler_pressure",
            "coverage",
            "plot_scale",
            "text_height_mm",
            "label_all",
        ] {
            assert!(ids.contains(required), "missing {required}");
        }
    }
}
