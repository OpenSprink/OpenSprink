//! Every interactive command the plugin starts goes through [`start`].
//!
//! Open CAD Studio 2026.49 (out of process) answers a dialog's OK or Cancel by queuing the
//! response for the plugin and asking the command for its next dialog straight away, before
//! the plugin has seen the response. The command still reports the dialog it just showed, so
//! the host opened it a second time and the user had to enter everything twice.
//!
//! [`OneDialogPerResponse`] hands out each dialog once: after `modal_dialog` returned one, it
//! returns `None` until the command received a dialog response.
//!
//! The same timing lost every dialog a command wanted to show again after OK (the project
//! window with a validation error on Apply, Dec 2026): the host had already asked, got `None`,
//! and never asked again, so the window closed, nothing was saved and the error was not shown.
//! Every dialog is therefore handed out with `validate_on_submit`: OK reaches the command as an
//! `accept`/`submit` event first. The command's response is run then; if it wants a dialog
//! again, that dialog replaces the open one (the window stays, with the error); otherwise the
//! window closes and the step is returned when the host's response arrives.

use std::sync::atomic::{AtomicBool, Ordering};

use ocs_plugin_api::dialog::{
    DialogActionResponse, DialogDef, DialogEvent, DialogResponse, DialogValue,
};
use ocs_plugin_api::host::{
    CommandStep, Handle, HostApi, InteractiveCommand, InteractiveInputKind, PreviewWire,
};

/// Start `command` with the dialog guard.
pub fn start(host: &mut dyn HostApi, command: Box<dyn InteractiveCommand>) {
    host.start_interactive(Box::new(OneDialogPerResponse::new(command)));
}

/// Forwards everything to the wrapped command; see the module docs for `modal_dialog`.
pub struct OneDialogPerResponse {
    inner: Box<dyn InteractiveCommand>,
    /// A dialog was handed out and its response has not arrived yet.
    served: AtomicBool,
    /// The step of an OK already handled at the submit event, for the host's response.
    submitted: Option<CommandStep>,
}

impl OneDialogPerResponse {
    pub fn new(inner: Box<dyn InteractiveCommand>) -> Self {
        Self {
            inner,
            served: AtomicBool::new(false),
            submitted: None,
        }
    }
}

impl InteractiveCommand for OneDialogPerResponse {
    fn prompt(&self) -> String {
        self.inner.prompt()
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        self.inner.on_point(pt)
    }
    fn on_enter(&mut self) -> CommandStep {
        self.inner.on_enter()
    }
    fn needs_object_pick(&self) -> bool {
        self.inner.needs_object_pick()
    }
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        self.inner.on_object_pick(handle, pt)
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.inner.on_cursor_move(pt)
    }
    fn is_selection_gathering(&self) -> bool {
        self.inner.is_selection_gathering()
    }
    fn accepts_drag_selection(&self) -> bool {
        self.inner.accepts_drag_selection()
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        self.inner.on_selection_complete(handles)
    }
    fn selection_rejects_locked_layers(&self) -> bool {
        self.inner.selection_rejects_locked_layers()
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        if self.served.load(Ordering::Relaxed) {
            return None;
        }
        let dialog = self.inner.modal_dialog().map(validated);
        if dialog.is_some() {
            self.served.store(true, Ordering::Relaxed);
        }
        dialog
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.served.store(false, Ordering::Relaxed);
        if let Some(step) = self.submitted.take() {
            // The OK was handled at its submit event; this is the host closing the window.
            return step;
        }
        self.inner.on_dialog_response(response)
    }
    fn take_pending_panel_updates(
        &mut self,
    ) -> Vec<(String, std::collections::HashMap<String, DialogValue>)> {
        self.inner.take_pending_panel_updates()
    }
    fn on_dialog_action(&mut self, event: DialogEvent) -> DialogActionResponse {
        if event.control_id != "accept" || event.action != "submit" {
            // A dialog the command rebuilds in place (page switch, live choice) keeps OK on the
            // submit event too.
            return match self.inner.on_dialog_action(event) {
                DialogActionResponse::ReplaceDialog(next) => {
                    DialogActionResponse::ReplaceDialog(Box::new(validated(*next)))
                }
                other => other,
            };
        }
        self.served.store(false, Ordering::Relaxed);
        let step = self
            .inner
            .on_dialog_response(DialogResponse::Submitted(event.current_values));
        if matches!(step, CommandStep::NeedPoint) {
            if let Some(next) = self.inner.modal_dialog() {
                // Shown again (an error, the next page): keep the window open with it.
                self.served.store(true, Ordering::Relaxed);
                return DialogActionResponse::ReplaceDialog(Box::new(validated(next)));
            }
        }
        self.submitted = Some(step);
        DialogActionResponse::Submit
    }
    fn on_undo_step(&mut self) -> Option<CommandStep> {
        self.inner.on_undo_step()
    }
    fn input_kind(&self) -> InteractiveInputKind {
        self.inner.input_kind()
    }
    fn on_text_input(&mut self, text: &str) -> CommandStep {
        self.inner.on_text_input(text)
    }
}

