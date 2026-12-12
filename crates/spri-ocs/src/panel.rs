//! The "Sprinkler" dock panel: project, network status, design
//! areas, the calculation verdict with key figures and warnings, and display controls.
//!
//! The panel is rebuilt and re-registered after every plugin command that changes what it
//! shows (registering a panel with an existing id replaces its content). Buttons carry plugin
//! commands as their action, which the host dispatches directly.

use crate::i18n::{t, tf};
use crate::units::Quantity;
use std::sync::Mutex;

use ocs_plugin_api::dialog::{DialogControl, PanelDef, TextStyle};
use ocs_plugin_api::host::HostApi;
use spri_model::Project;

use crate::calc::critical_sprinkler;

/// Panel id and its toggle command.
pub const PANEL_ID: &str = "spri_sprinkler";
/// Command that opens/refreshes the panel.
pub const PANEL_COMMAND: &str = "SPRI_PANEL";

/// What the last `SPRI_CHECK` found (kept until the next check or calculation).
#[derive(Debug, Clone, Default)]
pub struct CheckStatus {
    /// Number of errors.
    pub errors: usize,
    /// Number of warnings.
    pub warnings: usize,
    /// The first few issue lines, already formatted.
    pub lines: Vec<String>,
}

/// One pump's duty figures (Pumpe).
#[derive(Debug, Clone, PartialEq)]
pub struct PumpFigures {
    /// Stable pump id.
    pub id: spri_model::PumpId,
    /// Pump number or label for the panel/report.
    pub label: String,
    /// Duty flow through the pump link, l/min.
    pub flow_l_min: f64,
    /// Speed-scaled available head `H(Q)` at the duty flow, bar.
    pub head_bar: f64,
    /// Suction pressure at the pump inlet node, bar.
    pub suction_bar: f64,
    /// Discharge pressure at the pump outlet, bar.
    pub discharge_bar: f64,
    /// Pressure the network requires at the pump outlet for this duty flow, bar.
    pub required_outlet_bar: Option<f64>,
}

/// Supply figures computed by the calculation.
#[derive(Debug, Clone, Default)]
pub struct SupplyFigures {
    /// Pressure available at the supply, bar.
    pub available_bar: Option<f64>,
    /// Pressure required at the supply for the design area, bar (negative =
    /// surplus head; never clamped).
    pub required_bar: Option<f64>,
    /// Volumetric flow at the supply, l/min.
    pub flow_l_min: Option<f64>,
    /// One entry per placed pump (empty without pumps).
    pub pumps: Vec<PumpFigures>,
    /// Supply/pump diagram (one source for chart and reserves).
    pub diagram: Option<crate::calc::export::SupplyDiagram>,
}

impl SupplyFigures {
    /// Pressure reserve `P_op − P_hydr`, bar (negative = shortfall).
    pub fn reserve_bar(&self) -> Option<f64> {
        self.diagram
            .as_ref()
            .and_then(crate::calc::export::SupplyDiagram::pressure_reserve_bar)
    }
}

thread_local! {

    // Per thread: the plugin runs on one thread; parallel tests must not share it.

    static LAST_CHECK_CELL: &'static Mutex<Option<CheckStatus>> = Box::leak(Box::new(Mutex::new(None)));

}

#[allow(non_snake_case)]
fn LAST_CHECK() -> &'static Mutex<Option<CheckStatus>> {
    LAST_CHECK_CELL.with(|cell| *cell)
}
thread_local! {
    // Per thread: the plugin runs on one thread; parallel tests must not share it.
    static LAST_SUPPLY_CELL: &'static Mutex<Option<SupplyFigures>> = Box::leak(Box::new(Mutex::new(None)));
}

#[allow(non_snake_case)]
fn LAST_SUPPLY() -> &'static Mutex<Option<SupplyFigures>> {
    LAST_SUPPLY_CELL.with(|cell| *cell)
}
// Last `SPRI_STATUS` Q/P lines, shown in the panel.
thread_local! {
    // Per thread: the plugin runs on one thread; parallel tests must not share it.
    static LAST_STATUS_CELL: &'static Mutex<Vec<String>> = Box::leak(Box::new(Mutex::new(Vec::new())));
}

