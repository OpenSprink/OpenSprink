//! Drawing commands: pipes, sprinklers, supply, valves, design areas.
//!
//! Every drawing command
//! creates native CAD geometry and attaches the small `SPRINKLER_OCS` XDATA
//! identity stamp through [`crate::persist`]; the hydraulic model stays in the
//! NOD project record.
//!
//! # Commands
//! * `SPRI_PIPE` / `SPRI_BRANCH` — draw one pipe run (Strangrohr/…), one
//!   `LINE` per hydraulic segment.
//! * `SPRI_CONVERT` — stamp existing `LINE`s; explode `LWPOLYLINE`s into
//!   stamped `LINE`s.
//! * `SPRI_SPRINKLER` — place sprinklers, splitting a pipe at the pick point.
//! * `SPRI_SUPPLY` / `SPRI_VALVE` — place the supply / valve symbols.
//! * `SPRI_DESIGNAREA` — manual sprinkler selection → a `DesignArea` in the
//!   project record, plus an optional boundary `LWPOLYLINE`.
//!
//! The interactive commands only gather points or selections. The plugin API
//! gives an `InteractiveCommand` no host access, so each finishes with
//! [`ocs_plugin_api::host::CommandStep::Dispatch`] carrying the collected data
//! to an internal `SPRI_*_APPLY` command. `dispatch` then performs the writes
//! with an undo group and the XDATA stamps. This keeps every effect testable
//! against a mock host.
//!
//! # Units
//! Drawing coordinates are metres, nominal diameters millimetres, pressures
//! bar (the model stores SI internally).

#![forbid(unsafe_code)]

mod area;
pub(crate) mod block_convert;
mod command;
pub(crate) mod edit;
pub(crate) mod pipes;
pub(crate) mod supply;
pub(crate) mod symbols;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod units_tests;

pub use command::dispatch;

use crate::i18n::t;
use ocs_plugin_api::host::CommandStep;
use ocs_plugin_api::ribbon::{IconKind, ModuleEvent, RibbonGroup, RibbonItem, ToolDef};

use crate::persist::PersistError;

