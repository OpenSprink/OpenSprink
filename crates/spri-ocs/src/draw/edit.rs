//! `SPRI_EDIT`: change the stored properties of drawn plugin elements.
//!
//! The command follows the same two-phase shape as the draw commands: a
//! selection/point command gathers the user's input and finishes with a
//! dispatch, and the `_APPLY` half owns host access and writes the stamps.
//! A selection that is already active is used directly; an empty selection
//! starts selection-gathering first.
//!
//! Editing only changes the plugin's XDATA stamps (plus the insert block for a
//! changed sprinkler/valve type and the line layer for a changed pipe role).
//! The stored calculation results become stale, so the result display and the
//! NOD project's `results` are cleared and the panel is refreshed.

use crate::i18n::{t, tf};
use std::collections::BTreeMap;
use std::sync::Mutex;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{CommandStep, EntityType, Handle, HostApi, InteractiveCommand};
use spri_model::PipeRole;

use super::pipes::{
    encode_handles, parse_handles, pipe_dialog_with_fittings, pipe_fittings_from_stamp,
    pipe_fittings_from_values, pipe_params_from_values, role_layer, sanitize,
    write_fittings_to_extra, write_identity_to_extra, write_roughness_to_extra, PipeFittings,
    PipeParams,
};
use super::supply::{self, PumpChoice, SupplyParams};
use super::symbols::{
    block_and_scale, sprinkler_dialog, sprinkler_params_from_values, valve_dialog_params,
    valve_params_from_values, SprinklerParams, ValveParams,
};
use super::DrawError;
use crate::dialog_values::{choice_index, number};
use crate::features::pump::{self, PumpParams};
use crate::persist::{read_stamp, write_stamp, EntityStamp, PipeStamp, ValveStamp};
use crate::setup::block_name;

/// The kind of element the edit dialog targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EditKind {
    Pipe,
    Emitter,
    Valve,
    Supply,
    /// Placed pump object (Pumpe), a first-class pump stamp.
    Pump,
}

impl EditKind {
    fn name(self) -> &'static str {
        match self {
            EditKind::Pipe => t("edit.kind.pipe"),
            EditKind::Emitter => t("edit.kind.sprinkler"),
            EditKind::Valve => t("edit.kind.valve"),
            EditKind::Supply => t("edit.kind.supply"),
            EditKind::Pump => t("edit.kind.pump"),
        }
    }

    fn from_stamp(stamp: &EntityStamp) -> Option<Self> {
        match stamp {
            EntityStamp::Pipe(_) => Some(EditKind::Pipe),
            EntityStamp::Emitter(_) => Some(EditKind::Emitter),
            EntityStamp::Valve(_) => Some(EditKind::Valve),
            EntityStamp::Supply(_) => Some(EditKind::Supply),
            EntityStamp::Pump(_) => Some(EditKind::Pump),
            EntityStamp::Area(_) | EntityStamp::Result(_) => None,
        }
    }
}

/// Everything the edit dialog needs from the current selection.
struct EditSelection {
    kind: EditKind,
    handles: Vec<Handle>,
    /// The first element of the dominant kind (dialog pre-fill).
    first: EntityStamp,
    /// Catalog pumps offered by a supply dialog.
    pumps: Vec<PumpChoice>,
    /// Project C-factor default for a pipe without a stored override.
    default_c: f64,
    /// Stored project record, for the pipe dialog's solver-matched equivalent
    /// length. `None` = no record yet.
    project: Option<spri_model::Project>,
}

/// Interactive command that owns one element-type dialog.
struct EditCommand {
    selection: EditSelection,
    dialog_pending: bool,
    /// Pump group currently shown in a supply dialog's two-step choice.
    pump_group: Option<String>,
    /// Supply parameters after a kind switch in the split supply dialog.
    supply_params: Option<SupplyParams>,
    /// Pump parameters after a pump/group change in the pump dialog.
    pump_params: Option<PumpParams>,
    /// Sprinkler parameters after a hose model change in the open dialog.
    emitter_params: Option<SprinklerParams>,
    /// Valve parameters after a kind change in the open dialog.
    valve_params: Option<ValveParams>,
    error: Option<String>,
}

impl EditCommand {
    fn new(selection: EditSelection) -> Self {
        Self {
            selection,
            dialog_pending: true,
            pump_group: None,
            supply_params: None,
            pump_params: None,
            emitter_params: None,
            valve_params: None,
            error: None,
        }
    }

    /// The sprinkler values the dialog shows: the first element's, or the live-changed ones.
    fn shown_emitter(&self) -> SprinklerParams {
        self.emitter_params
            .clone()
            .unwrap_or_else(|| match &self.selection.first {
                EntityStamp::Emitter(stamp) => sprinkler_params_from_stamp(stamp),
                _ => SprinklerParams::default(),
            })
    }

    /// The valve values the dialog shows: the first element's, or the live-changed ones.
    fn shown_valve(&self) -> ValveParams {
        self.valve_params
            .clone()
            .unwrap_or_else(|| match &self.selection.first {
                EntityStamp::Valve(stamp) => {
                    valve_params_from_stamp(stamp, self.selection.project.as_ref())
                }
                _ => ValveParams::default(),
            })
    }

    /// The pump shown in the pump dialog and its group.
    fn shown_pump(&self) -> (PumpParams, String) {
        let params = self
            .pump_params
            .clone()
            .unwrap_or_else(|| match &self.selection.first {
                EntityStamp::Pump(stamp) => pump::params_from_stamp(stamp).unwrap_or_default(),
                _ => PumpParams::default(),
            });
        let group = self
            .pump_group
            .clone()
            .or_else(|| {
                supply::default_pump_group(
                    &self.selection.pumps,
                    &params.pump_id,
                    &params.pump_name,
                )
            })
            .unwrap_or_default();
        (params, group)
    }

    fn title(&self, base: &str) -> String {
        let count = self.selection.handles.len();
        if count > 1 {
            tf("dedit.elements", &[("base", &base), ("count", &count)])
        } else {
            base.to_string()
        }
    }
}

/// A `SPRI_EDIT` started with an empty selection gathers entities first.
///
/// The host reports the full selection after every pick or window, so the
/// command keeps gathering and only dispatches on Enter.
#[derive(Default)]
struct EditSelectCommand {
    selected: Vec<Handle>,
}

