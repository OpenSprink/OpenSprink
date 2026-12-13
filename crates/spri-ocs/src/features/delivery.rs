//! Water delivery time of dry and pre-action systems (`SPRI_DELIVERY`).
//!
//! The Calculate group's button works like the rest of the program: it runs
//! the hydraulic calculation (`SPRI_CALC`, the project's design area), then
//! the transient simulation ([`super::dry::calculate_delivery`]), and shows
//! the result in a window. The open sprinklers are the ones the designer
//! picked before, else the standard's number by the remote-branch-line rule
//! (NFPA 13 §8.2.4.3/§8.2.4.4: 1, 2 or 4 by hazard; two on the most remote
//! branch line, two on the next). The window's **Choose open sprinklers…**
//! starts the pick loop; Enter there runs the simulation again and reopens
//! the window. The delivery time is the latest first water of the open heads.
//!
//! The result is stored with the hydraulic results
//! ([`spri_model::Results::delivery`]): a new calculation replaces both, and
//! an edit marks both out of date. The picked heads are kept in the project
//! (`delivery.picked`) so the next run starts with them.
//!
//! **Unverified:** unlike the Hazen–Williams calculation this has no
//! baseline; it has not been checked against an approved or listed simulator
//! or real trip tests. The window and every result say so
//! (`dry.delivery_unverified`).
//!
//! Commands: `SPRI_DELIVERY` (calculate, simulate, window),
//! `SPRI_DELIVERY_HEADS` (pick loop), `SPRI_DELIVERY_PICK id,…` (toggle
//! heads), `SPRI_DELIVERY_APPLY [auto | id,…]` (simulate and show; no
//! argument = the picked heads).

use ocs_plugin_api::dialog::{
    DialogActionResponse, DialogControl, DialogDef, DialogEvent, DialogResponse, DialogRow,
    TextStyle,
};
use ocs_plugin_api::host::{CommandStep, EntityType, Handle, HostApi, InteractiveCommand};
use spri_model::{EmitterId, Project};

use super::{Feature, Group, Tool};
use crate::i18n::{t, tf};
use crate::persist::{find_stamped_entities, load_project, save_project, EntityStamp};
use crate::setup::dialog::SystemType;

/// Feature registration.
pub static FEATURE: Feature = Feature {
    name: "delivery",
    commands: &[
        "SPRI_DELIVERY",
        "SPRI_DELIVERY_HEADS",
        "SPRI_DELIVERY_PICK",
        "SPRI_DELIVERY_APPLY",
    ],
    dispatch,
    tools: &[Tool {
        group: Group::Calculate,
        command: "SPRI_DELIVERY",
        label: "ribbon.delivery",
        icon: include_bytes!("../../icons/delivery_time.svg"),
        large: false,
    }],
};

/// Project key of the picked open heads (emitter ids).
pub const PICKED_KEY: &str = "delivery.picked";

/// How close (plan, metres) the cursor must be to a sprinkler to pick it.
const PICK_RADIUS_M: f64 = 0.6;

fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let (verb, payload) = match cmd.split_once(char::is_whitespace) {
        Some((verb, payload)) => (verb, payload.trim()),
        None => (cmd.trim(), ""),
    };
    let outcome = match verb {
        "SPRI_DELIVERY" => start(host),
        "SPRI_DELIVERY_HEADS" => heads(host),
        "SPRI_DELIVERY_PICK" => pick(host, payload),
        "SPRI_DELIVERY_APPLY" => apply(host, payload),
        _ => return false,
    };
    if let Err(error) = outcome {
        host.push_error(&error);
    }
    true
}

