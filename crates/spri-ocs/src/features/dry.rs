//! Dry, pre-action and deluge system design checks.
//!
//! This module owns the **plugin-side** system-type semantics:
//!
//!
//! * **Design-area increase** for dry and pre-action systems
//!   (Wirkflächenzuschlag). NFPA 13-2025 19.2.3.2.6 adds **30 %** to the
//!   design area of dry-pipe and double-interlock pre-action systems (density
//!   unchanged). VdS CEA 4001 uses the dry column of Table 6.01 and the +25 %
//!   footnote of Table 6.02 (e.g. OH1 90 m² dry vs 72 m² wet). FM DS 2-0 /
//!   DS 3-26 have no design-area increase; their water-delivery-time limit
//!   governs instead. The factor is applied to the reported design-area and
//!   required-flow check, not to the drawn sprinkler membership (the drawing's
//!   area is selected by membership; extending it geometrically is the
//!   area-search task).
//! * **System volume** (Rohrleitungsvolumen) of all pipes downstream of the
//!   dry/pre-action alarm valve: `V = Σ π/4 · d² · L` from the model
//!   (the dry-pipe volume is a required report output).
//! * **Water delivery time** (Fließzeit / Füllzeit) of dry and pre-action
//!   systems: the transient simulation `spri_calc::delivery` (air venting
//!   through the open heads, valve trip, rigid water columns filling the
//!   tree, trapped air in dead ends) runs on its own command after the
//!   calculation (`SPRI_DELIVERY`, [`super::delivery`], [`calculate_delivery`])
//!   and is stored in [`spri_model::Results::delivery`]. The open heads are
//!   the sprinklers the designer selects as the most remote ones (NFPA 13
//!   §8.2.4.3), or by default the standard's count by the remote-branch-line
//!   rule (§8.2.4.4). End point: first water at the last open head, no
//!   safety factor. Valve trip ratio and minimum air pressure come from the
//!   valve catalogue ([`super::dry_valves`]). Standard limits and open-head
//!   counts: NFPA 13-2025 Table 8.2.4.3.2, VdS CEA 4001 §10.2,
//!   FM DS 2-0 2.2.1.11.
//! * **Flow time** `Σ L_i / v_i` along the critical path of the steady
//!   solution ([`SystemSummary::flow_time_s`]), for every system.
//! * **Deluge** (Sprühflutanlage): all open nozzles/sprinklers of the
//!   protection area flow simultaneously; the run must not ask for a remote
//!   design area. [`apply_to_project`] merges several areas into one before
//!   the calculation so the area-choice dialog is skipped.
//! * **Tandem** (Tandemanlage): the sources name it only (`Anlagenart` id 4)
//!   v6 `Anlagenart` id 4) and give no hydraulic rule. The existing valve
//!   column already maps tandem to the wet column
//!   (`spri_calc::valve_kind_from_anlagenart`), so a tandem system is
//!   calculated as a wet network. This is an **open question**, not a guessed
//!   special mode.
//!
//! Units: lengths m, diameters m, pressures bar in field names, volume m³,
//! volume flow l/min, time s.

use crate::i18n::{t, tf};
use crate::units::Quantity;
use std::collections::BTreeSet;

use spri_model::{DeliveryHead, DeliveryRecord, Project, ProjectHeader, ValveKind};

use crate::setup::{PluginSettings, Standard, SystemType};

/// Project-record key holding the index of the design area that the last
/// calculation used (`SPRI_CALC_APPLY <index>`), so the dry/pre-action and
/// report summaries describe the calculated area.
pub const ACTIVE_AREA_KEY: &str = "legacy.active_area_index";

/// Where [`area_for_calculation`] took its answer from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AreaSource {
    /// The project dialog's active-area number.
    Header,
    /// The area stored with the last [`spri_model::Results`].
    Run,
    /// [`ACTIVE_AREA_KEY`] written before the run snapshot existed.
    Legacy,
    /// The first drawn area (no stored choice).
    First,
}

/// Resolve the area of a calculation with one documented precedence.
fn resolve_for_calculation(project: &Project) -> Option<(usize, AreaSource)> {
    if project.design_areas.is_empty() {
        return None;
    }
    // 1. Project-dialog choice.
    let configured = project.header.active_area_number.trim();
    if !configured.is_empty() {
        if let Some(index) = project
            .design_areas
            .iter()
            .position(|area| area.number.trim().eq_ignore_ascii_case(configured))
        {
            return Some((index, AreaSource::Header));
        }
    }
    // 2. The area the stored run used.
    if let Some(index) = stored_run_area_index(project) {
        return Some((index, AreaSource::Run));
    }
    // 3. Index written by calculations before the run snapshot.
    if let Some(index) = project
        .legacy
        .get(ACTIVE_AREA_KEY)
        .and_then(|value| value.as_u64())
        .map(|index| index as usize)
        .filter(|index| *index < project.design_areas.len())
    {
        return Some((index, AreaSource::Legacy));
    }
    // 4. First drawn area.
    Some((0, AreaSource::First))
}

/// Index of the area the **next** calculation/edit uses (Wirkfläche).
///
/// Used only by `SPRI_CALC`, `SPRI_SCHLUESSEL`, `SPRI_AREA_TOGGLE` and the
/// hydrant dialog:
///
/// 1. `header.active_area_number` when it names an existing area;
/// 2. the area the stored run used (snapshot, then legacy index);
/// 3. the legacy [`ACTIVE_AREA_KEY`] index;
/// 4. the first drawn area.
///
/// `None` only when the drawing has no design area.
pub fn area_for_calculation(project: &Project) -> Option<usize> {
    resolve_for_calculation(project).map(|(index, _)| index)
}

/// `true` when several areas exist and [`area_for_calculation`] fell back to
/// the first one because no choice was stored.
pub(crate) fn area_for_calculation_is_fallback(project: &Project) -> bool {
    project.design_areas.len() > 1
        && matches!(
            resolve_for_calculation(project),
            Some((_, AreaSource::First))
        )
}

/// Index of the area the **stored results** belong to (Wirkfläche).
///
/// Every output of stored results (panel, results window, HTML/PDF/XLSX
/// report, diagram, density table, design check and dry summaries) uses this:
/// the run snapshot's area when the record has one, else
/// [`area_for_calculation`] for old records.
pub fn area_of_results(project: &Project) -> Option<usize> {
    stored_run_area_index(project).or_else(|| area_for_calculation(project))
}

/// Area index stored with the results, if that area still exists.
fn stored_run_area_index(project: &Project) -> Option<usize> {
    let run = project.results.as_ref()?.run.as_ref()?;
    match run.active_area_id {
        Some(id) => project.design_areas.iter().position(|area| area.id == id),
        None => run
            .active_area_index
            .filter(|index| *index < project.design_areas.len()),
    }
}

/// Design area at `index`.
pub fn design_area_at(project: &Project, index: usize) -> Option<&spri_model::DesignArea> {
    project.design_areas.get(index)
}

/// The area the next calculation/edit uses, or `None` without areas.
pub fn design_area_for_calculation(project: &Project) -> Option<&spri_model::DesignArea> {
    area_for_calculation(project).and_then(|index| design_area_at(project, index))
}

/// The area the stored results belong to, or `None` without areas.
pub fn design_area_of_results(project: &Project) -> Option<&spri_model::DesignArea> {
    area_of_results(project).and_then(|index| design_area_at(project, index))
}

/// Presentation number of the area the next calculation/edit uses.
pub fn area_for_calculation_number(project: &Project) -> Option<String> {
    design_area_for_calculation(project)
        .filter(|area| !area.number.trim().is_empty())
        .map(|area| area.number.clone())
}

/// Presentation number of the area the stored results belong to.
pub fn area_of_results_number(project: &Project) -> Option<String> {
    design_area_of_results(project)
        .filter(|area| !area.number.trim().is_empty())
        .map(|area| area.number.clone())
}

/// Method text printed with the delivery-time result.
pub fn delivery_method() -> &'static str {
    t("dry.delivery_method")
}

/// Assumptions printed with the delivery-time result.
pub fn delivery_assumptions() -> &'static str {
    t("dry.delivery_assumptions")
}