impl InteractiveCommand for EditSelectCommand {
    fn prompt(&self) -> String {
        t("dedit.select_pipes_sprinklers_valves_or").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        if self.selected.is_empty() {
            CommandStep::Done
        } else {
            crate::command_line::dispatch(format!(
                "SPRI_EDIT_SELECT {}",
                encode_handles(&self.selected)
            ))
        }
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn accepts_drag_selection(&self) -> bool {
        true
    }

    fn selection_rejects_locked_layers(&self) -> bool {
        true
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        self.selected = handles;
        CommandStep::NeedPoint
    }
}

impl InteractiveCommand for EditCommand {
    fn prompt(&self) -> String {
        t("dedit.edit_the_selected_element_s").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        if !self.dialog_pending {
            return None;
        }
        let mut dialog = match self.selection.kind {
            EditKind::Pipe => {
                let (params, c_factor, fittings) = match &self.selection.first {
                    EntityStamp::Pipe(stamp) => {
                        let (params, c_factor) = pipe_params_from_stamp(
                            stamp,
                            self.selection.default_c,
                            self.selection.project.as_ref(),
                        );
                        (params, c_factor, pipe_fittings_from_stamp(stamp))
                    }
                    _ => (
                        PipeParams::default(),
                        self.selection.default_c,
                        PipeFittings::default(),
                    ),
                };
                let mut dialog =
                    pipe_dialog_with_fittings(&params, &fittings, self.selection.project.as_ref());
                dialog.title = self.title(t("dedit.pipe"));
                // The pipe dialog's material row shows the C; without a stored C it shows the
                // project default (the C the calculation uses).
                let _ = c_factor;
                dialog
            }
            EditKind::Emitter => {
                let mut dialog = sprinkler_dialog(&self.shown_emitter());
                dialog.title = self.title(t("symbols.title"));
                dialog
            }
            EditKind::Valve => {
                let mut dialog = valve_dialog_params(&self.shown_valve());
                dialog.title = self.title(t("dedit.valve"));
                dialog
            }
            EditKind::Supply => {
                let params =
                    self.supply_params
                        .clone()
                        .unwrap_or_else(|| match &self.selection.first {
                            EntityStamp::Supply(stamp) => supply_params_from_stamp(stamp),
                            _ => SupplyParams::default(),
                        });
                let group = self
                    .pump_group
                    .clone()
                    .or_else(|| edit_pump_group(&params, &self.selection.pumps))
                    .unwrap_or_default();
                let mut dialog =
                    supply::supply_dialog(&params, &self.selection.pumps, &group, None);
                dialog.title = self.title(t("dedit.supply"));
                dialog
            }
            EditKind::Pump => {
                let (params, group) = self.shown_pump();
                let mut dialog = pump::pump_dialog(&params, &self.selection.pumps, &group, None);
                dialog.title = self.title(t("dedit.pump"));
                dialog
            }
        };
        if let Some(error) = &self.error {
            dialog.rows.insert(
                0,
                ocs_plugin_api::dialog::DialogRow::single(DialogControl::InfoText {
                    text: format!("⚠ {error}"),
                    align_h: None,
                }),
            );
        }
        Some(dialog)
    }

