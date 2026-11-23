//! `SPRI_BLOCKS_TO_SPRINKLERS` — turn existing block inserts (an architect's or another
//! program's sprinkler symbols) into calculation sprinklers, the counterpart of "Lines to
//! pipes".
//!
//! Flow: the sprinkler dialog (K-factor, minimum pressure, type …) plus two choices, then the
//! inserts are picked (a selection made before the command is used directly). The apply
//! command places one sprinkler at each insert's insertion point through the normal
//! sprinkler path (`apply_sprinklers`: it snaps onto a pipe end or splits the pipe), and
//! optionally erases the source inserts. "All inserts of the picked blocks" converts every
//! insert of the same block names, so one pick converts a whole floor.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogRow, DialogValue};
use ocs_plugin_api::host::{CommandStep, EntityType, Handle, HostApi, InteractiveCommand};

use super::pipes::{encode_handles, parse_handles};
use super::symbols::{
    apply_sprinklers_in_open_group, sprinkler_dialog_with_error, sprinkler_params_from_values,
    SprinklerParams,
};
use super::DrawError;
use crate::i18n::{t, tf};

/// Choices of one conversion, kept between the dialog and the apply command.
#[derive(Debug, Clone)]
struct Pending {
    params: SprinklerParams,
    erase_originals: bool,
    same_name: bool,
}

thread_local! {
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
    /// The last (erase source inserts, all inserts of the same block) choice, for the next run.
    /// "Same block" starts off: a plan's sprinkler blocks usually all share one name, and
    /// the selection is what should be converted.
    static LAST_CHOICES: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((true, false)) };
}

/// Interactive command: dialog, then pick inserts (or use the preselection).
pub struct BlockConvertCommand {
    params: SprinklerParams,
    erase_originals: bool,
    same_name: bool,
    dialog_pending: bool,
    error: Option<String>,
    selected: Vec<Handle>,
}

impl BlockConvertCommand {
    /// A new conversion with the last sprinkler values and `preselected` inserts.
    pub fn new(params: SprinklerParams, preselected: Vec<Handle>) -> Self {
        let (erase_originals, same_name) = LAST_CHOICES.with(std::cell::Cell::get);
        Self {
            params,
            erase_originals,
            same_name,
            dialog_pending: true,
            error: None,
            selected: preselected,
        }
    }

    fn finish(&self) -> CommandStep {
        if self.selected.is_empty() {
            return CommandStep::Done;
        }
        PENDING.with(|cell| {
            *cell.borrow_mut() = Some(Pending {
                params: self.params.clone(),
                erase_originals: self.erase_originals,
                same_name: self.same_name,
            });
        });
        crate::command_line::dispatch(format!(
            "SPRI_BLOCKS_TO_SPRINKLERS_APPLY {}",
            encode_handles(&self.selected)
        ))
    }
}

impl InteractiveCommand for BlockConvertCommand {
    fn prompt(&self) -> String {
        t("blockconv.prompt").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn is_selection_gathering(&self) -> bool {
        !self.dialog_pending
    }

    fn accepts_drag_selection(&self) -> bool {
        true
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        self.selected = handles;
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        if self.dialog_pending {
            return CommandStep::NeedPoint;
        }
        self.finish()
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.dialog_pending.then(|| {
            sprinkler_dialog_with_error(&self.params, self.error.as_deref())
                .with_row(DialogRow::single(DialogControl::Checkbox {
                    id: "blockconv_same_name".to_string(),
                    label: t("blockconv.same_name").to_string(),
                    default: self.same_name,
                }))
                .with_row(DialogRow::single(DialogControl::Checkbox {
                    id: "blockconv_erase".to_string(),
                    label: t("blockconv.erase").to_string(),
                    default: self.erase_originals,
                }))
        })
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.dialog_pending = false;
            return CommandStep::Cancel;
        };
        match sprinkler_params_from_values(&values, &self.params) {
            Ok(params) => {
                self.params = params;
                self.error = None;
                self.dialog_pending = false;
                self.same_name = flag(&values, "blockconv_same_name").unwrap_or(self.same_name);
                self.erase_originals =
                    flag(&values, "blockconv_erase").unwrap_or(self.erase_originals);
                LAST_CHOICES.with(|cell| cell.set((self.erase_originals, self.same_name)));
                // A selection made before the command converts at once.
                if self.selected.is_empty() {
                    CommandStep::NeedPoint
                } else {
                    self.finish()
                }
            }
            Err(error) => {
                self.error = Some(error.to_string());
                CommandStep::NeedPoint
            }
        }
    }
}

