//! Calculation and results: `SPRI_CHECK`, `SPRI_CALC`, results panel and labels.
//!

#![forbid(unsafe_code)]

pub(crate) mod chart;
pub(crate) mod design;
mod emitters;
pub(crate) mod export;
pub mod export_formats;
pub(crate) mod labels;
mod pdf_chart;
mod report;
pub(crate) mod report_doc;
pub(crate) mod report_pages;
pub mod report_pdf;
pub mod results_window;

pub(crate) use export::supply_figures;
pub use export::ReportMeta;
pub(crate) use labels::critical_sprinkler;
pub use labels::{colour_mode, ColourMode};

/// Whether result labels are switched on.
pub fn labels_enabled() -> bool {
    labels::enabled()
}
#[cfg(test)]
mod gather_order_tests;
#[cfg(test)]
mod tests;

use crate::i18n::{t, tf};
use crate::units::Quantity;
use std::collections::{BTreeMap, BTreeSet};

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{CommandStep, EntityType, HostApi, InteractiveCommand};
use ocs_plugin_api::ribbon::{IconKind, ModuleEvent, RibbonGroup, RibbonItem, ToolDef};
use spri_calc::{CalcError as SolverError, CalcOptions, CalcScenario};
use spri_geom::{
    build_network, EntityMap, PipeSegment, SprinklerData, Symbol, SymbolData, SymbolKind,
    TopoError, TopoIssue, TopologyOptions, TopologyResult,
};
use spri_hydraulics::CompatProfile;
use spri_model::{
    DesignAreaId, EmitterId, EmitterKind, KFactor, Length, PipeRole, Pressure, Project, Severity,
    SupplyKind, ValveKind, Warning,
};

use crate::persist::{self, EntityStamp, PersistError};

/// Results/label layer (`Ergebnisdarstellung`), created by `SPRI_SETUP`.
pub(crate) const RESULT_LAYER: &str = "SPRI-RESULT";
/// Label text height in metres; the drawing unit is metre.
pub(crate) const LABEL_HEIGHT_M: f64 = 0.2;
/// Worst-sprinkler post-solve tolerance in l/min.
const WORST_SPRINKLER_TOL_L_MIN: f64 = 0.1;

/// Project-record key: the stored results no longer match the drawing.
///
pub(crate) const STALE_KEY: &str = "calc.results_stale";
/// Project-record key: model id → geometry fingerprint of the network the
/// results were calculated for.
const STAMPED_KEY: &str = "calc.stamped_ids";