    fn on_dialog_action(
        &mut self,
        event: ocs_plugin_api::dialog::DialogEvent,
    ) -> ocs_plugin_api::dialog::DialogActionResponse {
        use ocs_plugin_api::dialog::DialogActionResponse;
        let live = match self.selection.kind {
            EditKind::Emitter => {
                crate::draw::symbols::sprinkler_dialog_event(&event, &self.shown_emitter())
                    .map(|next| self.emitter_params = Some(next))
            }
            EditKind::Valve => {
                crate::draw::symbols::valve_dialog_event(&event, &self.shown_valve())
                    .map(|next| self.valve_params = Some(next))
            }
            _ => None,
        };
        if live.is_some() {
            self.error = None;
            return match self.modal_dialog() {
                Some(dialog) => DialogActionResponse::ReplaceDialog(Box::new(dialog)),
                None => DialogActionResponse::None,
            };
        }
        if self.selection.kind == EditKind::Pump {
            let (params, group) = self.shown_pump();
            let Some((next, group)) =
                pump::pump_dialog_event(&event, &params, &self.selection.pumps, &group)
            else {
                return DialogActionResponse::None;
            };
            self.pump_params = Some(next);
            self.pump_group = Some(group);
            self.error = None;
            return match self.modal_dialog() {
                Some(dialog) => DialogActionResponse::ReplaceDialog(Box::new(dialog)),
                None => DialogActionResponse::None,
            };
        }
        if self.selection.kind != EditKind::Supply {
            return DialogActionResponse::None;
        }
        let current = self
            .supply_params
            .clone()
            .unwrap_or_else(|| match &self.selection.first {
                EntityStamp::Supply(stamp) => supply_params_from_stamp(stamp),
                _ => SupplyParams::default(),
            });
        let group = self
            .pump_group
            .clone()
            .or_else(|| edit_pump_group(&current, &self.selection.pumps))
            .unwrap_or_default();
        let Some((next, group)) =
            supply::supply_dialog_event(&event, &current, &self.selection.pumps, &group)
        else {
            return DialogActionResponse::None;
        };
        self.supply_params = Some(next);
        self.pump_group = Some(group);
        self.error = None;
        match self.modal_dialog() {
            Some(dialog) => DialogActionResponse::ReplaceDialog(Box::new(dialog)),
            None => DialogActionResponse::None,
        }
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        if response == DialogResponse::Cancelled {
            self.dialog_pending = false;
            return CommandStep::Cancel;
        }
        let DialogResponse::Submitted(values) = response else {
            return CommandStep::NeedPoint;
        };
        let handles = self.selection.handles.clone();
        if self.selection.kind == EditKind::Supply {
            let current =
                self.supply_params
                    .clone()
                    .unwrap_or_else(|| match &self.selection.first {
                        EntityStamp::Supply(stamp) => supply_params_from_stamp(stamp),
                        _ => SupplyParams::default(),
                    });
            let submitted_kind =
                choice_index(&values, "kind").unwrap_or_else(|| current.kind_index());
            if submitted_kind != current.kind_index() {
                self.supply_params = Some(SupplyParams::for_kind(submitted_kind, &current));
                self.error = None;
                return CommandStep::NeedPoint;
            }
            let active = self
                .pump_group
                .clone()
                .or_else(|| edit_pump_group(&current, &self.selection.pumps))
                .unwrap_or_default();
            if let Some(group) = supply::pump_group_from_values(&values, &self.selection.pumps) {
                if group != active {
                    self.pump_group = Some(group);
                    // Re-open the dialog with the chosen group's pump list.
                    return CommandStep::NeedPoint;
                }
            }
        }
        // The dialog's own values as shown, parsed like the submitted ones: a multi-element edit
        // compares the two to find the fields the user changed.
        let live = (self.emitter_params.take(), self.valve_params.take());
        let shown_values = self
            .modal_dialog()
            .map(|dialog| crate::setup::default_values(&dialog))
            .unwrap_or_default();
        (self.emitter_params, self.valve_params) = live;
        let plan = match self.selection.kind {
            EditKind::Pipe => {
                let (current, current_c, current_fittings) = match &self.selection.first {
                    EntityStamp::Pipe(stamp) => {
                        let (params, c_factor) = pipe_params_from_stamp(
                            stamp,
                            self.selection.default_c,
                            self.selection.project.as_ref(),
                        );
                        (params, c_factor, pipe_fittings_from_stamp(stamp))
                    }
                    _ => (
                        PipeParams::default(),
                        self.selection.default_c,
                        PipeFittings::default(),
                    ),
                };
                pipe_plan(
                    &values,
                    &shown_values,
                    handles,
                    &current,
                    current_c,
                    &current_fittings,
                )
            }
            EditKind::Emitter => {
                let original = match &self.selection.first {
                    EntityStamp::Emitter(stamp) => sprinkler_params_from_stamp(stamp),
                    _ => SprinklerParams::default(),
                };
                emitter_plan(
                    &values,
                    &shown_values,
                    handles,
                    &self.shown_emitter(),
                    &original,
                )
            }
            EditKind::Valve => valve_plan(&values, handles, &self.shown_valve()),
            EditKind::Supply => {
                let current =
                    self.supply_params
                        .clone()
                        .unwrap_or_else(|| match &self.selection.first {
                            EntityStamp::Supply(stamp) => supply_params_from_stamp(stamp),
                            _ => SupplyParams::default(),
                        });
                let group = self
                    .pump_group
                    .clone()
                    .or_else(|| edit_pump_group(&current, &self.selection.pumps))
                    .unwrap_or_default();
                let group_pumps = supply::pumps_in_group(&self.selection.pumps, &group);
                supply::supply_params_from_values(&values, &current, &group_pumps)
                    .map(|params| EditPlan::Supply { handles, params })
                    .map_err(|error| error.to_string())
            }
            EditKind::Pump => {
                // The pump choice indexes the shown group's pumps, not the whole catalogue.
                let (current, group) = self.shown_pump();
                let group_pumps = supply::pumps_in_group(&self.selection.pumps, &group);
                pump::pump_params_from_values(&values, &current, &group_pumps)
                    .map(|params| EditPlan::Pump { handles, params })
                    .map_err(|error| error.to_string())
            }
        };
        match plan {
            Ok(plan) => {
                store_plan(plan);
                self.dialog_pending = false;
                self.supply_params = None;
                self.error = None;
                crate::command_line::dispatch("SPRI_EDIT_APPLY")
            }
            Err(error) => {
                self.error = Some(error);
                // Keep the dialog pending: OCS re-queries `modal_dialog`
                // after every response, so the error line is shown again.
                CommandStep::NeedPoint
            }
        }
    }
}

/// Values written by one successful edit dialog.
enum EditPlan {
    Pipe {
        handles: Vec<Handle>,
        params: PipeParams,
        fittings: PipeFittings,
        c_factor: f64,
        /// Whether the identity keys were part of the edit (so an empty value
        /// clears them); a pipe without any identity keeps automatic numbering.
        write_identity: bool,
        /// The values the dialog was filled with (first selected pipe, its C factor and
        /// fittings). With several pipes selected only the changed fields are written.
        shown: Box<(PipeParams, f64, PipeFittings)>,
    },
    Emitter {
        handles: Vec<Handle>,
        params: SprinklerParams,
        /// The values the dialog was filled with (the first selected sprinkler). With several
        /// sprinklers selected only the fields that differ from these are written, so editing
        /// one value transfers that value and leaves each sprinkler's other data alone.
        shown: SprinklerParams,
    },
    Valve {
        handles: Vec<Handle>,
        params: ValveParams,
    },
    Supply {
        handles: Vec<Handle>,
        params: SupplyParams,
    },
    Pump {
        handles: Vec<Handle>,
        params: PumpParams,
    },
}

fn pipe_plan(
    values: &std::collections::HashMap<String, DialogValue>,
    shown_values: &std::collections::HashMap<String, DialogValue>,
    handles: Vec<Handle>,
    current: &PipeParams,
    current_c: f64,
    current_fittings: &PipeFittings,
) -> Result<EditPlan, String> {
    let params = pipe_params_from_values(values, current);
    let fittings = pipe_fittings_from_values(values, current_fittings, &params);
    // Material row: a preset or typed C; "project default" clears the stored C (written as
    // `0`, the explicit clear the gather reads).
    let c_factor = match super::pipes::hw_c_from_values(values, current.c_factor) {
        Some(c) if c.is_finite() && c > 0.0 => c,
        Some(_) => return Err(t("dedit.c_factor_must_be_a").to_string()),
        None => 0.0,
    };
    let _ = current_c;
    if !fittings.extra_equivalent_m.is_finite() || fittings.extra_equivalent_m < 0.0 {
        return Err(t("dedit.special_length_must_not_be").to_string());
    }
    let write_identity = [
        &current.number,
        &current.sub_number,
        &current.remark,
        &params.number,
        &params.sub_number,
        &params.remark,
    ]
    .iter()
    .any(|text| !text.trim().is_empty());
    Ok(EditPlan::Pipe {
        handles,
        params,
        fittings,
        c_factor,
        write_identity,
        shown: {
            let shown = pipe_params_from_values(shown_values, current);
            let shown_fittings = pipe_fittings_from_values(shown_values, current_fittings, &shown);
            let shown_c = number(shown_values, "c").unwrap_or(current_c);
            Box::new((shown, shown_c, shown_fittings))
        },
    })
}

fn emitter_plan(
    values: &std::collections::HashMap<String, DialogValue>,
    shown_values: &std::collections::HashMap<String, DialogValue>,
    handles: Vec<Handle>,
    current: &SprinklerParams,
    original: &SprinklerParams,
) -> Result<EditPlan, String> {
    let params =
        sprinkler_params_from_values(values, current).map_err(|error| error.to_string())?;
    Ok(EditPlan::Emitter {
        handles,
        params,
        shown: sprinkler_params_from_values(shown_values, original)
            .unwrap_or_else(|_| original.clone()),
    })
}

fn valve_plan(
    values: &std::collections::HashMap<String, DialogValue>,
    handles: Vec<Handle>,
    current: &ValveParams,
) -> Result<EditPlan, String> {
    let params = valve_params_from_values(values, current).map_err(|error| error.to_string())?;
    Ok(EditPlan::Valve { handles, params })
}

fn pipe_params_from_stamp(
    stamp: &PipeStamp,
    default_c: f64,
    project: Option<&spri_model::Project>,
) -> (PipeParams, f64) {
    let model = project.and_then(|project| project.network.pipes.get(&stamp.id));
    let identity = |key: &str, fallback: fn(&spri_model::Pipe) -> &String| {
        stamp
            .extra
            .get(key)
            .cloned()
            .or_else(|| model.map(fallback).cloned())
            .unwrap_or_default()
    };
    let params = PipeParams {
        role: stamp.role.unwrap_or(PipeRole::Strangrohr),
        dn_mm: stamp.nominal_dn_mm.unwrap_or(50),
        series: stamp.series.clone().unwrap_or_else(|| "DIN".to_string()),
        roughness_mm: stamp
            .extra
            .get("eps")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value > 0.0),
        c_factor: stamp
            .extra
            .get("c")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value > 0.0),
        number: identity(super::pipes::EXTRA_NUMBER, |pipe| &pipe.number),
        sub_number: identity(super::pipes::EXTRA_SUB_NUMBER, |pipe| &pipe.sub_number),
        remark: identity(super::pipes::EXTRA_REMARK, |pipe| &pipe.remark),
    };
    let c = stamp
        .extra
        .get("c")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(default_c);
    (params, c)
}

