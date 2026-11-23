//! Typed readers for submitted dialog values (shared by every dialog).
//!
//! A missing id or a value of another kind reads as `None`, so callers keep
//! their current value (`number(values, "k").unwrap_or(current.k)`).

use std::collections::HashMap;

use ocs_plugin_api::dialog::DialogValue;

use crate::units::{Quantity, Units};

/// A `Number` control's value.
pub(crate) fn number(values: &HashMap<String, DialogValue>, id: &str) -> Option<f64> {
    match values.get(id) {
        Some(DialogValue::Number(value)) => Some(*value),
        _ => None,
    }
}

/// A `Number` control's value typed in `units`, converted to SI.
pub(crate) fn number_si(
    values: &HashMap<String, DialogValue>,
    id: &str,
    units: Units,
    quantity: Quantity,
) -> Option<f64> {
    number(values, id).map(|value| units.from_display(quantity, value))
}

/// A `Checkbox` control's value.
pub(crate) fn flag(values: &HashMap<String, DialogValue>, id: &str) -> Option<bool> {
    match values.get(id) {
        Some(DialogValue::Bool(value)) => Some(*value),
        _ => None,
    }
}

/// A `Choice` control's selected index.
pub(crate) fn choice_index(values: &HashMap<String, DialogValue>, id: &str) -> Option<usize> {
    match values.get(id) {
        Some(DialogValue::Choice { index, .. }) => Some(*index),
        _ => None,
    }
}

/// A `Text` control's value.
pub(crate) fn text(values: &HashMap<String, DialogValue>, id: &str) -> Option<String> {
    match values.get(id) {
        Some(DialogValue::Text(value)) => Some(value.clone()),
        _ => None,
    }
}

/// Nominal pipe sizes offered in every pipe-diameter dropdown (DN, mm).
pub(crate) const DN_SIZES: [i32; 19] = [
    15, 20, 25, 32, 40, 50, 65, 80, 100, 125, 150, 200, 250, 300, 350, 400, 450, 500, 600,
];

/// NFPA nominal size in inches for a DN (the US-units label).
fn nominal_inches(dn: i32) -> Option<&'static str> {
    Some(match dn {
        15 => "1/2",
        20 => "3/4",
        25 => "1",
        32 => "1-1/4",
        40 => "1-1/2",
        50 => "2",
        65 => "2-1/2",
        80 => "3",
        100 => "4",
        125 => "5",
        150 => "6",
        200 => "8",
        250 => "10",
        300 => "12",
        350 => "14",
        400 => "16",
        450 => "18",
        500 => "20",
        600 => "24",
        _ => return None,
    })
}

/// Dropdown label of one size: `DN 25`, or `1 in (DN 25)` in US units.
fn dn_label(units: Units, dn: i32) -> String {
    match (units, nominal_inches(dn)) {
        (Units::Us, Some(inches)) => format!("{inches} in (DN {dn})"),
        _ => format!("DN {dn}"),
    }
}

/// A pipe-diameter dropdown with the standard sizes pre-populated; a current size outside
/// the list is kept as an extra entry.
pub(crate) fn dn_choice(
    id: &str,
    label: String,
    units: Units,
    current_dn: i32,
) -> ocs_plugin_api::dialog::DialogControl {
    let mut sizes: Vec<i32> = DN_SIZES.to_vec();
    if current_dn > 0 && !sizes.contains(&current_dn) {
        sizes.push(current_dn);
        sizes.sort_unstable();
    }
    let default_index = sizes.iter().position(|dn| *dn == current_dn).unwrap_or(0);
    ocs_plugin_api::dialog::DialogControl::Choice {
        id: id.to_string(),
        label,
        options: sizes.iter().map(|dn| dn_label(units, *dn)).collect(),
        default_index,
    }
}

/// The DN chosen in a [`dn_choice`] dropdown (read from its label), or a number typed in
/// `units` (older callers and tests send a `Number`).
pub(crate) fn dn_value(
    values: &HashMap<String, DialogValue>,
    id: &str,
    units: Units,
) -> Option<i32> {
    match values.get(id) {
        Some(DialogValue::Choice { text, index }) => text
            .rsplit("DN ")
            .next()
            .and_then(|rest| rest.trim_end_matches(')').trim().parse::<i32>().ok())
            .or_else(|| DN_SIZES.get(*index).copied()),
        Some(DialogValue::Number(value)) => {
            Some(units.from_display(Quantity::Diameter, *value).round() as i32)
        }
        _ => None,
    }
}