/// Result of the dry/pre-action volume and water-delivery check.
#[derive(Debug, Clone, PartialEq)]
pub struct SystemSummary {
    /// Selected system type (Anlagenart).
    pub system: SystemType,
    /// Design area (Wirkfläche) the stored run used, m² (header fallback).
    pub design_area_m2: f64,
    /// Design density the stored run used, mm/min (header fallback).
    pub design_density_mm_min: f64,
    /// Design-area factor (1.0 = no increase).
    pub area_factor: f64,
    /// Design area after the standard's increase, m².
    pub effective_design_area_m2: f64,
    /// Clause/source of the area factor.
    pub area_clause: &'static str,
    /// Required design flow `density × effective area`, l/min.
    pub required_design_flow_l_min: Option<f64>,
    /// Pipe volume downstream of the dry/pre-action valve (dry systems only).
    pub volume: Option<VolumeSummary>,
    /// Flow time from the feed point along the critical path, s
    /// (`Σ L_i / v_i` with the solver's local pipe velocity).
    ///
    /// Computed for **every** system when stored results exist: the
    /// flow time has no system-type gate. The
    /// report prints it on the cover and in the system block for every system.
    ///
    pub flow_time_s: Option<f64>,
    /// End node of [`SystemSummary::flow_time_s`] (the node with the largest
    /// arrival time).
    pub flow_time_node: Option<spri_model::NodeId>,
    /// Water-delivery-time check (dry/pre-action systems only).
    pub delivery: Option<DeliverySummary>,
    /// Method/assumptions/endpoint notes for the report.
    pub notes: Vec<String>,
    /// Standard-limit warnings (volume, delivery time).
    pub warnings: Vec<String>,
    /// The delivery-time part of [`Self::warnings`] (no time, limit
    /// exceeded, open-sprinkler count, air beyond the valve table).
    pub delivery_warnings: Vec<String>,
}

/// Pipe-network volume downstream of the dry/pre-action alarm valve.
#[derive(Debug, Clone, PartialEq)]
pub struct VolumeSummary {
    /// Water volume of all downstream pipes, m³.
    pub volume_m3: f64,
    /// Same volume in litres.
    pub volume_l: f64,
    /// Standard volume guidance/limit in m³ (`None` = no numeric limit).
    pub limit_m3: Option<f64>,
    /// Clause/source of the volume limit.
    pub limit_clause: &'static str,
    /// Whether the volume exceeds the standard limit/guidance.
    pub exceeded: bool,
}

/// Water-delivery-time design check (from the stored simulation).
#[derive(Debug, Clone, PartialEq)]
pub struct DeliverySummary {
    /// Valve trip time, s from the opening of the heads.
    pub trip_s: f64,
    /// Transit time from the trip to the last first water, s.
    pub transit_s: f64,
    /// Water delivery time (first water at the last open head), s.
    pub delivery_s: f64,
    /// Number of initially open sprinklers in the run.
    pub open_sprinklers: usize,
    /// Number of initially open sprinklers the standard asks for.
    pub required_open: usize,
    /// The designer selected the open sprinklers.
    pub heads_selected: bool,
    /// First water per open head, s.
    pub heads: Vec<(spri_model::EmitterId, f64)>,
    /// Standard limit, s.
    pub limit_s: f64,
    /// Clause/source of the time limit.
    pub limit_clause: &'static str,
    /// Standard end point and how it relates to the calculated first water.
    pub endpoint: &'static str,
    /// Whether the computed time exceeds the standard limit.
    pub exceeded: bool,
    /// Supervisory air pressure at the start, bar gauge.
    pub air_gauge_bar: f64,
    /// Whether the air pressure is the valve's minimum.
    pub air_from_valve: bool,
    /// Static water pressure at the valve, bar gauge.
    pub static_at_valve_bar: f64,
    /// Valve differential trip ratio (water : air).
    pub trip_ratio: f64,
    /// Air pressure at which the valve trips, bar gauge.
    pub trip_gauge_bar: f64,
    /// Whether the accelerator tripped the valve.
    pub tripped_by_accelerator: bool,
    /// Dry valve model label.
    pub valve: String,
}

/// System summary for the active drawing using the settings the run used.
///
/// A solved record describes its own run; records without a
/// [`spri_model::RunSnapshot`] fall back to the live project settings once.
pub fn summary(project: &Project) -> SystemSummary {
    summary_with(project, run_header(project), &run_settings(project))
}

/// Plugin settings the stored run used, falling back to
/// [`settings_of`](crate::setup::command::settings_of) for old records.
pub(crate) fn run_settings(project: &Project) -> PluginSettings {
    let mut settings = crate::setup::command::settings_of(project);
    let Some(run) = project
        .results
        .as_ref()
        .and_then(|results| results.run.as_ref())
    else {
        return settings;
    };
    if let Some(standard) = setting_from_slug::<Standard>(&run.standard) {
        settings.standard = standard;
    }
    if let Some(system) = setting_from_slug::<SystemType>(&run.system_type) {
        settings.system = system;
    }
    if let Some(mode) =
        setting_from_slug::<crate::setup::dialog::CalculationMode>(&run.calculation_mode)
    {
        settings.calculation_mode = mode;
    }
    if let Some(accelerator) = run.dry_accelerator {
        settings.dry_accelerator = accelerator;
    }
    settings
}

/// The project header the stored run read: the snapshot when the
/// results carry one, else the live header (old records, or no results yet,
/// where it is what the next calculation would read).
///
/// The one source for every calculation input an output of stored results
/// prints: hazard class, design density/area, duration, hose allowance,
/// fluid, friction law and C value. Cover text (addresses, names, dates) is
/// presentation and stays live.
pub(crate) fn run_header(project: &Project) -> &ProjectHeader {
    project
        .results
        .as_ref()
        .and_then(|results| results.run.as_ref())
        .and_then(|run| run.header.as_ref())
        .unwrap_or(&project.header)
}

/// Hazard class the stored run used (`None` without results).
pub fn run_hazard_class(project: &Project) -> Option<&str> {
    project
        .results
        .as_ref()
        .map(|_| run_header(project).hazard_class.as_str())
}

/// Friction law the stored run used, see [`run_header`].
pub(crate) fn run_friction_method(project: &Project) -> spri_model::FrictionMethod {
    run_header(project).friction_method
}

/// Project-wide Hazen–Williams C default the stored run used,
/// see [`run_header`]. The solver adds its own 120 fallback when it is unset.
pub(crate) fn run_c_value_default(project: &Project) -> f64 {
    run_header(project).c_value_default
}

/// Standard the stored run used (else the live project settings once).
pub(crate) fn run_standard(project: &Project) -> Standard {
    run_settings(project).standard
}

/// Calculation mode the stored run used (else the live settings once).
pub(crate) fn run_calculation_mode(project: &Project) -> crate::setup::dialog::CalculationMode {
    run_settings(project).calculation_mode
}

/// Stable serde slug of a settings value (`spri-model` must not know the
/// plugin enums, so the snapshot stores their `kebab-case` serde form).
pub(crate) fn setting_slug<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// Parse a slug written by [`setting_slug`]. Empty/unknown slugs mean "not
/// stored" so old records keep the live value.
fn setting_from_slug<T: serde::de::DeserializeOwned>(slug: &str) -> Option<T> {
    if slug.trim().is_empty() {
        return None;
    }
    serde_json::from_value(serde_json::Value::String(slug.to_string())).ok()
}

/// Snapshot of the settings and design area a calculation used.
pub(crate) fn run_snapshot(
    project: &Project,
    settings: &PluginSettings,
    area_index: Option<usize>,
) -> spri_model::RunSnapshot {
    let area = area_index.and_then(|index| project.design_areas.get(index));
    spri_model::RunSnapshot {
        calculation_mode: setting_slug(&settings.calculation_mode),
        system_type: setting_slug(&settings.system),
        valve_kind: Some(crate::calc::live_valve_kind(project)),
        dry_accelerator: Some(settings.dry_accelerator),
        dry_air_pressure_bar: None,
        standard: setting_slug(&settings.standard),
        active_area_id: area.map(|area| area.id),
        active_area_number: area.map(|area| area.number.clone()).unwrap_or_default(),
        active_area_index: area_index,
        header: Some(project.header.clone()),
        tables_hash: Some(project.tables.content_hash()),
    }
}

