//! Group select / erase of plugin elements (`sselect` /
//! `serase`).
//!
//! Both commands gather a normal CAD selection (pick or window) and then keep
//! only the entities that carry a `SPRINKLER_OCS` stamp and match the optional
//! filter tokens:
//!
//! * `SPRI_GROUP_SELECT [kind=pipe|sprinkler|valve|supply|pump] [role=branch]
//!   [dn=50]` — replace the selection with the matching plugin elements.
//! * `SPRI_GROUP_ERASE …` — delete the matching plugin elements (one undo
//!   group). Plain CAD entities that carry no stamp are never touched by the
//!   filter, so a window that also hits walls/lines is safe.
//!
//! * `SPRI_GROUP_COPY [kind=…] [role=…] [dn=…]` — copy the matching plugin
//!   elements by a base point and a destination point (Gruppenkopie, one undo
//!   group). Every copy is a **new element**: a fresh id in its stamp and
//!   design record, no stored presentation number (so the numbering assigns
//!   the next free numbers on the next calculation), a fresh run id per copied
//!   run, everything else (DN, role, series, K-factor, valve kind, supply
//!   data, …) is kept. Design areas and result labels are not copied.
//!
//! The plugin's own elements are identified by [`crate::persist::find`], so no
//! XDATA parsing is duplicated here.

use crate::i18n::{t, tf};
use ocs_plugin_api::host::{CommandStep, Handle, HostApi, InteractiveCommand};
use spri_model::PipeRole;

use crate::draw::pipes::{encode_handles, parse_handles, PipeParams};
use crate::features::Feature;
use crate::persist::{self, EntityStamp};

#[path = "group_copy.rs"]
mod copy;

use copy::{apply_copy, CopyCommand};
pub use copy::{copy_elements, GroupCopyError};

use crate::features::numbering::STAMP_NUMBER_KEY;

/// Feature registration.
pub static FEATURE: Feature = Feature {
    name: "group",
    commands: &[
        "SPRI_GROUP_SELECT",
        "SPRI_GROUP_SELECT_APPLY",
        "SPRI_GROUP_ERASE",
        "SPRI_GROUP_ERASE_APPLY",
        "SPRI_GROUP_COPY",
        "SPRI_GROUP_COPY_APPLY",
    ],
    dispatch,
    // Select/erase/copy of plugin elements is done with OCS's own selection, Erase and Copy;
    // the commands stay for scripts, without ribbon tools.
    tools: &[],
};

/// Plugin element family used by `kind=…`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    /// Pipe `LINE`.
    Pipe,
    /// Sprinkler / emitter `INSERT`.
    Sprinkler,
    /// Valve `INSERT`.
    Valve,
    /// Supply `INSERT`.
    Supply,
    /// Placed pump `INSERT`.
    Pump,
}

impl GroupKind {
    fn parse(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "pipe" | "rohr" => Some(GroupKind::Pipe),
            "sprinkler" | "emitter" | "duese" | "düse" => Some(GroupKind::Sprinkler),
            "valve" | "ventil" => Some(GroupKind::Valve),
            "supply" | "einspeisung" => Some(GroupKind::Supply),
            "pump" | "pumpe" => Some(GroupKind::Pump),
            _ => None,
        }
    }

    fn token(self) -> &'static str {
        match self {
            GroupKind::Pipe => "pipe",
            GroupKind::Sprinkler => "sprinkler",
            GroupKind::Valve => "valve",
            GroupKind::Supply => "supply",
            GroupKind::Pump => "pump",
        }
    }

    fn matches(self, stamp: &EntityStamp) -> bool {
        matches!(
            (self, stamp),
            (GroupKind::Pipe, EntityStamp::Pipe(_))
                | (GroupKind::Sprinkler, EntityStamp::Emitter(_))
                | (GroupKind::Valve, EntityStamp::Valve(_))
                | (GroupKind::Supply, EntityStamp::Supply(_))
                | (GroupKind::Pump, EntityStamp::Pump(_))
        )
    }
}

/// Optional filter for a group operation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupFilter {
    /// Element family (`kind=…`).
    pub kind: Option<GroupKind>,
    /// Pipe role (`role=…`); only pipes.
    pub role: Option<PipeRole>,
    /// Nominal pipe diameter DN in millimetres (`dn=…`); only pipes.
    pub dn_mm: Option<i32>,
}