/// The drawing's project when the delivery time can run, else the reason
/// (shown as information: nothing is wrong with the drawing).
fn ready_project(host: &dyn HostApi) -> Result<Project, &'static str> {
    let project = load_project(host)
        .ok()
        .flatten()
        .ok_or_else(|| t("delivery.calculate_first"))?;
    let system = super::dry::run_settings(&project).system;
    if !matches!(system, SystemType::Dry | SystemType::PreAction) {
        return Err(t("delivery.not_dry"));
    }
    if project.results.is_none() {
        return Err(t("delivery.calculate_first"));
    }
    let stale = project
        .legacy
        .get(crate::calc::STALE_KEY)
        .and_then(serde_json::Value::as_bool)
        == Some(true);
    if stale {
        return Err(t("delivery.results_out_of_date"));
    }
    Ok(project)
}

/// The picked heads that still exist in the network.
fn picked(project: &Project) -> Vec<EmitterId> {
    project
        .legacy
        .get(PICKED_KEY)
        .and_then(|value| serde_json::from_value::<Vec<EmitterId>>(value.clone()).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|id| project.network.emitters.contains_key(id))
        .collect()
}

fn store_picked(project: &mut Project, heads: &[EmitterId]) {
    project.legacy.insert(
        PICKED_KEY.to_string(),
        serde_json::to_value(heads).unwrap_or_default(),
    );
}

/// Emitter ids from `id,id,…`.
fn parse_ids(list: &str) -> Result<Vec<EmitterId>, String> {
    list.split(',')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(|token| {
            uuid::Uuid::parse_str(token)
                .map(EmitterId::from)
                .map_err(|_| format!("bad sprinkler id '{token}'"))
        })
        .collect()
}

/// `SPRI_DELIVERY`: calculate the drawing, run the delivery time with the
/// picked (else the automatic) open sprinklers and show the window.
fn start(host: &mut dyn HostApi) -> Result<(), String> {
    // A wet system gets the reason at once, not after a calculation.
    if let Some(project) = load_project(host).ok().flatten() {
        let system = crate::setup::command::settings_of(&project).system;
        if !matches!(system, SystemType::Dry | SystemType::PreAction) {
            host.push_info(t("delivery.not_dry"));
            return Ok(());
        }
    }
    if !crate::calc::calculate_now(host) {
        // The calculation printed why; the old results are not used.
        host.push_info(t("delivery.calculation_failed"));
        return Ok(());
    }
    apply(host, "")
}

/// `SPRI_DELIVERY_HEADS`: the pick loop for the open sprinklers.
fn heads(host: &mut dyn HostApi) -> Result<(), String> {
    let project = match ready_project(host) {
        Ok(project) => project,
        Err(reason) => {
            host.push_info(reason);
            return Ok(());
        }
    };
    start_picking(host, &project);
    Ok(())
}