/// System summary for explicit header/settings (pure; used by the report and
/// by tests).
pub fn summary_with(
    project: &Project,
    header: &ProjectHeader,
    settings: &PluginSettings,
) -> SystemSummary {
    let units = crate::units::current();
    let system = settings.system;
    let (area_factor, area_clause) = area_factor_and_clause(settings.standard, system);
    // Outputs of stored results describe the area the run used; a record
    // without results uses the calculation choice.
    // Area and density always come from that same area; the project header is
    // the final value fallback.
    let active = design_area_of_results(project);
    let design_area_m2 = active
        .map(|area| area.area_m2)
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(header.design_area_m2)
        .max(0.0);
    let design_density_mm_min = active
        .map(|area| area.target_density_mm_min)
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(header.design_density_mm_min);
    let effective_design_area_m2 = design_area_m2 * area_factor;
    let required_design_flow_l_min = (design_density_mm_min > 0.0
        && effective_design_area_m2 > 0.0)
        .then_some(design_density_mm_min * effective_design_area_m2);

    let dry_like = matches!(system, SystemType::Dry | SystemType::PreAction);
    // Flow time is a property of the solved network, not of the system type:
    // it is calculated for every project. The
    // dry-specific volume/trip check below stays dry-only.
    let flow_time = critical_path_transit_s(project);
    let flow_time_s = flow_time.map(|(seconds, _)| seconds);
    let flow_time_node = flow_time.map(|(_, node)| node);
    let volume = dry_like.then(|| volume_summary(project, settings.standard, settings));
    let record = project
        .results
        .as_ref()
        .and_then(|results| results.delivery.as_ref());
    let delivery = dry_like
        .then(|| delivery_summary(project, header, settings, design_density_mm_min, record))
        .flatten();

    let mut warnings = Vec::new();
    let mut delivery_warnings = Vec::new();
    // Every delivery result carries the disclaimer first: unlike the
    // Hazen–Williams calculation it has no baseline and is unverified.
    if dry_like && record.is_some() {
        delivery_warnings.push(t("dry.delivery_unverified").to_string());
    }
    if let Some(volume) = &volume {
        if volume.exceeded {
            let limit = volume
                .limit_m3
                .map(|limit| {
                    tf(
                        "dry.m",
                        &[("limit", &units.format(Quantity::Volume, limit, 2))],
                    )
                })
                .unwrap_or_else(|| t("dry.the_standard").to_string());
            warnings.push(tf(
                "dry.dry_system_volume_m_l",
                &[
                    (
                        "volume_m3",
                        &units.format(Quantity::Volume, volume.volume_m3, 2),
                    ),
                    ("volume_l", &format!("{:.0}", volume.volume_l)),
                    ("limit", &limit),
                    ("limit_clause", &volume.limit_clause),
                ],
            ));
        }
    }
    if let Some(delivery) = &delivery {
        if delivery.exceeded {
            delivery_warnings.push(tf(
                "dry.water_delivery_time_s_exceeds",
                &[
                    ("delivery_s", &format!("{:.0}", delivery.delivery_s)),
                    ("limit_s", &format!("{:.0}", delivery.limit_s)),
                    ("limit_clause", &delivery.limit_clause),
                ],
            ));
        }
    }
    if dry_like {
        if volume
            .as_ref()
            .is_some_and(|volume| volume.volume_m3 <= 0.0)
        {
            warnings.push(t("dry.dry_system_volume_is_0").to_string());
        }
        if delivery.is_none() && volume.as_ref().is_some_and(|volume| volume.volume_m3 > 0.0) {
            delivery_warnings.push(delivery_missing_reason(project, record));
        }
        if let Some(delivery) = &delivery {
            if delivery.open_sprinklers != delivery.required_open {
                delivery_warnings.push(tf(
                    "dry.open_count_differs",
                    &[
                        ("count", &delivery.open_sprinklers),
                        ("required", &delivery.required_open),
                        ("clause", &delivery.limit_clause),
                    ],
                ));
            }
            if delivery.air_from_valve && record.is_some_and(|record| record.air_beyond_table) {
                delivery_warnings.push(tf(
                    "dry.air_beyond_valve_table",
                    &[(
                        "static",
                        &units.format(Quantity::Pressure, delivery.static_at_valve_bar, 2),
                    )],
                ));
            }
        }
    }
    warnings.extend(delivery_warnings.iter().cloned());

    let mut notes = Vec::new();
    match system {
        SystemType::Dry | SystemType::PreAction => {
            notes.push(delivery_method().to_string());
            notes.push(tf("dry.assumptions", &[("text", &delivery_assumptions())]));
            if let Some(delivery) = &delivery {
                notes.push(delivery_inputs_note(delivery));
                notes.push(if delivery.heads_selected {
                    tf(
                        "dry.heads_selected",
                        &[("count", &delivery.open_sprinklers)],
                    )
                } else {
                    tf(
                        "dry.heads_automatic",
                        &[("count", &delivery.open_sprinklers)],
                    )
                });
                notes.push(delivery.endpoint.to_string());
                if settings.standard == Standard::Nfpa {
                    notes.push(t("dry.nfpa_listed_program").to_string());
                }
            }
        }
        SystemType::Deluge => notes.push(t("dry.deluge_all_open_nozzles_sprinklers").to_string()),
        _ => {}
    }

    SystemSummary {
        system,
        design_area_m2,
        design_density_mm_min,
        area_factor,
        effective_design_area_m2,
        area_clause,
        required_design_flow_l_min,
        volume,
        flow_time_s,
        flow_time_node,
        delivery,
        notes,
        warnings,
        delivery_warnings,
    }
}

/// Apply the system-type semantics to the gathered model.
///
/// Called from the gather step (`calc/mod.rs`). Deluge systems need a single
/// simultaneous-open area, so several drawn areas are merged; dry/pre-action
/// do not mutate the model here (the area increase is a report/check value and
/// must not compound across runs).
pub fn apply_to_project(project: &mut Project) {
    // The drawing's own stored settings, never another drawing's session state.
    let settings = crate::setup::command::settings_of(project);
    if matches!(settings.system, SystemType::Deluge) {
        merge_areas_for_deluge(project);
    }
}

/// Merge every design area into the first one (deluge: all open heads flow).
///
/// Only the first area's number/label/design values survive; all members are
/// kept. Emitters that pointed at a removed area are re-pointed at the kept
/// one. No-op for zero or one area.
pub fn merge_areas_for_deluge(project: &mut Project) {
    if project.design_areas.len() <= 1 {
        return;
    }
    let first_id = project.design_areas[0].id;
    let mut members: BTreeSet<_> = BTreeSet::new();
    for area in &project.design_areas {
        members.extend(area.members.iter().copied());
    }
    project.design_areas[0].members = members.into_iter().collect();
    project.design_areas.truncate(1);
    for emitter in project.network.emitters.values_mut() {
        if emitter.design_area.is_some() {
            emitter.design_area = Some(first_id);
        }
    }
}

/// Design-area factor and its clause for one standard/system pairing.
fn area_factor_and_clause(standard: Standard, system: SystemType) -> (f64, &'static str) {
    match (standard, system) {
        (_, SystemType::Wet)
        | (_, SystemType::Deluge)
        | (_, SystemType::TailEnd)
        | (_, SystemType::Hydrant) => (1.0, t("dry.no_design_area_increase")),
        (Standard::Nfpa, SystemType::Dry) | (Standard::Nfpa, SystemType::PreAction) => {
            (1.30, t("dry.nfpa_13_2025_19_2"))
        }
        // VdS Table 6.01 already has a separate dry column (OH1 72 → 90 m²,
        // i.e. 1.25×). The project dialog pre-fills that column, so applying
        // 1.25 again would double-count.
        (Standard::Vds, SystemType::Dry) => (1.0, t("dry.vds_cea_4001_table_6")),
        (Standard::Vds, SystemType::PreAction) => (1.0, t("dry.vds_cea_4001_table_6_2")),
        (Standard::Fm, SystemType::Dry) | (Standard::Fm, SystemType::PreAction) => {
            (1.0, t("dry.fm_ds_2_0_2"))
        }
        _ => (1.0, t("dry.no_design_area_increase")),
    }
}

/// Volume of all pipes downstream of the dry/pre-action valve.
fn volume_summary(
    project: &Project,
    standard: Standard,
    settings: &PluginSettings,
) -> VolumeSummary {
    let volume_m3 = downstream_volume_m3(project, standard.label());
    let (limit_m3, limit_clause) = volume_limit(standard, settings.dry_accelerator);
    let exceeded = limit_m3.is_some_and(|limit| volume_m3 > limit);
    VolumeSummary {
        volume_m3,
        volume_l: volume_m3 * 1000.0,
        limit_m3,
        limit_clause,
        exceeded,
    }
}

/// `Σ π/4 · d² · L` over the pipes downstream of a dry alarm valve.
///
/// Without a dry valve in the model the whole network is treated as
/// downstream (the drawing is the dry system). A pipe counts when either end
/// is reachable from the valve's downstream node.
///
/// The diameter is the calculation's one resolution (model value → selected
/// series row → catalog); a selected series without a
/// row contributes no volume — never a built-in-table fallback.
fn downstream_volume_m3(project: &Project, standard: &str) -> f64 {
    let network = &project.network;
    let starts = dry_valve_downstream_nodes(project);
    let reached = reachable_nodes(project, &starts);
    let mut volume = 0.0;
    for pipe in network.pipes.values() {
        if !starts.is_empty() && !reached.contains(&pipe.from) && !reached.contains(&pipe.to) {
            continue;
        }
        let Some(diameter_m) = spri_calc::pipe_inner_diameter_mm(standard, &project.tables, pipe)
            .map(|mm| mm / 1000.0)
        else {
            continue;
        };
        if diameter_m <= 0.0 || !pipe.length.m().is_finite() {
            continue;
        }
        volume += std::f64::consts::FRAC_PI_4 * diameter_m * diameter_m * pipe.length.m();
    }
    volume
}