/// Errors of the calculation module.
#[derive(Debug, thiserror::Error)]
pub enum CalcError {
    /// Persistence (XDATA/NOD) failed.
    #[error("persistence: {0}")]
    Persist(#[from] PersistError),
    /// The topology builder rejected the input outright.
    #[error("topology: {0}")]
    Topology(#[from] TopoError),
    /// The hydraulic solver failed.
    #[error("{}", crate::i18n::tf("calc.solver", &[("v0", &.0)]))]
    Solver(#[from] SolverError),
    /// The chosen design area has no sprinkler that exists in the network.
    #[error("{}", crate::i18n::tf("calc.the_design_area_has_no", &[]))]
    NoSprinklers,
    /// The solve did not converge; no partial results are written.
    #[error("{}", crate::i18n::tf("calc.the_solver_did_not_converge", &[]))]
    NotConverged,
}

/// Ribbon group of this module (appended after project and draw).
pub fn ribbon_group() -> Option<RibbonGroup> {
    Some(RibbonGroup {
        title: t("ribbon.group.calculate"),
        tools: vec![
            // The one big, filled button of the group ("needs to be bigger
            // and more prominent"); Check is a small tool beside it.
            RibbonItem::LargeTool(ToolDef {
                id: "SPRI_CALC",
                label: t("ribbon.calc"),
                icon: IconKind::Svg(include_bytes!("../../icons/calc_run.svg")),
                event: ModuleEvent::Command("SPRI_CALC".to_string()),
            }),
            RibbonItem::LabeledTool(ToolDef {
                id: "SPRI_CHECK",
                label: t("ribbon.check"),
                icon: IconKind::Svg(include_bytes!("../../icons/check.svg")),
                event: ModuleEvent::Command("SPRI_CHECK".to_string()),
            }),
            RibbonItem::LabeledTool(ToolDef {
                id: "SPRI_RESULTS",
                label: t("ribbon.results"),
                icon: IconKind::Svg(include_bytes!("../../icons/results.svg")),
                event: ModuleEvent::Command("SPRI_RESULTS".to_string()),
            }),
            RibbonItem::LabeledTool(ToolDef {
                id: "SPRI_CLEAR_RESULTS",
                label: t("ribbon.clear_results"),
                icon: IconKind::Svg(include_bytes!("../../icons/clear_results.svg")),
                event: ModuleEvent::Command("SPRI_CLEAR_RESULTS".to_string()),
            }),
            RibbonItem::LabeledTool(ToolDef {
                id: "SPRI_REPORT",
                label: t("ribbon.report"),
                icon: IconKind::Svg(include_bytes!("../../icons/report.svg")),
                // One export path: the report button opens
                // the export dialog (PDF, XLSX, CSV, HTML).
                event: ModuleEvent::Command("SPRI_RESULTS_EXPORT".to_string()),
            }),
            RibbonItem::LabeledTool(ToolDef {
                id: "SPRI_COLOR",
                label: t("ribbon.color"),
                icon: IconKind::Svg(include_bytes!("../../icons/colours.svg")),
                event: ModuleEvent::Command("SPRI_COLOR".to_string()),
            }),
        ],
    })
}

/// Handles this module's commands; returns `false` if `cmd` isn't one of them.
pub fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let decoded = crate::command_line::decode(cmd);
    let cmd = decoded.as_str();
    let mut parts = cmd.split_whitespace();
    match parts.next() {
        Some("SPRI_CHECK") => {
            run_check(host);
            true
        }
        Some("SPRI_CALC") => {
            run_calc(host);
            true
        }
        Some("SPRI_CALC_APPLY") => {
            let index = parts.next().and_then(|token| token.parse::<usize>().ok());
            run_calc_with_area(host, index);
            true
        }
        Some("SPRI_RESULTS") => {
            run_results(host);
            true
        }
        Some("SPRI_RESULTS_EXPORT") => {
            results_window::start_export(host);
            true
        }
        Some("SPRI_RESULTS_EXPORT_RESULT") => {
            results_window::print_last_export(host);
            true
        }
        // Typed alias of the export dialog (one export path; the former
        // silent HTML writer is gone).
        Some("SPRI_REPORT") => {
            results_window::start_export(host);
            true
        }
        Some("SPRI_CLEAR_RESULTS") => {
            run_clear_results(host);
            true
        }
        Some("SPRI_LABELS") => {
            run_labels(host);
            refresh_panel_from_record(host);
            true
        }
        Some("SPRI_COLOR") => {
            run_colour(host, parts.next());
            refresh_panel_from_record(host);
            true
        }
        Some(_) | None => false,
    }
}

/// The result of gathering drawing entities and building the topology.
pub(crate) struct Gathered {
    /// Project header/settings/design areas plus the freshly built network.
    pub(crate) project: Project,
    /// Model-id ↔ entity-handle maps.
    pub(crate) entity_map: EntityMap,
    /// Topology warnings/errors.
    pub(crate) issues: Vec<TopoIssue>,
    /// Emitters whose Properties/dialog switch says "Active = no"
    /// (`stamp.active = Some(false)`). They stay in the drawing model but are
    /// excluded from the calculation.
    pub(crate) inactive_emitters: std::collections::BTreeSet<spri_model::EmitterId>,
}

/// Connect every same-height crossing the topology finds and report it.
///
/// Returns `true` when the drawing changed (the caller must gather again). One
/// info line per crossing makes the automatic edit visible; different heights
/// are not crossings in the topology builder and stay untouched.
fn connect_crossings_if_any(host: &mut dyn HostApi) -> bool {
    // Zero-length pipes and pipe ends a hair off another pipe first: they cut
    // the network without anything visible on screen.
    let repaired = match crate::features::pipe_repair::auto_repair(host) {
        Ok(repairs) => {
            for repair in &repairs {
                host.push_info(&repair.info_line());
            }
            !repairs.is_empty()
        }
        Err(error) => {
            host.push_error(&error.to_string());
            false
        }
    };
    repaired
        | match crate::features::connect_crossings::auto_connect(host) {
            Ok(crossings) => {
                let changed = !crossings.is_empty();
                for crossing in &crossings {
                    host.push_info(&crossing.info_line());
                }
                changed
            }
            Err(error) => {
                host.push_error(&error.to_string());
                false
            }
        }
}

/// `SPRI_CHECK`: gather, build the topology and print every finding.
fn run_check(host: &mut dyn HostApi) {
    let mut gathered = match gather(host) {
        Ok(gathered) => gathered,
        Err(error) => {
            print_calc_error(host, &error, "SPRI_CHECK");
            return;
        }
    };
    if connect_crossings_if_any(host) {
        gathered = match gather(host) {
            Ok(gathered) => gathered,
            Err(error) => {
                print_calc_error(host, &error, "SPRI_CHECK");
                return;
            }
        };
    }

    // One digest for the command line and the dock panel.
    let digest = crate::features::check_digest::build(&gathered);
    crate::features::check_digest::print(host, &digest);
    let error_count = digest.errors.len();

    // Highlight what blocks the calculation only. Selecting the entities of every warning too
    // selected each flat pipe ("pipe elevation assumed 0"), so the highlight looked like a
    // network broken at every riser.
    let mut handles: Vec<u64> = gathered
        .issues
        .iter()
        .filter(|issue| issue.severity == spri_model::Severity::Error)
        .flat_map(|issue| issue.entities.iter().copied())
        .collect();
    handles.sort_unstable();
    handles.dedup();
    select_entities(host, &handles);

    let mut lines: Vec<String> = gathered
        .issues
        .iter()
        .filter(|issue| issue.severity == Severity::Error)
        .map(format_issue)
        .collect();
    lines.extend(
        gathered
            .project
            .network
            .validate()
            .iter()
            .filter(|issue| issue.severity == Severity::Error)
            .map(|issue| issue.message.clone()),
    );
    // The counts the gather step applied (project conventions).
    let fittings = spri_geom::applied_summary_with_options(
        &gathered.project.network,
        fitting_options(&gathered.project),
    );
    host.push_info(&tf(
        "calc.automatic_fittings",
        &[
            ("elbows_90", &fittings.elbows_90),
            ("elbows_45", &fittings.elbows_45),
            ("tees", &fittings.tees),
            ("crosses", &fittings.crosses),
            ("reducers", &fittings.reducers_not_priced),
            ("skipped", &fittings.skipped_at_emitters),
        ],
    ));
    // Stored bores that differ from the table bore of the pipe's DN and
    // standard: an imported or entered value, or a left-over from a size
    // change (two such cases cost up to 2.8 bar, Nov 2026). Listed so a wrong
    // one is seen before it enters a calculation.
    let deviations = stored_bore_deviations(&gathered.project);
    if !deviations.is_empty() {
        host.push_info(&tf("calc.stored_bores", &[("count", &deviations.len())]));
        for line in deviations.iter().take(15) {
            host.push_info(&format!("  {line}"));
        }
        if deviations.len() > 15 {
            host.push_info(&tf(
                "calc.stored_bores_more",
                &[("count", &(deviations.len() - 15))],
            ));
        }
    }
    if let Err(error) = persist::write_fitting_rows(host, &gathered.project) {
        host.push_error(&tf(
            "calc.cannot_write_the_fitting_rows",
            &[("error", &error)],
        ));
    }
    // Refresh the fitting 3-D bodies after a topology check.
    if let Err(error) = crate::features::fittings3d::regenerate(host, &gathered.project) {
        host.push_info(&tf(
            "fittings3d.redraw_failed",
            &[("error", &error.to_string())],
        ));
    }
    crate::panel::set_check_status(crate::panel::CheckStatus {
        errors: error_count,
        warnings: digest.warnings.len(),
        lines,
    });
    crate::panel::refresh(host, Some(&gathered.project));

    if error_count == 0 {
        host.push_info(&tf(
            "calc.ok_node_s_pipe_s",
            &[
                ("count", &gathered.project.network.nodes.len()),
                ("count2", &gathered.project.network.pipes.len()),
                ("count3", &gathered.project.network.emitters.len()),
                ("count4", &(digest.errors.len() + digest.warnings.len())),
            ],
        ));
    } else {
        host.push_error(&tf(
            "calc.error_s_found_fix_them",
            &[("error_count", &error_count)],
        ));
    }
}

/// Drain the host notification queue.
///
/// Change notifications are not used to detect stale results: the plugin's
/// own writes (labels, stamps, the project record during `SPRI_CALC`) raise
/// them too, and out of process they arrive after the command returned, so a
/// flag set here would wipe fresh results. [`cleanup_after_drawing_change`]
/// compares geometry fingerprints instead.
pub(crate) fn poll_notifications(host: &mut dyn HostApi) {
    while host.try_recv_notification().is_some() {}
}

/// Remove result/display graphics and mark stored results stale when the
/// network in the drawing no longer matches the one that was calculated:
/// a model element erased, added or moved.
pub(crate) fn cleanup_after_drawing_change(host: &mut dyn HostApi) {
    let Some(mut project) = persist::load_project(host).ok().flatten() else {
        return;
    };
    if project.results.is_none()
        || project
            .legacy
            .get(STALE_KEY)
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    {
        return;
    }
    let Some(current) = network_fingerprint(host) else {
        return;
    };
    let changed = match project.legacy.get(STAMPED_KEY).and_then(|v| v.as_object()) {
        Some(stored) => {
            stored.len() != current.len()
                || stored
                    .iter()
                    .any(|(id, print)| current.get(id).map(String::as_str) != print.as_str())
        }
        // Results stored before fingerprints existed: only an element unknown
        // to the stored network can be detected.
        None => current.keys().any(|id| !network_contains(&project, id)),
    };
    if !changed {
        return;
    }
    // The fitting bodies follow the geometry and go; the result labels and
    // colours stay as the last calculation's values while editing (velocities
    // and sprinkler flows guide the change) until the next
    // SPRI_CALC or SPRI_CLEAR_RESULTS. Removing ~40k labels on the first edit
    // also made that edit very slow.
    let _ = crate::features::fittings3d::remove(host);
    // Erased elements must not leave their labels behind.
    // Ids in the drawing at calculation time that are missing now (model-only
    // pipes such as arm-overs never were drawing entities).
    let gone: std::collections::BTreeSet<String> = project
        .legacy
        .get(STAMPED_KEY)
        .and_then(|v| v.as_object())
        .map(|stored| {
            stored
                .keys()
                .filter(|id| !current.contains_key(*id))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let _ = labels::remove_orphans(host, &gone);
    mark_results_stale(host, &mut project);
}

/// Flag the stored results as out of date (kept for reference while editing).
fn mark_results_stale(host: &mut dyn HostApi, project: &mut Project) {
    project
        .legacy
        .insert(STALE_KEY.to_string(), serde_json::Value::Bool(true));
    let _ = persist::save_project(host, project);
    host.push_info(t("calc.results_out_of_date"));
}

/// After an edit through the plugin: keep the results (labels, record rows)
/// and mark them out of date. A no-op without results or when already stale.
pub(crate) fn mark_results_stale_after_edit(host: &mut dyn HostApi) {
    let Some(mut project) = persist::load_project(host).ok().flatten() else {
        return;
    };
    let stale = project
        .legacy
        .get(STALE_KEY)
        .and_then(serde_json::Value::as_bool)
        == Some(true);
    if project.results.is_some() && !stale {
        mark_results_stale(host, &mut project);
    }
}

/// `SPRI_CLEAR_RESULTS`: remove the stored results, their record rows and the
/// result display (labels, colours, arrows) in one undo step.
fn run_clear_results(host: &mut dyn HostApi) {
    let had_results = persist::load_project(host)
        .ok()
        .flatten()
        .is_some_and(|project| project.results.is_some());
    crate::undo::begin(host, t("calc.clear_results"));
    clear_results(host);
    crate::undo::end(host);
    host.push_info(if had_results {
        t("calc.results_cleared")
    } else {
        t("calc.no_results_to_clear")
    });
}

fn network_contains(project: &Project, id: &str) -> bool {
    let network = &project.network;
    network.pipes.keys().any(|k| k.to_string() == id)
        || network.emitters.keys().any(|k| k.to_string() == id)
        || network.valves.keys().any(|k| k.to_string() == id)
        || network.pumps.keys().any(|k| k.to_string() == id)
        || network.supplies.keys().any(|k| k.to_string() == id)
}

/// Model id → rounded geometry (1 mm) of every stamped network element in the
/// drawing: pipe end points, symbol insertion points.
fn network_fingerprint(host: &mut dyn HostApi) -> Option<BTreeMap<String, String>> {
    let found = persist::find_stamped_entities(host).ok()?;
    let point = |p: [f64; 3]| format!("{:.3},{:.3},{:.3}", p[0], p[1], p[2]);
    let mut prints = BTreeMap::new();
    for item in &found {
        let id = match &item.stamp {
            EntityStamp::Pipe(stamp) => stamp.id.to_string(),
            EntityStamp::Emitter(stamp) => stamp.id.to_string(),
            EntityStamp::Valve(stamp) => stamp.id.to_string(),
            EntityStamp::Pump(stamp) => stamp.id.to_string(),
            EntityStamp::Supply(stamp) => stamp.id.to_string(),
            EntityStamp::Area(_) | EntityStamp::Result(_) => continue,
        };
        let print = match host.document().get_entity(item.handle) {
            Some(EntityType::Line(line)) => {
                format!("{}|{}", point(vector(line.start)), point(vector(line.end)))
            }
            Some(EntityType::Insert(insert)) => point(vector(insert.insert_point)),
            _ => String::new(),
        };
        // A pipe drawn as several segments shares one id.
        let entry: &mut String = prints.entry(id).or_default();
        if !entry.is_empty() {
            entry.push(';');
        }
        entry.push_str(&print);
    }
    Some(prints)
}

/// Remember the network geometry at calculation time, so a later erase, add
/// or move is detected even though the stored network still has the element.
fn record_stamped_ids(host: &mut dyn HostApi, project: &mut Project) {
    let Some(prints) = network_fingerprint(host) else {
        return;
    };
    project.legacy.insert(
        STAMPED_KEY.to_string(),
        serde_json::Value::Object(
            prints
                .into_iter()
                .map(|(id, print)| (id, serde_json::Value::String(print)))
                .collect(),
        ),
    );
}

/// Report a solver failure.
///
/// A pipe series with no catalog row for its DN is one clear localized message
/// per affected series/DN, naming every pipe of that group; every
/// other failure keeps the generic `SPRI_CALC:` wrapper.
fn print_solver_error(host: &mut dyn HostApi, error: &SolverError, prefix: &str) {
    if let SolverError::InnerDiameterMissing { problems } = error {
        for problem in problems {
            host.push_error(&format!(
                "{prefix}: {}",
                tf(
                    "calc.pipe_series_missing_row",
                    &[
                        ("series", &problem.series),
                        ("dn", &problem.dn),
                        ("pipes", &problem.pipes.join(", ")),
                        ("suggestion", &problem.suggestion),
                    ],
                )
            ));
        }
        return;
    }
    if let SolverError::SupplyNotSet { count } = error {
        if *count == 1 {
            host.push_error(t("calc.supply_not_set"));
        } else {
            host.push_error(&tf("calc.supply_not_set_count", &[("count", count)]));
        }
        return;
    }
    host.push_error(&format!("{prefix}: {error}"));
}

/// Report a gather/solve failure; the series/DN message is localized by
/// [`print_solver_error`], everything else keeps the command prefix.
fn print_calc_error(host: &mut dyn HostApi, error: &CalcError, prefix: &str) {
    match error {
        CalcError::Solver(solver) => print_solver_error(host, solver, prefix),
        other => host.push_error(&format!("{prefix}: {other}")),
    }
}

/// Water supplies the run has no value for: not entered (an import may store none) or a
/// fixed 0 bar without a pump. Such a run calculates what the source must deliver instead of
/// refusing: "run a calculation for the explicit purpose of determining the
/// required supply" — to choose the pump).
fn supplies_without_value(project: &Project) -> Vec<&spri_model::Supply> {
    project
        .network
        .supplies
        .values()
        .filter(|supply| {
            let zero = matches!(supply.kind, SupplyKind::FixedPressure(pressure) if pressure.bar() <= 0.0)
                && project.network.pumps.is_empty();
            !supply.defined || zero
        })
        .collect()
}

/// A copy of `project` whose supplies without a value count as entered (0 bar); the
/// required-supply search then sets their pressure itself.
fn with_supplies_defined(project: &Project) -> Project {
    let mut prepared = project.clone();
    for supply in prepared.network.supplies.values_mut() {
        if !supply.defined {
            supply.defined = true;
            supply.kind = SupplyKind::FixedPressure(spri_model::Pressure::from_bar(0.0));
        }
    }
    prepared
}

/// Drop stamped entities that live only inside a block definition.
///
/// CAD selections, erase and the properties window only see model/paper space.
/// A copied block can bring stamped supplies/elements into the drawing that the
/// user can never select; the calculation must not treat that block geometry as
/// a real network. Paper space is kept because reports may carry labels there.
fn filter_drawable_entities(
    host: &mut dyn HostApi,
    found: Vec<persist::StampedEntity>,
) -> Vec<persist::StampedEntity> {
    let owners: BTreeMap<u64, String> = host
        .document()
        .block_records
        .iter()
        .map(|record| (record.handle.value(), record.name.clone()))
        .collect();
    let mut kept = Vec::with_capacity(found.len());
    for item in found {
        let Some(entity) = host.document().get_entity(item.handle) else {
            host.push_info(&tf(
                "calc.stamped_entity_without_drawing",
                &[
                    ("kind", &stamp_kind_label(&item.stamp)),
                    ("handle", &format!("{}", item.handle)),
                ],
            ));
            continue;
        };
        let owner = entity.common().owner_handle.value();
        match owners.get(&owner) {
            Some(name) if name.starts_with("*Model_Space") || name.starts_with("*Paper_Space") => {
                kept.push(item);
            }
            Some(name) => {
                host.push_info(&tf(
                    "calc.ignoring_stamped_entity_in_block",
                    &[
                        ("kind", &stamp_kind_label(&item.stamp)),
                        ("handle", &format!("{}", item.handle)),
                        ("block", name),
                    ],
                ));
            }
            // An unresolved owner is kept: a host that does not expose block
            // records must not lose every element.
            None => kept.push(item),
        }
    }
    kept
}

/// Human label of a stamp kind, for messages.
fn stamp_kind_label(stamp: &EntityStamp) -> String {
    match stamp {
        EntityStamp::Pipe(_) => t("dedit.pipe").to_string(),
        EntityStamp::Emitter(_) => t("ribbon.sprinkler").to_string(),
        EntityStamp::Valve(_) => t("dedit.valve").to_string(),
        EntityStamp::Supply(_) => t("dedit.supply").to_string(),
        EntityStamp::Pump(_) => t("dedit.pump").to_string(),
        EntityStamp::Area(_) => t("ribbon.designarea").to_string(),
        EntityStamp::Result(_) => t("ribbon.labels").to_string(),
    }
}

/// Warn about a supply on a layer the user cannot select or edit.
fn report_unselectable_supplies(host: &mut dyn HostApi, found: &[persist::StampedEntity]) {
    for item in found {
        let EntityStamp::Supply(stamp) = &item.stamp else {
            continue;
        };
        let Some(entity) = host.document().get_entity(item.handle) else {
            continue;
        };
        let layer_name = entity.common().layer.clone();
        let Some(layer) = host.document().layers.get(&layer_name) else {
            continue;
        };
        let mut states = Vec::new();
        if layer.flags.locked {
            states.push(t("calc.layer_locked"));
        }
        if layer.flags.frozen {
            states.push(t("calc.layer_frozen"));
        }
        if layer.flags.off {
            states.push(t("calc.layer_off"));
        }
        if states.is_empty() {
            continue;
        }
        let number = stamp
            .extra
            .get("nr")
            .filter(|value| !value.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| format!("{}", item.handle));
        host.push_info(&tf(
            "calc.supply_on_unselectable_layer",
            &[
                ("number", &number),
                ("handle", &format!("{}", item.handle)),
                ("layer", &layer_name),
                ("state", &states.join(", ")),
            ],
        ));
    }
}

/// Name project-record elements whose drawing entity no longer exists.
fn report_stored_without_entity(
    host: &mut dyn HostApi,
    project: &Project,
    found: &[persist::StampedEntity],
) {
    let found_ids: BTreeSet<String> = found
        .iter()
        .filter_map(|item| item.stamp.id().map(|id| id.to_string()))
        .collect();
    // Elements deleted from the drawing stay in the project record until the next successful
    // calculation rewrites it. Listing each one made every check after an edit name "a new
    // pipe" (101 lines in one drawing whose calculation could not finish, Dec 2026): one
    // summary line with a few numbers instead.
    let mut missing: Vec<String> = Vec::new();
    let mut report = |kind: String, number: &str, id: String| {
        if found_ids.contains(&id) {
            return;
        }
        missing.push(if number.trim().is_empty() {
            kind
        } else {
            format!("{kind} {number}")
        });
    };
    for supply in project.network.supplies.values() {
        report(
            stamp_kind_label(&EntityStamp::Supply(persist::SupplyStamp {
                id: supply.id,
                kind: None,
                extra: BTreeMap::new(),
            })),
            &supply.number,
            supply.id.to_string(),
        );
    }
    for pipe in project.network.pipes.values() {
        report(
            stamp_kind_label(&EntityStamp::Pipe(persist::PipeStamp {
                id: pipe.id,
                role: None,
                nominal_dn_mm: None,
                series: None,
                geometry: None,
                run: None,
                extra: BTreeMap::new(),
            })),
            &pipe.number,
            pipe.id.to_string(),
        );
    }
    for emitter in project.network.emitters.values() {
        report(
            stamp_kind_label(&EntityStamp::Emitter(persist::EmitterStamp {
                id: emitter.id,
                k_factor_lpm_bar_n: None,
                min_pressure_bar: None,
                active: None,
                design_area_number: None,
                extra: BTreeMap::new(),
            })),
            &emitter.number,
            emitter.id.to_string(),
        );
    }
    for valve in project.network.valves.values() {
        report(
            stamp_kind_label(&EntityStamp::Valve(persist::ValveStamp {
                id: valve.id,
                kind: None,
                extra: BTreeMap::new(),
            })),
            &valve.number,
            valve.id.to_string(),
        );
    }
    for pump in project.network.pumps.values() {
        report(
            stamp_kind_label(&EntityStamp::Pump(persist::PumpStamp {
                id: pump.id,
                extra: BTreeMap::new(),
            })),
            &pump.number,
            pump.id.to_string(),
        );
    }
    if missing.is_empty() {
        return;
    }
    const SHOWN: usize = 5;
    let mut examples = missing
        .iter()
        .take(SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if missing.len() > SHOWN {
        examples.push_str(", …");
    }
    host.push_info(&tf(
        "calc.stored_elements_without_entity",
        &[
            ("count", &missing.len().to_string()),
            ("examples", &examples),
        ],
    ));
}

/// `SPRI_CALC`: gather → choose active sprinklers → solve → persist results → display.
fn run_calc(host: &mut dyn HostApi) {
    run_calc_with_area(host, None);
}

/// `SPRI_CALC_APPLY <index>`: continue a calculation after the design-area dialog.
fn run_calc_with_area(host: &mut dyn HostApi, area_index: Option<usize>) {
    let mut gathered = match crate::profile::timed("calc_gather", || gather(host)) {
        Ok(gathered) => gathered,
        Err(error) => {
            print_calc_error(host, &error, "SPRI_CALC");
            return;
        }
    };
    if crate::profile::timed("calc_crossings", || connect_crossings_if_any(host)) {
        gathered = match crate::profile::timed("calc_gather", || gather(host)) {
            Ok(gathered) => gathered,
            Err(error) => {
                print_calc_error(host, &error, "SPRI_CALC");
                return;
            }
        };
    }
    // The area this calculation uses: the project dialog's number, else the
    // area the last run stored, else the first area.
    let stored_choice = area_index.is_some();
    let area_index =
        area_index.or_else(|| crate::features::dry::area_for_calculation(&gathered.project));
    if !stored_choice && crate::features::dry::area_for_calculation_is_fallback(&gathered.project) {
        if let Some(area) = area_index
            .and_then(|index| crate::features::dry::design_area_at(&gathered.project, index))
        {
            let units = crate::units::current();
            host.push_info(&tf(
                "calc.design_area_fallback",
                &[
                    ("number", &area.number),
                    ("area", &units.format_value(Quantity::Area, area.area_m2, 0)),
                    ("unit", &units.unit(Quantity::Area).to_string()),
                ],
            ));
        }
    }
    // One digest for the command line and the dock panel: the
    // calculation refuses to solve on a hard error, with the same message intent.
    let digest = crate::profile::timed("calc_check_digest", || {
        crate::features::check_digest::build(&gathered)
    });
    crate::features::check_digest::print(host, &digest);
    crate::panel::set_check_status(digest.status());
    crate::profile::timed("calc_panel", || {
        crate::panel::refresh(host, Some(&gathered.project))
    });
    if !digest.errors.is_empty() {
        host.push_error(t("calc.topology_errors_no_results_written"));
        return;
    }
    // Darcy–Weisbach, the premix power law and the foam calculations have not
    // been verified against another program: calculate only after the user
    // accepted that in the project dialog, and say so every time.
    let header = crate::features::dry::run_header(&gathered.project);
    if header.uses_untested_methods() {
        if !header.untested_methods_accepted {
            host.push_error(t("calc.untested_methods_refused"));
            return;
        }
        host.push_info(t("calc.untested_methods_warning"));
    }
    // No supply value: calculate the required pressure and flow at the source.
    let required_mode = {
        let without = supplies_without_value(&gathered.project);
        for supply in &without {
            host.push_info(&tf(
                "calc.required_supply_mode",
                &[("number", &supply.number)],
            ));
        }
        !without.is_empty()
    };

    // `active_area_favourability` is a report-cover field only; design areas
    // are never ranked.

    // Several design areas and no winner: let the interactive command own the
    // choice dialog.
    if area_index.is_none() && gathered.project.design_areas.len() > 1 {
        let options = design_area_options(&gathered.project);
        crate::interactive::start(host, Box::new(DesignAreaChoiceCommand::new(options)));
        return;
    }

    crate::features::progress::phase(host, 20, "progress.calculation");
    if crate::features::progress::abort_requested(host) {
        host.push_info(crate::features::progress::aborted_message());
        return;
    }
    let active = match select_active_emitters(
        host,
        &gathered.project,
        area_index,
        &gathered.inactive_emitters,
    ) {
        Ok(active) => active,
        Err(error) => {
            host.push_error(&format!("SPRI_CALC: {error}"));
            return;
        }
    };

    crate::features::progress::phase(host, 45, "progress.not_relevant");
    if crate::features::progress::abort_requested(host) {
        host.push_info(crate::features::progress::aborted_message());
        return;
    }
    crate::features::progress::phase(host, 65, "progress.network");

    // One settings source for calc limits and the valve column: the project
    // record, not the process-wide session copy.
    let settings = crate::setup::command::settings_of(&gathered.project);
    // One live builder for every next calculation; the valve
    // column comes from the settings system type (foam is orthogonal).
    let options = calc_options_live(&gathered.project);
    let scenario = CalcScenario {
        active_emitters: active.clone(),
        mode: if required_mode {
            spri_calc::CalcMode::RequiredSupplyForRequiredFlows
        } else {
            spri_calc::CalcMode::default()
        },
        ..CalcScenario::default()
    };

    if !required_mode
        && settings.calculation_mode == crate::setup::dialog::CalculationMode::WorstSprinkler
        && pump_fed(&gathered.project)
    {
        host.push_info(t("calc.pump_operating_point"));
    }
    // The stored calculation method decides whether the run is a single pass
    // or the two-pass worst-sprinkler search.
    let solution = if required_mode {
        match spri_calc::solve_scenario(
            &with_supplies_defined(&gathered.project),
            &options,
            &scenario,
        ) {
            Ok(solution) => {
                if let Some(pressure) = solution.supply_pressure {
                    let units = crate::units::current();
                    host.push_info(&tf(
                        "calc.required_supply_result",
                        &[
                            (
                                "pressure",
                                &units.format(Quantity::Pressure, pressure.bar(), 3),
                            ),
                            (
                                "flow",
                                &units.format(
                                    Quantity::Flow,
                                    solution.results.summary.total_supply.l_min(),
                                    1,
                                ),
                            ),
                        ],
                    ));
                }
                solution
            }
            Err(error) => {
                print_solver_error(host, &error, "SPRI_CALC");
                return;
            }
        }
    } else if settings.calculation_mode == crate::setup::dialog::CalculationMode::WorstSprinkler
        && !pump_fed(&gathered.project)
    {
        match crate::profile::timed("calc_worst_search", || {
            spri_calc::scenario::search_worst_sprinkler(
                &gathered.project,
                &options,
                active.as_ref(),
                10.0,
            )
        }) {
            Ok(search) => {
                host.push_info(&tf(
                    "calc.worst_sprinkler_mode_picked",
                    &[
                        (
                            "pass1_supply_bar",
                            &format!("{:.2}", search.pass1_supply_bar),
                        ),
                        (
                            "deviation",
                            &format!("{:+.1} %", 100.0 * search.worst.deviation),
                        ),
                    ],
                ));
                search.solution
            }
            Err(error) => {
                print_solver_error(host, &error, "SPRI_CALC");
                return;
            }
        }
    } else {
        match crate::profile::timed("calc_solve", || {
            spri_calc::solve_scenario(&gathered.project, &options, &scenario)
        }) {
            Ok(solution) => solution,
            Err(error) => {
                print_solver_error(host, &error, "SPRI_CALC");
                return;
            }
        }
    };
    if !solution.results.summary.converged {
        host.push_error(&tf(
            "calc.no_results_written",
            &[("NotConverged", &CalcError::NotConverged)],
        ));
        return;
    }
    if let Some(iterations) = solution.results.summary.iterations {
        host.push_info(&tf("progress.iterations", &[("count", &iterations)]));
    }
    let aborted = crate::features::progress::abort_requested(host);
    if aborted {
        // Nothing was written yet: the previous results stay intact.
        host.push_info(crate::features::progress::aborted_message());
        return;
    }

    // Keep the full gathered network: `solve_scenario_with_table` returns a prepared copy
    // with inactive emitters removed, and the drawing's master model must not
    // lose them.
    let mut project = gathered.project;
    let mut results = solution.results;
    // Keep the stored automatic fittings on the same
    // flow-oriented tee placement the solve converged to.
    spri_calc::apply_solved_fittings_for_standard(
        &mut project,
        &results,
        settings.standard.label(),
    );
    // In-memory only; the stored results must compare equal to a reloaded copy.
    results.take_solved_fittings();
    // Pressure/velocity limits come from the same design-basis table as the
    // standard check.
    let limits =
        spri_design::basis::design_basis(settings.standard.design_standard(), &project).ok();
    add_policy_warnings(
        &mut results,
        &project,
        scenario.active_emitters.as_ref(),
        settings.effective_velocity_limit_m_s(),
        Some(
            limits
                .as_ref()
                .and_then(|basis| basis.max_system_pressure_bar)
                .unwrap_or_else(|| {
                    settings
                        .standard
                        .design_standard()
                        .component_pressure_rating_bar()
                }),
        ),
    );

    // Store what this run used before anything reads it back.
    let chosen_area = active_area_choice(&project, area_index);
    results.run = Some(crate::features::dry::run_snapshot(
        &project,
        &settings,
        chosen_area,
    ));
    // One shared definition for panel, command line and report.
    // Store the results first so the report-side valve column also reads the
    // run snapshot, not a previous run.
    project.results = Some(results);
    let supply_figures = export::supply_figures(
        &project,
        project.results.as_ref().expect("results just stored"),
    );
    // Run the standard check with the selected area's per-area data
    // and store it in the project record.
    design::capture(host, &mut project, chosen_area, &supply_figures);
    if let Some(active_index) = chosen_area {
        project.legacy.insert(
            crate::features::dry::ACTIVE_AREA_KEY.to_string(),
            serde_json::json!(active_index),
        );
    }

    project.legacy.remove(STALE_KEY);
    record_stamped_ids(host, &mut project);
    if let Err(error) = crate::profile::timed("calc_store_results", || {
        store_results(
            host,
            &project,
            &gathered.entity_map,
            t("calc.calculation_results"),
        )
    }) {
        host.push_error(&format!("SPRI_CALC: {error}"));
        return;
    }

    crate::panel::set_check_status(crate::panel::CheckStatus::default());
    report::print_summary(host, &project, &supply_figures);
    design::print_summary(host, &project, "SPRI_CALC");
    crate::panel::set_supply_figures(supply_figures);
    crate::panel::refresh(host, Some(&project));
    crate::features::progress::phase(host, 100, "progress.done");
}

/// Number of calculations that stored their results in this session. A command that runs
/// `SPRI_CALC` first (the delivery time) compares it before and after, so a failed run is
/// never followed by work on the previous results.
pub(crate) static STORED_RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Run `SPRI_CALC` with the project's design area; `true` if it stored new results.
pub(crate) fn calculate_now(host: &mut dyn HostApi) -> bool {
    use std::sync::atomic::Ordering;
    let before = STORED_RUNS.load(Ordering::SeqCst);
    run_calc(host);
    STORED_RUNS.load(Ordering::SeqCst) != before
}

/// Stores solved results and refreshes the result display — the common tail of
/// `SPRI_CALC` and the worst-sprinkler modes.
pub(crate) fn store_results(
    host: &mut dyn HostApi,
    project: &Project,
    entity_map: &EntityMap,
    undo_label: &str,
) -> Result<(), String> {
    host.push_undo(undo_label);
    persist::save_project(host, project)
        .map_err(|error| tf("calc.cannot_store_results", &[("error", &error)]))?;
    STORED_RUNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    if let Err(error) = persist::write_result_rows(host, project) {
        host.push_error(&tf(
            "calc.cannot_write_the_result_rows",
            &[("error", &error)],
        ));
    }
    if labels::enabled() {
        if let Err(error) = labels::regenerate(host, project, entity_map) {
            host.push_error(&tf("calc.labels", &[("error", &error)]));
        }
    } else if let Err(error) = labels::remove_all(host) {
        host.push_error(&tf("calc.cannot_clear_old_labels", &[("error", &error)]));
    }
    // Fitting bodies follow every recalculated/labelled model.
    if let Err(error) = crate::features::fittings3d::regenerate(host, project) {
        host.push_info(&tf(
            "fittings3d.redraw_failed",
            &[("error", &error.to_string())],
        ));
    }
    Ok(())
}

/// `SPRI_RESULTS`: show the stored results again.
fn run_results(host: &mut dyn HostApi) {
    let project = match persist::load_project(host) {
        Ok(Some(project)) => project,
        Ok(None) => {
            host.push_info(t("calc.the_drawing_has_no_project"));
            return;
        }
        Err(error) => {
            host.push_error(&format!("SPRI_RESULTS: {error}"));
            return;
        }
    };
    if project.results.is_none() {
        host.push_info(t("calc.no_stored_results_run_spri"));
        return;
    }
    let figures =
        export::supply_figures(&project, project.results.as_ref().expect("checked above"));
    report::print_summary(host, &project, &figures);
    results_window::show(host, &project);
}

/// `SPRI_COLOR [OFF|VELOCITY|PRESSURE|FLOW|LOSS]`: choose the colour overlay
/// (no argument: next mode) and redraw the result display.
fn run_colour(host: &mut dyn HostApi, argument: Option<&str>) {
    let mode = match argument {
        Some(token) => match ColourMode::parse(token) {
            Some(mode) => mode,
            None => {
                host.push_error(t("calc.use_off_velocity_pressure_flow"));
                return;
            }
        },
        None => match colour_mode() {
            ColourMode::Off => ColourMode::Velocity,
            ColourMode::Velocity => ColourMode::Pressure,
            ColourMode::Pressure => ColourMode::Flow,
            ColourMode::Flow => ColourMode::PressureLoss,
            ColourMode::PressureLoss => ColourMode::Supply,
            ColourMode::Supply => ColourMode::Off,
        },
    };
    labels::set_colour_mode(mode);
    host.push_info(&format!("SPRI_COLOR: {}", mode.name()));
    // Range echo from the stored results only.
    if let Ok(Some(project)) = persist::load_project(host) {
        if let Some(echo) = labels::range_echo(&project, mode) {
            host.push_info(&echo);
        }
    }
    redraw_display(host);
}

/// Redraw labels/colours from the stored results (no-op without results).
fn redraw_display(host: &mut dyn HostApi) {
    let project = match persist::load_project(host) {
        Ok(Some(project)) if project.results.is_some() => project,
        Ok(_) => return,
        Err(error) => {
            host.push_error(&format!("SPRI: {error}"));
            return;
        }
    };
    match gather(host) {
        Ok(gathered) => {
            if let Err(error) = labels::regenerate(host, &project, &gathered.entity_map) {
                host.push_error(&tf("calc.result_display", &[("error", &error)]));
            }
        }
        Err(error) => host.push_error(&format!("SPRI: {error}")),
    }
}

/// Refresh the dock panel from the stored project record.
pub(crate) fn refresh_panel_from_record(host: &mut dyn HostApi) {
    let project = persist::load_project(host).ok().flatten();
    crate::panel::refresh(host, project.as_ref());
}

/// Invalidate stored results after a drawing edit: clear the NOD result data,
/// remove the regenerated result display and reset the panel figures.
pub(crate) fn clear_results(host: &mut dyn HostApi) {
    match persist::load_project(host) {
        Ok(Some(mut project)) if project.results.is_some() => {
            project.results = None;
            host.push_undo(t("calc.clear_results"));
            if let Err(error) = persist::save_project(host, &project) {
                host.push_error(&tf(
                    "calc.cannot_clear_stored_results",
                    &[("error", &error)],
                ));
            }
            if let Err(error) = persist::record::clear_result_rows(host, &project) {
                host.push_error(&tf(
                    "calc.cannot_clear_the_properties_result",
                    &[("error", &error)],
                ));
            }
        }
        Ok(_) => {}
        Err(error) => host.push_error(&tf("calc.cannot_read_project_record", &[("error", &error)])),
    }
    if let Err(error) = labels::remove_all(host) {
        host.push_error(&tf(
            "calc.cannot_clear_result_display",
            &[("error", &error)],
        ));
    }
    crate::panel::set_check_status(crate::panel::CheckStatus::default());
    crate::panel::set_supply_figures(crate::panel::SupplyFigures::default());
    refresh_panel_from_record(host);
}

/// `SPRI_LABELS`: toggle the reference-only result labels.
fn run_labels(host: &mut dyn HostApi) {
    let now_enabled = labels::toggle();
    if !now_enabled {
        match labels::remove_all(host) {
            Ok(()) => host.push_info(t("calc.labels_off")),
            Err(error) => host.push_error(&format!("SPRI_LABELS: {error}")),
        }
        return;
    }

    // Node and sprinkler numbers come from the freshly gathered topology, not
    // from stored results: `SPRI_CHECK` + `SPRI_LABELS` must show them.
    let gathered = match gather(host) {
        Ok(gathered) => gathered,
        Err(error) => {
            host.push_error(&format!("SPRI_LABELS: {error}"));
            return;
        }
    };
    if gathered.project.network.nodes.is_empty() && gathered.project.network.emitters.is_empty() {
        host.push_info(t("calc.labels_on"));
        return;
    }
    match labels::regenerate(host, &gathered.project, &gathered.entity_map) {
        Ok(()) => host.push_info(t("calc.labels_regenerated")),
        Err(error) => host.push_error(&format!("SPRI_LABELS: {error}")),
    }
}

/// Read the drawing's stamped entities, build the network and attach it to the
/// project loaded from the NOD record.
/// The single drawing → model path: every command that needs the network
/// (calculation, check, labels, area search) uses this, so feature hooks
/// (hydrants, pumps, fittings, …) apply everywhere.
/// Every topology issue of the drawing as one line (`code severity message @ point`), for
/// diagnosing a drawing from a test.
#[doc(hidden)]
pub fn topology_issue_lines(host: &mut dyn HostApi) -> Vec<String> {
    match gather(host) {
        Ok(gathered) => gathered
            .issues
            .iter()
            .map(|issue| {
                format!(
                    "{} {} {} @ {:?}",
                    issue.code, issue.severity, issue.message, issue.point
                )
            })
            .collect(),
        Err(error) => vec![format!("gather failed: {error}")],
    }
}

/// A defined water supply feeds the network through pumps. The worst-sprinkler search varies the
/// feed pressure, which a tank with pumps cannot do (it gave a negative suction pressure: the
/// required discharge minus the pump head); such a system is calculated at its
/// operating point instead: tank at its water level, pumps on their curves, each sprinkler checked
/// against its requirement.
fn pump_fed(project: &Project) -> bool {
    !project.network.pumps.is_empty() && supplies_without_value(project).is_empty()
}

/// Requirement inputs of every sprinkler in a design area (diagnosis from a test).
#[doc(hidden)]
pub fn requirement_lines(host: &mut dyn HostApi) -> Vec<String> {
    let Ok(gathered) = gather(host) else {
        return vec!["gather failed".to_string()];
    };
    let project = &gathered.project;
    project
        .network
        .emitters
        .values()
        .filter(|emitter| emitter.design_area.is_some())
        .map(|emitter| {
            format!(
                "{} k={:.1} cov={:?} dens={:?} req={:?} pmin={:?}",
                emitter.number,
                emitter.k_factor.l_min_bar(),
                emitter.coverage_area_m2,
                emitter.density_mm_min,
                spri_model::requirements::emitter_required_flow_l_min(project, emitter),
                emitter.min_pressure.map(|p| p.bar())
            )
        })
        .collect()
}

pub(crate) fn gather(host: &mut dyn HostApi) -> Result<Gathered, CalcError> {
    let mut project = match persist::load_project(host)? {
        Some(project) => project,
        None => {
            host.push_info(t("calc.no_project_record_using_project"));
            Project::new()
        }
    };
    // Fill a schema-1 project's table snapshots before the
    // first element is read. A missing/foreign library is recorded as an
    // unresolved reference; it is never silently replaced.
    for warning in crate::persist::ensure_project_tables(&mut project) {
        host.push_info(&warning);
    }
    if let Some(notice) = crate::features::tables::notice(&project) {
        host.push_info(&notice);
    }
    let mut found = persist::find_stamped_entities(host)?;
    found = filter_drawable_entities(host, found);
    report_unselectable_supplies(host, &found);
    report_stored_without_entity(host, &project, &found);
    // A millimetre drawing holds its coordinates in mm; the model is in metres.
    let mpu = crate::drawing_units::metres_per_unit(host);
    // The design record is authoritative for editable values.
    // Overlay it onto the identity stamps (record wins) and back-fill missing
    // class keys/records before the topology is built.
    let (element_records, record_warnings) =
        persist::sync_records(host, &mut found, Some(&project))?;
    for warning in &record_warnings {
        host.push_info(&tf("calc.properties", &[("warning", &warning)]));
    }

    let stored = project.network.clone();
    // An imported drawing carries no pipe-size series; the project table
    // prices every fitting. Its stamps may still carry the old display
    // series, so do not re-attach it here.
    // A drawing without a conversion-table id has no project-table
    // binding, but is still priced by its project table (the stamps'
    // `DIN` must not become the settings' EN 10255 variant, whose
    // bores differ from the table's from DN 65 up).
    let imported_drawing = crate::features::spricad_import::is_spricad_import(&project);
    let mut segments = Vec::new();
    let mut symbols = Vec::new();
    let mut emitter_area_numbers: BTreeMap<EmitterId, String> = BTreeMap::new();
    let mut inactive_emitters: std::collections::BTreeSet<EmitterId> =
        std::collections::BTreeSet::new();

    for item in &found {
        let geometry = host.document().get_entity(item.handle).cloned();
        match (&item.stamp, geometry) {
            (EntityStamp::Pipe(stamp), Some(EntityType::Line(line))) => {
                let old = stored.pipes.get(&stamp.id);
                let mut segment = PipeSegment::new(
                    item.handle.value(),
                    vector_m(line.start, mpu),
                    vector_m(line.end, mpu),
                    stamp
                        .role
                        .or_else(|| old.map(|pipe| pipe.role))
                        .unwrap_or(PipeRole::Strangrohr),
                    stamp
                        .nominal_dn_mm
                        .or_else(|| old.map(|pipe| pipe.nominal_dn))
                        .unwrap_or(0),
                )
                .with_id(stamp.id.as_uuid());
                if segment.dn > 0 {
                    // One standard source for the catalog resolver;
                    // the header is only the dialog's mirror.
                    // A selected series without a row for this DN stays
                    // unresolved and is reported by the one resolver in
                    // `spri-calc` — never another series/diameter.
                    if let Some(diameter_mm) = project
                        .tables
                        .pipe_inner_diameter_mm(stamp.series.as_deref(), segment.dn)
                    {
                        segment = segment.with_inner_diameter_mm(diameter_mm);
                    }
                }
                if !imported_drawing {
                    if let Some(series) = stamp.series.clone() {
                        segment = segment.with_series(series);
                    }
                }
                if let Some(pipe) = old {
                    if !pipe.number.is_empty() {
                        segment = segment.with_number(pipe.number.clone());
                    }
                    if !pipe.label.is_empty() {
                        segment = segment.with_label(pipe.label.clone());
                    }
                }
                segments.push(segment);
            }
            (EntityStamp::Emitter(stamp), Some(EntityType::Insert(insert))) => {
                let old = stored.emitters.get(&stamp.id);
                let k_factor = KFactor::from_l_min_bar(
                    stamp
                        .k_factor_lpm_bar_n
                        .or_else(|| old.map(|emitter| emitter.k_factor.l_min_bar()))
                        .unwrap_or(80.0),
                    stamp
                        .extra
                        .get("n")
                        .and_then(|value| value.parse::<f64>().ok())
                        .filter(|value| value.is_finite())
                        .or_else(|| old.map(|emitter| emitter.k_factor.exponent()))
                        .unwrap_or(0.5),
                );
                let mut data = SprinklerData {
                    kind: old
                        .map(|emitter| emitter.kind)
                        .unwrap_or(EmitterKind::Sprinkler),
                    k_factor,
                    min_pressure: stamp
                        .min_pressure_bar
                        .map(Pressure::from_bar)
                        .or_else(|| old.and_then(|emitter| emitter.min_pressure)),
                    coverage_area_m2: crate::persist::stamp_coverage_m2(stamp)
                        .or_else(|| old.and_then(|emitter| emitter.coverage_area_m2)),
                    catalog_ref: old.and_then(|emitter| emitter.catalog_ref.clone()),
                    type_name: stamp
                        .extra
                        .get("type")
                        .cloned()
                        .or_else(|| old.and_then(|emitter| emitter.type_name.clone())),
                    // The imported and dialog arm-over stamps
                    // are the one source for the model's connection; the
                    // stored model fills old drawings that predate the keys.
                    connection: crate::persist::record::emitter_connection_from_stamp(stamp)
                        .or_else(|| old.and_then(|emitter| emitter.connection.clone())),
                };
                if let Some(emitter) = old {
                    data.kind = emitter.kind;
                }
                // The applied standard, like the pipes and fittings: the
                // header mirror can differ (imports leave it empty), and a run
                // then mixed VdS pipes with a UL hose.
                let standard = crate::setup::command::settings_of(&project)
                    .standard
                    .label();
                add_flex_hose(&mut data.connection, stamp, standard, host);
                let mut symbol = Symbol {
                    entity: item.handle.value(),
                    id: Some(stamp.id.as_uuid()),
                    kind: SymbolKind::Sprinkler,
                    at: vector_m(insert.insert_point, mpu),
                    elevation: None,
                    number: old.map(|emitter| emitter.number.clone()),
                    label: old.map(|emitter| emitter.label.clone()),
                    data: SymbolData::Sprinkler(data),
                };
                if stamp.active == Some(false) {
                    inactive_emitters.insert(stamp.id);
                }
                if let Some(number) = &stamp.design_area_number {
                    let is_area = project
                        .design_areas
                        .iter()
                        .any(|area| area.number.trim() == number.trim());
                    if is_area {
                        emitter_area_numbers.insert(stamp.id, number.clone());
                    } else if let SymbolData::Sprinkler(data) = &mut symbol.data {
                        // Old drawings wrote the coverage under the design-area key: a
                        // number that names no area is that coverage (m²).
                        if data.coverage_area_m2.is_none() {
                            data.coverage_area_m2 = number
                                .trim()
                                .parse::<f64>()
                                .ok()
                                .filter(|value| value.is_finite() && *value > 0.0);
                        }
                    }
                }
                symbol.label = symbol.label.filter(|label| !label.is_empty());
                symbol.number = symbol.number.filter(|number| !number.is_empty());
                symbols.push(symbol);
            }
            (EntityStamp::Supply(stamp), Some(EntityType::Insert(insert))) => {
                let old = stored.supplies.get(&stamp.id);
                let kind = crate::draw::supply::supply_kind_from_stamp(stamp)
                    .or_else(|| old.map(|supply| supply.kind.clone()))
                    .unwrap_or_else(|| match stamp.kind {
                        Some(persist::SupplyKindToken::Tank) => SupplyKind::Tank {
                            level_m: Length::zero(),
                        },
                        _ => SupplyKind::FixedPressure(Pressure::zero()),
                    });
                let mut symbol = Symbol::supply(
                    item.handle.value(),
                    vector_m(insert.insert_point, mpu),
                    kind,
                )
                .with_id(stamp.id.as_uuid());
                if let SymbolData::Supply(data) = &mut symbol.data {
                    data.defined = crate::draw::supply::supply_defined_from_stamp(stamp);
                }
                if let Some(supply) = old {
                    symbol.number = Some(supply.number.clone()).filter(|n| !n.is_empty());
                    symbol.label = Some(supply.label.clone()).filter(|l| !l.is_empty());
                }
                if let Some(label) = crate::draw::supply::supply_label_from_stamp(stamp) {
                    symbol.label = Some(label);
                }
                symbols.push(symbol);
            }
            (EntityStamp::Valve(stamp), Some(EntityType::Insert(insert))) => {
                let old = stored.valves.get(&stamp.id);
                let kind = stamp
                    .kind
                    .or_else(|| old.map(|valve| valve.kind))
                    .unwrap_or(ValveKind::WetAlarm);
                let mut symbol = Symbol::valve(
                    item.handle.value(),
                    vector_m(insert.insert_point, mpu),
                    kind,
                )
                .with_id(stamp.id.as_uuid());
                if let Some(valve) = old {
                    symbol.number = Some(valve.number.clone()).filter(|n| !n.is_empty());
                    symbol.label = Some(valve.label.clone()).filter(|l| !l.is_empty());
                }
                symbols.push(symbol);
            }
            // A pump is an inline symbol: the builder only attaches it to its
            // node (no supply); `pump::apply_to_project` installs the model
            // pump with its curve afterwards.
            (EntityStamp::Pump(stamp), Some(EntityType::Insert(insert))) => {
                let old = stored.pumps.get(&stamp.id);
                let mut symbol =
                    Symbol::pump(item.handle.value(), vector_m(insert.insert_point, mpu))
                        .with_id(stamp.id.as_uuid());
                if let Some(pump) = old {
                    symbol.number = Some(pump.number.clone()).filter(|n| !n.is_empty());
                    symbol.label = Some(pump.label.clone()).filter(|l| !l.is_empty());
                }
                symbols.push(symbol);
            }
            // Design-area boundaries and result entities do not enter the
            // hydraulic graph; areas come from the NOD record (§2.6, §1.2).
            (EntityStamp::Area(_), _) | (EntityStamp::Result(_), _) => {}
            // A stamp whose entity kind does not match: report it instead of
            // silently dropping the element.
            (stamp, _) => {
                host.push_info(&tf(
                    "calc.ignoring_stamp_on_handle_wrong",
                    &[
                        ("kind", &format!("{:?}", stamp.kind())),
                        ("handle", &item.handle),
                    ],
                ));
            }
        }
    }

    let TopologyResult {
        mut network,
        entity_map,
        issues,
        ..
    } = build_network(
        &segments,
        &symbols,
        &TopologyOptions::default().with_height_tolerance_m(
            report_pages::ReportOptions::from_project(&project)
                .display()
                .height_tolerance_m(),
        ),
    )?;

    apply_stored_c_factors(&mut network, &stored, &found, &entity_map);
    apply_stored_lengths(&mut network, &found, &entity_map);
    for warning in apply_stored_inner_diameters(&mut network, &stored, &found, &entity_map) {
        host.push_info(&tf("calc.properties", &[("warning", &warning)]));
    }
    crate::draw::pipes::apply_stored_fittings(&project, &mut network, &found);
    // Valve stamps first: the stale-override check in
    // `apply_records_to_network` compares the valves the solver will price, so
    // it must see the stamped `aequi`/`aequi_auto`, not `build_network`'s
    // default. Production order: stamps → records →
    // automatic fittings.
    crate::draw::symbols::apply_valve_stamps(&mut network, &found);
    let mut record_apply_warnings = Vec::new();
    persist::apply_records_to_network(
        &mut network,
        &stored,
        &element_records,
        &mut record_apply_warnings,
    );
    for warning in &record_apply_warnings {
        host.push_info(&tf("calc.properties", &[("warning", &warning)]));
    }
    // VdS projects use the flow-turn convention; NFPA/FM keep
    // the standard branch-counting convention. One
    // selector, shared with the solver's tee iteration, and the same source:
    // the settings standard, never the header mirror.
    spri_geom::apply_automatic_fittings_with_options(&mut network, fitting_options(&project));
    crate::features::hydrant::apply_to_network(&mut network, &found);
    apply_design_areas(&mut project, &mut network, &emitter_area_numbers);
    project.network = network;
    // A series chosen after the first load needs its project variant snapshot;
    // fill it now, then block on an unresolved series (never a library
    // fallback at solve time).
    for warning in crate::persist::ensure_project_tables(&mut project) {
        host.push_info(&warning);
    }
    // A fixed demand (hydrant/external element) switched off in Properties
    // contributes no demand; sprinklers are handled by the active set.
    for id in &inactive_emitters {
        if let Some(emitter) = project.network.emitters.get_mut(id) {
            if matches!(emitter.kind, EmitterKind::Hydrant | EmitterKind::External) {
                emitter.min_flow = spri_model::units::Flow::zero();
            }
        }
    }
    crate::features::pump::apply_to_project(host, &mut project, &found, &entity_map);
    crate::features::area_search::apply_to_project(host, &mut project);
    crate::features::numbering::apply_to_project(host, &mut project, &stored, &found, &entity_map);
    // A user-entered pipe number/sub-number/remark wins over automatic
    // numbering.
    crate::draw::pipes::apply_stored_identity(&mut project.network, &found);
    crate::features::dry::apply_to_project(&mut project);
    // An empty header standard (the `.SPR`/`.DAT` importers store none) is the
    // applied one from the settings, so readers of the header (standard check,
    // basis capture, symbols) agree with the calculation; a calculation stores
    // it with its results. A named one is kept.
    if project.header.standard.trim().is_empty() {
        project.header.standard = crate::setup::command::settings_of(&project)
            .standard
            .label()
            .to_string();
    }

    // The one inner-diameter resolver reports a stored series
    // without a row for its DN here, before the topology check would turn it
    // into generic "non-positive diameter" errors. One entry per series/DN;
    // the standard is the settings source, not the header mirror.
    let standard = crate::setup::command::settings_of(&project)
        .standard
        .label();
    let dropped = drop_foreign_dn_bores(&mut project, standard);
    if let Some(first) = dropped.first() {
        let summary = if dropped.len() == 1 {
            first.clone()
        } else {
            format!(
                "{} pipes with a left-over bore of another DN, e.g. {first}",
                dropped.len()
            )
        };
        host.push_info(&tf("calc.properties", &[("warning", &summary)]));
    }
    let missing_rows =
        spri_calc::missing_inner_diameter_rows_for(&project, standard, &project.tables);
    if !missing_rows.is_empty() {
        return Err(CalcError::Solver(SolverError::InnerDiameterMissing {
            problems: missing_rows,
        }));
    }

    Ok(Gathered {
        project,
        entity_map,
        issues,
        inactive_emitters,
    })
}

/// Pipes whose stored inner diameter differs from the table bore of their DN
/// and pipe standard (> 0.05 mm), as report lines, largest relative
/// deviation first.
fn stored_bore_deviations(project: &Project) -> Vec<String> {
    let standard = crate::setup::command::settings_of(project).standard.label();
    let mut rows: Vec<(f64, String)> = Vec::new();
    for pipe in project.network.pipes.values() {
        let Some(stored) = pipe.inner_diameter_override.map(|d| d.mm()) else {
            continue;
        };
        let mut probe = pipe.clone();
        probe.inner_diameter_override = None;
        let Some(table) = spri_calc::pipe_inner_diameter_mm(standard, &project.tables, &probe)
        else {
            continue;
        };
        if (stored - table).abs() <= 0.05 {
            continue;
        }
        let series = pipe.material.as_deref().unwrap_or("project default");
        rows.push((
            ((stored - table) / table).abs(),
            tf(
                "calc.stored_bore_line",
                &[
                    ("pipe", &pipe.number),
                    ("dn", &pipe.nominal_dn),
                    ("series", &series),
                    ("stored", &format!("{stored:.1}")),
                    ("table", &format!("{table:.1}")),
                ],
            ),
        ));
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    rows.into_iter().map(|(_, line)| line).collect()
}

/// Drop stored inner diameters that are exactly another DN's table bore.
///
/// A DN change used to leave the old size's displayed bore in the
/// Properties row, and the next sync stored it as an override: 52 DN150 pipes
/// of a large real-world network carried DN100's 107.9 mm (+2.8 bar on two design areas).
/// A bore equal to the table value of a different DN of the same pipe standard is that leftover,
/// never a measured bore: the table
/// value of the pipe's own DN applies, with a note.
fn drop_foreign_dn_bores(project: &mut Project, standard: &str) -> Vec<String> {
    const DNS: [i32; 16] = [
        15, 20, 25, 32, 40, 50, 65, 80, 100, 125, 150, 200, 250, 300, 350, 400,
    ];
    let mut warnings = Vec::new();
    let ids: Vec<_> = project.network.pipes.keys().copied().collect();
    for id in ids {
        let pipe = &project.network.pipes[&id];
        let Some(stored) = pipe.inner_diameter_override.map(|d| d.mm()) else {
            continue;
        };
        let mut probe = pipe.clone();
        probe.inner_diameter_override = None;
        let Some(own) = spri_calc::pipe_inner_diameter_mm(standard, &project.tables, &probe) else {
            continue;
        };
        if (stored - own).abs() <= 0.05 {
            continue;
        }
        let foreign = DNS
            .iter()
            .copied()
            .filter(|dn| *dn != pipe.nominal_dn)
            .find(|dn| {
                probe.nominal_dn = *dn;
                spri_calc::pipe_inner_diameter_mm(standard, &project.tables, &probe)
                    .is_some_and(|bore| (bore - stored).abs() <= 0.05)
            });
        if let Some(dn) = foreign {
            let pipe = project.network.pipes.get_mut(&id).expect("pipe");
            warnings.push(format!(
                "pipe {} DN{}: stored inner diameter {stored:.1} mm is the DN{dn} bore \
                 (left over from a size change); the DN{} table value {own:.1} mm is used",
                pipe.number, pipe.nominal_dn, pipe.nominal_dn
            ));
            pipe.inner_diameter_override = None;
        }
    }
    warnings
}

/// Apply the per-pipe element inner diameter: a user entry in the stamp
/// (`dovr`, mm) or the stored model's `inner_diameter_override` from a
/// an import. `dovr=0` is an explicit clear; an absent key keeps
/// the imported element value. A present but unparsable value warns and keeps
/// the stored element diameter.
fn apply_stored_inner_diameters(
    network: &mut spri_model::Network,
    stored: &spri_model::Network,
    found: &[persist::StampedEntity],
    entity_map: &EntityMap,
) -> Vec<String> {
    let mut warnings = Vec::new();
    for item in found {
        let EntityStamp::Pipe(stamp) = &item.stamp else {
            continue;
        };
        let fallback = [stamp.id];
        let pipe_ids = entity_map
            .pipes_of_entity
            .get(&item.handle.value())
            .map(Vec::as_slice)
            .unwrap_or(&fallback);
        for pipe_id in pipe_ids {
            let Some(pipe) = network.pipes.get_mut(pipe_id) else {
                continue;
            };
            // A split LINE has generated piece ids that an import record may
            // not have stored yet; the drawn entity's first piece carries the
            // model value for the whole line.
            let old = stored
                .pipes
                .get(pipe_id)
                .or_else(|| stored.pipes.get(&stamp.id));
            match stamp
                .extra
                .get(crate::persist::record::PIPE_INNER_DIAMETER_OVERRIDE_KEY)
            {
                Some(text) if text.trim() == "0" => {
                    pipe.inner_diameter_override = None;
                }
                Some(text) => {
                    let millimetres = text
                        .parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite() && *value > 0.0);
                    match millimetres {
                        Some(millimetres) => {
                            pipe.inner_diameter_override = Some(Length::from_mm(millimetres));
                        }
                        None => {
                            pipe.inner_diameter_override =
                                old.and_then(|pipe| pipe.inner_diameter_override);
                            warnings.push(format!(
                                "pipe {}: inner-diameter override {text:?} is not a positive \
                                 number; keeping the stored element diameter",
                                pipe.number
                            ));
                        }
                    }
                }
                None => {
                    pipe.inner_diameter_override =
                        old.and_then(|pipe| pipe.inner_diameter_override);
                }
            }
        }
    }
    warnings
}

/// Pipe stamp key: the hydraulic length (m) an import stored for the line (the
/// stored length, which can differ from the drawn one).
pub(crate) const STORED_LENGTH_KEY: &str = "slen";
/// Pipe stamp key: the drawn length (m) at import. The stored length applies only while the
/// line still has this length; a moved or stretched line calculates with its drawn length.
pub(crate) const STORED_LENGTH_DRAWN_KEY: &str = "slen_drawn";

/// Use an imported pipe's stored length while its line is unchanged; split pieces share it in
/// proportion to their drawn lengths.
fn apply_stored_lengths(
    network: &mut spri_model::Network,
    found: &[persist::StampedEntity],
    entity_map: &EntityMap,
) {
    for item in found {
        let EntityStamp::Pipe(stamp) = &item.stamp else {
            continue;
        };
        let value = |key: &str| {
            stamp
                .extra
                .get(key)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
        };
        let (Some(stored), Some(drawn_then)) =
            (value(STORED_LENGTH_KEY), value(STORED_LENGTH_DRAWN_KEY))
        else {
            continue;
        };
        let fallback = [stamp.id];
        let pipe_ids = entity_map
            .pipes_of_entity
            .get(&item.handle.value())
            .map(Vec::as_slice)
            .unwrap_or(&fallback);
        let drawn_now: f64 = pipe_ids
            .iter()
            .filter_map(|id| network.pipes.get(id))
            .map(|pipe| pipe.length.m())
            .sum();
        if (drawn_now - drawn_then).abs() > 1e-3 || drawn_now <= 0.0 {
            continue;
        }
        let factor = stored / drawn_now;
        for id in pipe_ids {
            if let Some(pipe) = network.pipes.get_mut(id) {
                pipe.length = spri_model::Length::from_m(pipe.length.m() * factor);
            }
        }
    }
}

/// Apply the per-pipe C-factor override stored by `SPRI_EDIT` (`c` extra) or
/// the stored model's `c_factor` from an import.
///
/// A value stored on an element always wins over the project default.
/// Both the stamp key and the stored-model value apply to
/// **every** piece of a split LINE (`entity_map.pipes_of_entity`), so one
/// drawn pipe cannot mix two C-factors.
fn apply_stored_c_factors(
    network: &mut spri_model::Network,
    stored: &spri_model::Network,
    found: &[persist::StampedEntity],
    entity_map: &EntityMap,
) {
    for item in found {
        let EntityStamp::Pipe(stamp) = &item.stamp else {
            continue;
        };
        // `"0"` is the Properties row's explicit clear (like `dovr`): drop the
        // element **and** the stored-model C. An absent key keeps the imported
        // value; a positive value sets it. One rule for every piece of a split
        // LINE.
        let stamped = stamp
            .extra
            .get("c")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite());
        let explicit_clear = stamped.is_some_and(|value| value <= 0.0);
        let stamped = stamped.filter(|value| *value > 0.0);
        let fallback = [stamp.id];
        let pipe_ids = entity_map
            .pipes_of_entity
            .get(&item.handle.value())
            .map(Vec::as_slice)
            .unwrap_or(&fallback);
        for pipe_id in pipe_ids {
            let Some(pipe) = network.pipes.get_mut(pipe_id) else {
                continue;
            };
            let old = stored
                .pipes
                .get(pipe_id)
                .or_else(|| stored.pipes.get(&stamp.id));
            pipe.c_factor = if explicit_clear {
                None
            } else {
                stamped.or_else(|| old.and_then(|pipe| pipe.c_factor))
            };
        }
    }
    // Darcy–Weisbach roughness override (`eps`, mm) from SPRI_EDIT / Properties.
    // Also applied to every piece of a split LINE; a missing key keeps the
    // value the topology already carries (the import wrote `eps`).
    for item in found {
        let EntityStamp::Pipe(stamp) = &item.stamp else {
            continue;
        };
        let Some(roughness_mm) = stamp
            .extra
            .get("eps")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value > 0.0)
        else {
            continue;
        };
        let fallback = [stamp.id];
        let pipe_ids = entity_map
            .pipes_of_entity
            .get(&item.handle.value())
            .map(Vec::as_slice)
            .unwrap_or(&fallback);
        for pipe_id in pipe_ids {
            if let Some(pipe) = network.pipes.get_mut(pipe_id) {
                pipe.roughness = Some(Length::from_mm(roughness_mm));
            }
        }
    }
}

/// Add a sprinkler's flexible hose to its arm-over: the manufacturer's equivalent length for
/// the hose length and the project standard (`spri_catalog::flex_hoses`). A sprinkler without
/// an arm-over gets one of DN 25 (the size the published equivalent lengths refer to).
fn add_flex_hose(
    connection: &mut Option<spri_model::EmitterConnection>,
    stamp: &persist::EmitterStamp,
    standard: &str,
    host: &mut dyn HostApi,
) {
    let (Some(model), Some(length_mm)) = (
        stamp.extra.get("flex"),
        stamp
            .extra
            .get("flexlen")
            .and_then(|value| value.parse::<u32>().ok()),
    ) else {
        return;
    };
    let Some(equivalent_m) =
        spri_catalog::flex_hoses::flex_equivalent_length_m(model, length_mm, standard)
    else {
        host.push_info(&tf(
            "calc.flex_no_value",
            &[
                ("model", model),
                ("length", &length_mm),
                ("standard", &standard),
            ],
        ));
        return;
    };
    let connection = connection.get_or_insert(spri_model::EmitterConnection {
        equivalent_length_m: 0.0,
        nominal_dn: 25,
        c_factor: None,
        height_m: 0.0,
        elbow_count: 0,
        series: None,
    });
    connection.equivalent_length_m += equivalent_m;
}

/// Convert a CAD point to the topology builder's `[x, y, z]` metres.
fn vector(point: ocs_plugin_api::host::acadrust::types::Vector3) -> [f64; 3] {
    [point.x, point.y, point.z]
}

/// [`vector`] scaled from drawing units to metres (`mpu` = metres per drawing unit).
fn vector_m(point: ocs_plugin_api::host::acadrust::types::Vector3, mpu: f64) -> [f64; 3] {
    [point.x * mpu, point.y * mpu, point.z * mpu]
}

/// Wire the NOD design areas to the freshly built emitters.
fn apply_design_areas(
    project: &mut Project,
    network: &mut spri_model::Network,
    emitter_area_numbers: &BTreeMap<EmitterId, String>,
) {
    // Drop stale member ids (entities deleted from the drawing).
    let had_members: Vec<bool> = project
        .design_areas
        .iter()
        .map(|area| !area.members.is_empty())
        .collect();
    for area in &mut project.design_areas {
        area.members.retain(|id| network.emitters.contains_key(id));
    }

    // NOD membership is authoritative; an entity stamp may also name the area
    // by presentation number (design §1.2 `area=<n>`).
    for area in &project.design_areas {
        for id in &area.members {
            if let Some(emitter) = network.emitters.get_mut(id) {
                emitter.design_area = Some(area.id);
            }
        }
    }
    let by_number: BTreeMap<&str, DesignAreaId> = project
        .design_areas
        .iter()
        .map(|area| (area.number.as_str(), area.id))
        .collect();
    for (id, number) in emitter_area_numbers {
        if let Some(area_id) = by_number.get(number.as_str()) {
            if let Some(emitter) = network.emitters.get_mut(id) {
                emitter.design_area = Some(*area_id);
            }
        }
    }

    // Keep `DesignArea::members` in sync for the areas we just assigned.
    for area in &mut project.design_areas {
        for (id, emitter) in &network.emitters {
            if emitter.design_area == Some(area.id) && !area.members.contains(id) {
                area.members.push(*id);
            }
        }
    }
    // The stored count follows the members when the area has (or had) a
    // membership; the report prints it (4 heads
    // reported for a 3-head run after an erase). An imported count without
    // members stays; `additional_sprinkler_count` is imported metadata.
    for (area, had) in project.design_areas.iter_mut().zip(had_members) {
        if had || !area.members.is_empty() {
            area.sprinkler_count = area.members.len() as i32;
        }
    }
}

/// Index of the area a run actually solved (`None` without a design area).
fn active_area_choice(project: &Project, area_index: Option<usize>) -> Option<usize> {
    if project.design_areas.is_empty() {
        return None;
    }
    Some(
        area_index
            .unwrap_or(0)
            .min(project.design_areas.len().saturating_sub(1)),
    )
}

/// Options shown by the design-area choice dialog.
fn design_area_options(project: &Project) -> Vec<String> {
    let existing: BTreeSet<EmitterId> = project.network.emitters.keys().copied().collect();
    project
        .design_areas
        .iter()
        .map(|area| {
            tf(
                "calc.sprinkler",
                &[
                    ("number", &area.number),
                    (
                        "count",
                        &area
                            .members
                            .iter()
                            .filter(|id| existing.contains(id))
                            .count(),
                    ),
                ],
            )
        })
        .collect()
}

/// Resolve the active emitter set for a calculation.
///
/// `None` means "all sprinklers" (no design area defined). With several
/// design areas `choice` selects one; without a choice the first is used.
fn select_active_emitters(
    host: &mut dyn HostApi,
    project: &Project,
    choice: Option<usize>,
    inactive: &BTreeSet<EmitterId>,
) -> Result<Option<BTreeSet<EmitterId>>, CalcError> {
    let existing: BTreeSet<EmitterId> = project.network.emitters.keys().copied().collect();
    if project.design_areas.is_empty() {
        host.push_info(t("calc.no_design_area_defined_calculating"));
        if inactive.is_empty() {
            return Ok(None);
        }
        // No area, but the user switched heads off: keep all others.
        let active: BTreeSet<EmitterId> = existing.difference(inactive).copied().collect();
        return if active.is_empty() {
            let has_fixed_demand = project.network.emitters.values().any(|emitter| {
                matches!(emitter.kind, EmitterKind::Hydrant | EmitterKind::External)
            });
            if has_fixed_demand {
                Ok(Some(existing))
            } else {
                Err(CalcError::NoSprinklers)
            }
        } else {
            Ok(Some(active))
        };
    }

    let index = if project.design_areas.len() == 1 {
        0
    } else {
        choice.unwrap_or(0)
    };
    let area = &project.design_areas[index.min(project.design_areas.len() - 1)];
    let members: BTreeSet<EmitterId> = area
        .members
        .iter()
        .copied()
        .filter(|id| existing.contains(id) && !inactive.contains(id))
        .collect();
    if members.is_empty() {
        // A drawing whose only demand is a hydrant/external element still
        // calculates; only an empty sprinkler area is an error.
        let has_fixed_demand =
            project.network.emitters.values().any(|emitter| {
                matches!(emitter.kind, EmitterKind::Hydrant | EmitterKind::External)
            });
        if has_fixed_demand {
            return Ok(None);
        }
        return Err(CalcError::NoSprinklers);
    }
    host.push_info(&tf(
        "calc.design_area_with_sprinkler_s",
        &[("number", &area.number), ("count", &members.len())],
    ));
    Ok(Some(members))
}

/// Interactive command that owns the design-area choice dialog.
///
/// Real OCS shows the dialog through [`InteractiveCommand::modal_dialog`];
/// `HostApi::show_dialog` returns `Cancelled` immediately. The submitted choice
/// is handed to `SPRI_CALC_APPLY <index>`, which owns host access.
struct DesignAreaChoiceCommand {
    options: Vec<String>,
    dialog_pending: bool,
}

impl DesignAreaChoiceCommand {
    fn new(options: Vec<String>) -> Self {
        Self {
            options,
            dialog_pending: true,
        }
    }
}

impl InteractiveCommand for DesignAreaChoiceCommand {
    fn prompt(&self) -> String {
        t("calc.choose_the_active_design_area").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Cancel
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        if !self.dialog_pending {
            return None;
        }
        Some(
            DialogDef::new(t("calc.design_area"))
                .submit_label("Calculate")
                .cancel_label("Cancel")
                .with_control(DialogControl::Choice {
                    id: "area".to_string(),
                    label: t("calc.active_design_area").to_string(),
                    options: self.options.clone(),
                    default_index: 0,
                }),
        )
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.dialog_pending = false;
        match response {
            DialogResponse::Cancelled => CommandStep::Cancel,
            DialogResponse::Submitted(values) => {
                let index = match values.get("area") {
                    Some(DialogValue::Choice { index, .. }) => *index,
                    _ => 0,
                };
                crate::command_line::dispatch(format!("SPRI_CALC_APPLY {index}"))
            }
        }
    }
}

/// One issue with code, handle(s) and world point (§3.3).
fn format_issue(issue: &TopoIssue) -> String {
    let handles = if issue.entities.is_empty() {
        "-".to_string()
    } else {
        // A disconnected part carries all its entities; list a few.
        let mut shown: Vec<String> = issue
            .entities
            .iter()
            .take(6)
            .map(|handle| handle.to_string())
            .collect();
        if issue.entities.len() > 6 {
            shown.push(format!("… ({} in all)", issue.entities.len()));
        }
        shown.join(",")
    };
    let point = issue
        .point
        .map(|p| format!("({:.3}, {:.3}, {:.3}) m", p[0], p[1], p[2]))
        .unwrap_or_else(|| "-".to_string());
    format!(
        "{} [{}] {} — handle={} point={}",
        issue.code, issue.severity, issue.message, handles, point
    )
}

/// Best-effort drawing selection of the offending entities.
fn select_entities(host: &mut dyn HostApi, handles: &[u64]) {
    if handles.is_empty() {
        return;
    }
    let handles: Vec<_> = handles
        .iter()
        .map(|value| ocs_plugin_api::host::Handle::new(*value))
        .collect();
    if let Err(error) = host.set_selection(&handles) {
        host.push_info(&tf(
            "calc.could_not_highlight_the_offending",
            &[("error", &error)],
        ));
    }
}

/// AEQUIVAL valve column of a project: a pure function of the **system type**.
/// Foam is orthogonal to wet/dry/deluge: a wet
/// project with foam still prices `N_`, a deluge project with foam prices
/// `P_`. The one definition for calculation, report, diagram, CSV and
/// searches.
pub(crate) fn valve_kind(project: &Project) -> ValveKind {
    // Reports and CSV read the column stored with the run.
    project
        .results
        .as_ref()
        .and_then(|results| results.run.as_ref())
        .and_then(|run| run.valve_kind)
        .unwrap_or_else(|| live_valve_kind(project))
}

/// Valve column a **new** calculation uses: the current project settings
/// (never the previous run's snapshot).
///
/// The column depends only on the system type. `ProjectHeader::foam_enabled`
/// is deliberately not consulted: foam is orthogonal to wet/dry/deluge and
/// must not turn a wet system into a deluge column.
pub(crate) fn live_valve_kind(project: &Project) -> ValveKind {
    crate::setup::command::settings_of(project)
        .system
        .valve_kind()
}

/// Calculation options for a **new** calculation: `SPRI_CALC`, the
/// worst-sprinkler search, area search and the pipe-dialog preview.
///
/// One live builder: the pipe standard is the project's
/// plugin settings (the same source [`crate::features::dry::run_standard`]
/// falls back to for old records), friction law and C are the project header
/// (their only source), and the valve column is the live system type
/// ([`live_valve_kind`]). The stored-results outputs use
/// [`calc_options_for_results`] instead.
///
/// The profile is the current compatibility profile: the plugin follows the
/// current network rule for the undrawn sprinkler connection (no 2 mm
/// auto-filled pipe).
pub(crate) fn calc_options_live(project: &Project) -> CalcOptions {
    let settings = crate::setup::command::settings_of(project);
    CalcOptions {
        profile: CompatProfile::Production,
        valve_kind: live_valve_kind(project),
        apply_c_correction: true,
        standard: Some(settings.standard.label().to_string()),
        friction_method: Some(project.header.friction_method),
        c_value_default: Some(project.header.c_value_default),
    }
}

/// Project settings → automatic-fitting options, the one source for the
/// gather step, the solver's tee iteration and the `SPRI_CHECK` summary
///
pub(crate) fn fitting_options(project: &Project) -> spri_geom::FittingOptions {
    let settings = crate::setup::command::settings_of(project);
    spri_geom::FittingOptions {
        convention: spri_geom::FittingConvention::for_standard(settings.standard.label()),
        price_sprinkler_fitting: settings.price_sprinkler_fitting,
    }
}

/// Calculation options for outputs of **stored results** (report, PDF, CSV,
/// HTML, results window): the valve column and pipe standard the run used
/// (`calc::valve_kind` reads the run snapshot, else the live setting for an
/// unsolved drawing). The live [`calc_options_live`] stays for `SPRI_CALC`,
/// area search and the pipe dialog.
/// Like the live builder, results are reproduced with the current
/// compatibility profile.
///
pub(crate) fn calc_options_for_results(project: &Project) -> CalcOptions {
    let run = project
        .results
        .as_ref()
        .and_then(|results| results.run.as_ref());
    CalcOptions {
        profile: CompatProfile::Production,
        valve_kind: valve_kind(project),
        apply_c_correction: true,
        standard: Some(
            crate::features::dry::run_standard(project)
                .label()
                .to_string(),
        ),
        friction_method: run
            .and_then(|run| run.header.as_ref())
            .map(|header| header.friction_method),
        c_value_default: run
            .and_then(|run| run.header.as_ref())
            .map(|header| header.c_value_default),
    }
}

/// Add the plugin-policy warnings of design §2.8 (velocity, low/high pressure).
fn add_policy_warnings(
    results: &mut spri_model::Results,
    project: &Project,
    active: Option<&BTreeSet<EmitterId>>,
    velocity_limit_m_s: f64,
    max_sprinkler_pressure_bar: Option<f64>,
) {
    let units = crate::units::current();
    if velocity_limit_m_s > 0.0 {
        for (id, pipe_result) in &results.pipe {
            if pipe_result.velocity_m_s > velocity_limit_m_s {
                let number = project
                    .network
                    .pipes
                    .get(id)
                    .map(|pipe| pipe.number.as_str())
                    .unwrap_or("?");
                results.warnings.push(Warning {
                    code: "velocity-high".to_string(),
                    message: tf(
                        "calc.velocity_m_s_m_s",
                        &[
                            (
                                "velocity_m_s",
                                &units.format(Quantity::Velocity, pipe_result.velocity_m_s, 2),
                            ),
                            (
                                "velocity_limit_m_s",
                                &units.format(Quantity::Velocity, velocity_limit_m_s, 2),
                            ),
                            ("number", &number),
                        ],
                    ),
                });
            }
        }
    }

    let max_pressure = max_sprinkler_pressure_bar.map(Pressure::from_bar);
    for (id, emitter_result) in &results.emitter {
        if let Some(set) = active {
            if !set.contains(id) {
                continue;
            }
        }
        let Some(emitter) = project.network.emitters.get(id) else {
            continue;
        };
        if let Some(minimum) = emitter.min_pressure {
            if emitter_result.pressure < minimum {
                results.warnings.push(Warning {
                    code: "sprinkler-pressure-low".to_string(),
                    message: tf(
                        "calc.sprinkler_bar_minimum_bar",
                        &[
                            ("number", &emitter.number),
                            (
                                "pressure",
                                &units.format(Quantity::Pressure, emitter_result.pressure.bar(), 3),
                            ),
                            (
                                "minimum",
                                &units.format(Quantity::Pressure, minimum.bar(), 3),
                            ),
                        ],
                    ),
                });
            }
        }
        if let Some(max_pressure) = max_pressure {
            if emitter_result.pressure > max_pressure {
                results.warnings.push(Warning {
                    code: "sprinkler-pressure-high".to_string(),
                    message: tf(
                        "calc.sprinkler_bar_standard_maximum_bar",
                        &[
                            ("number", &emitter.number),
                            (
                                "pressure",
                                &units.format(Quantity::Pressure, emitter_result.pressure.bar(), 3),
                            ),
                            (
                                "max_sprinkler_pressure_bar",
                                &units.format(Quantity::Pressure, max_pressure.bar(), 1),
                            ),
                        ],
                    ),
                });
            }
        }
    }

    // F3: the designated (least favourable) sprinkler must meet its required
    // flow within 0.1 l/min; warn on either side
    // One ranking for the warning and
    // the labels/report: `spri_calc::scenario::worst_sprinkler`.
    if let Some(worst) = spri_calc::scenario::worst_sprinkler(project, results, active) {
        let difference_l_min = worst.actual_flow_l_min - worst.required_flow_l_min;
        if difference_l_min.abs() > WORST_SPRINKLER_TOL_L_MIN {
            let number = project
                .network
                .emitters
                .get(&worst.emitter)
                .map(|emitter| emitter.number.as_str())
                .unwrap_or("?");
            let (code, key) = if difference_l_min < 0.0 {
                ("worst-flow-undershot", "calc.worst_sprinkler_undershot")
            } else {
                ("worst-flow-overshot", "calc.worst_sprinkler_overshot")
            };
            results.warnings.push(Warning {
                code: code.to_string(),
                message: tf(
                    key,
                    &[
                        ("number", &number),
                        (
                            "percent",
                            &crate::units::format_number(100.0 * worst.deviation.abs(), 2),
                        ),
                        (
                            "difference",
                            &units.format(Quantity::Flow, difference_l_min.abs(), 2),
                        ),
                    ],
                ),
            });
        }
    }

    // A7: project/pump flow limit (l/min), warning only.
    let limit = project.header.limit_flow_l_min;
    let supply_flow = results.summary.total_supply.l_min();
    if limit > 0.0 && supply_flow > limit + 1e-9 {
        results.warnings.push(Warning {
            code: "flow-limit".to_string(),
            message: tf(
                "calc.limit_flow_exceeded",
                &[
                    ("flow", &units.format(Quantity::Flow, supply_flow, 1)),
                    ("limit", &units.format(Quantity::Flow, limit, 1)),
                ],
            ),
        });
    }

    // Supply/pump check: an available pressure below the required pressure
    // (or no intersection at all) is a hard warning shown in the results
    // window, the report and here.
    let figures = export::supply_figures(project, results);
    let meta = export::ReportMeta {
        available_bar: figures.available_bar,
        required_bar: figures.required_bar,
        supply_flow_l_min: figures.flow_l_min,
        pumps: figures.pumps.clone(),
        diagram: figures.diagram.clone(),
        ..export::ReportMeta::default()
    };
    let reserves = export::reserve_figures(project, &meta);
    if reserves.pressure_bar.is_some_and(|reserve| reserve < -1e-9)
        || reserves.flow_l_min.is_some_and(|reserve| reserve < -1e-9)
    {
        results.warnings.push(Warning {
            code: "supply-insufficient".to_string(),
            message: tf(
                "calc.reserve_negative",
                &[
                    (
                        "pressure_reserve",
                        &reserves
                            .pressure_bar
                            .map(|reserve| units.format(Quantity::Pressure, reserve, 2))
                            .unwrap_or_else(|| t("common.none").to_string()),
                    ),
                    (
                        "flow_reserve",
                        &reserves
                            .flow_l_min
                            .map(|reserve| units.format(Quantity::Flow, reserve, 0))
                            .unwrap_or_else(|| t("common.none").to_string()),
                    ),
                ],
            ),
        });
    }
    // The inverse design point could not be answered: the
    // report loses its supply diagram, so say why instead of dropping it
    // silently.
    if let Some(reason) = figures
        .diagram
        .as_ref()
        .and_then(|diagram| diagram.design_error.clone())
    {
        results.warnings.push(Warning {
            code: "required-supply".to_string(),
            message: format!(
                "required feed pressure could not be calculated; the supply diagram and its \
                 design point are missing (Versorgungsdruck nicht berechenbar): {reason}"
            ),
        });
    }
}
