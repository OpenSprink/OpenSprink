//! `SPRI_IMPORT_EXPORT` — one **Import/Export** button in the Project group:
//! a single, format-neutral entry point.
//!
//! The dialog lists the formats; each one runs its own command:
//! * import the network from the legacy objects in this drawing (`SPRI_IMPORT_SPRICAD`);
//! * export the calculation input as data files into a folder next to the drawing
//!   (`SPRI_EXPORT_SPRICALC`). An export never writes into the open drawing.

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogRow, DialogValue};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};

use super::{Feature, Group, Tool};
use crate::i18n::t;

/// Feature registration (ribbon **Project** group).
pub static FEATURE: Feature = Feature {
    name: "import_export",
    commands: &["SPRI_IMPORT_EXPORT"],
    dispatch,
    tools: &[Tool {
        group: Group::Project,
        command: "SPRI_IMPORT_EXPORT",
        label: "ribbon.import_export",
        icon: include_bytes!("../../icons/project.svg"),
        large: false,
    }],
};

/// The formats in dialog order with the command each one runs.
fn formats() -> [(&'static str, &'static str); 3] {
    [
        (t("impexp.import_legacy"), "SPRI_IMPORT_SPRICAD"),
        (t("impexp.export_data"), "SPRI_EXPORT_SPRICALC"),
        (t("impexp.export_winsprink"), "SPRI_EXPORT_WINSPRINK"),
    ]
}

/// `SPRI_IMPORT_EXPORT`: open the format choice.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    if cmd.split_whitespace().next() != Some("SPRI_IMPORT_EXPORT") {
        return false;
    }
    crate::interactive::start(host, Box::new(ImportExportDialog { open: true }));
    true
}

struct ImportExportDialog {
    open: bool,
}

impl InteractiveCommand for ImportExportDialog {
    fn prompt(&self) -> String {
        t("impexp.title").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.open.then(|| {
            DialogDef::new(t("impexp.title"))
                .with_row(DialogRow::single(DialogControl::Choice {
                    id: "format".to_string(),
                    label: t("impexp.format").to_string(),
                    options: formats()
                        .iter()
                        .map(|(label, _)| label.to_string())
                        .collect(),
                    default_index: 0,
                }))
                .with_row(DialogRow::single(DialogControl::InfoText {
                    text: t("impexp.hint").to_string(),
                    align_h: None,
                }))
        })
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.open = false;
        let DialogResponse::Submitted(values) = response else {
            return CommandStep::Done;
        };
        let index = match values.get("format") {
            Some(DialogValue::Choice { index, .. }) => *index,
            _ => 0,
        };
        match formats().get(index) {
            Some((_, command)) => crate::command_line::dispatch(*command),
            None => CommandStep::Done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn the_chosen_format_runs_its_command() {
        let mut dialog = ImportExportDialog { open: true };
        let def = dialog.modal_dialog().expect("dialog");
        assert!(!def.title.to_lowercase().contains("spricad"));
        let step = dialog.on_dialog_response(DialogResponse::Submitted(HashMap::from([(
            "format".to_string(),
            DialogValue::Choice {
                index: 1,
                text: String::new(),
            },
        )])));
        match step {
            CommandStep::Dispatch(script) => {
                assert_eq!(crate::command_line::decode(&script), "SPRI_EXPORT_SPRICALC")
            }
            other => panic!("expected the export command, got {other:?}"),
        }
        assert!(dialog.modal_dialog().is_none());
    }
}
