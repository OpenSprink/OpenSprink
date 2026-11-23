//! Nesting-safe undo groups.
//!
//! The host has one undo group at a time: an inner `end_undo_group` closes the outer group.
//! Every plugin group goes through here, so only the outermost begin/end reach the host and a
//! whole command (check, calculation) can be one undo step around helpers that group their
//! own edits. Outside any group the host records every single edit as its own history step,
//! which on a large plan costs ~170 ms per edit.

use std::cell::Cell;

use ocs_plugin_api::host::HostApi;

thread_local! {
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// Open a group (only the outermost reaches the host).
pub fn begin(host: &mut dyn HostApi, label: &str) {
    let depth = DEPTH.with(|depth| {
        let value = depth.get();
        depth.set(value + 1);
        value
    });
    if depth == 0 {
        host.begin_undo_group(label);
    }
}

/// Close a group (only the outermost reaches the host).
pub fn end(host: &mut dyn HostApi) {
    let depth = DEPTH.with(|depth| {
        let value = depth.get().saturating_sub(1);
        depth.set(value);
        value
    });
    if depth == 0 {
        host.end_undo_group();
    }
}