fn start_picking(host: &mut dyn HostApi, project: &Project) {
    let stamped: Vec<(Handle, EmitterId)> = find_stamped_entities(host)
        .map(|found| {
            found
                .into_iter()
                .filter_map(|item| match item.stamp {
                    EntityStamp::Emitter(stamp) => Some((item.handle, stamp.id)),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let sprinklers: Vec<(EmitterId, [f64; 2])> = stamped
        .iter()
        .filter_map(|&(handle, id)| match host.document().get_entity(handle) {
            Some(EntityType::Insert(insert)) => {
                Some((id, [insert.insert_point.x, insert.insert_point.y]))
            }
            _ => None,
        })
        .collect();
    let (required, clause) = super::dry::required_open_heads(project);
    let pick_radius = PICK_RADIUS_M * crate::drawing_units::units_per_metre(host);
    crate::interactive::start(
        host,
        Box::new(PickCommand {
            sprinklers,
            handles: stamped,
            picked: picked(project),
            required,
            clause,
            cursor: None,
            pick_radius,
        }),
    );
}

/// The pick loop. Every pick (click or window) toggles the picked sprinklers
/// through `SPRI_DELIVERY_PICK`, which starts the loop again; Enter runs the
/// simulation. As in the design-area pick, a click that only hits the branch
/// pipe through a symbol picks the sprinkler nearest the cursor.
struct PickCommand {
    /// Every sprinkler and its plan position.
    sprinklers: Vec<(EmitterId, [f64; 2])>,
    /// Drawing handle → sprinkler.
    handles: Vec<(Handle, EmitterId)>,
    picked: Vec<EmitterId>,
    required: usize,
    clause: &'static str,
    cursor: Option<[f64; 3]>,
    pick_radius: f64,
}

impl PickCommand {
    fn nearest(&self, pt: [f64; 3]) -> Option<(EmitterId, [f64; 2])> {
        self.sprinklers
            .iter()
            .map(|(id, at)| (*id, *at, (at[0] - pt[0]).hypot(at[1] - pt[1])))
            .filter(|(_, _, distance)| *distance <= self.pick_radius)
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(id, at, _)| (id, at))
    }

    fn dispatch_pick(&self, ids: &[EmitterId]) -> CommandStep {
        let list = ids
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        crate::command_line::dispatch(format!("SPRI_DELIVERY_PICK {list}"))
    }
}

impl InteractiveCommand for PickCommand {
    fn prompt(&self) -> String {
        tf(
            "delivery.pick_prompt",
            &[
                ("count", &self.picked.len()),
                ("required", &self.required),
                ("clause", &self.clause),
            ],
        )
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn accepts_drag_selection(&self) -> bool {
        true
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<ocs_plugin_api::host::PreviewWire> {
        self.cursor = Some(pt);
        // The picked heads stay ringed; the one a click would toggle too.
        let ring = |at: [f64; 2], radius: f64| ocs_plugin_api::host::PreviewWire::Circle {
            center: [at[0], at[1], pt[2]],
            radius,
            color: None,
        };
        let mut wires: Vec<_> = self
            .sprinklers
            .iter()
            .filter(|(id, _)| self.picked.contains(id))
            .map(|(_, at)| ring(*at, 0.45 * self.pick_radius / PICK_RADIUS_M))
            .collect();
        if let Some((_, at)) = self.nearest(pt) {
            wires.push(ring(at, 0.35 * self.pick_radius / PICK_RADIUS_M));
        }
        wires
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        let ids: Vec<EmitterId> = handles
            .iter()
            .filter_map(|handle| {
                self.handles
                    .iter()
                    .find(|(known, _)| known == handle)
                    .map(|(_, id)| *id)
            })
            .collect();
        if !ids.is_empty() {
            return self.dispatch_pick(&ids);
        }
        match self.cursor.and_then(|cursor| self.nearest(cursor)) {
            Some((id, _)) => self.dispatch_pick(&[id]),
            None => CommandStep::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CommandStep {
        crate::command_line::dispatch("SPRI_DELIVERY_APPLY")
    }
}

/// `SPRI_DELIVERY_PICK id,…`: toggle the heads in the picked set.
fn pick(host: &mut dyn HostApi, payload: &str) -> Result<(), String> {
    let mut project = match ready_project(host) {
        Ok(project) => project,
        Err(reason) => {
            host.push_info(reason);
            return Ok(());
        }
    };
    let mut heads = picked(&project);
    for id in parse_ids(payload)? {
        if !project.network.emitters.contains_key(&id) {
            continue;
        }
        match heads.iter().position(|head| *head == id) {
            Some(index) => {
                heads.remove(index);
            }
            None => heads.push(id),
        }
    }
    store_picked(&mut project, &heads);
    save_project(host, &project).map_err(|error| error.to_string())?;
    // The host reports the whole growing selection to the next pick: clear it
    // (see the design-area pick).
    let _ = host.set_selection(&[]);
    host.push_info(&tf("delivery.picked", &[("count", &heads.len())]));
    start_picking(host, &project);
    Ok(())
}

/// `SPRI_DELIVERY_APPLY [auto | id,…]`: run the simulation and store it.
fn apply(host: &mut dyn HostApi, payload: &str) -> Result<(), String> {
    let mut project = match ready_project(host) {
        Ok(project) => project,
        Err(reason) => {
            host.push_info(reason);
            return Ok(());
        }
    };
    let selected = match payload {
        "" => picked(&project),
        _ if payload.eq_ignore_ascii_case("auto") => Vec::new(),
        list => parse_ids(list)?,
    };
    // Standard and system of the stored run; dry valve, air and accelerator
    // as set now (they do not change the hydraulic results).
    let run = super::dry::run_settings(&project);
    let settings = crate::setup::dialog::PluginSettings {
        standard: run.standard,
        system: run.system,
        ..crate::setup::command::settings_of(&project)
    };
    let record = super::dry::calculate_delivery(&project, &settings, &selected);
    store_picked(&mut project, &selected);
    if let Some(results) = project.results.as_mut() {
        results.delivery = record;
    }
    save_project(host, &project).map_err(|error| error.to_string())?;
    let _ = host.set_selection(&[]);
    report(host, &project);
    crate::interactive::start(host, Box::new(DeliveryWindow::new(&project)));
    Ok(())
}

/// The result window: the time against the limit, the valve and air figures,
/// first water per open sprinkler and the warnings. **Choose open
/// sprinklers…** starts the pick loop.
struct DeliveryWindow {
    dialog: DialogDef,
    open: bool,
    choose_heads: bool,
}

impl DeliveryWindow {
    fn new(project: &Project) -> Self {
        Self {
            dialog: window(project),
            open: true,
            choose_heads: false,
        }
    }
}

/// Build the window of the stored delivery result.
fn window(project: &Project) -> DialogDef {
    let units = crate::units::current();
    let pressure = |bar: f64| units.format(crate::units::Quantity::Pressure, bar, 2);
    let summary = super::dry::summary(project);
    let mut dialog = DialogDef::new(t("delivery.window_title"))
        .width(640.0)
        .submit_label(t("common.close"))
        .cancel_label("");
    dialog = dialog.with_control(DialogControl::StyledText {
        text: t("dry.delivery_unverified").to_string(),
        style: TextStyle::Warning,
        align_h: None,
    });
    let warnings: Vec<&String> = summary
        .delivery_warnings
        .iter()
        .filter(|warning| warning.as_str() != t("dry.delivery_unverified"))
        .collect();
    if let Some(delivery) = &summary.delivery {
        let (symbol, style) = if delivery.exceeded {
            ("✖", TextStyle::Danger)
        } else {
            ("✔", TextStyle::Success)
        };
        dialog = dialog.with_control(DialogControl::StyledText {
            text: format!(
                "{symbol}  {}",
                tf(
                    "delivery.window_verdict",
                    &[
                        ("delivery_s", &format!("{:.1}", delivery.delivery_s)),
                        ("limit_s", &format!("{:.0}", delivery.limit_s)),
                        ("limit_clause", &delivery.limit_clause),
                    ],
                )
            ),
            style,
            align_h: None,
        });
        let open = if delivery.heads_selected {
            tf(
                "delivery.window_open_picked",
                &[("count", &delivery.open_sprinklers)],
            )
        } else {
            tf(
                "delivery.window_open_auto",
                &[("count", &delivery.open_sprinklers)],
            )
        };
        let rows = vec![
            (
                t("delivery.row_trip").to_string(),
                format!("{:.1} s", delivery.trip_s),
            ),
            (
                t("delivery.row_transit").to_string(),
                format!("{:.1} s", delivery.transit_s),
            ),
            (t("delivery.row_open").to_string(), open),
            (
                t("delivery.row_required").to_string(),
                delivery.required_open.to_string(),
            ),
            (t("delivery.row_valve").to_string(), delivery.valve.clone()),
            (
                t("delivery.row_static").to_string(),
                pressure(delivery.static_at_valve_bar),
            ),
            (
                t("delivery.row_air").to_string(),
                pressure(delivery.air_gauge_bar),
            ),
            (
                t("delivery.row_trip_pressure").to_string(),
                format!(
                    "{} ({}{})",
                    pressure(delivery.trip_gauge_bar),
                    tf(
                        "delivery.ratio",
                        &[("ratio", &format!("{:.1}", delivery.trip_ratio))]
                    ),
                    if delivery.tripped_by_accelerator {
                        format!(", {}", t("delivery.accelerator"))
                    } else {
                        String::new()
                    }
                ),
            ),
            (
                t("delivery.row_endpoint").to_string(),
                delivery.endpoint.to_string(),
            ),
        ];
        dialog = dialog.with_control(DialogControl::Table {
            id: "delivery_figures".to_string(),
            label: None,
            headers: vec![t("rw.col.item").to_string(), t("rw.col.value").to_string()],
            rows: rows
                .into_iter()
                .map(|(name, value)| vec![name, value])
                .collect(),
            allow_add: false,
            allow_delete: false,
        });
        let mut heads: Vec<(String, f64)> = delivery
            .heads
            .iter()
            .map(|(id, seconds)| {
                let number = project
                    .network
                    .emitters
                    .get(id)
                    .map(|emitter| emitter.number.clone())
                    .unwrap_or_else(|| id.to_string());
                (number, *seconds)
            })
            .collect();
        heads.sort_by(|a, b| b.1.total_cmp(&a.1));
        dialog = dialog.with_control(DialogControl::Table {
            id: "delivery_heads".to_string(),
            label: Some(t("delivery.heads_title").to_string()),
            headers: vec![
                t("delivery.col_sprinkler").to_string(),
                t("delivery.col_first_water").to_string(),
            ],
            rows: heads
                .into_iter()
                .map(|(number, seconds)| vec![number, format!("{seconds:.1}")])
                .collect(),
            allow_add: false,
            allow_delete: false,
        });
    } else {
        dialog = dialog.with_control(DialogControl::StyledText {
            text: t("delivery.window_no_result").to_string(),
            style: TextStyle::Danger,
            align_h: None,
        });
    }
    for warning in warnings {
        dialog = dialog.with_control(DialogControl::InfoText {
            text: format!("• {warning}"),
            align_h: None,
        });
    }
    dialog.with_row(DialogRow::new(vec![DialogControl::Button {
        id: "heads".to_string(),
        label: t("delivery.choose_heads").to_string(),
        action: None,
        align_h: None,
        width: None,
    }]))
}

impl InteractiveCommand for DeliveryWindow {
    fn prompt(&self) -> String {
        t("delivery.window_title").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        // The window closes the command; an Enter from the command line must not.
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.open.then(|| self.dialog.clone())
    }

    fn on_dialog_action(&mut self, event: DialogEvent) -> DialogActionResponse {
        if event.control_id != "heads" {
            return DialogActionResponse::None;
        }
        self.choose_heads = true;
        DialogActionResponse::Submit
    }

    fn on_dialog_response(&mut self, _response: DialogResponse) -> CommandStep {
        self.open = false;
        if self.choose_heads {
            crate::command_line::dispatch("SPRI_DELIVERY_HEADS")
        } else {
            CommandStep::Done
        }
    }
}

/// The outcome on the command line: the time, or why there is none, and
/// the delivery warnings (limit exceeded, open count, air table).
fn report(host: &mut dyn HostApi, project: &Project) {
    let summary = super::dry::summary(project);
    if let Some(delivery) = &summary.delivery {
        host.push_info(&tf(
            "delivery.result",
            &[
                ("delivery_s", &format!("{:.1}", delivery.delivery_s)),
                ("trip_s", &format!("{:.1}", delivery.trip_s)),
                ("count", &delivery.open_sprinklers),
                ("limit_s", &format!("{:.0}", delivery.limit_s)),
                ("limit_clause", &delivery.limit_clause),
            ],
        ));
    }
    for warning in &summary.delivery_warnings {
        host.push_info(warning);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprinkler_lists_parse_and_reject_garbage() {
        let a = EmitterId::new();
        let b = EmitterId::new();
        let parsed = parse_ids(&format!("{a}, {b},")).unwrap();
        assert_eq!(parsed, vec![a, b]);
        // The host may uppercase command lines.
        let upper = parse_ids(&a.to_string().to_uppercase()).unwrap();
        assert_eq!(upper, vec![a]);
        assert!(parse_ids("12,x").is_err());
    }
}