#[allow(non_snake_case)]
fn LAST_STATUS() -> &'static Mutex<Vec<String>> {
    LAST_STATUS_CELL.with(|cell| *cell)
}

/// Remember the result of a network check for the panel.
pub fn set_check_status(status: CheckStatus) {
    *LAST_CHECK().lock().unwrap_or_else(|p| p.into_inner()) = Some(status);
}

/// Remember the last Q/P status line of the selected element for the panel.
pub fn set_status(lines: Vec<String>) {
    *LAST_STATUS().lock().unwrap_or_else(|p| p.into_inner()) = lines;
}

/// Remember the supply figures of the last calculation for the panel.
pub fn set_supply_figures(figures: SupplyFigures) {
    *LAST_SUPPLY().lock().unwrap_or_else(|p| p.into_inner()) = Some(figures);
}

/// Rebuild and show the panel for `project` (`None`: no project in the drawing yet).
pub fn refresh(host: &mut dyn HostApi, project: Option<&Project>) {
    let check = LAST_CHECK()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let supply = LAST_SUPPLY()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .unwrap_or_default();
    let mut panel = PanelDef::new(PANEL_ID, t("panel.title"));
    panel.width = Some(340.0);
    panel.command = Some(PANEL_COMMAND.to_string());
    panel.controls = build_controls(project, check.as_ref(), supply);
    // Registering again replaces the content; a host without panels simply returns false.
    if host.register_panel(panel) {
        let _ = host.toggle_panel(PANEL_ID, Some(true));
    }
}

fn info(text: impl Into<String>) -> DialogControl {
    DialogControl::InfoText {
        text: text.into(),
        align_h: None,
    }
}

fn styled(text: impl Into<String>, style: TextStyle) -> DialogControl {
    DialogControl::StyledText {
        text: text.into(),
        style,
        align_h: None,
    }
}

/// Label/value rows as two aligned columns: labels plain with a bullet, values in `style`.
fn fact_table(facts: Vec<(String, String, TextStyle)>) -> DialogControl {
    let mut labels = Vec::new();
    let mut values = Vec::new();
    for (label, value, style) in facts {
        labels.push(styled(format!("•  {label}"), TextStyle::Normal));
        values.push(styled(value, style));
    }
    row(vec![
        DialogControl::Column {
            controls: labels,
            align_h: None,
            align_v: None,
        },
        DialogControl::Column {
            controls: values,
            align_h: None,
            align_v: None,
        },
    ])
}

fn button(id: &str, label: &str, action: &str) -> DialogControl {
    DialogControl::Button {
        id: id.to_string(),
        label: label.to_string(),
        // One token, so the host does not feed the arguments to the command (`command_line`).
        action: Some(crate::command_line::single(action)),
        align_h: None,
        width: None,
    }
}

fn row(controls: Vec<DialogControl>) -> DialogControl {
    DialogControl::Row {
        controls,
        align_h: None,
        align_v: None,
    }
}

fn section(id: &str, title: &str, controls: Vec<DialogControl>) -> DialogControl {
    DialogControl::Fields {
        id: id.to_string(),
        title: Some(title.to_string()),
        controls,
        collapsed: false,
    }
}

