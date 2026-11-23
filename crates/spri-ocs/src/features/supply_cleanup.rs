//! `SPRI_SUPPLY_REMOVE` — delete supply symbols by number or duplicate.
//!
//! A supply copied from another drawing can end up on a layer the user cannot
//! select (or inside a block definition) while the plugin still sees it. The
//! command erases the drawing entity directly, so an unselectable duplicate no
//! longer has to be found with a pick:
//!
//! * `SPRI_SUPPLY_REMOVE <number>` — erase every supply whose stored number
//!   (`nr`, e.g. `E2`) matches;
//! * `SPRI_SUPPLY_REMOVE` / `SPRI_SUPPLY_REMOVE DUPLICATES` — keep one supply
//!   per connection point and erase the copies (the case the solver rejects:
//!   two supplies on one node).
//!
//! The command is one undo step and never touches pipes or other elements.

use std::collections::BTreeMap;

use ocs_plugin_api::host::HostApi;

use super::Feature;
use crate::draw::DrawError;
use crate::i18n::{t, tf};
use crate::persist::{self, EntityStamp};

/// Feature registration (command line; no ribbon tool of its own).
pub static FEATURE: Feature = Feature {
    name: "supply_cleanup",
    commands: &["SPRI_SUPPLY_REMOVE"],
    dispatch,
    tools: &[],
};

fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut parts = cmd.split_whitespace();
    if parts.next() != Some("SPRI_SUPPLY_REMOVE") {
        return false;
    }
    let argument = parts.next().unwrap_or("");
    match remove(host, argument) {
        Ok(removed) => {
            if removed.is_empty() {
                if argument.is_empty() || argument.eq_ignore_ascii_case("duplicates") {
                    host.push_info(t("sc.none_duplicates"));
                } else {
                    host.push_info(&tf("sc.none_number", &[("number", &argument)]));
                }
            } else {
                host.push_info(&tf(
                    "sc.removed",
                    &[("count", &removed.len()), ("supplies", &removed.join(", "))],
                ));
            }
        }
        Err(error) => host.push_error(&error.to_string()),
    }
    true
}

/// Remove matching supply symbols; returns their names (number or handle).
fn remove(host: &mut dyn HostApi, argument: &str) -> Result<Vec<String>, DrawError> {
    let duplicates = argument.is_empty() || argument.eq_ignore_ascii_case("duplicates");
    let mut supplies = Vec::new();
    for item in persist::find_stamped_entities(host)? {
        let EntityStamp::Supply(stamp) = &item.stamp else {
            continue;
        };
        let Some(ocs_plugin_api::host::EntityType::Insert(insert)) =
            host.document().get_entity(item.handle).cloned()
        else {
            continue;
        };
        supplies.push((item.handle, stamp.clone(), insert.insert_point));
    }
    supplies.sort_by_key(|(handle, _, _)| handle.value());
    let mut remove = Vec::new();
    if duplicates {
        let units = crate::drawing_units::units_per_metre(host);
        let mut seen: BTreeMap<(i64, i64, i64), ()> = BTreeMap::new();
        for (handle, stamp, point) in supplies {
            let key = (
                (point.x * units).round() as i64,
                (point.y * units).round() as i64,
                (point.z * units).round() as i64,
            );
            if seen.insert(key, ()).is_some() {
                remove.push((handle, supply_name(&stamp, handle.value())));
            }
        }
    } else {
        for (handle, stamp, _) in supplies {
            if stamp
                .extra
                .get("nr")
                .is_some_and(|number| number.trim().eq_ignore_ascii_case(argument.trim()))
            {
                remove.push((handle, supply_name(&stamp, handle.value())));
            }
        }
    }
    if remove.is_empty() {
        return Ok(Vec::new());
    }
    crate::undo::begin(host, t("ribbon.supply_remove"));
    let mut names = Vec::new();
    for (handle, name) in remove {
        if !host.remove_entity(handle) {
            crate::undo::end(host);
            return Err(DrawError::HostRefused {
                operation: "remove_entity",
            });
        }
        names.push(name);
    }
    crate::undo::end(host);
    Ok(names)
}

/// Stored supply number (`nr`) or its handle when unnumbered.
fn supply_name(stamp: &persist::SupplyStamp, handle: u64) -> String {
    stamp
        .extra
        .get("nr")
        .filter(|number| !number.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| format!("handle {handle}"))
}
