//! `SPRI_EXPORT_WINSPRINK [file]` — write the gathered network as a WinSprink `.SPR` project file.
//!
//! The plugin front end of [`spri_io::export::spr`]: the one drawing → model path
//! ([`crate::calc::gather`]), then the element/segment mapping and the export
//! template. Without a file name the export goes next to the drawing as `<drawing>.SPR`. No
//! drawing data changes.

use std::path::PathBuf;

use ocs_plugin_api::host::HostApi;

use crate::features::spricalc_export::first_argument;
use crate::features::Feature;
use crate::i18n::{t, tf};

/// Feature registration; reached through the Project group's Import/Export.
pub static FEATURE: Feature = Feature {
    name: "winsprink_export",
    commands: &["SPRI_EXPORT_WINSPRINK"],
    dispatch,
    tools: &[],
};

/// `SPRI_EXPORT_WINSPRINK [file]`.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let Some(rest) = cmd.strip_prefix("SPRI_EXPORT_WINSPRINK") else {
        return false;
    };
    if rest
        .chars()
        .next()
        .is_some_and(|character| !character.is_whitespace())
    {
        return false;
    }
    let target = first_argument(rest).map(PathBuf::from);
    if let Err(error) = export(host, target) {
        host.push_error(&tf("winsprink.failed", &[("error", &error)]));
    }
    true
}

fn export(host: &mut dyn HostApi, target: Option<PathBuf>) -> Result<(), String> {
    let drawing = host.document_path(host.tab_id());
    let path = match target {
        Some(path) => path,
        None => drawing
            .as_ref()
            .ok_or_else(|| t("winsprink.no_path").to_string())?
            .with_extension("SPR"),
    };
    let title = drawing
        .as_ref()
        .and_then(|path| path.file_stem())
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let gathered = crate::calc::gather(host).map_err(|error| error.to_string())?;
    let project = &gathered.project;
    // Every design area becomes a Wirkfläche in the project file: its own number when
    // that is a plain positive number (and unused), else its position. The
    // one the last calculation used is the calculated one.
    let mut numbers: Vec<u32> = Vec::new();
    for (index, area) in project.design_areas.iter().enumerate() {
        let own = area.number.trim().parse::<u32>().ok().filter(|n| *n > 0);
        let number = match own {
            Some(n) if !numbers.contains(&n) => n,
            _ => (index as u32 + 1..)
                .find(|n| !numbers.contains(n))
                .unwrap_or(1),
        };
        numbers.push(number);
    }
    let mut areas: std::collections::BTreeMap<spri_model::EmitterId, u32> = Default::default();
    for (area, number) in project.design_areas.iter().zip(&numbers) {
        for member in &area.members {
            // A sprinkler is in at most one Wirkfläche: the first area wins.
            areas.entry(*member).or_insert(*number);
        }
    }
    let active_area = crate::calc::design::active_area(project, None)
        .filter(|area| !area.members.is_empty())
        .or_else(|| {
            project
                .design_areas
                .iter()
                .find(|area| !area.members.is_empty())
        });
    let active = active_area
        .and_then(|active| project.design_areas.iter().position(|a| a.id == active.id))
        .map_or(1, |index| numbers[index]);

    // Automatic tees follow the flow direction (the calculation re-places
    // them after solving). Without the solved directions the export kept the
    // pre-solve placement (13 DN150 / 21 DN100 tees too few on one area,
    // 0.125 bar). Use the stored results when they belong to
    // the exported area and are current.
    let mut network = project.network.clone();
    if let Some(stored) = crate::persist::load_project(host).ok().flatten() {
        let current = stored
            .legacy
            .get(crate::calc::STALE_KEY)
            .and_then(serde_json::Value::as_bool)
            != Some(true);
        let same_area = crate::features::dry::design_area_of_results(&stored)
            .zip(active_area)
            .is_some_and(|(solved, exported)| solved.id == exported.id);
        if let (Some(results), true, true) = (stored.results.as_ref(), current, same_area) {
            let flows: std::collections::BTreeMap<_, _> = results
                .pipe
                .iter()
                .map(|(id, result)| (*id, result.flow.m3_s()))
                .collect();
            let options = spri_geom::FittingOptions {
                convention: spri_geom::FittingConvention::for_standard(
                    crate::setup::command::settings_of(project).standard.label(),
                ),
                ..spri_geom::FittingOptions::default()
            };
            spri_geom::fittings::apply_to_network_with_flow_directions(
                &mut network,
                options,
                &flows,
            );
        } else {
            host.push_info(t("winsprink.tees_unsolved"));
        }
    }

    // The drawing's Arbeitsweise decides the exported mode: a project set to
    // "Druck am Einspeisepunkt" exports that mode and its supply pressure, the
    // two-pass worst-sprinkler mode (the default) exports the required-supply
    // mode.
    let calculation = match crate::setup::command::settings_of(project).calculation_mode {
        crate::setup::dialog::CalculationMode::Prescribed => {
            let pressure = project
                .network
                .supplies
                .values()
                .find_map(|supply| match supply.kind {
                    spri_model::SupplyKind::FixedPressure(pressure) => Some(pressure.bar()),
                    _ => None,
                })
                .unwrap_or(0.0);
            spri_io::export::SprCalculation::GivenSupply {
                pressure_bar: pressure,
            }
        }
        crate::setup::dialog::CalculationMode::WorstSprinkler => {
            spri_io::export::SprCalculation::RequiredSupply
        }
    };
    let exported = spri_io::export::network_to_spr_with_areas_and_calculation(
        &network,
        &title,
        &areas,
        active,
        calculation,
    )
    .map_err(|error| error.to_string())?;
    for (area, number) in project.design_areas.iter().zip(&numbers) {
        let name = if area.label.trim().is_empty() {
            area.number.clone()
        } else {
            area.label.clone()
        };
        host.push_info(&tf(
            if *number == active {
                "winsprink.design_area_active"
            } else {
                "winsprink.design_area"
            },
            &[
                ("name", &name),
                ("number", &number),
                ("count", &area.members.len()),
            ],
        ));
    }
    spri_io::spr::write(&path, &exported.file).map_err(|error| error.to_string())?;
    host.push_info(&tf(
        "winsprink.exported",
        &[("path", &path.display().to_string())],
    ));
    for note in &exported.notes {
        host.push_info(&tf("winsprink.note", &[("note", note)]));
    }
    Ok(())
}