/// The panel's controls, built from plain data so it can be tested without a host.
pub fn build_controls(
    project: Option<&Project>,
    check: Option<&CheckStatus>,
    supply: SupplyFigures,
) -> Vec<DialogControl> {
    let units = crate::units::current();
    // The panel describes the stored run, not the settings as they are now;
    // an unsolved drawing uses the project settings.
    let settings = match project {
        Some(project) => crate::features::dry::run_settings(project),
        None => crate::setup::current_state().1,
    };
    let mut controls = Vec::new();

    // 1. Project
    let mut project_rows = Vec::new();
    match project {
        Some(p) => {
            let h = &p.header;
            if !h.object_name.is_empty() || !h.project_number.is_empty() {
                project_rows.push(info(
                    format!("{} {}", h.project_number, h.object_name)
                        .trim()
                        .to_string(),
                ));
            }
            let hazard = &crate::features::dry::run_header(p).hazard_class;
            project_rows.push(info(format!(
                "{} · {} · {}",
                settings.standard.label(),
                if hazard.is_empty() {
                    t("panel.hazard_class_not_set")
                } else {
                    hazard
                },
                settings.system.label()
            )));
            // The run the block describes (run settings + run header).
            let system = crate::features::dry::summary(p);
            project_rows.push(info(tf(
                "panel.density_mm_min_over_m",
                &[
                    (
                        "design_density_mm_min",
                        &units.format(Quantity::Density, system.design_density_mm_min, 1),
                    ),
                    (
                        "design_area_m2",
                        &units.format(Quantity::Area, system.design_area_m2, 0),
                    ),
                    (
                        "c_value_default",
                        &format!("{:.0}", crate::features::dry::run_c_value_default(p)),
                    ),
                    ("label", &h.pipe_standard),
                ],
            )));
            if !matches!(system.system, crate::setup::SystemType::Wet) {
                project_rows.push(info(tf(
                    "panel.area_factor_m",
                    &[
                        ("area_factor", &format!("{:.2}", system.area_factor)),
                        (
                            "effective_design_area_m2",
                            &units.format(Quantity::Area, system.effective_design_area_m2, 1),
                        ),
                        (
                            "required_design_flow_l_min",
                            &system
                                .required_design_flow_l_min
                                .map(|flow| {
                                    tf(
                                        "panel.design_flow_l_min",
                                        &[("flow", &units.format(Quantity::Flow, flow, 0))],
                                    )
                                })
                                .unwrap_or_default(),
                        ),
                    ],
                )));
            }
            if let Some(volume) = &system.volume {
                project_rows.push(info(tf(
                    "panel.dry_volume_m_accelerator",
                    &[
                        (
                            "volume_m3",
                            &units.format(Quantity::Volume, volume.volume_m3, 2),
                        ),
                        (
                            "limit_m3",
                            &volume
                                .limit_m3
                                .map(|limit| {
                                    tf(
                                        "panel.m",
                                        &[("limit", &units.format(Quantity::Volume, limit, 2))],
                                    )
                                })
                                .unwrap_or_else(|| t("common.none").to_string()),
                        ),
                        (
                            "value",
                            &if settings.dry_accelerator {
                                t("common.yes")
                            } else {
                                t("common.no")
                            },
                        ),
                    ],
                )));
            }
            if let Some(delivery) = &system.delivery {
                project_rows.push(info(tf(
                    "panel.water_delivery_s_trip_s",
                    &[
                        ("delivery_s", &format!("{:.0}", delivery.delivery_s)),
                        ("limit_s", &format!("{:.0}", delivery.limit_s)),
                        ("trip_s", &format!("{:.1}", delivery.trip_s)),
                        ("transit_s", &format!("{:.1}", delivery.transit_s)),
                        (
                            "value",
                            &if delivery.exceeded {
                                t("panel.exceeded")
                            } else {
                                ""
                            },
                        ),
                    ],
                )));
            }
            if matches!(system.system, crate::setup::SystemType::Deluge) {
                project_rows.push(info(
                    t("panel.deluge_all_open_nozzles_sprinklers").to_string(),
                ));
            }
            for warning in &system.warnings {
                project_rows.push(info(format!("⚠ {warning}")));
            }
            project_rows.extend(crate::features::foam::panel_lines(p).into_iter().map(info));
        }
        None => project_rows.push(info(t("panel.no_sprinkler_project_in_this"))),
    }
    project_rows.push(row(vec![
        button("project", t("panel.edit_project"), "SPRI_PROJECT"),
        button("setup", t("panel.layers_symbols"), "SPRI_SETUP"),
    ]));
    controls.push(section("sec_project", t("panel.sec.project"), project_rows));

    // 2. Network
    let mut network_rows = Vec::new();
    if let Some(p) = project {
        let n = &p.network;
        // The counts are those of the last check; before one the stored network is empty and
        // "0 pipes · 0 sprinklers" would contradict the drawing.
        if !n.pipes.is_empty() || !n.emitters.is_empty() {
            network_rows.push(info(tf(
                "panel.pipes_sprinklers_nodes_supplies",
                &[
                    ("count", &n.pipes.len()),
                    ("count2", &n.emitters.len()),
                    ("count3", &n.nodes.len()),
                    ("count4", &n.supplies.len()),
                ],
            )));
        }
        let supply_labels: Vec<String> = n
            .supplies
            .values()
            .filter_map(|supply| {
                // An imported feed-in without a value must not read as "0.00 bar".
                if !supply.defined {
                    return Some(tf("panel.supply_not_set", &[("number", &supply.number)]));
                }
                if !supply.label.is_empty() {
                    Some(supply.label.clone())
                } else if !supply.number.is_empty() {
                    Some(supply.number.clone())
                } else {
                    None
                }
            })
            .collect();
        if !supply_labels.is_empty() {
            network_rows.push(info(tf(
                "panel.supply",
                &[("supply_labels", &supply_labels.join(" · "))],
            )));
        }
    }
    match check {
        Some(c) if c.errors == 0 => network_rows.push(info(tf(
            "panel.network_valid",
            &[(
                "value",
                &if c.warnings > 0 {
                    tf("panel.network_warnings", &[("count", &c.warnings)])
                } else {
                    String::new()
                },
            )],
        ))),
        Some(c) => {
            network_rows.push(info(tf("panel.problem_s_to_fix", &[("errors", &c.errors)])));
            for line in c.lines.iter().take(6) {
                network_rows.push(info(format!("  • {line}")));
            }
        }
        None => network_rows.push(info(t("panel.not_checked_yet"))),
    }
    network_rows.push(row(vec![button(
        "check",
        t("panel.check_network"),
        "SPRI_CHECK",
    )]));
    controls.push(section("sec_network", t("panel.sec.network"), network_rows));

    // 3. Design areas: one current area (see `features::design_area`). Each area is
    // a button that makes it current; the current one is marked and is what Calculate uses.
    let mut area_rows = Vec::new();
    match project {
        Some(p) if !p.design_areas.is_empty() => {
            let current = crate::features::design_area::current_index(p);
            // Areas listed by group (the `Group` level), ungrouped areas first.
            let grouped = p
                .design_areas
                .iter()
                .any(|area| !area.group.trim().is_empty());
            let mut order: Vec<usize> = (0..p.design_areas.len()).collect();
            order.sort_by(|a, b| {
                p.design_areas[*a]
                    .group
                    .trim()
                    .cmp(p.design_areas[*b].group.trim())
                    .then(a.cmp(b))
            });
            let mut last_group: Option<&str> = None;
            for index in order {
                let a = &p.design_areas[index];
                let group = a.group.trim();
                if grouped && last_group != Some(group) {
                    last_group = Some(group);
                    let heading = if group.is_empty() {
                        t("panel.no_group").to_string()
                    } else {
                        tf("panel.group", &[("group", &group)])
                    };
                    area_rows.push(DialogControl::StyledText {
                        text: heading,
                        style: ocs_plugin_api::dialog::TextStyle::Heading,
                        align_h: None,
                    });
                    let members = p
                        .design_areas
                        .iter()
                        .filter(|other| other.group.trim() == group)
                        .count();
                    if !group.is_empty() {
                        let mut buttons = Vec::new();
                        if members > 1 {
                            buttons.push(button(
                                &format!("calc_group_{index}"),
                                t("panel.calc_group"),
                                &format!("SPRI_CALC_ALL {group}"),
                            ));
                        }
                        let hidden = crate::features::design_area::hidden_groups(p).contains(group);
                        buttons.push(if hidden {
                            button(
                                &format!("show_group_{index}"),
                                t("panel.show_group"),
                                &format!("SPRI_DESIGNAREA_GROUP_SHOW {group}"),
                            )
                        } else {
                            button(
                                &format!("hide_group_{index}"),
                                t("panel.hide_group"),
                                &format!("SPRI_DESIGNAREA_GROUP_HIDE {group}"),
                            )
                        });
                        buttons.push(button(
                            &format!("delete_group_{index}"),
                            t("panel.delete_group"),
                            &format!("SPRI_DESIGNAREA_GROUP_DELETE {group}"),
                        ));
                        area_rows.push(row(buttons));
                    }
                }
                let name = if a.label.trim().is_empty() {
                    a.number.clone()
                } else {
                    format!("{} — {}", a.number, a.label.trim())
                };
                let covered = crate::features::design_area::covered_m2(p, a);
                let summary = if a.area_m2 > 0.0 && a.target_density_mm_min > 0.0 {
                    tf(
                        "panel.area_summary",
                        &[
                            ("name", &name),
                            ("count", &a.members.len()),
                            ("covered", &units.format(Quantity::Area, covered, 0)),
                            ("area", &units.format(Quantity::Area, a.area_m2, 0)),
                            (
                                "density",
                                &units.format(Quantity::Density, a.target_density_mm_min, 1),
                            ),
                        ],
                    )
                } else {
                    tf(
                        "panel.area_summary_unsized",
                        &[
                            ("name", &name),
                            ("count", &a.members.len()),
                            ("covered", &units.format(Quantity::Area, covered, 0)),
                        ],
                    )
                };
                if current == Some(index) {
                    area_rows.push(DialogControl::StyledText {
                        text: tf("panel.area_current", &[("summary", &summary)]),
                        style: ocs_plugin_api::dialog::TextStyle::Strong,
                        align_h: None,
                    });
                } else {
                    area_rows.push(button(
                        &format!("area_{index}"),
                        &tf("panel.area_other", &[("summary", &summary)]),
                        &format!("SPRI_DESIGNAREA_SET {}", a.number),
                    ));
                }
            }
            area_rows.push(info(t("panel.area_hint")));
        }
        _ => area_rows.push(info(t("panel.no_design_area_yet_all"))),
    }
    let has_areas = project.is_some_and(|p| !p.design_areas.is_empty());
    if has_areas {
        area_rows.push(row(vec![
            button("area_pick", t("panel.area_pick"), "SPRI_DESIGNAREA"),
            button(
                "area_new",
                t("panel.new_design_area"),
                "SPRI_DESIGNAREA_NEW",
            ),
        ]));
        area_rows.push(row(vec![
            button("area_edit", t("panel.area_edit"), "SPRI_DESIGNAREA_EDIT"),
            button(
                "area_delete",
                t("panel.area_delete"),
                "SPRI_DESIGNAREA_DELETE",
            ),
        ]));
    } else {
        area_rows.push(button(
            "area_new",
            t("panel.new_design_area"),
            "SPRI_DESIGNAREA_NEW",
        ));
    }
    let calc_label = match project.and_then(crate::features::design_area::current) {
        Some(area) => tf("panel.calc_area", &[("number", &area.number)]),
        None => t("common.calculate").to_string(),
    };
    if project.is_some_and(|p| p.design_areas.len() > 1) {
        area_rows.push(row(vec![
            button("calc", &calc_label, "SPRI_CALC"),
            button("calc_all", t("panel.calc_all"), "SPRI_CALC_ALL"),
        ]));
    } else {
        area_rows.push(button("calc", &calc_label, "SPRI_CALC"));
    }
    controls.push(section("sec_areas", t("panel.design_areas"), area_rows));

    // 4. Result: a coloured verdict, then label/value rows (values bold).
    let mut result_rows = Vec::new();
    match project.and_then(|p| p.results.as_ref().map(|r| (p, r))) {
        Some((p, r)) => {
            if p.legacy
                .get(crate::calc::STALE_KEY)
                .and_then(|value| value.as_bool())
                .unwrap_or(false)
            {
                result_rows.push(styled(t("panel.results_stale"), TextStyle::Warning));
            }
            let meta = crate::calc::export::ReportMeta {
                available_bar: supply.available_bar,
                required_bar: supply.required_bar,
                supply_flow_l_min: supply.flow_l_min,
                pumps: supply.pumps.clone(),
                diagram: supply.diagram.clone(),
                ..crate::calc::export::ReportMeta::default()
            };
            // The design flow (`Q hydr`) is the flow the required pressure
            // belongs to; never the solved supply flow.
            let outcome = crate::calc::export::supply_outcome(&meta);
            let no_intersection = matches!(
                outcome,
                crate::calc::export::SupplyOutcome::NoIntersection(_)
            );
            let pressure = |bar: f64| units.format(Quantity::Pressure, bar, 2);
            let mut facts: Vec<(String, String, TextStyle)> = Vec::new();
            let headline = match &outcome {
                crate::calc::export::SupplyOutcome::Sufficient {
                    required_bar,
                    available_bar,
                    reserve_bar,
                } => {
                    facts.push((
                        t("panel.f.required").into(),
                        pressure(*required_bar),
                        TextStyle::Strong,
                    ));
                    facts.push((
                        t("panel.f.available").into(),
                        pressure(*available_bar),
                        TextStyle::Strong,
                    ));
                    facts.push((
                        t("panel.f.reserve").into(),
                        pressure(*reserve_bar),
                        TextStyle::Success,
                    ));
                    styled(t("fmt.supply_sufficient"), TextStyle::Success)
                }
                crate::calc::export::SupplyOutcome::Insufficient {
                    required_bar,
                    available_bar,
                    shortfall_bar,
                } => {
                    facts.push((
                        t("panel.f.required").into(),
                        pressure(*required_bar),
                        TextStyle::Strong,
                    ));
                    facts.push((
                        t("panel.f.available").into(),
                        pressure(*available_bar),
                        TextStyle::Strong,
                    ));
                    facts.push((
                        t("panel.f.shortfall").into(),
                        pressure(*shortfall_bar),
                        TextStyle::Danger,
                    ));
                    styled(t("fmt.supply_insufficient"), TextStyle::Danger)
                }
                crate::calc::export::SupplyOutcome::NoIntersection(_) => {
                    styled(t("exp.no_intersection_pump_curve"), TextStyle::Danger)
                }
                crate::calc::export::SupplyOutcome::Undetermined => {
                    if let Some(required) = supply.required_bar {
                        facts.push((
                            t("panel.f.required").into(),
                            pressure(required),
                            TextStyle::Strong,
                        ));
                    }
                    styled(
                        crate::calc::export::supply_verdict_text(
                            &meta,
                            crate::calc::export::VerdictStyle::Short,
                        ),
                        TextStyle::Warning,
                    )
                }
            };
            result_rows.push(headline);
            if let Some(flow) = supply.flow_l_min {
                facts.push((
                    t("panel.f.design_flow").into(),
                    units.format(Quantity::Flow, flow, 1),
                    TextStyle::Strong,
                ));
            }
            if let Some(envelope) = crate::calc::export::pressure_envelope(r) {
                facts.push((
                    t("panel.f.sprinklers_flowing").into(),
                    envelope.count.to_string(),
                    TextStyle::Strong,
                ));
                facts.push((
                    t("panel.f.sprinkler_pressure").into(),
                    format!(
                        "{} – {}",
                        units.format_value(Quantity::Pressure, envelope.min_bar, 2),
                        pressure(envelope.max_bar)
                    ),
                    TextStyle::Strong,
                ));
                if let Some(e) =
                    critical_sprinkler(p, r).and_then(|(id, _)| p.network.emitters.get(&id))
                {
                    let name = if e.number.is_empty() {
                        &e.label
                    } else {
                        &e.number
                    };
                    facts.push((
                        t("panel.f.critical").into(),
                        name.clone(),
                        TextStyle::Strong,
                    ));
                }
            }
            let vmax = crate::calc::export::max_velocity(r);
            let limit = settings.effective_velocity_limit_m_s();
            facts.push((
                t("panel.f.max_velocity").into(),
                tf(
                    "panel.f.velocity_of_limit",
                    &[
                        ("vmax", &units.format(Quantity::Velocity, vmax, 1)),
                        ("limit", &units.format(Quantity::Velocity, limit, 1)),
                    ],
                ),
                if vmax > limit {
                    TextStyle::Warning
                } else {
                    TextStyle::Strong
                },
            ));
            result_rows.push(fact_table(facts));
            for pump in &supply.pumps {
                let n_ok = || t("exp.n_ok").to_string();
                result_rows.push(styled(
                    tf("panel.f.pump", &[("label", &pump.label)]),
                    TextStyle::Heading,
                ));
                result_rows.push(fact_table(vec![
                    (
                        "Q".to_string(),
                        if no_intersection {
                            n_ok()
                        } else {
                            units.format(Quantity::Flow, pump.flow_l_min, 0)
                        },
                        TextStyle::Strong,
                    ),
                    (
                        "H".to_string(),
                        if no_intersection {
                            n_ok()
                        } else {
                            pressure(pump.head_bar)
                        },
                        TextStyle::Strong,
                    ),
                    (
                        t("panel.f.suction").into(),
                        pressure(pump.suction_bar),
                        TextStyle::Strong,
                    ),
                    (
                        t("panel.f.discharge").into(),
                        pressure(pump.discharge_bar),
                        TextStyle::Strong,
                    ),
                ]));
            }
            if r.warnings.is_empty() {
                result_rows.push(styled(
                    format!("✔ {}", t("panel.no_warnings")),
                    TextStyle::Success,
                ));
            } else {
                result_rows.push(styled(
                    tf(
                        "panel.warning_s",
                        &[("count", &r.warnings.len()), ("value", &String::new())],
                    ),
                    TextStyle::Warning,
                ));
                for w in r.warnings.iter().take(8) {
                    result_rows.push(styled(format!("•  {}", w.message), TextStyle::Normal));
                }
                if r.warnings.len() > 8 {
                    result_rows.push(info(tf(
                        "panel.more_see_results",
                        &[("value", &(r.warnings.len() - 8))],
                    )));
                }
            }
            result_rows.push(row(vec![
                button("results", t("panel.result_tables"), "SPRI_RESULTS"),
                button("report", t("panel.report"), "SPRI_RESULTS_EXPORT"),
            ]));
            result_rows.push(row(vec![button(
                "clear_results",
                t("panel.clear_results"),
                "SPRI_CLEAR_RESULTS",
            )]));
        }
        None => result_rows.push(info(t("panel.no_calculation_yet"))),
    }
    controls.push(section("sec_result", t("panel.sec.result"), result_rows));

    // 5. Standard check (Normprüfung)
    if let Some(p) = project {
        let design_lines = crate::calc::design::panel_lines(p);
        if !design_lines.is_empty() {
            controls.push(section(
                "sec_design",
                t("panel.standard_check"),
                design_lines.into_iter().map(info).collect(),
            ));
        }
    }

    // The output pages and the result tables live in the Results window (SPRI_RESULTS):
    // in a 340 px panel they were unreadable.

    // 7. Display
    let mode = crate::calc::colour_mode();
    controls.push(section(
        "sec_display",
        t("panel.sec.display"),
        vec![
            info(tf(
                "panel.labels_colours",
                &[
                    (
                        "value",
                        &if crate::calc::labels_enabled() {
                            t("common.on")
                        } else {
                            t("common.off")
                        },
                    ),
                    ("name", &mode.name()),
                ],
            )),
            row(vec![
                button("labels", t("panel.labels_on_off"), "SPRI_LABELS"),
                button("col_s", t("panel.btn.standard"), "SPRI_COLOR S"),
                button("col_w", t("panel.btn.water_flow"), "SPRI_COLOR W"),
            ]),
            row(vec![
                button("col_d", t("panel.btn.loss"), "SPRI_COLOR D"),
                button("col_f", t("panel.btn.velocity"), "SPRI_COLOR F"),
                button("col_a", t("panel.btn.supply"), "SPRI_COLOR A"),
            ]),
            row(vec![button("status", t("panel.btn.status"), "SPRI_STATUS")]),
        ],
    ));

    // 8. Last Q/P status line of the selected element.
    let status = LAST_STATUS()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    if !status.is_empty() {
        controls.push(section(
            "sec_status",
            t("panel.status_line"),
            status.into_iter().map(info).collect(),
        ));
    }
    controls
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(controls: &[DialogControl], out: &mut Vec<String>) {
        for c in controls {
            match c {
                DialogControl::InfoText { text, .. } | DialogControl::StyledText { text, .. } => {
                    out.push(text.clone())
                }
                DialogControl::Fields { controls, .. }
                | DialogControl::Row { controls, .. }
                | DialogControl::Column { controls, .. } => texts(controls, out),
                _ => {}
            }
        }
    }

    #[test]
    fn supply_label_is_shown_in_the_network_section() {
        let mut project = Project::new();
        let mut supply =
            spri_model::Supply::new(spri_model::SupplyId::new(), "E0", spri_model::NodeId::new());
        supply.label = "Pump 17 — Test pump".to_string();
        project.network.insert_supply(supply);
        let controls = build_controls(Some(&project), None, SupplyFigures::default());
        let mut all = Vec::new();
        texts(&controls, &mut all);
        assert!(all.iter().any(|text| text.contains("Pump 17 — Test pump")));
    }

    #[test]
    fn result_verdict_uses_the_design_flow_and_the_shared_outcome() {
        // The verdict flow is `Q hydr` from the supply
        // figures, not the solved supply flow, and the wording comes from the
        // same `SupplyOutcome` as the report.
        let mut project = Project::new();
        project.results = Some(spri_model::Results {
            summary: spri_model::Summary {
                total_supply: spri_model::Flow::from_l_min(805.0),
                ..spri_model::Summary::default()
            },
            ..spri_model::Results::default()
        });
        let controls = build_controls(
            Some(&project),
            None,
            SupplyFigures {
                available_bar: Some(3.5),
                required_bar: Some(4.0),
                flow_l_min: Some(256.48),
                ..SupplyFigures::default()
            },
        );
        let mut all = Vec::new();
        texts(&controls, &mut all);
        assert!(
            all.iter()
                .any(|line| line.contains("Water supply inadequate")),
            "supply verdict: {all:?}"
        );
        assert!(all.iter().any(|line| line.contains("256")), "{all:?}");
        assert!(!all.iter().any(|line| line.contains("805")), "{all:?}");
        // The verdict is coloured, the shortfall red.
        let text = format!("{controls:?}");
        assert!(text.contains("Danger"), "{text}");
    }

    #[test]
    fn empty_drawing_shows_guidance_and_actions() {
        let controls = build_controls(None, None, SupplyFigures::default());
        let mut all = Vec::new();
        texts(&controls, &mut all);
        assert!(all.iter().any(|t| t.contains("No sprinkler project")));
        assert!(all.iter().any(|t| t.contains("Not checked yet")));
        assert!(all.iter().any(|t| t.contains("No calculation yet")));
    }

    #[test]
    fn area_summary_shows_the_live_member_coverage_against_the_area_size() {
        let mut project = Project::new();
        let emitter = spri_model::EmitterId::new();
        let mut sprinkler = spri_model::Emitter::new(
            emitter,
            "S1",
            spri_model::EmitterKind::Sprinkler,
            spri_model::NodeId::new(),
        );
        sprinkler.coverage_area_m2 = Some(12.0);
        project.network.insert_emitter(sprinkler);
        let mut area =
            spri_model::DesignArea::new(spri_model::DesignAreaId::new(), "A1", 5.0, 72.0);
        area.members.push(emitter);
        project.design_areas.push(area);

        let controls = build_controls(Some(&project), None, SupplyFigures::default());
        let text = format!("{controls:?}");
        assert!(
            text.contains("A1 · 1 sprinklers · covering 12 m² of 72 m²"),
            "summary missing: {text}"
        );
    }

    /// The result tables and the output pages live in the Results window only.
    #[test]
    fn the_panel_has_no_result_tables_or_output_pages() {
        let mut project = Project::new();
        project.results = Some(spri_model::Results::default());
        let controls = build_controls(Some(&project), None, SupplyFigures::default());
        let text = format!("{controls:?}");
        assert!(!text.contains("Table {"), "{text}");
        assert!(!text.contains("sec_pages"), "{text}");
    }

    #[test]
    fn check_errors_are_listed() {
        let status = CheckStatus {
            errors: 2,
            warnings: 0,
            lines: vec![
                "SPRI-E-TOP-001 open pipe end".into(),
                "SPRI-E-TOP-004 no supply".into(),
            ],
        };
        let controls = build_controls(
            Some(&Project::new()),
            Some(&status),
            SupplyFigures::default(),
        );
        let mut all = Vec::new();
        texts(&controls, &mut all);
        assert!(all.iter().any(|t| t.contains("2 problem(s)")));
        assert!(all.iter().any(|t| t.contains("no supply")));
    }
}
