//! `SPRI_OPTIONS`: per-user plugin options (Optionen), today the language.
//!
//! The language is a **user** setting (`~/.config/OpenSprink/settings.toml`,
//! key `language`), not a drawing setting: it never travels with a drawing.
//! The choice lists every shipped catalog plus the user override files found
//! in `~/.config/OpenSprink/i18n/` (see [`crate::i18n`]). Dialogs and command
//! line messages switch immediately; the ribbon is built once when the plugin
//! loads, so its labels change after Open CAD Studio is restarted.
//!
//! The command is dialog-driven (`InteractiveCommand::modal_dialog`): OCS's
//! `HostApi::show_dialog` is non-blocking. Accepting the dialog dispatches
//! the internal `SPRI_OPTIONS_APPLY <code>` command, which owns host access.

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse};
use ocs_plugin_api::host::{CommandStep, HostApi, InteractiveCommand};

use crate::dialog_values::choice_index;
use crate::features::{Feature, Group, Tool};
use crate::i18n::{self, t, tf};

/// The feature registration consumed by [`crate::features::FEATURES`].
pub static FEATURE: Feature = Feature {
    name: "options",
    commands: &["SPRI_OPTIONS", "SPRI_OPTIONS_APPLY"],
    dispatch,
    tools: &[Tool {
        group: Group::Project,
        command: "SPRI_OPTIONS",
        label: "ribbon.options",
        icon: include_bytes!("../../icons/options.svg"),
        large: false,
    }],
};

/// Build the options dialog: one language choice, preselected to the active
/// language, plus the restart note.
pub fn options_dialog() -> DialogDef {
    let languages = i18n::available_languages();
    let active = i18n::language();
    let default_index = languages
        .iter()
        .position(|code| *code == active)
        .unwrap_or(0);
    let settings_note = i18n::config_dir()
        .map(|dir| dir.join("settings.toml").display().to_string())
        .unwrap_or_default();
    DialogDef::new(t("options.title"))
        .width(460.0)
        .submit_label(t("common.ok"))
        .cancel_label(t("common.cancel"))
        .with_control(DialogControl::InfoText {
            text: tf(
                "options.version",
                &[
                    ("version", &env!("CARGO_PKG_VERSION")),
                    ("engine", &crate::ENGINE_VERSION),
                ],
            ),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "language".to_string(),
            label: t("options.language").to_string(),
            options: languages
                .iter()
                .map(|code| format!("{} ({code})", i18n::language_name(code)))
                .collect(),
            default_index,
        })
        .with_control(DialogControl::InfoText {
            text: tf("options.restart_note", &[("path", &settings_note)]),
            align_h: None,
        })
}

/// The language code a submitted dialog selects, if the index is valid.
pub fn language_from_values(
    values: &std::collections::HashMap<String, ocs_plugin_api::dialog::DialogValue>,
) -> Option<String> {
    let index = choice_index(values, "language")?;
    i18n::available_languages().into_iter().nth(index)
}

/// Dispatch this feature's commands.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let (name, rest) = match cmd.trim().split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (cmd.trim(), ""),
    };
    match name {
        "SPRI_OPTIONS" if rest.is_empty() => {
            crate::interactive::start(host, Box::new(OptionsCommand::default()));
            true
        }
        "SPRI_OPTIONS" | "SPRI_OPTIONS_APPLY" => {
            apply(host, rest);
            true
        }
        _ => false,
    }
}

/// Activate and store the language `code`.
fn apply(host: &mut dyn HostApi, code: &str) {
    if !i18n::available_languages()
        .iter()
        .any(|known| known == code)
    {
        host.push_error(&tf("options.unknown_language", &[("code", &code)]));
        return;
    }
    match i18n::save_language(code) {
        Ok(()) => host.push_info(&tf(
            "options.language_saved",
            &[("language", &i18n::language_name(code))],
        )),
        Err(error) => host.push_error(&tf("options.save_failed", &[("error", &error)])),
    }
}

/// Interactive command that owns the options dialog.
#[derive(Default)]
struct OptionsCommand {
    /// Set once the dialog was answered, so it is not shown again.
    answered: bool,
}

impl InteractiveCommand for OptionsCommand {
    fn prompt(&self) -> String {
        t("options.prompt").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.answered).then(options_dialog)
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.answered = true;
        match response {
            DialogResponse::Submitted(values) => match language_from_values(&values) {
                Some(code) => crate::command_line::dispatch(format!("SPRI_OPTIONS_APPLY {code}")),
                None => CommandStep::Cancel,
            },
            DialogResponse::Cancelled => CommandStep::Cancel,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::dialog::DialogValue;
    use std::collections::HashMap;

    #[test]
    fn dialog_lists_every_shipped_language_and_preselects_the_active_one() {
        let dialog = options_dialog();
        let choice = dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .find_map(|control| match control {
                DialogControl::Choice {
                    options,
                    default_index,
                    ..
                } => Some((options.clone(), *default_index)),
                _ => None,
            })
            .expect("language choice");
        assert!(choice.0.iter().any(|label| label.starts_with("English")));
        assert!(choice.0.iter().any(|label| label.starts_with("Deutsch")));
        assert!(choice.1 < choice.0.len());
    }

    #[test]
    fn submitted_index_maps_to_the_language_code() {
        let values = HashMap::from([(
            "language".to_string(),
            DialogValue::Choice {
                index: 1,
                text: String::new(),
            },
        )]);
        assert_eq!(language_from_values(&values).as_deref(), Some("de"));
        assert_eq!(language_from_values(&HashMap::new()), None);
    }
}