impl GroupFilter {
    /// Parse `kind=… role=… dn=…` tokens (case-insensitive keys).
    ///
    /// # Errors
    /// A human-readable message for an unknown kind, role or DN.
    pub fn parse(tokens: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut filter = GroupFilter::default();
        for token in tokens {
            let Some((key, value)) = token.split_once('=') else {
                return Err(tf(
                    "grp.expected_key_value_got",
                    &[("token", &format!("{:?}", token))],
                ));
            };
            match key.trim().to_ascii_lowercase().as_str() {
                "kind" | "type" => {
                    filter.kind = Some(GroupKind::parse(value).ok_or_else(|| {
                        tf(
                            "grp.unknown_element_kind",
                            &[("value", &format!("{:?}", value))],
                        )
                    })?);
                }
                "role" => {
                    filter.role = Some(PipeParams::parse_role(value).ok_or_else(|| {
                        tf(
                            "grp.unknown_pipe_role",
                            &[("value", &format!("{:?}", value))],
                        )
                    })?);
                }
                "dn" => {
                    filter.dn_mm = Some(
                        value
                            .trim()
                            .parse::<i32>()
                            .ok()
                            .filter(|value| *value > 0)
                            .ok_or_else(|| {
                                tf("grp.invalid_dn", &[("value", &format!("{:?}", value))])
                            })?,
                    );
                }
                other => {
                    return Err(tf(
                        "grp.unknown_filter_key",
                        &[("other", &format!("{:?}", other))],
                    ))
                }
            }
        }
        Ok(filter)
    }

    /// Encode back into command tokens.
    pub fn encode(&self) -> String {
        let mut tokens = Vec::new();
        if let Some(kind) = self.kind {
            tokens.push(format!("kind={}", kind.token()));
        }
        if let Some(role) = self.role {
            tokens.push(format!("role={}", role.legacy_letter()));
        }
        if let Some(dn) = self.dn_mm {
            tokens.push(format!("dn={dn}"));
        }
        tokens.join(" ")
    }

    /// Whether `stamp` is a plugin element this filter selects.
    pub fn matches(&self, stamp: &EntityStamp) -> bool {
        if let Some(kind) = self.kind {
            if !kind.matches(stamp) {
                return false;
            }
        }
        // Role/DN are pipe properties; a filter that asks for them excludes
        // non-pipes.
        if self.role.is_some() || self.dn_mm.is_some() {
            let EntityStamp::Pipe(pipe) = stamp else {
                return false;
            };
            if let Some(role) = self.role {
                if pipe.role != Some(role) {
                    return false;
                }
            }
            if let Some(dn) = self.dn_mm {
                if pipe.nominal_dn_mm != Some(dn) {
                    return false;
                }
            }
        }
        true
    }
}

/// Group command operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupOp {
    Select,
    Erase,
}

impl GroupOp {
    fn apply_command(self) -> &'static str {
        match self {
            GroupOp::Select => "SPRI_GROUP_SELECT_APPLY",
            GroupOp::Erase => "SPRI_GROUP_ERASE_APPLY",
        }
    }
}

/// Interactive command that gathers a pick/window selection.
struct GroupCommand {
    op: GroupOp,
    filter: GroupFilter,
    selected: Vec<Handle>,
}

impl GroupCommand {
    fn new(op: GroupOp, filter: GroupFilter, preselected: Vec<Handle>) -> Self {
        Self {
            op,
            filter,
            selected: preselected,
        }
    }
}

impl InteractiveCommand for GroupCommand {
    fn prompt(&self) -> String {
        if self.op == GroupOp::Select {
            t("grp.select_plugin_elements_by_window").to_string()
        } else {
            t("grp.select_plugin_elements_to_erase").to_string()
        }
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        if self.selected.is_empty() {
            return CommandStep::Cancel;
        }
        crate::command_line::dispatch(format!(
            "{} {}|{}",
            self.op.apply_command(),
            encode_handles(&self.selected),
            self.filter.encode()
        ))
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn accepts_drag_selection(&self) -> bool {
        true
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        self.selected = handles;
        CommandStep::NeedPoint
    }
}

/// Dispatch `SPRI_GROUP_*`; `false` for unrelated commands.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut tokens = cmd.split_whitespace();
    let Some(command) = tokens.next() else {
        return false;
    };
    match command {
        "SPRI_GROUP_SELECT" | "SPRI_GROUP_ERASE" => {
            let op = if command == "SPRI_GROUP_SELECT" {
                GroupOp::Select
            } else {
                GroupOp::Erase
            };
            let filter = match GroupFilter::parse(tokens.map(str::to_string)) {
                Ok(filter) => filter,
                Err(error) => {
                    host.push_error(&format!("{command}: {error}"));
                    return true;
                }
            };
            let preselected = host.selection();
            crate::interactive::start(host, Box::new(GroupCommand::new(op, filter, preselected)));
            true
        }
        "SPRI_GROUP_COPY" => {
            let filter = match GroupFilter::parse(tokens.map(str::to_string)) {
                Ok(filter) => filter,
                Err(error) => {
                    host.push_error(&format!("{command}: {error}"));
                    return true;
                }
            };
            let preselected = host.selection();
            crate::interactive::start(host, Box::new(CopyCommand::new(filter, preselected)));
            true
        }
        "SPRI_GROUP_SELECT_APPLY" | "SPRI_GROUP_ERASE_APPLY" => {
            apply(host, command, payload_of(cmd, command));
            true
        }
        "SPRI_GROUP_COPY_APPLY" => {
            apply_copy(host, command, payload_of(cmd, command));
            true
        }
        _ => false,
    }
}