/// Valve dialog values from a stamp and the gathered model.
fn valve_params_from_stamp(
    stamp: &ValveStamp,
    project: Option<&spri_model::Project>,
) -> ValveParams {
    let model = project.and_then(|project| project.network.valves.get(&stamp.id));
    let equivalent_length_m = stamp
        .extra
        .get("aequi")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .or_else(|| {
            model
                .and_then(|valve| valve.equivalent_length_m)
                .map(|length| length.m())
        })
        .unwrap_or(0.0);
    let use_table = stamp
        .extra
        .get("aequi_auto")
        .map(|value| value != "0")
        .or_else(|| model.map(|valve| valve.use_table))
        .unwrap_or(true);
    let label = stamp
        .extra
        .get("label")
        .cloned()
        .or_else(|| model.map(|valve| valve.label.clone()))
        .unwrap_or_default();
    ValveParams {
        kind: stamp
            .kind
            .or_else(|| model.map(|valve| valve.kind))
            .unwrap_or(spri_model::ValveKind::Gate),
        equivalent_length_m,
        use_table,
        label,
        product: stamp
            .extra
            .get(crate::draw::symbols::VALVE_PRODUCT_KEY)
            .cloned()
            .or_else(|| model.and_then(|valve| valve.catalog_ref.clone()))
            .unwrap_or_default(),
    }
}

fn sprinkler_params_from_stamp(stamp: &crate::persist::EmitterStamp) -> SprinklerParams {
    SprinklerParams {
        k_factor_lpm_bar_n: stamp.k_factor_lpm_bar_n.unwrap_or(80.0),
        exponent: stamp
            .extra
            .get("n")
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(0.5),
        min_pressure_bar: stamp.min_pressure_bar.unwrap_or(0.5),
        type_name: stamp
            .extra
            .get("type")
            .cloned()
            .unwrap_or_else(|| "pendant".to_string()),
        active: stamp.active.unwrap_or(true),
        arm_over_length_m: stamp
            .extra
            .get("arm")
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(0.0),
        arm_over_dn_mm: stamp
            .extra
            .get("armdn")
            .and_then(|value| value.parse::<i32>().ok())
            .unwrap_or(25),
        arm_over_elbows: stamp
            .extra
            .get("armelb")
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0),
        arm_over_series: stamp.extra.get("armser").cloned().unwrap_or_default(),
        // The drawn drop/rise is geometry: shown, but an edit does not redraw it.
        drop_m: stamp
            .extra
            .get("drop")
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(0.0),
        drop_dn_mm: 25,
        flex_model: stamp.extra.get("flex").cloned().unwrap_or_default(),
        flex_length_mm: stamp
            .extra
            .get("flexlen")
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0),
        coverage_area_m2: crate::persist::stamp_coverage_m2(stamp),
        density_mm_min: stamp
            .extra
            .get("dens")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value > 0.0),
        comment: stamp
            .extra
            .get(super::symbols::EXTRA_COMMENT)
            .cloned()
            .unwrap_or_default(),
        symbol_display: stamp
            .extra
            .get(super::symbols::EXTRA_SYMBOL_DISPLAY)
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|value| *value >= 1)
            .unwrap_or(1),
    }
}

fn supply_params_from_stamp(stamp: &crate::persist::SupplyStamp) -> SupplyParams {
    SupplyParams::from_stamp(stamp).unwrap_or_else(|| SupplyParams::Fixed {
        pressure_bar: stamp
            .extra
            .get("p")
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(4.0),
    })
}

fn plan_state() -> &'static Mutex<Option<EditPlan>> {
    thread_local! {
        // Per thread: the plugin runs on one thread; parallel tests must not share it.
        static PLAN: &'static std::sync::Mutex<Option<EditPlan>> =
            Box::leak(Box::new(std::sync::Mutex::new(None)));
    }
    PLAN.with(|cell| *cell)
}

fn store_plan(plan: EditPlan) {
    *plan_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(plan);
}