/// The smallest pipe flow that counts as flow, m³/s:
/// [`spri_calc::NO_FLOW_RELATIVE`] of the largest stored pipe flow (0.001 l/min on a 1000 l/min main, far below any
/// open sprinkler). Pipes to closed sprinklers keep only solver noise
/// (|Q| ≈ 1e-13…1e-8 of the main); taken as flow, their `L/v` gave flow times
/// of 10^13 s. The calculation follows only flowing
/// pipes. The one definition for the flow-time walk and the flow-time column.
pub fn flow_floor_m3_s(project: &Project) -> f64 {
    project
        .results
        .as_ref()
        .map(|results| {
            results
                .pipe
                .values()
                .map(|result| result.flow.m3_s().abs())
                .filter(|flow| flow.is_finite())
                .fold(0.0_f64, f64::max)
        })
        .unwrap_or(0.0)
        * spri_calc::NO_FLOW_RELATIVE
}

/// Per-node water-front arrival times `Σ L_i / v_i` from the feed points, s.
///
/// `v_i` is the solver's stored local pipe velocity
/// ([`spri_model::results::PipeResult::velocity_m_s`], magnitude), so the
/// diameter is not needed here; `L_i` is the geometric pipe length
/// (`Pipe::length`, fittings excluded). The walk follows the solved flow
/// direction from every supply and takes the longest path. Used once for the summary
/// and once for the report's pipe-table flow-time column.
///
///
/// Empty without stored pipe results, without supplies, or when no pipe
/// carries flow.
pub fn flow_arrival_times_s(
    project: &Project,
) -> std::collections::BTreeMap<spri_model::NodeId, f64> {
    let mut distance: std::collections::BTreeMap<spri_model::NodeId, f64> =
        std::collections::BTreeMap::new();
    let Some(results) = project.results.as_ref() else {
        return distance;
    };
    let network = &project.network;
    let flow_floor_m3_s = flow_floor_m3_s(project);
    let mut edges: Vec<(spri_model::NodeId, spri_model::NodeId, f64)> = Vec::new();
    for pipe in network.pipes.values() {
        let Some(result) = results.pipe.get(&pipe.id) else {
            continue;
        };
        let flow_m3_s = result.flow.m3_s();
        let length_m = pipe.length.m();
        let velocity_m_s = result.velocity_m_s.abs();
        // Only pipes without a solved flow have no travel time. A zero-length
        // ideal connector (or a zero stored velocity) is a 0-second edge: the
        // solver keeps it between real pipes.
        if !flow_m3_s.is_finite() || flow_m3_s.abs() <= flow_floor_m3_s {
            continue;
        }
        let seconds = if !velocity_m_s.is_finite()
            || velocity_m_s <= 0.0
            || !length_m.is_finite()
            || length_m <= 0.0
        {
            0.0
        } else {
            length_m / velocity_m_s
        };
        let (from, to) = if flow_m3_s > 0.0 {
            (pipe.from, pipe.to)
        } else {
            (pipe.to, pipe.from)
        };
        edges.push((from, to, seconds));
    }
    if edges.is_empty() {
        return distance;
    }

    // Longest-path relaxation from the feed points. The iteration bound keeps
    // a (physically impossible) directed cycle from spinning; a normal tree or
    // ring converges in at most `nodes` passes.
    for supply in network.supplies.values() {
        distance.insert(supply.node, 0.0);
    }
    if distance.is_empty() {
        return distance;
    }
    for _ in 0..=network.nodes.len() {
        let mut changed = false;
        for (from, to, seconds) in &edges {
            let Some(base) = distance.get(from).copied() else {
                continue;
            };
            let candidate = base + seconds;
            let improved = distance
                .get(to)
                .map_or(true, |current| candidate > *current + 1e-12);
            if improved {
                distance.insert(*to, candidate);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    distance
}

/// Critical-path flow time and its end node: the largest arrival time in
/// [`flow_arrival_times_s`].
///
/// Returns `None` without stored pipe results or when no pipe carries flow.
fn critical_path_transit_s(project: &Project) -> Option<(f64, spri_model::NodeId)> {
    flow_arrival_times_s(project)
        .into_iter()
        .filter(|(_, seconds)| seconds.is_finite() && *seconds > 0.0)
        .max_by(|left, right| left.1.total_cmp(&right.1))
        .map(|(node, seconds)| (seconds, node))
}

/// Downstream nodes of all dry alarm valves; empty when no dry valve exists.
fn dry_valve_downstream_nodes(project: &Project) -> Vec<spri_model::NodeId> {
    project
        .network
        .valves
        .values()
        .filter(|valve| valve.kind == ValveKind::DryAlarm)
        .filter_map(|valve| valve.to.or(valve.from))
        .collect()
}

/// Nodes reachable from `starts` over the pipe graph (undirected BFS).
fn reachable_nodes(
    project: &Project,
    starts: &[spri_model::NodeId],
) -> BTreeSet<spri_model::NodeId> {
    let mut reached: BTreeSet<_> = starts.iter().copied().collect();
    if starts.is_empty() {
        return reached;
    }
    let mut queue: Vec<_> = starts.to_vec();
    while let Some(node) = queue.pop() {
        for pipe in project.network.pipes.values() {
            let next = if pipe.from == node {
                pipe.to
            } else if pipe.to == node {
                pipe.from
            } else {
                continue;
            };
            if reached.insert(next) {
                queue.push(next);
            }
        }
    }
    reached
}

/// Volume guidance/limit per standard.
fn volume_limit(standard: Standard, accelerator: bool) -> (Option<f64>, &'static str) {
    match standard {
        Standard::Vds => (
            Some(if accelerator { 4.0 } else { 1.5 }),
            if accelerator {
                t("dry.vds_cea_4001_table_10")
            } else {
                t("dry.vds_cea_4001_table_10_2")
            },
        ),
        Standard::Nfpa => (
            Some(if accelerator { 2.85 } else { 1.90 }),
            if accelerator {
                t("dry.nfpa_13_2025_8_2")
            } else {
                t("dry.nfpa_13_2025_8_2_2")
            },
        ),
        Standard::Fm => (None, t("dry.fm_ds_2_0_ds")),
    }
}

/// Delivery-time check from the stored simulation record (`None` when the
/// run has no record, the simulation failed or the water did not arrive).
fn delivery_summary(
    project: &Project,
    header: &ProjectHeader,
    settings: &PluginSettings,
    design_density_mm_min: f64,
    record: Option<&DeliveryRecord>,
) -> Option<DeliverySummary> {
    let record = record.filter(|record| record.error.is_none())?;
    let delivery_s = record.delivery_s?;
    let heads = record
        .heads
        .iter()
        .map(|head| head.first_water_s.map(|time| (head.emitter, time)))
        .collect::<Option<Vec<_>>>()?;
    let hazard = run_hazard_class(project).unwrap_or(&header.hazard_class);
    let (required_open, limit_s, limit_clause, endpoint) = delivery_requirement(
        settings.standard,
        settings.system,
        hazard,
        design_density_mm_min,
    );
    let valve = setting_from_slug::<super::dry_valves::DryValve>(&record.valve)
        .map(|valve| valve.label().to_string())
        .unwrap_or_else(|| record.valve.clone());
    Some(DeliverySummary {
        trip_s: record.trip_s.unwrap_or(0.0),
        transit_s: record.transit_s.unwrap_or(0.0),
        delivery_s,
        open_sprinklers: heads.len(),
        required_open,
        heads_selected: record.heads_selected,
        heads,
        limit_s,
        limit_clause,
        endpoint,
        exceeded: delivery_s > limit_s,
        air_gauge_bar: record.air_gauge_bar,
        air_from_valve: record.air_from_valve,
        static_at_valve_bar: record.static_at_valve_bar,
        trip_ratio: record.trip_ratio,
        trip_gauge_bar: record.trip_gauge_bar,
        tripped_by_accelerator: record.tripped_by_accelerator,
        valve,
    })
}

/// Why a dry/pre-action run shows no delivery time.
fn delivery_missing_reason(project: &Project, record: Option<&DeliveryRecord>) -> String {
    match record {
        None if project.results.is_some() => t("dry.delivery_recalculate").to_string(),
        None => t("dry.water_delivery_time_not_computed").to_string(),
        Some(DeliveryRecord {
            error: Some(error), ..
        }) => tf("dry.delivery_failed", &[("reason", error)]),
        Some(record) => tf(
            "dry.delivery_not_reached",
            &[("limit_s", &format!("{:.0}", record.time_limit_s))],
        ),
    }
}

/// The run's valve, air and trip figures as one report note.
fn delivery_inputs_note(delivery: &DeliverySummary) -> String {
    let units = crate::units::current();
    let pressure = |bar: f64| units.format(Quantity::Pressure, bar, 2);
    tf(
        "dry.delivery_inputs",
        &[
            ("valve", &delivery.valve),
            ("ratio", &format!("{:.2}", delivery.trip_ratio)),
            ("static", &pressure(delivery.static_at_valve_bar)),
            ("air", &pressure(delivery.air_gauge_bar)),
            (
                "air_source",
                &if delivery.air_from_valve {
                    t("dry.air_from_valve")
                } else {
                    t("dry.air_entered")
                },
            ),
            ("trip_pressure", &pressure(delivery.trip_gauge_bar)),
            (
                "trip_by",
                &if delivery.tripped_by_accelerator {
                    t("dry.tripped_by_accelerator")
                } else {
                    t("dry.tripped_by_differential")
                },
            ),
        ],
    )
}

/// Time the simulation may run before it gives up, s.
const DELIVERY_MAX_TIME_S: f64 = 600.0;

/// Runs the water-delivery-time simulation for a solved dry/pre-action
/// project (`None` for other systems), with the `selected` sprinklers open;
/// none selected = the standard's count by the remote-branch-line rule.
/// Reads the run's header; the dry valve, air and accelerator come from
/// `settings`. Run by `SPRI_DELIVERY`, separately from the calculation.
pub(crate) fn calculate_delivery(
    project: &Project,
    settings: &PluginSettings,
    selected: &[spri_model::EmitterId],
) -> Option<DeliveryRecord> {
    use spri_calc::delivery::{
        delivery_input, simulate, Accelerator, DeliverySettings, GasSpec, Numerics, OpenHeads,
        TripCriterion, TripSpec,
    };
    if !matches!(settings.system, SystemType::Dry | SystemType::PreAction) {
        return None;
    }
    let header = run_header(project);
    let density = design_area_of_results(project)
        .map(|area| area.target_density_mm_min)
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(header.design_density_mm_min);
    let (open_heads, _, _, _) = delivery_requirement(
        settings.standard,
        settings.system,
        &header.hazard_class,
        density,
    );
    let accelerator = settings
        .dry_accelerator
        .then_some(match settings.dry_accelerator_method {
            super::dry_valves::AcceleratorMethod::PressureDrop => Accelerator::PressureDrop {
                drop_pa: settings.dry_accelerator_drop_bar * 1.0e5,
                delay_s: settings.dry_accelerator_delay_s,
            },
            super::dry_valves::AcceleratorMethod::FixedTime => Accelerator::Time {
                trip_s: settings.dry_accelerator_time_s,
            },
        });
    let mut record = DeliveryRecord {
        valve: setting_slug(&settings.dry_valve),
        time_limit_s: DELIVERY_MAX_TIME_S,
        heads_selected: !selected.is_empty(),
        ..DeliveryRecord::default()
    };
    let opts = crate::calc::calc_options_for_results(project);
    let delivery_settings = DeliverySettings {
        open_heads: if selected.is_empty() {
            OpenHeads::Remote(open_heads)
        } else {
            OpenHeads::Selected(selected.to_vec())
        },
        // Air pressure and trip ratio follow from the static pressure at the
        // valve, known once the network is extracted.
        gas: GasSpec::air(0.0),
        trip: TripSpec {
            criterion: TripCriterion::Ratio(1.0),
            accelerator,
        },
        numerics: Numerics {
            max_time_s: DELIVERY_MAX_TIME_S,
            ..Numerics::default()
        },
    };
    let mut prepared = match delivery_input(project, &opts, &delivery_settings) {
        Ok(prepared) => prepared,
        Err(error) => {
            record.error = Some(error.to_string());
            return Some(record);
        }
    };
    let static_bar = prepared.input.static_at_valve_pa() / 1.0e5;
    let trip_ratio = settings.dry_valve.trip_ratio(static_bar);
    let (air_gauge_bar, air_beyond_table) = if settings.dry_air_auto {
        let minimum = settings.dry_valve.minimum_air(static_bar);
        (minimum.gauge_bar, minimum.beyond_table)
    } else {
        (settings.dry_air_gauge_bar, false)
    };
    prepared.input.gas = GasSpec::air(air_gauge_bar * 1.0e5);
    prepared.input.trip.criterion = TripCriterion::Ratio(trip_ratio);
    record.static_at_valve_bar = static_bar;
    record.trip_ratio = trip_ratio;
    record.air_gauge_bar = air_gauge_bar;
    record.air_from_valve = settings.dry_air_auto;
    record.air_beyond_table = air_beyond_table;
    record.trip_gauge_bar = prepared.input.trip_pressure_pa() / 1.0e5;
    let result = match crate::profile::timed("calc_delivery_time", || simulate(&prepared.input)) {
        Ok(result) => result,
        Err(error) => {
            record.error = Some(error.to_string());
            return Some(record);
        }
    };
    record.dry_volume_m3 = result.dry_volume_m3;
    record.trip_s = result.trip_s;
    record.tripped_by_accelerator = result.tripped_by_accelerator;
    record.delivery_s = result.delivery_s;
    record.transit_s = result.transit_s;
    record.heads = prepared
        .open_emitters
        .iter()
        .zip(&prepared.input.open_heads)
        .zip(&result.heads)
        .map(|((&emitter, head), arrival)| DeliveryHead {
            emitter,
            k_l_min_bar: head.k_l_min_bar,
            first_water_s: arrival.first_water_s,
        })
        .collect();
    Some(record)
}

/// The open-sprinkler count and its clause the run's standard and hazard ask
/// for (NFPA 13 Table 8.2.4.3.2, FM DS 2-0, VdS 1).
pub(crate) fn required_open_heads(project: &Project) -> (usize, &'static str) {
    let settings = run_settings(project);
    let header = run_header(project);
    let density = design_area_of_results(project)
        .map(|area| area.target_density_mm_min)
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(header.design_density_mm_min);
    let (count, _, clause, _) = delivery_requirement(
        settings.standard,
        settings.system,
        &header.hazard_class,
        density,
    );
    (count, clause)
}

/// Open-sprinkler count, time limit, clause and end point per standard.
fn delivery_requirement(
    standard: Standard,
    system: SystemType,
    hazard: &str,
    design_density_mm_min: f64,
) -> (usize, f64, &'static str, &'static str) {
    let hazard = hazard.to_ascii_uppercase();
    match standard {
        Standard::Nfpa => {
            let (open, limit, clause) = nfpa_open_and_limit(&hazard);
            (open, limit, clause, t("dry.stop_when_the_design_pressure"))
        }
        Standard::Vds => {
            let limit = if design_density_mm_min <= 5.0 {
                90.0
            } else {
                60.0
            };
            (
                1,
                limit,
                t("dry.vds_cea_4001_10_2"),
                t("dry.stop_at_first_water_at"),
            )
        }
        Standard::Fm => {
            let (open, limit, clause) = fm_open_and_limit(&hazard, system);
            (open, limit, clause, t("dry.stop_when_the_pressure_at"))
        }
    }
}

/// NFPA 13-2025 Table 8.2.4.3.2: hazard → open heads and limit.
fn nfpa_open_and_limit(hazard: &str) -> (usize, f64, &'static str) {
    if hazard.contains("DWELL") {
        (1, 15.0, t("dry.nfpa_13_2025_table_8"))
    } else if hazard.contains("HHP") || hazard.contains("HHS") || hazard.contains("HIGH") {
        (4, 40.0, t("dry.nfpa_13_2025_table_8_2"))
    } else if hazard.contains("EH") {
        (4, 45.0, t("dry.nfpa_13_2025_table_8_3"))
    } else if hazard.contains("OH") {
        (2, 50.0, t("dry.nfpa_13_2025_table_8_4"))
    } else if hazard.contains("LH") {
        (1, 60.0, t("dry.nfpa_13_2025_table_8_5"))
    } else {
        (1, 60.0, t("dry.nfpa_13_2025_8_2_3"))
    }
}

/// FM DS 2-0 §2.2.1.11 / DS 3-26: occupancy → open heads and limit.
fn fm_open_and_limit(hazard: &str, system: SystemType) -> (usize, f64, &'static str) {
    if matches!(system, SystemType::Deluge) {
        return (1, 30.0, t("dry.fm_ds_2_0_2_2"));
    }
    if hazard.contains("HHP") || hazard.contains("HHS") || hazard.contains("HIGH") {
        (4, 40.0, t("dry.fm_ds_2_0_2_3"))
    } else if hazard.contains("OH") || hazard.contains("EH") {
        (2, 50.0, t("dry.fm_ds_2_0_2_4"))
    } else {
        (1, 60.0, t("dry.fm_ds_2_0_2_5"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_model::ids::{DesignAreaId, EmitterId, NodeId, PipeId, SupplyId, ValveId};
    use spri_model::network::SupplyKind;
    use spri_model::network::{Network, PipeRole};
    use spri_model::units::{Flow, Length, Pressure};
    use spri_model::{
        DesignArea, Emitter, EmitterKind, Node, Pipe, PipeResult, Results, Supply, Valve,
    };

    fn header_with(area_m2: f64, density_mm_min: f64) -> ProjectHeader {
        let mut header = ProjectHeader::with_water_defaults();
        header.design_area_m2 = area_m2;
        header.design_density_mm_min = density_mm_min;
        header.hazard_class = "OH1".to_string();
        header
    }

    fn settings_for(standard: Standard, system: SystemType) -> PluginSettings {
        PluginSettings {
            standard,
            system,
            ..PluginSettings::default()
        }
    }

    fn add_node(network: &mut Network, number: &str) -> NodeId {
        let id = NodeId::new();
        network.insert_node(Node::new(id, number));
        id
    }

    fn add_pipe(
        network: &mut Network,
        from: NodeId,
        to: NodeId,
        inner_diameter_mm: f64,
        length_m: f64,
    ) -> PipeId {
        let id = PipeId::new();
        let mut pipe = Pipe::new(id, "R1", from, to, PipeRole::Strangrohr);
        pipe.nominal_dn = inner_diameter_mm.round() as i32;
        pipe.inner_diameter = Length::from_mm(inner_diameter_mm);
        pipe.length = Length::from_m(length_m);
        network.insert_pipe(pipe);
        id
    }

    fn add_supply(network: &mut Network, node: NodeId, pressure_bar: f64) -> SupplyId {
        let id = SupplyId::new();
        let mut supply = Supply::new(id, "E0", node);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(pressure_bar));
        network.insert_supply(supply);
        id
    }

    fn add_sprinkler(network: &mut Network, node: NodeId, number: &str) -> EmitterId {
        let id = EmitterId::new();
        network.insert_emitter(Emitter::new(id, number, EmitterKind::Sprinkler, node));
        id
    }

    fn set_pipe_flow(project: &mut Project, pipe: PipeId, flow_l_min: f64) {
        // The solver stores the velocity magnitude; the flow time reads it
        // instead of deriving the diameter itself.
        let diameter_m = project.network.pipes[&pipe].inner_diameter.m();
        let area_m2 = std::f64::consts::PI * (diameter_m / 2.0).powi(2);
        let velocity_m_s = if area_m2 > 0.0 {
            (flow_l_min / 60_000.0).abs() / area_m2
        } else {
            0.0
        };
        let results = project
            .results
            .get_or_insert_with(|| Results::new("transit-test"));
        results.pipe.insert(
            pipe,
            PipeResult {
                flow: Flow::from_l_min(flow_l_min),
                velocity_m_s,
                friction_loss: Pressure::zero(),
                static_loss: Pressure::zero(),
                total_loss: Pressure::zero(),
            },
        );
    }

    #[test]
    fn dry_area_factor_follows_the_standard() {
        let project = Project::new();
        let header = header_with(100.0, 5.0);

        let nfpa_dry = summary_with(
            &project,
            &header,
            &settings_for(Standard::Nfpa, SystemType::Dry),
        );
        assert!((nfpa_dry.area_factor - 1.30).abs() < 1e-12);
        assert!((nfpa_dry.effective_design_area_m2 - 130.0).abs() < 1e-9);
        assert!((nfpa_dry.required_design_flow_l_min.unwrap() - 650.0).abs() < 1e-9);

        let vds_dry = summary_with(
            &project,
            &header,
            &settings_for(Standard::Vds, SystemType::Dry),
        );
        // The VdS dry area is already the enlarged column.
        assert!((vds_dry.area_factor - 1.0).abs() < 1e-12);
        assert!((vds_dry.effective_design_area_m2 - 100.0).abs() < 1e-9);

        // VdS pre-action uses the wet/pre-action column; NFPA increases it.
        let vds_preaction = summary_with(
            &project,
            &header,
            &settings_for(Standard::Vds, SystemType::PreAction),
        );
        assert!((vds_preaction.area_factor - 1.0).abs() < 1e-12);
        let nfpa_preaction = summary_with(
            &project,
            &header,
            &settings_for(Standard::Nfpa, SystemType::PreAction),
        );
        assert!((nfpa_preaction.area_factor - 1.30).abs() < 1e-12);

        let wet = summary_with(
            &project,
            &header,
            &settings_for(Standard::Nfpa, SystemType::Wet),
        );
        assert!((wet.area_factor - 1.0).abs() < 1e-12);
        assert!((wet.effective_design_area_m2 - 100.0).abs() < 1e-9);
        assert!(wet.volume.is_none());
        assert!(wet.delivery.is_none());
    }

    #[test]
    fn system_volume_of_two_pipes_matches_the_hand_calculation() {
        let mut network = Network::new();
        let a = add_node(&mut network, "N1");
        let b = add_node(&mut network, "N2");
        let c = add_node(&mut network, "N3");
        add_pipe(&mut network, a, b, 53.0, 10.0);
        add_pipe(&mut network, b, c, 82.5, 20.0);
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        project.network = network;
        spri_calc::augment_table_with_model_diameters(&project.network, &mut project.tables);

        let header = header_with(100.0, 5.0);
        let summary = summary_with(
            &project,
            &header,
            &settings_for(Standard::Vds, SystemType::Dry),
        );

        // The calculation's one diameter source: the project table (built-in
        // VdS table, DN50 = 53.0 mm, DN80 = 82.5 mm — F-03).
        // π/4 · (0.053²·10 + 0.0825²·20) = 0.128994 m³
        let expected =
            std::f64::consts::FRAC_PI_4 * (0.053_f64.powi(2) * 10.0 + 0.0825_f64.powi(2) * 20.0);
        let volume = summary.volume.expect("dry volume");
        assert!(
            (volume.volume_m3 - expected).abs() < 1e-12,
            "got {} expected {expected}",
            volume.volume_m3
        );
        assert!((volume.volume_l - expected * 1000.0).abs() < 1e-9);
        assert_eq!(volume.limit_m3, Some(1.5));
        assert!(!volume.exceeded);
    }

    #[test]
    fn volume_starts_downstream_of_the_dry_valve() {
        let mut network = Network::new();
        let upstream = add_node(&mut network, "N0");
        let feed = add_node(&mut network, "N1");
        let valve_out = add_node(&mut network, "N1a");
        let downstream = add_node(&mut network, "N2");
        // 10 m DN100 upstream (0.100 m) and 10 m DN50 downstream (0.052 m).
        add_pipe(&mut network, upstream, feed, 100.0, 10.0);
        add_pipe(&mut network, valve_out, downstream, 52.0, 10.0);
        let mut valve = Valve::new(ValveId::new(), "V1", ValveKind::DryAlarm);
        valve.from = Some(feed);
        valve.to = Some(valve_out);
        network.insert_valve(valve);
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        project.network = network;
        spri_calc::augment_table_with_model_diameters(&project.network, &mut project.tables);

        let volume = summary_with(
            &project,
            &header_with(100.0, 5.0),
            &settings_for(Standard::Vds, SystemType::Dry),
        )
        .volume
        .expect("dry volume")
        .volume_m3;
        let downstream_only = std::f64::consts::FRAC_PI_4 * 0.052_f64.powi(2) * 10.0;
        assert!(
            (volume - downstream_only).abs() < 1e-12,
            "got {volume} expected {downstream_only}"
        );
    }

    /// A stored record with two open heads (2.0 s trip, first water 30 s / 32 s).
    fn record() -> DeliveryRecord {
        DeliveryRecord {
            valve: "tyco-dpv1".to_string(),
            dry_volume_m3: 1.2,
            air_gauge_bar: 1.72,
            air_from_valve: true,
            static_at_valve_bar: 6.9,
            trip_ratio: 5.5,
            trip_gauge_bar: 6.9 / 5.5,
            trip_s: Some(2.0),
            heads: vec![
                DeliveryHead {
                    emitter: EmitterId::new(),
                    k_l_min_bar: 80.0,
                    first_water_s: Some(32.0),
                },
                DeliveryHead {
                    emitter: EmitterId::new(),
                    k_l_min_bar: 80.0,
                    first_water_s: Some(30.0),
                },
            ],
            delivery_s: Some(32.0),
            transit_s: Some(30.0),
            time_limit_s: 600.0,
            ..DeliveryRecord::default()
        }
    }

    fn dry_project_with(record: Option<DeliveryRecord>) -> Project {
        let mut network = Network::new();
        let a = add_node(&mut network, "N1");
        let b = add_node(&mut network, "N2");
        add_supply(&mut network, a, 6.0);
        add_pipe(&mut network, a, b, 53.0, 10.0);
        add_sprinkler(&mut network, b, "S1");
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        project.network = network;
        project.header.hazard_class = "OH1".to_string();
        spri_calc::augment_table_with_model_diameters(&project.network, &mut project.tables);
        project.results = Some(Results {
            delivery: record,
            ..Results::default()
        });
        project
    }

    #[test]
    fn delivery_check_reads_the_stored_simulation() {
        let project = dry_project_with(Some(record()));
        let summary = summary_with(
            &project,
            &header_with(100.0, 5.0),
            &settings_for(Standard::Nfpa, SystemType::Dry),
        );
        let delivery = summary.delivery.expect("dry delivery");
        assert_eq!(delivery.trip_s, 2.0);
        assert_eq!(delivery.transit_s, 30.0);
        assert_eq!(delivery.delivery_s, 32.0);
        assert_eq!(delivery.open_sprinklers, 2);
        assert_eq!(delivery.heads.len(), 2);
        assert_eq!(delivery.valve, "Tyco DPV-1");
        // OH1 under NFPA 13: 50 s.
        assert_eq!(delivery.limit_s, 50.0);
        assert!(!delivery.exceeded);
        assert!(summary.notes.iter().any(|note| note.contains("Tyco DPV-1")));

        let mut slow = record();
        slow.delivery_s = Some(55.0);
        slow.heads[0].first_water_s = Some(55.0);
        let summary = summary_with(
            &dry_project_with(Some(slow)),
            &header_with(100.0, 5.0),
            &settings_for(Standard::Nfpa, SystemType::Dry),
        );
        assert!(summary.delivery.expect("delivery").exceeded);
        assert!(summary
            .warnings
            .iter()
            .any(|warning| warning.contains("55 s exceeds the 50 s")));
    }

    #[test]
    fn missing_or_failed_delivery_is_reported_not_estimated() {
        let settings = settings_for(Standard::Vds, SystemType::Dry);
        let header = header_with(100.0, 5.0);
        // Calculated, but the delivery time not run (or an older record).
        let summary = summary_with(&dry_project_with(None), &header, &settings);
        assert!(summary.delivery.is_none());
        assert!(
            summary
                .delivery_warnings
                .iter()
                .any(|warning| warning.contains("SPRI_DELIVERY")),
            "{:?}",
            summary.warnings
        );
        // The simulation refused the drawing.
        let failed = DeliveryRecord {
            error: Some("the dry system contains a loop (pipe 3)".to_string()),
            ..DeliveryRecord::default()
        };
        let summary = summary_with(&dry_project_with(Some(failed)), &header, &settings);
        assert!(summary.delivery.is_none());
        assert!(summary
            .warnings
            .iter()
            .any(|warning| warning.contains("contains a loop")));
        // The water did not arrive within the simulated time.
        let mut stalled = record();
        stalled.delivery_s = None;
        stalled.heads[0].first_water_s = None;
        let summary = summary_with(&dry_project_with(Some(stalled)), &header, &settings);
        assert!(summary.delivery.is_none());
        assert!(summary
            .warnings
            .iter()
            .any(|warning| warning.contains("within 600 s")));
    }

    #[test]
    fn dry_volume_and_flow_time_use_the_selected_series_and_stored_velocity() {
        // DN 50 Schedule 10 has 54.8 mm inner diameter,
        // not the built-in table's DN 50 (53.0 mm). The volume must use the
        // series row and the flow time the solver's stored velocity.
        let mut network = Network::new();
        let supply_node = add_node(&mut network, "N1");
        let end_node = add_node(&mut network, "N2");
        let pipe_id = add_pipe(&mut network, supply_node, end_node, 0.0, 10.0);
        {
            let pipe = network.pipes.get_mut(&pipe_id).expect("pipe");
            pipe.nominal_dn = 50;
            pipe.material = Some("sch10".to_string());
            pipe.inner_diameter = Length::zero();
        }
        add_supply(&mut network, supply_node, 4.0);
        let mut project = Project::new();
        project.tables = spri_calc::project_tables_for_standard(
            &spri_catalog::default_equivalent_table(),
            "NFPA 13",
        );
        project.network = network;
        spri_calc::augment_table_with_model_diameters(&project.network, &mut project.tables);
        let results = project
            .results
            .get_or_insert_with(|| Results::new("series-volume-test"));
        results.pipe.insert(
            pipe_id,
            PipeResult {
                flow: Flow::from_l_min(100.0),
                velocity_m_s: 2.0,
                friction_loss: Pressure::zero(),
                static_loss: Pressure::zero(),
                total_loss: Pressure::zero(),
            },
        );

        let summary = summary_with(
            &project,
            &header_with(100.0, 5.0),
            &settings_for(Standard::Nfpa, SystemType::Dry),
        );
        let volume = summary.volume.expect("dry volume").volume_m3;
        let sch10_m = 0.0548_f64;
        let expected = std::f64::consts::FRAC_PI_4 * sch10_m * sch10_m * 10.0;
        assert!(
            (volume - expected).abs() < 1e-12,
            "volume {volume} m³, Sch10 row {expected} m³"
        );
        let built_in_m =
            spri_catalog::seamless_inner_diameter_mm(50).expect("built-in DN 50") / 1000.0;
        let built_in_volume = std::f64::consts::FRAC_PI_4 * built_in_m * built_in_m * 10.0;
        assert!(
            (volume - built_in_volume).abs() > 1e-6,
            "the built-in-table diameter must not be used"
        );
        // Flow time is Σ L / velocity_m_s from the stored results.
        assert!((summary.flow_time_s.expect("flow time") - 5.0).abs() < 1e-12);
        assert_eq!(summary.flow_time_node, Some(end_node));

        // A selected series without a row contributes no volume (no fallback).
        project
            .network
            .pipes
            .get_mut(&pipe_id)
            .expect("pipe")
            .material = Some("sch30".to_string());
        let missing = summary_with(
            &project,
            &header_with(100.0, 5.0),
            &settings_for(Standard::Nfpa, SystemType::Dry),
        );
        assert_eq!(
            missing.volume.expect("dry volume").volume_m3,
            0.0,
            "Sch 30 has no DN 50 row"
        );
    }

    #[test]
    fn flow_time_is_the_sum_of_local_pipe_travel_times() {
        // Two branches with the same flow but different lengths: the trunk
        // carries 200 l/min, each branch 100 l/min. `Σ L_i / v_i` along the
        // critical path (trunk + long branch) differs from the lumped `ΣV/ΣQ`.
        let mut network = Network::new();
        let supply = add_node(&mut network, "N1");
        let junction = add_node(&mut network, "N2");
        let long_end = add_node(&mut network, "N3");
        let short_end = add_node(&mut network, "N4");
        add_supply(&mut network, supply, 4.0);
        let trunk = add_pipe(&mut network, supply, junction, 100.0, 10.0);
        let long = add_pipe(&mut network, junction, long_end, 52.0, 20.0);
        let short = add_pipe(&mut network, junction, short_end, 52.0, 10.0);
        add_sprinkler(&mut network, long_end, "S1");
        add_sprinkler(&mut network, short_end, "S2");
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        project.network = network;
        spri_calc::augment_table_with_model_diameters(&project.network, &mut project.tables);
        set_pipe_flow(&mut project, trunk, 200.0);
        set_pipe_flow(&mut project, long, 100.0);
        set_pipe_flow(&mut project, short, 100.0);

        let summary = summary_with(
            &project,
            &header_with(100.0, 5.0),
            &settings_for(Standard::Vds, SystemType::Dry),
        );
        let transit = summary.flow_time_s.expect("flow time");

        // Hand calculation (Q in m³/s, D in m): v = Q / (π (D/2)²).
        let volume_flow = |q_l_min: f64, d_m: f64| {
            (q_l_min / 60_000.0) / (std::f64::consts::PI * (d_m / 2.0).powi(2))
        };
        let trunk_s = 10.0 / volume_flow(200.0, 0.100);
        let long_s = 20.0 / volume_flow(100.0, 0.052);
        let short_s = 10.0 / volume_flow(100.0, 0.052);
        let critical = trunk_s + long_s.max(short_s);
        let lumped = (std::f64::consts::FRAC_PI_4
            * (0.100_f64.powi(2) * 10.0 + 0.052_f64.powi(2) * 20.0 + 0.052_f64.powi(2) * 10.0))
            / (200.0 / 60_000.0);

        assert!(
            (transit - critical).abs() < 1e-9,
            "ΣL/v = {transit}, hand {critical}"
        );
        assert_eq!(
            summary.flow_time_node,
            Some(long_end),
            "the flow time ends at the end of the longer branch"
        );
        let arrival = flow_arrival_times_s(&project);
        assert!((arrival[&long_end] - critical).abs() < 1e-9);
        assert!((arrival[&short_end] - (trunk_s + short_s)).abs() < 1e-9);
        assert!(
            critical > lumped + 1.0,
            "test must separate the formulas: critical {critical}, lumped {lumped}"
        );
        // Every system gets a flow time, not only dry/pre-action (§3.4).
        let wet = summary_with(
            &project,
            &header_with(100.0, 5.0),
            &settings_for(Standard::Vds, SystemType::Wet),
        );
        assert!((wet.flow_time_s.expect("wet flow time") - critical).abs() < 1e-9);
        assert!(wet.delivery.is_none(), "the dry check stays dry-only");
    }

    #[test]
    fn flow_time_ignores_branches_that_carry_only_solver_noise() {
        // A branch to a closed sprinkler keeps |Q| ~ 1e-13 of the trunk after
        // the solve; its L/v must not become the flow time (10^13 s before).
        let mut network = Network::new();
        let supply = add_node(&mut network, "N1");
        let junction = add_node(&mut network, "N2");
        let open_end = add_node(&mut network, "N3");
        let closed_end = add_node(&mut network, "N4");
        add_supply(&mut network, supply, 4.0);
        let trunk = add_pipe(&mut network, supply, junction, 100.0, 10.0);
        let open = add_pipe(&mut network, junction, open_end, 52.0, 10.0);
        let closed = add_pipe(&mut network, junction, closed_end, 52.0, 10.0);
        add_sprinkler(&mut network, open_end, "S1");
        add_sprinkler(&mut network, closed_end, "S2");
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        project.network = network;
        spri_calc::augment_table_with_model_diameters(&project.network, &mut project.tables);
        set_pipe_flow(&mut project, trunk, 100.0);
        set_pipe_flow(&mut project, open, 100.0);
        set_pipe_flow(&mut project, closed, -1e-11);

        let arrival = flow_arrival_times_s(&project);
        assert!(arrival.contains_key(&open_end));
        assert!(
            !arrival.contains_key(&closed_end),
            "a noise-flow branch has no arrival time: {arrival:?}"
        );
        let summary = summary_with(
            &project,
            &header_with(100.0, 5.0),
            &settings_for(Standard::Vds, SystemType::Wet),
        );
        assert_eq!(summary.flow_time_node, Some(open_end));
        assert!(summary.flow_time_s.expect("flow time") < 60.0);
    }

    #[test]
    fn deluge_merges_all_areas_and_emitters_flow_together() {
        let mut network = Network::new();
        let n1 = add_node(&mut network, "N1");
        let n2 = add_node(&mut network, "N2");
        let s1 = add_sprinkler(&mut network, n1, "S1");
        let s2 = add_sprinkler(&mut network, n2, "S2");

        let first = DesignAreaId::new();
        let second = DesignAreaId::new();
        let mut area1 = DesignArea::new(first, "A1", 5.0, 72.0);
        area1.members = vec![s1];
        let mut area2 = DesignArea::new(second, "A2", 5.0, 72.0);
        area2.members = vec![s2];
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        project.network = network;
        spri_calc::augment_table_with_model_diameters(&project.network, &mut project.tables);
        project.design_areas = vec![area1, area2];
        project
            .network
            .emitters
            .get_mut(&s1)
            .expect("s1")
            .design_area = Some(first);
        project
            .network
            .emitters
            .get_mut(&s2)
            .expect("s2")
            .design_area = Some(second);

        merge_areas_for_deluge(&mut project);

        assert_eq!(project.design_areas.len(), 1);
        assert_eq!(project.design_areas[0].members.len(), 2);
        assert_eq!(project.design_areas[0].id, first);
        assert!(project
            .network
            .emitters
            .values()
            .all(|emitter| emitter.design_area == Some(first)));
    }

    #[test]
    fn current_area_is_the_project_choice_then_the_last_calculation() {
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        project
            .design_areas
            .push(DesignArea::new(DesignAreaId::new(), "1", 5.0, 144.0));
        project
            .design_areas
            .push(DesignArea::new(DesignAreaId::new(), "2", 5.0, 144.0));
        project.header.active_area_number = "2".to_string();
        assert_eq!(area_for_calculation_number(&project).as_deref(), Some("2"));
        project.header.active_area_number.clear();
        project
            .legacy
            .insert(ACTIVE_AREA_KEY.to_string(), serde_json::json!(0));
        assert_eq!(area_for_calculation_number(&project).as_deref(), Some("1"));
        // Unknown numbers fall back to the first area.
        project.header.active_area_number = "missing".to_string();
        assert_eq!(area_for_calculation_number(&project).as_deref(), Some("1"));
    }

    #[test]
    fn stored_run_area_outranks_the_legacy_index() {
        // The area stored with the results is the one the
        // run used; the legacy index is only the fallback for old records.
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        let first = DesignArea::new(DesignAreaId::new(), "1", 5.0, 144.0);
        let second_id = DesignAreaId::new();
        let second = DesignArea::new(second_id, "2", 10.0, 200.0);
        project.design_areas.push(first);
        project.design_areas.push(second);
        project
            .legacy
            .insert(ACTIVE_AREA_KEY.to_string(), serde_json::json!(0));
        project.results = Some(spri_model::Results {
            run: Some(spri_model::RunSnapshot {
                active_area_id: Some(second_id),
                active_area_index: Some(1),
                ..spri_model::RunSnapshot::default()
            }),
            ..spri_model::Results::default()
        });
        assert_eq!(area_for_calculation(&project), Some(1));
        assert_eq!(area_of_results(&project), Some(1));
        // The dialog may point at another area for the *next* run; stored
        // outputs stay with the area the results came from.
        project.header.active_area_number = "1".to_string();
        assert_eq!(area_for_calculation(&project), Some(0));
        assert_eq!(area_of_results(&project), Some(1));
        assert_eq!(area_of_results_number(&project).as_deref(), Some("2"));
        let summary = summary_with(
            &project,
            &project.header,
            &settings_for(Standard::Vds, SystemType::Wet),
        );
        assert!((summary.design_area_m2 - 200.0).abs() < 1e-9);
    }

    #[test]
    fn run_settings_come_from_the_stored_snapshot() {
        // After a run, a later settings edit must not
        // change the described standard/system/mode.
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        let live = PluginSettings {
            standard: Standard::Nfpa,
            system: SystemType::Dry,
            dry_accelerator: false,
            ..PluginSettings::default()
        };
        project.legacy.insert(
            crate::setup::SETTINGS_KEY.to_string(),
            serde_json::to_value(&live).expect("settings"),
        );
        project.results = Some(spri_model::Results {
            run: Some(spri_model::RunSnapshot {
                calculation_mode: setting_slug(&crate::setup::dialog::CalculationMode::Prescribed),
                system_type: setting_slug(&SystemType::Wet),
                dry_accelerator: Some(true),
                standard: setting_slug(&Standard::Vds),
                ..spri_model::RunSnapshot::default()
            }),
            ..spri_model::Results::default()
        });
        let used = run_settings(&project);
        assert_eq!(used.standard, Standard::Vds);
        assert_eq!(used.system, SystemType::Wet);
        assert!(used.dry_accelerator, "the run's quick-opener flag wins");
        assert_eq!(
            used.calculation_mode,
            crate::setup::dialog::CalculationMode::Prescribed
        );
    }

    #[test]
    fn system_types_are_complete_and_choose_the_valve_column() {
        // System types: wet / dry (+accelerator flag) / dry pilot /
        // tail-end / deluge / hydrant, no foam in the selectable list.
        assert_eq!(
            SystemType::ALL,
            [
                SystemType::Wet,
                SystemType::Dry,
                SystemType::PreAction,
                SystemType::TailEnd,
                SystemType::Deluge,
                SystemType::Hydrant,
            ]
        );
        assert_eq!(SystemType::Wet.valve_kind(), ValveKind::WetAlarm);
        assert_eq!(SystemType::Dry.valve_kind(), ValveKind::DryAlarm);
        // Pre-action is `Anlagenart` 3 → dry alarm `R_`.
        assert_eq!(SystemType::PreAction.valve_kind(), ValveKind::DryAlarm);
        assert_eq!(SystemType::TailEnd.valve_kind(), ValveKind::WetAlarm);
        assert_eq!(SystemType::Deluge.valve_kind(), ValveKind::Deluge);
        assert_eq!(SystemType::Hydrant.valve_kind(), ValveKind::NoColumn);
        assert!(!SystemType::ALL.contains(&SystemType::Foam));
    }
}