/// The payload of `cmd`: everything after the command name. The filter part
/// contains spaces (`kind=pipe dn=50`), so it must not be split into tokens.
fn payload_of<'a>(cmd: &'a str, command: &str) -> &'a str {
    cmd.trim_start().strip_prefix(command).unwrap_or("").trim()
}

/// Apply a select/erase payload: `handles|filter`.
fn apply(host: &mut dyn HostApi, command: &str, payload: &str) {
    let Some((handle_text, filter_text)) = payload.split_once('|') else {
        host.push_error(&tf("grp.malformed_payload", &[("command", &command)]));
        return;
    };
    let handles = match parse_handles(handle_text) {
        Ok(handles) if !handles.is_empty() => handles,
        Ok(_) => {
            host.push_info(&tf("grp.nothing_selected", &[("command", &command)]));
            return;
        }
        Err(error) => {
            host.push_error(&format!("{command}: {error}"));
            return;
        }
    };
    let filter = match GroupFilter::parse(filter_text.split_whitespace().map(str::to_string)) {
        Ok(filter) => filter,
        Err(error) => {
            host.push_error(&format!("{command}: {error}"));
            return;
        }
    };
    let matching: Vec<Handle> = handles
        .into_iter()
        .filter(|handle| {
            matches!(
                persist::read_stamp(host, *handle),
                Ok(Some(stamp)) if filter.matches(&stamp)
            )
        })
        .collect();

    if command == "SPRI_GROUP_SELECT_APPLY" {
        match host.set_selection(&matching) {
            Ok(()) => host.push_info(&tf(
                "grp.plugin_element_s_selected",
                &[("count", &matching.len())],
            )),
            Err(error) => host.push_error(&format!("SPRI_GROUP_SELECT: {error}")),
        }
        return;
    }

    crate::undo::begin(host, t("grp.erase_plugin_elements"));
    let mut erased = 0usize;
    for handle in &matching {
        if host.remove_entity(*handle) {
            erased += 1;
        }
    }
    crate::undo::end(host);
    host.push_info(&tf("grp.plugin_element_s_erased", &[("erased", &erased)]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::PipeStamp;
    use spri_model::PipeId;

    fn pipe_stamp(role: PipeRole, dn: i32) -> EntityStamp {
        EntityStamp::Pipe(PipeStamp {
            id: PipeId::new(),
            role: Some(role),
            nominal_dn_mm: Some(dn),
            series: Some("DIN".to_string()),
            geometry: None,
            run: None,
            extra: Default::default(),
        })
    }

    #[test]
    fn filter_parses_kind_role_and_dn() {
        let filter = GroupFilter::parse(
            ["kind=pipe", "role=branch", "dn=50"]
                .into_iter()
                .map(str::to_string),
        )
        .expect("valid filter");
        assert_eq!(filter.kind, Some(GroupKind::Pipe));
        assert_eq!(filter.role, Some(PipeRole::Strangrohr));
        assert_eq!(filter.dn_mm, Some(50));
        assert_eq!(
            filter.encode(),
            "kind=pipe role=R dn=50",
            "encoding round-trips through the command line"
        );
    }

    #[test]
    fn filter_matches_only_the_requested_elements() {
        let filter = GroupFilter {
            kind: Some(GroupKind::Pipe),
            role: Some(PipeRole::Strangrohr),
            dn_mm: Some(50),
        };
        assert!(filter.matches(&pipe_stamp(PipeRole::Strangrohr, 50)));
        assert!(!filter.matches(&pipe_stamp(PipeRole::Verteilerleitung, 50)));
        assert!(!filter.matches(&pipe_stamp(PipeRole::Strangrohr, 80)));
        assert!(
            !filter.matches(&EntityStamp::Valve(crate::persist::ValveStamp {
                id: spri_model::ValveId::new(),
                kind: None,
                extra: Default::default(),
            }))
        );
    }

    #[test]
    fn role_or_dn_filter_excludes_non_pipes() {
        let filter = GroupFilter {
            dn_mm: Some(25),
            ..GroupFilter::default()
        };
        assert!(
            !filter.matches(&EntityStamp::Valve(crate::persist::ValveStamp {
                id: spri_model::ValveId::new(),
                kind: None,
                extra: Default::default(),
            }))
        );
    }

    #[test]
    fn unknown_filter_values_are_rejected() {
        assert!(GroupFilter::parse(["kind=bogus".to_string()].into_iter()).is_err());
        assert!(GroupFilter::parse(["dn=0".to_string()].into_iter()).is_err());
        assert!(GroupFilter::parse(["colour=red".to_string()].into_iter()).is_err());
    }
}