fn take_plan() -> Option<EditPlan> {
    plan_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
}

/// `SPRI_EDIT [handles]`: use the active selection or start selection gathering.
pub fn start_edit(host: &mut dyn HostApi, rest: &str) {
    let handles = if rest.trim().is_empty() {
        host.selection()
    } else {
        match parse_handles(rest) {
            Ok(handles) => handles,
            Err(error) => {
                host.push_error(&format!("SPRI_EDIT: {error}"));
                return;
            }
        }
    };
    if handles.is_empty() {
        crate::interactive::start(host, Box::<EditSelectCommand>::default());
    } else {
        start_edit_with_handles(host, &handles);
    }
}

/// Read the selected stamps, pick the dominant element kind and start the dialog.
pub fn start_edit_with_handles(host: &mut dyn HostApi, handles: &[Handle]) {
    let mut found: Vec<(Handle, EntityStamp)> = Vec::new();
    // Result display (colour overlay, labels) of an element: edit the element itself.
    let mut shown: Vec<(Handle, Option<uuid::Uuid>)> = Vec::new();
    for &handle in handles {
        match read_stamp(host, handle) {
            Ok(Some(stamp)) if EditKind::from_stamp(&stamp).is_some() => {
                found.push((handle, stamp));
            }
            Ok(Some(EntityStamp::Result(stamp))) => shown.push((handle, stamp.id)),
            Ok(_) => {}
            Err(error) => host.push_error(&tf(
                "dedit.handle",
                &[("handle", &handle), ("error", &error)],
            )),
        }
    }
    let handles_len = handles.len() - shown.len();
    if !shown.is_empty() {
        add_shown_elements(host, &shown, &mut found);
    }
    if found.is_empty() {
        host.push_error(t("dedit.the_selection_contains_no_editable"));
        return;
    }
    if found.len() < handles_len {
        host.push_info(&tf(
            "dedit.ignored_selected_object_s_without",
            &[("count", &(handles_len - found.len()))],
        ));
    }

    let mut counts: BTreeMap<EditKind, usize> = BTreeMap::new();
    for (_, stamp) in &found {
        if let Some(kind) = EditKind::from_stamp(stamp) {
            *counts.entry(kind).or_default() += 1;
        }
    }
    // `EditKind` has no Ord, so pick deterministically by declaration order.
    let dominant = [
        EditKind::Pipe,
        EditKind::Emitter,
        EditKind::Valve,
        EditKind::Supply,
        EditKind::Pump,
    ]
    .into_iter()
    .filter_map(|kind| counts.get(&kind).copied().map(|count| (kind, count)))
    .max_by_key(|(_, count)| *count)
    .map(|(kind, _)| kind);
    let Some(kind) = dominant else {
        host.push_error(t("dedit.the_selection_contains_no_editable"));
        return;
    };
    let selected: Vec<(Handle, EntityStamp)> = found
        .into_iter()
        .filter(|(_, stamp)| EditKind::from_stamp(stamp) == Some(kind))
        .collect();
    if counts.len() > 1 {
        host.push_info(&tf(
            "dedit.mixed_selection_editing_only_the",
            &[("count", &selected.len()), ("name", &kind.name())],
        ));
    }
    let Some((_, first)) = selected.first() else {
        host.push_error(t("dedit.the_selection_contains_no_editable"));
        return;
    };
    let first = first.clone();
    let default_c = crate::setup::current_state().0.c_value_default;
    let pumps = if matches!(kind, EditKind::Supply | EditKind::Pump) {
        supply::load_pump_choices(Some(host))
    } else {
        Vec::new()
    };
    let project = crate::persist::load_project(host).ok().flatten();
    crate::interactive::start(
        host,
        Box::new(EditCommand::new(EditSelection {
            kind,
            handles: selected.into_iter().map(|(handle, _)| handle).collect(),
            first,
            pumps,
            default_c,
            project,
        })),
    );
}

/// Add the elements whose result display was selected (`shown`: handle, element id) to
/// `found`, once each.
///
/// The colour overlay is a line on top of its pipe. The host keeps it out of picking only
/// while it is marked reference-only, and that mark is not saved with the drawing: after
/// reopening, a click on a pipe selected its overlay and `SPRI_EDIT` found nothing to edit.
/// The overlay carries the id of a calculation segment (a drawn pipe split at its
/// junctions), so an overlay line finds its pipe by lying on it; other display finds its
/// element by id.
fn add_shown_elements(
    host: &mut dyn HostApi,
    shown: &[(Handle, Option<uuid::Uuid>)],
    found: &mut Vec<(Handle, EntityStamp)>,
) {
    let Ok(stamped) = crate::persist::find_stamped_entities(host) else {
        return;
    };
    let line_of = |host: &dyn HostApi, handle: Handle| match host.document().get_entity(handle) {
        Some(EntityType::Line(line)) => Some((
            [line.start.x, line.start.y, line.start.z],
            [line.end.x, line.end.y, line.end.z],
        )),
        _ => None,
    };
    let overlays: Vec<([f64; 3], [f64; 3])> = shown
        .iter()
        .filter_map(|(handle, _)| line_of(host, *handle))
        .collect();
    for item in stamped {
        if EditKind::from_stamp(&item.stamp).is_none()
            || found.iter().any(|(handle, _)| *handle == item.handle)
        {
            continue;
        }
        let by_id = item
            .stamp
            .id()
            .is_some_and(|id| shown.iter().any(|(_, shown_id)| *shown_id == Some(id)));
        let by_geometry = matches!(item.stamp, EntityStamp::Pipe(_))
            && line_of(host, item.handle).is_some_and(|pipe| {
                overlays
                    .iter()
                    .any(|(a, b)| on_segment(pipe, *a) && on_segment(pipe, *b))
            });
        if by_id || by_geometry {
            found.push((item.handle, item.stamp));
        }
    }
}

/// `point` lies on the segment `(a, b)` (within a millionth of its length).
fn on_segment((a, b): ([f64; 3], [f64; 3]), point: [f64; 3]) -> bool {
    let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let len2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    if len2 <= 0.0 {
        return false;
    }
    let v = [point[0] - a[0], point[1] - a[1], point[2] - a[2]];
    let t = (v[0] * d[0] + v[1] * d[1] + v[2] * d[2]) / len2;
    let tol = len2.sqrt() * 1e-6;
    let along = len2.sqrt() * t;
    if along < -tol || along > len2.sqrt() + tol {
        return false;
    }
    let q = [a[0] + d[0] * t, a[1] + d[1] * t, a[2] + d[2] * t];
    (point[0] - q[0])
        .hypot(point[1] - q[1])
        .hypot(point[2] - q[2])
        <= tol
}