thread_local! {
    /// Set while a drawing import places elements: the per-element placement lines
    /// would flood the command line with hundreds of rows.
    static QUIET_PLACEMENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A placement confirmation ("1 sprinkler placed", "snapped to a pipe end"); silent
/// inside [`with_quiet_placement`].
pub(crate) fn placement_info(host: &mut dyn ocs_plugin_api::host::HostApi, message: &str) {
    if !QUIET_PLACEMENT.with(|quiet| quiet.get()) {
        host.push_info(message);
    }
}

/// Run `body` without placement confirmations (bulk placement by the import).
pub(crate) fn with_quiet_placement<R>(body: impl FnOnce() -> R) -> R {
    let before = QUIET_PLACEMENT.with(|quiet| quiet.replace(true));
    let result = body();
    QUIET_PLACEMENT.with(|quiet| quiet.set(before));
    result
}

/// Error raised while executing a drawing command.
#[derive(Debug, thiserror::Error)]
pub enum DrawError {
    /// A run needs at least one segment (two points).
    #[error("{}", crate::i18n::tf("draw.a_pipe_run_needs_at", &[]))]
    NotEnoughPoints,

    /// A command payload was missing or malformed.
    #[error("{}", crate::i18n::tf("draw.malformed_command_payload", &[("v0", &.0)]))]
    MalformedCommand(String),

    /// A numeric/text field could not be parsed.
    #[error("{}", crate::i18n::tf("draw.invalid_value", &[("field", &.field), ("value", &format!("{:?}", .value))]))]
    InvalidValue {
        /// Field name.
        field: &'static str,
        /// Offending value.
        value: String,
    },

    /// A drawing handle did not resolve to an entity.
    #[error("{}", crate::i18n::tf("draw.entity_not_found", &[("handle", &.handle)]))]
    MissingEntity {
        /// Printed handle.
        handle: String,
    },

    /// The host refused a write.
    #[error("{}", crate::i18n::tf("draw.host_refused", &[("operation", &.operation)]))]
    HostRefused {
        /// Refused operation.
        operation: &'static str,
    },

    /// No sprinkler was selected for a design area.
    #[error("{}", crate::i18n::tf("draw.no_sprinkler_selected_for_the", &[]))]
    NoSprinklers,

    /// XDATA/record persistence failed.
    #[error("{}", crate::i18n::tf("draw.drawing_record_error", &[("v0", &.0)]))]
    Persist(#[from] PersistError),
}

/// Ribbon group of this module, appended after the project group.
///
/// The tools follow the customary drawing order: pipe → branch pipe → sprinkler →
/// design area. The two main actions (pipe,
/// sprinkler) are large tools; the rest are compact labelled tools.
pub fn ribbon_group() -> Option<RibbonGroup> {
    fn tool(id: &'static str, label: &'static str, icon: IconKind, large: bool) -> RibbonItem {
        let def = ToolDef {
            id,
            label,
            icon,
            event: ModuleEvent::Command(id.to_string()),
        };
        if large {
            RibbonItem::LargeTool(def)
        } else {
            RibbonItem::LabeledTool(def)
        }
    }

    Some(RibbonGroup {
        title: t("ribbon.group.draw"),
        tools: vec![
            tool(
                "SPRI_PIPE",
                t("ribbon.pipe"),
                IconKind::Svg(include_bytes!("../../icons/pipe.svg")),
                true,
            ),
            tool(
                "SPRI_SPRINKLER",
                t("ribbon.sprinkler"),
                IconKind::Svg(include_bytes!("../../icons/sprinkler.svg")),
                true,
            ),
            tool(
                "SPRI_CONVERT",
                t("ribbon.convert"),
                IconKind::Svg(include_bytes!("../../icons/convert.svg")),
                false,
            ),
            tool(
                "SPRI_BLOCKS_TO_SPRINKLERS",
                t("ribbon.blocks_to_sprinklers"),
                IconKind::Svg(include_bytes!("../../icons/convert.svg")),
                false,
            ),
            // Several selected elements edited at once (OCS's Properties panel edits one
            // element's plugin data only).
            tool(
                "SPRI_EDIT",
                t("ribbon.edit"),
                IconKind::Svg(include_bytes!("../../icons/edit.svg")),
                false,
            ),
            // One tool per pipe kind.
            tool(
                "SPRI_BRANCH",
                t("ribbon.branch"),
                IconKind::Svg(include_bytes!("../../icons/pipe_branch.svg")),
                false,
            ),
            tool(
                "SPRI_DISTRIBUTION",
                t("ribbon.distribution_main"),
                IconKind::Svg(include_bytes!("../../icons/pipe_distribution.svg")),
                false,
            ),
            tool(
                "SPRI_MAIN",
                t("ribbon.main"),
                IconKind::Svg(include_bytes!("../../icons/pipe_main.svg")),
                false,
            ),
            tool(
                "SPRI_PIPE_UNDO",
                t("ribbon.pipe_undo"),
                IconKind::Svg(include_bytes!("../../icons/pipe_undo.svg")),
                false,
            ),
            tool(
                "SPRI_SUPPLY",
                t("ribbon.supply"),
                IconKind::Svg(include_bytes!("../../icons/supply.svg")),
                false,
            ),
            tool(
                "SPRI_VALVE",
                t("ribbon.valve"),
                IconKind::Svg(include_bytes!("../../icons/valve.svg")),
                false,
            ),
            tool(
                "SPRI_DESIGNAREA",
                t("ribbon.designarea"),
                IconKind::Svg(include_bytes!("../../icons/design_area.svg")),
                false,
            ),
        ],
    })
}

/// Shared guard for every interactive command that shows a `modal_dialog`:
/// while the dialog is pending, a point pick is ignored. Dispatching from
/// `on_point` with an open dialog makes the host orphan the dialog.
pub(crate) fn point_while_dialog(dialog_pending: bool) -> Option<CommandStep> {
    dialog_pending.then_some(CommandStep::NeedPoint)
}