/// `dialog` with OK routed through the submit event (module docs).
fn validated(mut dialog: DialogDef) -> DialogDef {
    dialog.validate_on_submit = true;
    dialog
}

#[cfg(test)]
mod tests {
    use super::*;

    struct OneDialog {
        pending: bool,
    }

    impl InteractiveCommand for OneDialog {
        fn prompt(&self) -> String {
            String::new()
        }
        fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
            CommandStep::NeedPoint
        }
        fn modal_dialog(&self) -> Option<DialogDef> {
            self.pending.then(|| DialogDef::new("Pipe"))
        }
        fn on_dialog_response(&mut self, _response: DialogResponse) -> CommandStep {
            // Asks for the dialog again, as a command that validates and re-shows would.
            self.pending = !self.pending;
            CommandStep::NeedPoint
        }
    }

    /// The host asks again before the response arrived: no second dialog.
    #[test]
    fn a_dialog_is_handed_out_once_per_response() {
        let mut command = OneDialogPerResponse::new(Box::new(OneDialog { pending: true }));
        assert!(command.modal_dialog().is_some());
        assert!(
            command.modal_dialog().is_none(),
            "asked before the response"
        );
        command.on_dialog_response(DialogResponse::Cancelled);
        assert!(
            command.modal_dialog().is_none(),
            "the command needs none now"
        );
        command.on_dialog_response(DialogResponse::Cancelled);
        assert!(
            command.modal_dialog().is_some(),
            "a new dialog after a response"
        );
    }

    fn submit() -> DialogEvent {
        DialogEvent {
            control_id: "accept".to_string(),
            action: "submit".to_string(),
            value: None,
            current_values: Default::default(),
        }
    }

    /// OK on a dialog the command wants to show again (a validation error): the window stays
    /// open with it instead of closing for good.
    #[test]
    fn a_dialog_shown_again_after_ok_stays_open() {
        let mut command = OneDialogPerResponse::new(Box::new(OneDialog { pending: true }));
        let dialog = command.modal_dialog().expect("dialog");
        assert!(
            dialog.validate_on_submit,
            "OK goes through the submit event"
        );
        // pending → false → the command needs none: closes, step returned on the response.
        assert!(matches!(
            command.on_dialog_action(submit()),
            DialogActionResponse::Submit
        ));
        assert!(command.modal_dialog().is_none());
        assert!(matches!(
            command.on_dialog_response(DialogResponse::Submitted(Default::default())),
            CommandStep::NeedPoint
        ));

        // Wants it again after OK: replaced in place.
        let mut again = OneDialogPerResponse::new(Box::new(OneDialog { pending: false }));
        match again.on_dialog_action(submit()) {
            DialogActionResponse::ReplaceDialog(next) => assert!(next.validate_on_submit),
            _ => panic!("the window must stay open"),
        }
    }
}