/// `SPRI_EDIT_APPLY`: write the pending edit plan and invalidate the results.
pub fn apply_edit_command(host: &mut dyn HostApi) {
    let Some(plan) = take_plan() else {
        host.push_info(t("dedit.no_pending_edit"));
        return;
    };
    match apply_edit(host, plan) {
        Ok(count) => {
            host.push_info(&tf("dedit.element_s_updated", &[("count", &count)]));
            crate::calc::mark_results_stale_after_edit(host);
        }
        Err(error) => host.push_error(&format!("SPRI_EDIT: {error}")),
    }
}

fn apply_edit(host: &mut dyn HostApi, plan: EditPlan) -> Result<usize, DrawError> {
    crate::undo::begin(host, t("dedit.edit"));
    let result = match plan {
        EditPlan::Pipe {
            handles,
            params,
            fittings,
            c_factor,
            write_identity,
            shown,
        } => edit_pipes(
            host,
            &handles,
            &params,
            &fittings,
            c_factor,
            write_identity,
            (handles.len() > 1).then_some(&*shown),
        ),
        EditPlan::Emitter {
            handles,
            params,
            shown,
        } => edit_emitters(
            host,
            &handles,
            &params,
            (handles.len() > 1).then_some(&shown),
        ),
        EditPlan::Valve { handles, params } => edit_valves(host, &handles, &params),
        EditPlan::Supply { handles, params } => edit_supplies(host, &handles, &params),
        EditPlan::Pump { handles, params } => pump::edit_pumps(host, &handles, &params),
    };
    crate::undo::end(host);
    result
}

fn edit_pipes(
    host: &mut dyn HostApi,
    handles: &[Handle],
    params: &PipeParams,
    fittings: &PipeFittings,
    c_factor: f64,
    write_identity: bool,
    shown: Option<&(PipeParams, f64, PipeFittings)>,
) -> Result<usize, DrawError> {
    // With `shown` (several pipes), only the fields the user changed are transferred.
    let changed = |differs: bool| shown.is_none() || differs;
    let set_role = changed(shown.is_some_and(|s| s.0.role != params.role));
    let set_dn =
        changed(shown.is_some_and(|s| s.0.dn_mm != params.dn_mm || s.0.series != params.series));
    let set_c = changed(shown.is_some_and(|s| s.1 != c_factor));
    let set_fittings = changed(shown.is_some_and(|s| s.2 != *fittings));
    let set_roughness = changed(shown.is_some_and(|s| s.0.roughness_mm != params.roughness_mm));
    let set_identity = write_identity
        && changed(shown.is_some_and(|s| {
            s.0.number != params.number
                || s.0.sub_number != params.sub_number
                || s.0.remark != params.remark
        }));
    let mut edited = 0usize;
    for &handle in handles {
        let Some(entity) = host.document().get_entity(handle).cloned() else {
            return Err(DrawError::MissingEntity {
                handle: handle.to_string(),
            });
        };
        let Ok(Some(EntityStamp::Pipe(mut stamp))) = read_stamp(host, handle) else {
            continue;
        };
        if set_role {
            stamp.role = Some(params.role);
        }
        if set_dn {
            // A stored bore belongs to the size it was entered or imported for:
            // a new DN or pipe standard clears it, so the table value of the
            // new size applies (a left-over 207.3 mm on a DN200 thin-wall and
            // DN100's 107.9 mm on DN150 pipes, Nov 2026).
            let size_changed = stamp.nominal_dn_mm != Some(params.dn_mm)
                || stamp.series.as_deref() != Some(params.series.as_str());
            if size_changed {
                stamp.extra.insert(
                    crate::persist::record::PIPE_INNER_DIAMETER_OVERRIDE_KEY.to_string(),
                    "0".to_string(),
                );
            }
            stamp.nominal_dn_mm = Some(params.dn_mm);
            stamp.series = Some(params.series.clone());
        }
        if set_c {
            stamp
                .extra
                .insert("c".to_string(), format!("{c_factor:.6}"));
        }
        if set_fittings {
            write_fittings_to_extra(&mut stamp.extra, fittings);
        }
        if set_roughness {
            write_roughness_to_extra(&mut stamp.extra, params.roughness_mm);
        }
        if set_identity {
            write_identity_to_extra(&mut stamp.extra, params);
        }
        write_stamp(host, handle, &EntityStamp::Pipe(stamp))?;

        if let (true, EntityType::Line(mut line)) = (set_role, entity) {
            let layer = role_layer(params.role);
            if line.common.layer != layer {
                line.common.layer = layer.to_string();
                if !host.update_entity(EntityType::Line(line)) {
                    return Err(DrawError::HostRefused {
                        operation: "update_entity",
                    });
                }
            }
        }
        edited += 1;
    }
    Ok(edited)
}

