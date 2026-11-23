//! US customary display units at the UI boundary: dialogs show US values and
//! parse them back into SI (the model never sees feet, psi or gpm).

use std::collections::HashMap;

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogValue};
use spri_model::ProjectHeader;

use super::pipes::{pipe_dialog_in, pipe_params_from_values_in, PipeParams};
use super::symbols::{sprinkler_dialog_in, sprinkler_params_from_values_in, SprinklerParams};
use crate::setup::{design_basis_dialog, parse_submitted, PluginSettings, Units};

/// Label and default of the number control `id` in `dialog`.
fn number(dialog: &DialogDef, id: &str) -> (String, f64) {
    dialog
        .rows
        .iter()
        .flat_map(|row| row.controls.iter())
        .find_map(|control| match control {
            DialogControl::Number {
                id: found,
                label,
                default,
                ..
            } if found == id => Some((label.clone(), *default)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no number control {id}"))
}

fn values(pairs: &[(&str, f64)]) -> HashMap<String, DialogValue> {
    pairs
        .iter()
        .map(|(id, value)| (id.to_string(), DialogValue::Number(*value)))
        .collect()
}

#[test]
fn sprinkler_dialog_shows_us_values_and_writes_si() {
    let current = SprinklerParams::default();
    let dialog = sprinkler_dialog_in(Units::Us, &current);
    let (label, k) = number(&dialog, "k");
    assert!(label.contains("gpm·psi^-n"), "{label}");
    // K 80 l/min·bar^-0.5 is 5.549 gpm·psi^-0.5 (80 / 14.417).
    assert!((k - 5.549).abs() < 1e-3, "{k}");
    let (label, pmin) = number(&dialog, "pmin");
    assert!(label.contains("psi"), "{label}");
    assert!((pmin - 0.5 * 14.503_773_8).abs() < 1e-3);

    // A user typing 5.6 gpm/√psi, 20 psi, 10 ft arm-over, 1 in, 100 ft² writes SI.
    let typed = values(&[
        ("k", 5.6),
        ("pmin", 20.0),
        ("arm", 10.0),
        ("arm_dn", 1.0),
        ("area", 100.0),
    ]);
    let params = sprinkler_params_from_values_in(Units::Us, &typed, &current).expect("valid");
    assert!((params.k_factor_lpm_bar_n - 5.6 * 14.417).abs() < 0.01);
    assert!((params.min_pressure_bar - 20.0 * 0.068_947_57).abs() < 1e-6);
    assert!((params.arm_over_length_m - 3.048).abs() < 1e-9);
    assert_eq!(params.arm_over_dn_mm, 25);
    assert!((params.coverage_area_m2.unwrap_or(0.0) - 9.290_304).abs() < 1e-6);
}

#[test]
fn project_dialog_shows_us_values_and_writes_si() {
    let us = PluginSettings {
        units: Units::Us,
        ..PluginSettings::default()
    };
    let header = ProjectHeader {
        design_density_mm_min: 5.0,
        design_area_m2: 140.0,
        hose_allowance_l_min: 946.352_946,
        hazard_class: "OH2".to_string(),
        pipe_standard: "DIN 2448".to_string(),
        design_duration_min: 60.0,
        ..ProjectHeader::with_water_defaults()
    };
    let dialog = design_basis_dialog(&header, &us);
    let (label, density) = number(&dialog, "design_density_mm_min");
    assert!(label.contains("gpm/ft²"), "{label}");
    assert!((density - 5.0 / 40.7458).abs() < 1e-3, "{density}");
    let (_, area) = number(&dialog, "design_area_m2");
    assert!((area - 140.0 / 0.092_903_04).abs() < 1e-6);
    let (_, hose) = number(&dialog, "hose_allowance_l_min");
    assert!((hose - 250.0).abs() < 1e-6, "{hose}");

    // Submitting 0.2 gpm/ft², 1500 ft², 250 gpm stores SI values.
    let typed = values(&[
        ("design_density_mm_min", 0.2),
        ("design_area_m2", 1500.0),
        ("hose_allowance_l_min", 250.0),
    ]);
    let (stored, _) = parse_submitted(&typed, &header, &us).expect("valid US input");
    assert!((stored.design_density_mm_min - 0.2 * 40.7458).abs() < 1e-3);
    assert!((stored.design_area_m2 - 139.354_56).abs() < 1e-6);
    assert!((stored.hose_allowance_l_min - 946.352_946).abs() < 1e-6);
}

#[test]
fn pipe_dialog_shows_inches_and_writes_millimetres() {
    let params = PipeParams {
        dn_mm: 50,
        ..PipeParams::default()
    };
    // The diameter is a dropdown of the standard sizes, labelled in inches in US units.
    let dialog = pipe_dialog_in(Units::Us, &params);
    let (options, default_index) = dialog
        .rows
        .iter()
        .flat_map(|row| row.controls.iter())
        .find_map(|control| match control {
            DialogControl::Choice {
                id,
                options,
                default_index,
                ..
            } if id == "dn" => Some((options.clone(), *default_index)),
            _ => None,
        })
        .expect("a dn dropdown");
    assert_eq!(options[default_index], "2 in (DN 50)");
    assert!(options.contains(&"1 in (DN 25)".to_string()));
    let back = pipe_params_from_values_in(
        Units::Us,
        &HashMap::from([(
            "dn".to_string(),
            DialogValue::Choice {
                index: 4,
                text: "1-1/2 in (DN 40)".to_string(),
            },
        )]),
        &params,
    );
    assert_eq!(back.dn_mm, 40);
    // A typed number is still read in display units.
    let typed = pipe_params_from_values_in(Units::Us, &values(&[("dn", 2.0)]), &params);
    assert_eq!(typed.dn_mm, 51);
    let metric = pipe_params_from_values_in(Units::Metric, &values(&[("dn", 65.0)]), &params);
    assert_eq!(metric.dn_mm, 65);
}