fn flag(values: &HashMap<String, DialogValue>, id: &str) -> Option<bool> {
    match values.get(id) {
        Some(DialogValue::Bool(value)) => Some(*value),
        _ => None,
    }
}

/// The block inserts among `handles` (plugin elements excluded).
pub fn block_inserts(host: &dyn HostApi, handles: &[Handle]) -> Vec<Handle> {
    handles
        .iter()
        .copied()
        .filter(|handle| is_foreign_insert(host, *handle))
        .collect()
}

fn is_foreign_insert(host: &dyn HostApi, handle: Handle) -> bool {
    matches!(
        host.document().get_entity(handle),
        Some(EntityType::Insert(_))
    ) && !matches!(crate::persist::read_stamp(host, handle), Ok(Some(_)))
}

/// `SPRI_BLOCKS_TO_SPRINKLERS_APPLY handle,…`: place the sprinklers, erase the source inserts.
pub fn apply(host: &mut dyn HostApi, payload: &str) -> Result<(), DrawError> {
    let Some(pending) = PENDING.with(|cell| cell.borrow_mut().take()) else {
        return Err(DrawError::MalformedCommand(
            t("blockconv.no_pending").to_string(),
        ));
    };
    let picked = block_inserts(host, &parse_handles(payload)?);
    if picked.is_empty() {
        host.push_info(t("blockconv.none"));
        return Ok(());
    }
    // The block names of the picked inserts; with "same name" every model-space insert of
    // those blocks is converted.
    let mut targets: BTreeSet<Handle> = picked.iter().copied().collect();
    if pending.same_name {
        let names: BTreeSet<String> = picked
            .iter()
            .filter_map(|handle| match host.document().get_entity(*handle) {
                Some(EntityType::Insert(insert)) => Some(insert.block_name.to_ascii_uppercase()),
                _ => None,
            })
            .collect();
        let more: Vec<Handle> = host
            .document()
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Insert(insert)
                    if names.contains(&insert.block_name.to_ascii_uppercase()) =>
                {
                    Some(insert.common.handle)
                }
                _ => None,
            })
            .collect();
        targets.extend(block_inserts(host, &more));
    }
    let points: Vec<[f64; 3]> = targets
        .iter()
        .filter_map(|handle| match host.document().get_entity(*handle) {
            Some(EntityType::Insert(insert)) => Some([
                insert.insert_point.x,
                insert.insert_point.y,
                insert.insert_point.z,
            ]),
            _ => None,
        })
        .collect();
    // Inserts with no pipe within reach stay free-standing; reported once, not per head.
    let free_standing = points
        .iter()
        .filter(|point| super::symbols::find_pipe_at(host, **point).is_none())
        .count();
    crate::undo::begin(host, t("blockconv.undo"));
    let result = super::with_quiet_placement(|| {
        let placed = apply_sprinklers_in_open_group(host, &pending.params, &points)?;
        if pending.erase_originals {
            let targets: Vec<Handle> = targets.iter().copied().collect();
            crate::profile::timed("erase_originals", || {
                crate::persist::remove_entities(host, &targets)
            });
        }
        Ok::<usize, DrawError>(placed)
    });
    crate::undo::end(host);
    let placed = result?;
    if free_standing > 0 {
        host.push_info(&tf("blockconv.free_standing", &[("count", &free_standing)]));
    }
    host.push_info(&tf(
        "blockconv.done",
        &[
            ("count", &placed),
            ("blocks", &targets.len()),
            (
                "erased",
                &if pending.erase_originals {
                    t("blockconv.erased")
                } else {
                    t("blockconv.kept")
                },
            ),
        ],
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_new_session_converts_only_the_selection_and_erases_the_originals() {
        // A fresh thread has the defaults (the choices are remembered per thread).
        let (erase, same_name) = std::thread::spawn(|| {
            let command = super::BlockConvertCommand::new(Default::default(), Vec::new());
            (command.erase_originals, command.same_name)
        })
        .join()
        .expect("thread");
        assert!(erase);
        assert!(!same_name);
    }
}