fn edit_emitters(
    host: &mut dyn HostApi,
    handles: &[Handle],
    params: &SprinklerParams,
    shown: Option<&SprinklerParams>,
) -> Result<usize, DrawError> {
    // With `shown`, only the fields the user changed are transferred.
    let changed = |differs: bool| shown.is_none() || differs;
    let set_k = changed(shown.is_some_and(|s| s.k_factor_lpm_bar_n != params.k_factor_lpm_bar_n));
    let set_exponent = changed(shown.is_some_and(|s| s.exponent != params.exponent));
    let set_pressure =
        changed(shown.is_some_and(|s| s.min_pressure_bar != params.min_pressure_bar));
    let set_active = changed(shown.is_some_and(|s| s.active != params.active));
    let set_type = changed(shown.is_some_and(|s| s.type_name != params.type_name));
    let set_arm = changed(shown.is_some_and(|s| {
        s.arm_over_length_m != params.arm_over_length_m
            || s.arm_over_dn_mm != params.arm_over_dn_mm
            || s.arm_over_elbows != params.arm_over_elbows
            || s.arm_over_series != params.arm_over_series
            || s.flex_model != params.flex_model
            || s.flex_length_mm != params.flex_length_mm
    }));
    let set_area = changed(shown.is_some_and(|s| s.coverage_area_m2 != params.coverage_area_m2));
    let set_density = changed(shown.is_some_and(|s| s.density_mm_min != params.density_mm_min));
    let set_comment = changed(shown.is_some_and(|s| s.comment != params.comment));
    let set_symbol = changed(shown.is_some_and(|s| s.symbol_display != params.symbol_display));
    let mut edited = 0usize;
    for &handle in handles {
        let Some(entity) = host.document().get_entity(handle).cloned() else {
            return Err(DrawError::MissingEntity {
                handle: handle.to_string(),
            });
        };
        let Ok(Some(EntityStamp::Emitter(mut stamp))) = read_stamp(host, handle) else {
            continue;
        };
        let old_type = stamp.extra.get("type").cloned().unwrap_or_default();
        if set_k {
            stamp.k_factor_lpm_bar_n = Some(params.k_factor_lpm_bar_n);
        }
        if set_pressure {
            stamp.min_pressure_bar = Some(params.min_pressure_bar);
        }
        if set_active {
            stamp.active = Some(params.active);
        }
        if set_type {
            stamp
                .extra
                .insert("type".to_string(), sanitize(&params.type_name));
        }
        if set_exponent {
            stamp
                .extra
                .insert("n".to_string(), format!("{}", params.exponent));
        }
        if set_arm {
            stamp
                .extra
                .insert("arm".to_string(), format!("{}", params.arm_over_length_m));
            stamp
                .extra
                .insert("armdn".to_string(), format!("{}", params.arm_over_dn_mm));
            if params.arm_over_elbows > 0 {
                stamp
                    .extra
                    .insert("armelb".to_string(), params.arm_over_elbows.to_string());
            } else {
                stamp.extra.remove("armelb");
            }
            // A new hose model edited without a length takes the model's first length.
            let flex_length = if params.flex_length_mm == 0 {
                spri_catalog::flex_hoses::flex_hose(&params.flex_model)
                    .and_then(|model| model.lengths.first())
                    .map_or(0, |length| length.length_mm)
            } else {
                params.flex_length_mm
            };
            if params.flex_model.is_empty() || flex_length == 0 {
                stamp.extra.remove("flex");
                stamp.extra.remove("flexlen");
            } else {
                stamp.extra.insert(
                    "flex".to_string(),
                    super::pipes::sanitize(&params.flex_model),
                );
                stamp
                    .extra
                    .insert("flexlen".to_string(), flex_length.to_string());
            }
            let series = params.arm_over_series.trim();
            if series.is_empty() {
                stamp.extra.remove("armser");
            } else {
                stamp
                    .extra
                    .insert("armser".to_string(), super::pipes::sanitize(series));
            }
        }
        if set_area {
            match params
                .coverage_area_m2
                .filter(|value| value.is_finite() && *value > 0.0)
            {
                Some(area) => {
                    stamp.extra.insert(
                        crate::persist::EXTRA_COVERAGE.to_string(),
                        format!("{area}"),
                    );
                }
                None => {
                    stamp.extra.remove(crate::persist::EXTRA_COVERAGE);
                }
            }
        }
        if set_density {
            match params
                .density_mm_min
                .filter(|value| value.is_finite() && *value > 0.0)
            {
                Some(density) => {
                    stamp.extra.insert("dens".to_string(), format!("{density}"));
                }
                None => {
                    stamp.extra.remove("dens");
                }
            }
        }
        if set_comment {
            if params.comment.trim().is_empty() {
                stamp.extra.remove(super::symbols::EXTRA_COMMENT);
            } else {
                stamp.extra.insert(
                    super::symbols::EXTRA_COMMENT.to_string(),
                    params.comment.trim().to_string(),
                );
            }
        }
        if set_symbol {
            if params.symbol_display == 1 {
                stamp.extra.remove(super::symbols::EXTRA_SYMBOL_DISPLAY);
            } else {
                stamp.extra.insert(
                    super::symbols::EXTRA_SYMBOL_DISPLAY.to_string(),
                    params.symbol_display.to_string(),
                );
            }
        }
        write_stamp(host, handle, &EntityStamp::Emitter(stamp))?;

        if set_type && old_type != params.type_name {
            if let EntityType::Insert(mut insert) = entity {
                let (block, scale) =
                    block_and_scale(host, super::symbols::sprinkler_role(&params.type_name));
                insert.block_name = block;
                insert.set_x_scale(scale);
                insert.set_y_scale(scale);
                if !retarget_insert(host, handle, insert) {
                    return Err(DrawError::HostRefused {
                        operation: "update_entity",
                    });
                }
            }
        }
        edited += 1;
    }
    Ok(edited)
}

/// Point an insert at another block (a new sprinkler type / valve kind).
///
/// The host refuses a block-name change through `update_entity` (it treats the block as the
/// insert's identity), so a refused update re-creates the insert with the new block, its stamp
/// (XDATA) and placement, and removes the old one (a change of sprinkler type used to keep
/// the old insert).
fn retarget_insert(
    host: &mut dyn HostApi,
    handle: Handle,
    mut insert: ocs_plugin_api::host::acadrust::entities::Insert,
) -> bool {
    if host.update_entity(EntityType::Insert(insert.clone())) {
        return true;
    }
    // The stamp just written lives on the current entity: take its XDATA.
    if let Some(current) = host.document().get_entity(handle) {
        insert.common.extended_data = current.common().extended_data.clone();
    }
    insert.common.handle = Handle::NULL;
    let stamp = read_stamp(host, handle).ok().flatten();
    let added = host.add_entity(EntityType::Insert(insert));
    if added.is_null() {
        return false;
    }
    // Write the stamp explicitly as well, in case the host drops XDATA on a new entity.
    if let Some(stamp) = stamp {
        if crate::persist::write_stamp(host, added, &stamp).is_err() {
            host.remove_entity(added);
            return false;
        }
    }
    host.remove_entity(handle)
}

