//! Calculation progress phases and abort.
//!
//! A calculation announces four phases (prepare, check, solve, write) and
//! offers an Abort button. The OCS plugin API has no progress dialog and no
//! cancellation callback *inside* a command: a plugin can send
//! [`PluginNotification::Progress`] and drain [`HostNotification::Cancel`]
//! between phases. That is the limit implemented here: phases are reported on
//! the command line and as progress notifications; an abort keeps the previous
//! results because nothing is written before the final phase.
//!

use crate::i18n::t;
use ocs_plugin_api::host::{HostApi, HostNotification, PluginNotification};

/// Report one phase: command-line line plus the host progress percentage.
pub fn phase(host: &mut dyn HostApi, percent: u8, key: &'static str) {
    host.push_info(t(key));
    host.notify_plugin(None, PluginNotification::Progress { percent });
}

/// Drain the host queue and report whether the user aborted the command.
///
/// In-process hosts run the command synchronously, so a cancel cannot arrive
/// mid-command; out-of-process hosts deliver it between phases.
pub fn abort_requested(host: &mut dyn HostApi) -> bool {
    let mut aborted = false;
    while let Some((_, notification)) = host.try_recv_notification() {
        if is_abort(&notification) {
            aborted = true;
        }
    }
    aborted
}

/// Whether a host notification means "cancel the running command".
pub fn is_abort(notification: &HostNotification) -> bool {
    matches!(notification, HostNotification::Cancel)
}

/// The abort message (kept as one catalog key so command and panel agree).
pub fn aborted_message() -> &'static str {
    t("progress.aborted")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_cancel_notification_aborts() {
        assert!(is_abort(&HostNotification::Cancel));
        assert!(!is_abort(&HostNotification::DocumentChanged { version: 3 }));
        assert!(!is_abort(&HostNotification::SelectionChanged {
            handles: Vec::new()
        }));
    }

    #[test]
    fn every_phase_has_catalog_text() {
        for key in [
            "progress.calculation",
            "progress.not_relevant",
            "progress.network",
            "progress.done",
            "progress.aborted",
        ] {
            assert_ne!(t(key), key, "missing catalog key {key}");
        }
    }
}