fn edit_valves(
    host: &mut dyn HostApi,
    handles: &[Handle],
    params: &ValveParams,
) -> Result<usize, DrawError> {
    let mut edited = 0usize;
    for &handle in handles {
        let Some(entity) = host.document().get_entity(handle).cloned() else {
            return Err(DrawError::MissingEntity {
                handle: handle.to_string(),
            });
        };
        let Ok(Some(EntityStamp::Valve(mut stamp))) = read_stamp(host, handle) else {
            continue;
        };
        let old_kind = stamp.kind;
        stamp.kind = Some(params.kind);
        for key in ["aequi", "aequi_auto", "label"] {
            stamp.extra.remove(key);
        }
        stamp.extra.extend(params.to_extra());
        write_stamp(host, handle, &EntityStamp::Valve(stamp))?;

        if old_kind != Some(params.kind) {
            if let EntityType::Insert(mut insert) = entity {
                let role = super::symbols::valve_role(params.kind);
                let library = super::symbols::project_library(host);
                // Keep the body size and direction of the old block (`…_DN<dn>[_V]`).
                insert.block_name = match body_variant(&insert.block_name) {
                    Some((dn, vertical)) => crate::setup::bootstrap::ensure_body_block(
                        host, library, role, dn, vertical,
                    )
                    .unwrap_or_else(|_| block_name(library, role)),
                    None => block_name(library, role),
                };
                let scale = super::symbols::insert_scale(library)
                    * crate::drawing_units::units_per_metre(host);
                insert.set_x_scale(scale);
                insert.set_y_scale(scale);
                if !retarget_insert(host, handle, insert) {
                    return Err(DrawError::HostRefused {
                        operation: "update_entity",
                    });
                }
            }
        }
        edited += 1;
    }
    Ok(edited)
}

fn edit_supplies(
    host: &mut dyn HostApi,
    handles: &[Handle],
    params: &SupplyParams,
) -> Result<usize, DrawError> {
    let mut edited = 0usize;
    for &handle in handles {
        let Ok(Some(EntityStamp::Supply(mut stamp))) = read_stamp(host, handle) else {
            continue;
        };
        for key in [
            "smode", "p", "ps", "pr", "qr", "dz", "pump", "pname", "suction", "level", "cq", "cp",
            "slabel",
        ] {
            stamp.extra.remove(key);
        }
        // Entering a value defines an imported feed-in that the drawing left unset; confirming
        // the shown 0 bar is not an entry (the same rule as the Properties panel).
        let entered = match params {
            SupplyParams::Fixed { pressure_bar } => *pressure_bar > 0.0,
            _ => true,
        };
        if entered {
            stamp.extra.remove(super::supply::SUPPLY_UNSET_KEY);
        }
        stamp.kind = Some(params.kind_token());
        stamp.extra.extend(params.to_extra());
        write_stamp(host, handle, &EntityStamp::Supply(stamp))?;
        edited += 1;
    }
    Ok(edited)
}

/// Pump group to show in the supply dialog for the current values.
fn edit_pump_group(params: &SupplyParams, pumps: &[PumpChoice]) -> Option<String> {
    match params {
        SupplyParams::Pump {
            pump_id, pump_name, ..
        } => supply::default_pump_group(pumps, pump_id, pump_name),
        _ => supply::default_pump_group(pumps, "", ""),
    }
}

/// `(dn, vertical)` of a per-DN body block name.
fn body_variant(block: &str) -> Option<(i32, bool)> {
    crate::setup::bootstrap::parse_body_block(block).map(|(_, dn, vertical, _)| (dn, vertical))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_kind_classifies_plugin_stamps() {
        let stamp = EntityStamp::Result(crate::persist::ResultStamp {
            id: None,
            extra: BTreeMap::new(),
        });
        assert_eq!(EditKind::from_stamp(&stamp), None);
    }

    #[test]
    fn valve_edit_dialog_reuses_the_placement_fields() {
        let stamp = EntityStamp::Valve(crate::persist::ValveStamp {
            id: spri_model::ValveId::new(),
            kind: Some(spri_model::ValveKind::DryAlarm),
            extra: BTreeMap::from([
                ("aequi".to_string(), "2.500000".to_string()),
                ("aequi_auto".to_string(), "0".to_string()),
                ("label".to_string(), "TAV 3".to_string()),
            ]),
        });
        let command = EditCommand::new(EditSelection {
            kind: EditKind::Valve,
            handles: vec![Handle::new(1)],
            first: stamp,
            pumps: Vec::new(),
            default_c: 120.0,
            project: None,
        });
        let dialog = command.modal_dialog().expect("valve dialog");
        let ids: Vec<&str> = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .filter_map(|control| match control {
                DialogControl::Choice { id, .. }
                | DialogControl::Number { id, .. }
                | DialogControl::Text { id, .. }
                | DialogControl::Checkbox { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        for id in ["kind", "aequi", "aequi_auto", "label"] {
            assert!(ids.contains(&id), "valve edit dialog is missing {id}");
        }
        let aequi = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .find_map(|control| match control {
                DialogControl::Number { id, default, .. } if id == "aequi" => Some(*default),
                _ => None,
            })
            .expect("equivalent-length field");
        assert!((aequi - 2.5).abs() < 1e-12);
        let label = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .find_map(|control| match control {
                DialogControl::Text { id, default, .. } if id == "label" => Some(default.as_str()),
                _ => None,
            })
            .expect("label field");
        assert_eq!(label, "TAV 3");
    }

    #[test]
    fn valve_edit_plan_reads_kind_length_toggle_and_label() {
        let current = ValveParams::default();
        let mut values = std::collections::HashMap::new();
        values.insert(
            "kind".to_string(),
            DialogValue::Choice {
                index: 1,
                text: String::new(),
            },
        );
        values.insert("aequi".to_string(), DialogValue::Number(1.5));
        values.insert("aequi_auto".to_string(), DialogValue::Bool(false));
        values.insert(
            "label".to_string(),
            DialogValue::Text("Main gate".to_string()),
        );
        let plan = valve_plan(&values, vec![Handle::new(1)], &current).expect("valid valve");
        let EditPlan::Valve { params, .. } = plan else {
            panic!("valve plan");
        };
        assert_eq!(
            params.kind,
            *spri_model::ValveKind::ALL.get(1).expect("second kind")
        );
        assert!((params.equivalent_length_m - 1.5).abs() < 1e-12);
        assert!(!params.use_table);
        assert_eq!(params.label, "Main gate");
    }
}
