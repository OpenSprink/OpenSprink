//! Independent first-principles checks of a stored project.
//!
//! Nothing here calls `spri-calc` or `spri-hydraulics`: the loss laws, the
//! diameter/table lookups, the equivalent-length assembly, the flow balance,
//! the emitter law, the velocity and the unit checks are re-derived from the
//! stored model and the standards (`VdS CEA 4001` F-01/F-05, `NFPA 13`
//! 27.2.2.1.2, FM DS 3-0 F-10/F-20).
//!
//! The only inputs are a [`Project`] after `SPRI_CALC` (model + stored
//! `Results`) and the drawing name / active design area for the report line.
//! Every divergence is returned as an [`Issue`] with the element, the value
//! the first principles give, the stored value and the input that differs.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use spri_model::network::{Emitter, FittingKind, Pipe, ValveKind};
use spri_model::{DesignArea, NodeId, PipeId, Project};

// ---------------------------------------------------------------------------
// Report types
// ---------------------------------------------------------------------------

/// One violation of a first-principles invariant.
#[derive(Debug, Clone)]
pub struct Issue {
    /// Which clause: `friction`, `continuity`, `flow-balance`, `emitter-law`,
    /// `required-flow`, `connection`, `velocity`, `pump`, `units`,
    /// `report`, `panel`.
    pub clause: &'static str,
    /// Element name (pipe number, node label, emitter number, valve …).
    pub element: String,
    /// What the independent calculation gives (with units).
    pub expected: String,
    /// What the stored result says (with units).
    pub stored: String,
    /// Which stored input explains the difference (field + value).
    pub cause: String,
}

/// One checked clause with its item counts.
#[derive(Debug, Clone)]
pub struct Tally {
    pub clause: &'static str,
    pub checked: usize,
    pub skipped: usize,
}

/// Everything one audit produced.
#[derive(Debug, Default)]
pub struct Report {
    pub tallies: Vec<Tally>,
    pub issues: Vec<Issue>,
    /// Informational lines (not violations), e.g. skipped non-Hazen-Williams
    /// projects or compensated zero-length auto-fills.
    pub notes: Vec<String>,
}

impl Report {
    fn tally(&mut self, clause: &'static str, checked: usize, skipped: usize) {
        if let Some(existing) = self.tallies.iter_mut().find(|t| t.clause == clause) {
            existing.checked += checked;
            existing.skipped += skipped;
        } else {
            self.tallies.push(Tally {
                clause,
                checked,
                skipped,
            });
        }
    }

    fn issue(&mut self, issue: Issue) {
        self.issues.push(issue);
    }

    /// Keep only the first `limit` issues of every clause (the report lists
    /// every element id and its cause; the console stays readable).
    pub fn truncate_per_clause(&mut self, limit: usize) -> Vec<Issue> {
        let mut seen: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut kept = Vec::new();
        for issue in self.issues.drain(..) {
            let count = seen.entry(issue.clause).or_insert(0);
            *count += 1;
            if *count <= limit {
                kept.push(issue);
            }
        }
        self.issues = kept;
        Vec::new()
    }
}

/// Drawing + design area a report line belongs to.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub drawing: String,
    pub area: String,
}

// ---------------------------------------------------------------------------
// Physics (re-derived, SI / native metric)
// ---------------------------------------------------------------------------

/// Standard Hazen–Williams constant in `Δp [bar] = k·L[m]·Q[l/min]^1.85 /
/// (C^1.85·d[mm]^4.87)`: `6.05e5` (VdS F-01, NFPA 27.2.2.1.2, FM F-10).
pub const HW_CONST: f64 = 6.05e5;

/// Hazen–Williams friction loss in bar (absolute flow).
pub fn hw_loss_bar(length_m: f64, q_lpm: f64, c: f64, d_mm: f64) -> f64 {
    if length_m <= 0.0 || d_mm <= 0.0 || c <= 0.0 || q_lpm == 0.0 {
        return 0.0;
    }
    HW_CONST * length_m * q_lpm.abs().powf(1.85) / (c.powf(1.85) * d_mm.powf(4.87))
}

/// Static head in bar for an elevation difference and a fluid density
/// (`Δp = ρ·g·Δz`; 0.0981 bar/m at ρ = 1000 kg/m³).
pub fn static_bar(dz_m: f64, rho_kg_m3: f64) -> f64 {
    dz_m * 9.81 * rho_kg_m3 / 1e5
}

/// Exact velocity `v = Q / (π d²/4)` in m/s.
pub fn velocity_m_s(q_lpm: f64, d_mm: f64) -> f64 {
    if d_mm <= 0.0 {
        return 0.0;
    }
    let q_m3s = q_lpm / 60_000.0;
    let d_m = d_mm / 1_000.0;
    q_m3s.abs() / (std::f64::consts::PI * d_m * d_m / 4.0)
}

/// Emitter discharge `Q = K·p^n` in l/min for p in bar.
pub fn emitter_flow_lpm(p_bar: f64, k: f64, exponent: f64) -> f64 {
    if p_bar <= 0.0 {
        return 0.0;
    }
    k * p_bar.powf(exponent)
}

// ---------------------------------------------------------------------------
// Model inputs, re-resolved
// ---------------------------------------------------------------------------

/// Valuation of one fitting row, from the project's own table.
#[derive(Debug, Clone, Copy)]
struct FittingPrice {
    tee_m: f64,
    elbow90_m: f64,
    elbow90_screwed_m: f64,
    elbow45_m: f64,
    gate_m: f64,
    check_m: f64,
    wet_alarm_m: f64,
    dry_alarm_m: f64,
    deluge_m: f64,
}

impl FittingPrice {
    /// Equivalent length for a fitting kind, or `None` when the table has no
    /// column for it (a missing row is reported by the caller).
    fn price(&self, kind: FittingKind, valve_kind: ValveKind) -> Option<f64> {
        let metres = match kind {
            FittingKind::TStueck => self.tee_m,
            FittingKind::Bogen => self.elbow90_m,
            FittingKind::Bogen45 => {
                if self.elbow45_m > 0.0 {
                    self.elbow45_m
                } else {
                    self.elbow90_m
                }
            }
            FittingKind::Winkel => self.elbow90_screwed_m,
            FittingKind::Schieber => self.gate_m,
            FittingKind::Klappe => self.check_m,
            FittingKind::Ventil => match valve_kind {
                ValveKind::WetAlarm => self.wet_alarm_m,
                ValveKind::DryAlarm => self.dry_alarm_m,
                ValveKind::Deluge => self.deluge_m,
                ValveKind::Gate => self.gate_m,
                ValveKind::Butterfly | ValveKind::Check => self.check_m,
                ValveKind::Globe | ValveKind::NoColumn => return Some(0.0),
            },
            FittingKind::Reducer => 0.0,
            FittingKind::Sonstiges | FittingKind::Other(_) => return Some(0.0),
        };
        Some(metres)
    }
}

/// Which equivalent-length/valve column the stored run priced.
/// Plugin settings the project record carries (`SETTINGS_KEY`).  This is the
/// run's own chosen system type, read from the stored record rather than from
/// the process-wide session copy.
fn stored_settings(project: &Project) -> spri_ocs::setup::dialog::PluginSettings {
    project
        .legacy
        .get(spri_ocs::setup::SETTINGS_KEY)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

fn valve_kind_of(project: &Project) -> ValveKind {
    // The run's own system type when it stored one, else the live settings.
    let system = stored_settings(project).system;
    match system {
        spri_ocs::setup::dialog::SystemType::Wet | spri_ocs::setup::dialog::SystemType::TailEnd => {
            ValveKind::WetAlarm
        }
        spri_ocs::setup::dialog::SystemType::Dry
        | spri_ocs::setup::dialog::SystemType::PreAction => ValveKind::DryAlarm,
        spri_ocs::setup::dialog::SystemType::Deluge | spri_ocs::setup::dialog::SystemType::Foam => {
            ValveKind::Deluge
        }
        spri_ocs::setup::dialog::SystemType::Hydrant => ValveKind::NoColumn,
    }
}

/// The fitting price row of the pipe's DN and series (a series resolves only
/// from its own variant, a pipe without a series only from the project table).
fn fitting_price(project: &Project, pipe: &Pipe) -> Option<FittingPrice> {
    let series = pipe
        .material
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("DIN"));
    if let Some(series) = series {
        let variant = project
            .tables
            .pipe_variants
            .iter()
            .find(|v| v.series.eq_ignore_ascii_case(series))?;
        let row = variant.rows.iter().find(|row| row.dn == pipe.nominal_dn)?;
        return Some(FittingPrice {
            tee_m: row.tee_m,
            elbow90_m: row.elbow90_m,
            elbow90_screwed_m: row.elbow90_screwed_m,
            elbow45_m: row.elbow45_m,
            gate_m: row.gate_m,
            check_m: row.check_m,
            wet_alarm_m: row.wet_alarm_m,
            dry_alarm_m: row.dry_alarm_m,
            deluge_m: row.deluge_m,
        });
    }
    let row = project
        .tables
        .equivalent_length
        .as_ref()?
        .rows
        .iter()
        .find(|row| row.dn == pipe.nominal_dn)?;
    Some(FittingPrice {
        tee_m: row.tee_m,
        elbow90_m: row.elbow_welded_m,
        elbow90_screwed_m: row.elbow_screwed_m,
        elbow45_m: row.elbow_45_m.unwrap_or(0.0),
        gate_m: row.gate_m,
        check_m: row.check_m,
        wet_alarm_m: row.wet_alarm_m,
        dry_alarm_m: row.dry_alarm_m,
        deluge_m: row.deluge_m,
    })
}

/// The hydraulic inner diameter in millimetres, re-resolved from the model:
/// an element-stored override, else the selected series' row, else the
/// project's AEQUIVAL row for the DN.
pub fn inner_diameter_mm(project: &Project, pipe: &Pipe) -> Option<f64> {
    if let Some(stored) = pipe.inner_diameter_override {
        if stored.m() > 0.0 {
            return Some(stored.m() * 1_000.0);
        }
    }
    let series = pipe
        .material
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("DIN"));
    if let Some(series) = series {
        let variant = project
            .tables
            .pipe_variants
            .iter()
            .find(|v| v.series.eq_ignore_ascii_case(series))?;
        return variant
            .rows
            .iter()
            .find(|row| row.dn == pipe.nominal_dn)
            .map(|row| row.inner_diameter_mm);
    }
    project
        .tables
        .equivalent_length
        .as_ref()?
        .rows
        .iter()
        .find(|row| row.dn == pipe.nominal_dn)
        .map(|row| row.inner_diameter_mm)
}

/// The pipe's Hazen–Williams C (override, else the project default).
pub fn c_factor(project: &Project, pipe: &Pipe) -> f64 {
    match pipe.c_factor {
        Some(c) if c > 0.0 => c,
        _ if project.header.c_value_default > 0.0 => project.header.c_value_default,
        _ => 120.0,
    }
}

/// Is the pipe a zero-loss connector (no length, no fittings at all)?
fn is_ideal_connector(pipe: &Pipe) -> bool {
    let custom: f64 = pipe
        .custom_fittings
        .iter()
        .map(spri_model::CustomFitting::total_length_m)
        .sum();
    pipe.length.m() == 0.0
        && pipe.extra_equivalent_length.m() == 0.0
        && pipe.fittings.is_empty()
        && custom == 0.0
        && pipe.reducer_equivalent_length.m() == 0.0
        && pipe
            .fittings_length_override
            .map_or(true, |stored| stored.m() == 0.0)
}

/// The zero-length auto-fill `L = 2.54e-6·D^2.17` (mm → m) that fills a
/// pipe whose assembled length is zero but which carries fittings.
fn zero_length_auto_fill_m(d_mm: f64) -> f64 {
    2.54e-6 * d_mm.abs().powf(2.17)
}

/// One pipe's independently rebuilt hydraulic length.
#[derive(Debug, Clone, Copy)]
pub struct HydraulicLength {
    /// Geometric length, metres.
    pub length_m: f64,
    /// Total equivalent length (fittings, Sonderlänge, reducers, custom,
    /// inline valve), metres, after `k_C`.
    pub equivalent_m: f64,
    /// Set when the engine's zero-length auto-fill applies.
    pub auto_filled: bool,
}

impl HydraulicLength {
    pub fn total_m(&self) -> f64 {
        self.length_m + self.equivalent_m
    }
}

/// The inline valve equivalent length that belongs to each pipe, rebuilt with
/// the model's own rule: a valve on a degree-2 emitter-free node is priced on
/// the smaller-DN incident pipe (ties by pipe id).
pub fn inline_valve_extras(project: &Project) -> BTreeMap<PipeId, f64> {
    let network = &project.network;
    let mut extra: BTreeMap<PipeId, f64> = BTreeMap::new();
    if network.valves.is_empty() {
        return extra;
    }
    let valve_kind = valve_kind_of(project);
    let emitter_nodes: BTreeSet<NodeId> = network.emitters.values().map(|e| e.node).collect();
    let mut incident: BTreeMap<NodeId, Vec<&Pipe>> = BTreeMap::new();
    for pipe in network.pipes.values() {
        incident.entry(pipe.from).or_default().push(pipe);
        if pipe.to != pipe.from {
            incident.entry(pipe.to).or_default().push(pipe);
        }
    }
    for valve in network.valves.values() {
        let node = match (valve.from, valve.to) {
            (Some(from), Some(to)) if from == to => from,
            (Some(node), None) | (None, Some(node)) => node,
            _ => continue, // own-link valve: a separate solver link
        };
        if emitter_nodes.contains(&node) {
            continue;
        }
        let pipes = incident.get(&node).cloned().unwrap_or_default();
        let unique: BTreeMap<PipeId, &Pipe> = pipes.iter().map(|p| (p.id, *p)).collect();
        if unique.len() != 2 {
            continue;
        }
        // Smaller nominal DN wins, ties by pipe id.
        let Some(loss_pipe) = unique
            .values()
            .min_by_key(|pipe| (pipe.nominal_dn, pipe.id))
            .copied()
        else {
            continue;
        };
        // A gate is priced as `S_`, a check/butterfly as `K_`, and
        // every alarm/globe valve with the project's system column (`N_`/`R_`/`P_`)
        // (`spri-calc` `valve_loss`,  §2.1/§2.4).
        let table_kind = match valve.kind {
            ValveKind::Gate | ValveKind::Check | ValveKind::Butterfly => valve.kind,
            ValveKind::Globe
            | ValveKind::WetAlarm
            | ValveKind::DryAlarm
            | ValveKind::Deluge
            | ValveKind::NoColumn => valve_kind,
        };
        let metres = if valve.use_table {
            if table_kind == ValveKind::NoColumn {
                0.0
            } else {
                fitting_price(project, loss_pipe)
                    .and_then(|price| price.price(FittingKind::Ventil, table_kind))
                    .unwrap_or(0.0)
            }
        } else {
            valve
                .equivalent_length_m
                .map(|m| m.m().max(0.0))
                .unwrap_or(0.0)
        };
        // The engine applies k_C to planned valve lengths too.
        let c = c_factor(project, loss_pipe);
        let factor = if project.header.friction_method == spri_model::FrictionMethod::HazenWilliams
        {
            (c / 120.0).powf(1.85)
        } else {
            1.0
        };
        *extra.entry(loss_pipe.id).or_insert(0.0) += metres * factor;
    }
    extra
}

/// Model nodes that a placed pump or an inline check valve splits in the
/// solver graph.  The stored node pressure is the upstream (suction) side while
/// the incident pipe hangs off the virtual downstream node, so a pipe end at
/// one of these nodes has no stored pressure of its own.
pub fn split_nodes(project: &Project) -> BTreeSet<NodeId> {
    let mut nodes = BTreeSet::new();
    for pump in project.network.pumps.values() {
        if let Some(node) = pump.node {
            nodes.insert(node);
        }
    }
    for valve in project.network.valves.values() {
        if valve.kind != ValveKind::Check {
            continue;
        }
        if let (Some(from), Some(to)) = (valve.from, valve.to) {
            if from == to {
                nodes.insert(from);
            }
        }
    }
    nodes
}

/// Rebuild one pipe's hydraulic length exactly from the model data (first
/// principles): `L = length + Sonderlänge + custom + reducers + fittings + valve`.
pub fn hydraulic_length(
    project: &Project,
    pipe: &Pipe,
    valve_extra: &BTreeMap<PipeId, f64>,
) -> Result<HydraulicLength, String> {
    let d_mm = inner_diameter_mm(project, pipe)
        .ok_or_else(|| format!("no inner diameter for DN {}", pipe.nominal_dn))?;
    let valve_kind = valve_kind_of(project);
    let c = c_factor(project, pipe);
    let k_c = if project.header.friction_method == spri_model::FrictionMethod::HazenWilliams {
        (c / 120.0).powf(1.85)
    } else {
        1.0
    };
    let stored_total = pipe
        .fittings_length_override
        .map(|stored| stored.m().max(0.0));
    let priced_fittings = if stored_total.is_none() {
        let price = fitting_price(project, pipe).ok_or_else(|| {
            format!(
                "no equivalent-length table row for DN {} ({})",
                pipe.nominal_dn,
                pipe.material.as_deref().unwrap_or("default table")
            )
        })?;
        let mut sum = 0.0;
        for count in &pipe.fittings {
            if count.count == 0 {
                continue;
            }
            let metres = price
                .price(count.kind, valve_kind)
                .ok_or_else(|| format!("no table column for fitting {:?}", count.kind))?;
            sum += metres * f64::from(count.count);
        }
        Some(sum * k_c)
    } else {
        None
    };
    let fittings_m = stored_total.or(priced_fittings).unwrap_or(0.0);
    let custom_m: f64 = pipe
        .custom_fittings
        .iter()
        .map(spri_model::CustomFitting::total_length_m)
        .sum();
    let reducers: u32 = pipe
        .fittings
        .iter()
        .filter(|fitting| fitting.kind == FittingKind::Reducer)
        .map(|fitting| fitting.count)
        .sum();
    let reducer_per_m = if pipe.reducer_equivalent_length.m() > 0.0 {
        pipe.reducer_equivalent_length.m()
    } else {
        project.header.reducer_equivalent_length_m
    };
    // A stored fitting total already contains the priced Ventil count and the
    // reducer; custom fittings stay additive (the model's documented rule).
    let stored = stored_total.is_some();
    let reducer_m = if stored {
        0.0
    } else {
        f64::from(reducers) * reducer_per_m.max(0.0)
    };
    let valve_m = if stored {
        0.0
    } else {
        valve_extra.get(&pipe.id).copied().unwrap_or(0.0)
    };
    let mut equivalent_m =
        pipe.extra_equivalent_length.m().max(0.0) + custom_m + reducer_m + valve_m + fittings_m;
    let mut length_m = pipe.length.m().max(0.0);
    let mut auto_filled = false;
    if length_m + equivalent_m == 0.0 && !is_ideal_connector(pipe) {
        length_m = zero_length_auto_fill_m(d_mm);
        equivalent_m = 0.0;
        auto_filled = true;
    }
    Ok(HydraulicLength {
        length_m,
        equivalent_m,
        auto_filled,
    })
}

// ---------------------------------------------------------------------------
// Emitter connection (arm-over) rebuild
// ---------------------------------------------------------------------------

/// The emitter connection's hydraulic length in metres and its static height.
/// `None` means "no drawn connection" (lossless, height 0).
fn connection_pipe(project: &Project, emitter: &Emitter) -> Option<(f64, f64, f64, f64)> {
    let connection = emitter.connection.as_ref()?;
    if !emitter.is_pressure_dependent() {
        return None;
    }
    let height = if connection.height_m.abs() < 1e-9 {
        0.0
    } else {
        connection.height_m
    };
    let stored = if connection.equivalent_length_m.is_finite() {
        connection.equivalent_length_m.max(0.0)
    } else {
        0.0
    };
    // 5.23 fills a zero-length connection with its auto-fill; 6.07 keeps the
    // emitter on its node (the run profile is Production, so a connection with
    // no length and no height is lossless and is not checked).
    if stored == 0.0 && height == 0.0 {
        return None;
    }
    if connection.nominal_dn == 0 {
        return None;
    }
    let dn = connection.nominal_dn as i32;
    let d_mm = connection
        .series
        .as_deref()
        .and_then(|series| {
            project
                .tables
                .pipe_variants
                .iter()
                .find(|v| v.series.eq_ignore_ascii_case(series.trim()))
                .and_then(|v| v.rows.iter().find(|row| row.dn == dn))
                .map(|row| row.inner_diameter_mm)
        })
        .or_else(|| {
            project
                .tables
                .equivalent_length
                .as_ref()
                .and_then(|t| t.rows.iter().find(|row| row.dn == dn))
                .map(|row| row.inner_diameter_mm)
        })?;
    let length_m = stored.max(height.abs());
    let c = connection
        .c_factor
        .filter(|c| c.is_finite() && *c > 0.0)
        .unwrap_or({
            if project.header.c_value_default > 0.0 {
                project.header.c_value_default
            } else {
                120.0
            }
        });
    let elbow_per_m = project
        .tables
        .equivalent_length
        .as_ref()
        .and_then(|t| t.rows.iter().find(|row| row.dn == dn))
        .map(|row| row.elbow_welded_m)
        .unwrap_or(0.0);
    let mut extra = f64::from(connection.elbow_count) * elbow_per_m;
    if project.header.friction_method == spri_model::FrictionMethod::HazenWilliams {
        extra *= (c / 120.0).powf(1.85);
    }
    Some((length_m + extra, height, d_mm, c))
}

// ---------------------------------------------------------------------------
// The audit
// ---------------------------------------------------------------------------

/// Run every numeric invariant on a solved project.
pub fn audit(project: &Project, ctx: &Ctx) -> Report {
    let mut report = Report::default();
    let Some(results) = project.results.as_ref() else {
        report.notes.push(format!(
            "{} / area {}: no stored results",
            ctx.drawing, ctx.area
        ));
        return report;
    };
    let rho = {
        let density = project.header.fluid_density.kg_m3();
        if density.is_finite() && density > 0.0 {
            density
        } else {
            1000.0
        }
    };
    let active_area = active_area(project);
    let valve_extra = inline_valve_extras(project);

    check_friction(project, results, &valve_extra, ctx, &mut report);
    check_continuity(project, results, rho, ctx, &mut report);
    check_flow_balance(project, results, ctx, &mut report);
    check_emitters(project, results, active_area, ctx, &mut report);
    check_connections(project, results, rho, ctx, &mut report);
    check_velocity(project, results, ctx, &mut report);
    check_pumps(project, results, ctx, &mut report);
    check_units(project, ctx, &mut report);
    check_summary(project, results, ctx, &mut report);
    report
}

/// The design area the run solved (`active_area_index`, else the number).
fn active_area(project: &Project) -> Option<&DesignArea> {
    let run = project.results.as_ref().and_then(|r| r.run.as_ref())?;
    if let Some(index) = run.active_area_index {
        if let Some(area) = project.design_areas.get(index) {
            return Some(area);
        }
    }
    project
        .design_areas
        .iter()
        .find(|area| area.number == run.active_area_number)
}

fn pipe_label(pipe: &Pipe) -> String {
    let mut label = pipe.number.clone();
    if !pipe.sub_number.is_empty() {
        label.push('-');
        label.push_str(&pipe.sub_number);
    }
    format!("pipe {label}")
}

fn node_label(project: &Project, id: NodeId) -> String {
    project
        .network
        .nodes
        .get(&id)
        .map(|node| {
            if node.label.is_empty() {
                node.number.clone()
            } else {
                node.label.clone()
            }
        })
        .unwrap_or_else(|| format!("{id:?}"))
}

/// Clause 1 — Hazen–Williams friction per pipe.
fn check_friction(
    project: &Project,
    results: &spri_model::Results,
    valve_extra: &BTreeMap<PipeId, f64>,
    ctx: &Ctx,
    report: &mut Report,
) {
    if project.header.friction_method != spri_model::FrictionMethod::HazenWilliams {
        report.tallies.push(Tally {
            clause: "friction",
            checked: 0,
            skipped: results.pipe.len(),
        });
        report.notes.push(format!(
            "{} / area {}: friction method {:?} — the Hazen–Williams clause was skipped",
            ctx.drawing, ctx.area, project.header.friction_method
        ));
        return;
    }
    let (mut checked, mut skipped) = (0, 0);
    for (id, pipe) in &project.network.pipes {
        let Some(result) = results.pipe.get(id) else {
            skipped += 1;
            continue;
        };
        if !result.flow.l_min().is_finite() || !result.friction_loss.bar().is_finite() {
            skipped += 1;
            continue;
        }
        let d_mm = match inner_diameter_mm(project, pipe) {
            Some(d) if d > 0.0 => d,
            _ => {
                report.issue(Issue {
                    clause: "friction",
                    element: pipe_label(pipe),
                    expected: "a resolvable DN/series inner diameter".to_string(),
                    stored: format!("DN {}", pipe.nominal_dn),
                    cause: "no row in the project table for this DN/series".to_string(),
                });
                skipped += 1;
                continue;
            }
        };
        let lengths = match hydraulic_length(project, pipe, valve_extra) {
            Ok(lengths) => lengths,
            Err(cause) => {
                report.issue(Issue {
                    clause: "friction",
                    element: pipe_label(pipe),
                    expected: "a rebuildable equivalent length".to_string(),
                    stored: format!("{:?}", pipe.fittings),
                    cause,
                });
                skipped += 1;
                continue;
            }
        };
        let c = c_factor(project, pipe);
        let q = result.flow.l_min();
        let expected = hw_loss_bar(lengths.total_m(), q, c, d_mm);
        // The stored value is signed with the drawn flow direction; the loss
        // magnitude is what the law gives.
        let stored = result.friction_loss.bar();
        let diff = (expected - stored.abs()).abs();
        let relative = if expected.abs() > 0.0 {
            diff / expected.abs()
        } else {
            diff
        };
        checked += 1;
        if lengths.auto_filled {
            report.notes.push(format!(
                "{} / area {}: {} — zero assembled length, auto-fill {:.6} m used",
                ctx.drawing,
                ctx.area,
                pipe_label(pipe),
                lengths.total_m()
            ));
        }
        if diff > 0.001 && relative > 0.005 {
            report.issue(Issue {
                clause: "friction",
                element: pipe_label(pipe),
                expected: format!(
                    "{:.6} bar (L_eq {:.4} m = {:.4} geom + {:.4} equiv, Q {:.3} l/min, C {:.1}, d {:.2} mm)",
                    expected,
                    lengths.total_m(),
                    lengths.length_m,
                    lengths.equivalent_m,
                    q,
                    c,
                    d_mm
                ),
                stored: format!("{stored:.6} bar"),
                cause: friction_cause(project, pipe, results, id, d_mm, lengths, c, expected, stored),
            });
        }
    }
    report.tally("friction", checked, skipped);
}

/// Name the likely differing input for a friction mismatch.
#[allow(clippy::too_many_arguments)]
fn friction_cause(
    _project: &Project,
    pipe: &Pipe,
    results: &spri_model::Results,
    id: &PipeId,
    d_mm: f64,
    lengths: HydraulicLength,
    c: f64,
    expected: f64,
    stored: f64,
) -> String {
    // Solve which single input would explain the stored loss: try the stored
    // bore, another C and the stored static/flow.
    let q = results.pipe[id].flow.l_min();
    let mut causes = Vec::new();
    if let Some(stored_bore) = pipe.inner_diameter_override {
        let other = stored_bore.m() * 1_000.0;
        if (other - d_mm).abs() > 1e-9 {
            let recomputed = hw_loss_bar(lengths.total_m(), q, c, other);
            if (recomputed - stored.abs()).abs() < (expected - stored.abs()).abs() {
                causes.push(format!(
                    "stored bore {other:.2} mm (table gives {d_mm:.2} mm) reproduces the stored loss"
                ));
            }
        }
    }
    // An equivalent length that would reproduce the stored loss.
    let denom = if q != 0.0 && c > 0.0 && d_mm > 0.0 {
        HW_CONST * q.abs().powf(1.85) / (c.powf(1.85) * d_mm.powf(4.87))
    } else {
        0.0
    };
    if denom > 0.0 {
        let needed_l = stored.abs() / denom;
        if (needed_l - lengths.total_m()).abs() > 1e-4 {
            causes.push(format!(
                "a hydraulic length of {needed_l:.4} m would reproduce it (rebuilt {:.4} m; geom {:.4}, equiv {:.4})",
                lengths.total_m(),
                lengths.length_m,
                lengths.equivalent_m
            ));
        }
    }
    let stored_static = results.pipe[id].static_loss.bar();
    if stored_static.abs() > 1e-9 {
        causes.push(format!("stored static loss {stored_static:.6} bar"));
    }
    if pipe.fittings_length_override.is_some() {
        causes.push("element-stored fittings length override".to_string());
    }
    if causes.is_empty() {
        format!(
            "no single input explains it (equivalent {:.4} m, material {:?})",
            lengths.equivalent_m, pipe.material
        )
    } else {
        causes.join("; ")
    }
}

/// Clause 2 — node pressure continuity across every pipe.
fn check_continuity(
    project: &Project,
    results: &spri_model::Results,
    rho: f64,
    _ctx: &Ctx,
    report: &mut Report,
) {
    let (mut checked, mut skipped) = (0, 0);
    // A placed pump or an inline check valve splits its model node in the
    // solver graph: the stored node pressure is the *upstream* side while the
    // pipe hangs off the virtual downstream node.  The pipe's end pressure is
    // therefore not the stored model-node pressure, and continuity across the
    // pipe cannot be read from `results.node` alone.
    let split_nodes = split_nodes(project);
    for (id, pipe) in &project.network.pipes {
        let Some(pipe_result) = results.pipe.get(id) else {
            skipped += 1;
            continue;
        };
        if split_nodes.contains(&pipe.from) || split_nodes.contains(&pipe.to) {
            skipped += 1;
            continue;
        }
        let (Some(from), Some(to)) = (results.node.get(&pipe.from), results.node.get(&pipe.to))
        else {
            skipped += 1;
            continue;
        };
        if !from.connected || !to.connected {
            skipped += 1;
            continue;
        }
        let (Some(from_node), Some(to_node)) = (
            project.network.nodes.get(&pipe.from),
            project.network.nodes.get(&pipe.to),
        ) else {
            skipped += 1;
            continue;
        };
        let q = pipe_result.flow.l_min();
        let friction_signed = pipe_result.friction_loss.bar();
        let static_rise = static_bar(to_node.elevation.m() - from_node.elevation.m(), rho);
        let expected = friction_signed + static_rise;
        let stored = from.pressure.bar() - to.pressure.bar();
        checked += 1;
        // 0.001 bar absolute or 0.1 % of the drop (measured drops can be tiny).
        let tolerance = 0.001f64.max(expected.abs() * 0.001);
        if (expected - stored).abs() > tolerance {
            report.issue(Issue {
                clause: "continuity",
                element: pipe_label(pipe),
                expected: format!(
                    "p_from − p_to = {expected:.6} bar (friction {friction_signed:.6} + static {static_rise:.6}; Δz {:.4} m, Q {q:.3})",
                    to_node.elevation.m() - from_node.elevation.m()
                ),
                stored: format!("{stored:.6} bar"),
                cause: format!(
                    "stored static_loss {:.6} bar; node z {:.4} → {:.4} m; from {} to {}",
                    pipe_result.static_loss.bar(),
                    from_node.elevation.m(),
                    to_node.elevation.m(),
                    node_label(project, pipe.from),
                    node_label(project, pipe.to)
                ),
            });
        }
    }
    report.tally("continuity", checked, skipped);
}

/// Clause 3 — flow balance at every node.
fn check_flow_balance(
    project: &Project,
    results: &spri_model::Results,
    _ctx: &Ctx,
    report: &mut Report,
) {
    let (mut checked, mut skipped) = (0, 0);
    let total_demand = results.summary.total_demand.m3_s().abs();
    // A valve with its own from/to link is a separate solver element whose
    // flow is not part of `results.pipe`; its two nodes are not checkable from
    // the stored pipe flows alone.
    let mut own_link_nodes: BTreeSet<NodeId> = BTreeSet::new();
    for valve in project.network.valves.values() {
        if let (Some(from), Some(to)) = (valve.from, valve.to) {
            if from != to {
                own_link_nodes.insert(from);
                own_link_nodes.insert(to);
            }
        }
    }
    // Emitter outflow per model node.
    let mut outflow: BTreeMap<NodeId, f64> = BTreeMap::new();
    for (id, emitter) in &project.network.emitters {
        let flow = if emitter.is_pressure_dependent() {
            results
                .emitter
                .get(id)
                .map(|r| r.flow.m3_s())
                .unwrap_or(0.0)
        } else if emitter.is_fixed_demand() {
            emitter.min_flow.m3_s().max(0.0)
        } else {
            0.0
        };
        *outflow.entry(emitter.node).or_insert(0.0) += flow;
    }
    let mut net: BTreeMap<NodeId, f64> = BTreeMap::new();
    for (id, pipe) in &project.network.pipes {
        let Some(result) = results.pipe.get(id) else {
            continue;
        };
        let q = result.flow.m3_s();
        *net.entry(pipe.from).or_insert(0.0) += q;
        *net.entry(pipe.to).or_insert(0.0) -= q;
    }
    for (node_id, node) in &project.network.nodes {
        if own_link_nodes.contains(node_id) {
            skipped += 1;
            continue;
        }
        let Some(result) = results.node.get(node_id) else {
            skipped += 1;
            continue;
        };
        if !result.connected {
            skipped += 1;
            continue;
        }
        // Supply nodes are feeds, not consumers: the balance is closed by the
        // water entering there, so check only that no emitter node leaks.
        let supply_node = project
            .network
            .supplies
            .values()
            .any(|supply| supply.node == *node_id);
        let net_out = net.get(node_id).copied().unwrap_or(0.0);
        let out = outflow.get(node_id).copied().unwrap_or(0.0);
        let residual = net_out + out;
        checked += 1;
        let tolerance = 1e-7f64.max(total_demand * 1e-6);
        if residual.abs() > tolerance {
            if supply_node {
                // The supply node's residual is the (unknown) inflow; record it
                // as a note only when it is implausibly small/large.
                continue;
            }
            report.issue(Issue {
                clause: "flow-balance",
                element: format!("node {}", node_label(project, *node_id)),
                expected: format!(
                    "inflow − outflow = 0 (emitter outflow {:.4} l/min)",
                    out * 60_000.0
                ),
                stored: format!("net residual {:.4} l/min", residual * 60_000.0),
                cause: format!(
                    "{} incident pipe flow(s) stored; node {}",
                    project
                        .network
                        .pipes
                        .values()
                        .filter(|p| p.from == *node_id || p.to == *node_id)
                        .count(),
                    node.number
                ),
            });
        }
    }
    report.tally("flow-balance", checked, skipped);
}

/// Clause 4a — emitter law and required flow.
fn check_emitters(
    project: &Project,
    results: &spri_model::Results,
    active_area: Option<&DesignArea>,
    _ctx: &Ctx,
    report: &mut Report,
) {
    let (mut checked, mut skipped) = (0, 0);
    let header_density = project.header.design_density_mm_min;
    for (id, emitter) in &project.network.emitters {
        let Some(result) = results.emitter.get(id) else {
            skipped += 1;
            continue;
        };
        if !result.connected {
            skipped += 1;
            continue;
        }
        let p_bar = result.pressure.bar();
        let q_stored = result.flow.l_min();
        if emitter.is_pressure_dependent() {
            let k = emitter.k_factor.l_min_bar();
            let n = emitter.k_factor.exponent();
            let q_expected = emitter_flow_lpm(p_bar, k, n);
            checked += 1;
            let diff = (q_expected - q_stored).abs();
            let tolerance = 1e-4f64.max(q_expected.abs() * 1e-4);
            if diff > tolerance {
                report.issue(Issue {
                    clause: "emitter-law",
                    element: format!("sprinkler {}", emitter.number),
                    expected: format!("{q_expected:.4} l/min (K {k:.0}·{p_bar:.4}^{n})"),
                    stored: format!("{q_stored:.4} l/min at {p_bar:.4} bar"),
                    cause: format!(
                        "K factor {}, exponent {}, min pressure {:?}",
                        k, n, emitter.min_pressure
                    ),
                });
            }
            // Required flow: max(K·√p_min, coverage × density, min_flow).
            let density = emitter
                .density_mm_min
                .filter(|d| d.is_finite() && *d > 0.0)
                .or_else(|| {
                    active_area
                        .map(|area| area.target_density_mm_min)
                        .filter(|d| d.is_finite() && *d > 0.0)
                })
                .unwrap_or(header_density);
            let coverage = emitter
                .coverage_area_m2
                .filter(|c| c.is_finite() && *c > 0.0)
                .or_else(|| {
                    active_area
                        .map(|area| area.max_protection_area_m2)
                        .filter(|c| c.is_finite() && *c > 0.0)
                });
            let p_min = emitter.min_pressure.map(|p| p.bar()).unwrap_or(0.0);
            let k_min = emitter_flow_lpm(p_min, k, n);
            let coverage_flow = coverage.map(|c| c * density).unwrap_or(0.0);
            let min_flow = emitter.min_flow.l_min().max(0.0);
            let required = k_min.max(coverage_flow).max(min_flow);
            if required > 0.0 && q_stored < required * 0.995 {
                report.issue(Issue {
                    clause: "required-flow",
                    element: format!("sprinkler {}", emitter.number),
                    expected: format!(
                        "≥ {required:.3} l/min (max of K√p_min {k_min:.3}, coverage {:.2} m² × density {density:.2} = {coverage_flow:.3}, min flow {min_flow:.3})",
                        coverage.unwrap_or(0.0)
                    ),
                    stored: format!("{q_stored:.3} l/min"),
                    cause: format!(
                        "design area {:?} density {:.2} mm/min, area {:.1} m²",
                        active_area.map(|a| a.number.clone()).unwrap_or_default(),
                        active_area.map(|a| a.target_density_mm_min).unwrap_or(0.0),
                        active_area.map(|a| a.area_m2).unwrap_or(0.0)
                    ),
                });
            }
        }
    }
    report.tally("emitter-law", checked, skipped);
}

/// Clause 4b — arm-over / drop loss between the branch node and the head.
fn check_connections(
    project: &Project,
    results: &spri_model::Results,
    rho: f64,
    _ctx: &Ctx,
    report: &mut Report,
) {
    let (mut checked, mut skipped) = (0, 0);
    for (id, emitter) in &project.network.emitters {
        let Some(result) = results.emitter.get(id) else {
            skipped += 1;
            continue;
        };
        let Some((length_m, height_m, d_mm, c)) = connection_pipe(project, emitter) else {
            skipped += 1;
            continue;
        };
        let Some(node) = results.node.get(&emitter.node) else {
            skipped += 1;
            continue;
        };
        if !node.connected || !result.connected {
            skipped += 1;
            continue;
        }
        let q = result.flow.l_min().abs();
        let friction = hw_loss_bar(length_m, q, c, d_mm);
        let static_rise = static_bar(height_m, rho);
        let expected = node.pressure.bar() - friction - static_rise;
        let stored = result.pressure.bar();
        checked += 1;
        let tolerance = 0.001f64.max(expected.abs() * 0.002);
        if (expected - stored).abs() > tolerance {
            report.issue(Issue {
                clause: "connection",
                element: format!("sprinkler {} arm-over", emitter.number),
                expected: format!(
                    "head {expected:.6} bar (branch {:.6} − friction {friction:.6} (L {length_m:.3} m, DN {d_mm:.1} mm, C {c:.0}, Q {q:.2}) − static {static_rise:.6} (h {height_m:.3} m))",
                    node.pressure.bar()
                ),
                stored: format!("{stored:.6} bar"),
                cause: format!(
                    "connection {:?}",
                    emitter.connection
                ),
            });
        }
    }
    report.tally("connection", checked, skipped);
}

/// Clause 5a — velocity `v = Q/(πd²/4)`.
fn check_velocity(
    project: &Project,
    results: &spri_model::Results,
    _ctx: &Ctx,
    report: &mut Report,
) {
    let (mut checked, mut skipped) = (0, 0);
    for (id, pipe) in &project.network.pipes {
        let Some(result) = results.pipe.get(id) else {
            skipped += 1;
            continue;
        };
        let Some(d_mm) = inner_diameter_mm(project, pipe) else {
            skipped += 1;
            continue;
        };
        let expected = velocity_m_s(result.flow.l_min(), d_mm);
        let stored = result.velocity_m_s;
        if !stored.is_finite() {
            skipped += 1;
            continue;
        }
        checked += 1;
        let tolerance = 0.001f64.max(expected * 0.001);
        if (expected - stored).abs() > tolerance {
            report.issue(Issue {
                clause: "velocity",
                element: pipe_label(pipe),
                expected: format!(
                    "{expected:.6} m/s (Q {:.3} l/min, d {d_mm:.2} mm)",
                    result.flow.l_min()
                ),
                stored: format!("{stored:.6} m/s"),
                cause: format!("DN {} / material {:?}", pipe.nominal_dn, pipe.material),
            });
        }
    }
    report.tally("velocity", checked, skipped);
}

/// Fritsch–Carlson monotone Hermite slopes of the pump points (``
/// §2.4 model, re-derived here).
fn hermite_slopes(points: &[(f64, f64)]) -> Vec<f64> {
    let n = points.len();
    let mut h = vec![0.0; n.saturating_sub(1)];
    let mut delta = vec![0.0; n.saturating_sub(1)];
    for i in 0..n.saturating_sub(1) {
        h[i] = points[i + 1].0 - points[i].0;
        delta[i] = (points[i + 1].1 - points[i].1) / h[i];
    }
    let mut m = vec![0.0; n];
    if n == 0 {
        return m;
    }
    m[0] = delta[0];
    m[n - 1] = delta[n - 2];
    for i in 1..n.saturating_sub(1) {
        m[i] = (delta[i - 1] + delta[i]) / 2.0;
    }
    for i in 0..n.saturating_sub(1) {
        if delta[i] == 0.0 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
            continue;
        }
        let alpha = m[i] / delta[i];
        let beta = m[i + 1] / delta[i];
        let s = alpha * alpha + beta * beta;
        if s > 9.0 {
            let tau = 3.0 / s.sqrt();
            m[i] = tau * alpha * delta[i];
            m[i + 1] = tau * beta * delta[i];
        }
    }
    m
}

/// Clause 5b — every pump on its own curve at its duty flow.
///
/// A placed pump splits its model node in the solver graph: the model node
/// result is the suction pressure, the pipe end at the pump is detached to a
/// virtual node carrying `suction + pump head`.  The pipe's own end pressure is
/// rebuilt from the far node and the pipe's signed friction/static term, so the
/// check compares like with like; parallel pumps at different supply nodes are
/// each checked against the same discharge pressure they create.
fn check_pumps(project: &Project, results: &spri_model::Results, _ctx: &Ctx, report: &mut Report) {
    let (mut checked, mut skipped) = (0, 0);
    if project.network.pumps.is_empty() {
        return;
    }
    let k_s = 0.0981; // bar per m of head at water density (Classic profile)
    let rho = {
        let density = project.header.fluid_density.kg_m3();
        if density.is_finite() && density > 0.0 {
            density
        } else {
            1000.0
        }
    };
    for pump in project.network.pumps.values() {
        let Some(node_id) = pump.node else {
            skipped += 1;
            continue;
        };
        if pump.curve.len() < 2 {
            skipped += 1;
            continue;
        }
        let Some(node_result) = results.node.get(&node_id) else {
            skipped += 1;
            continue;
        };
        let incident: Vec<&Pipe> = project
            .network
            .pipes
            .values()
            .filter(|pipe| pipe.from == node_id || pipe.to == node_id)
            .collect();
        if incident.is_empty() {
            skipped += 1;
            continue;
        }
        // The documented curve model (`` §2.4): monotone cubic Hermite
        // through the stored (Q, H) points, speed-scaled (Q·n, H·n²), head m→bar.
        let mut points: Vec<(f64, f64)> = pump
            .curve
            .iter()
            .map(|point| {
                (
                    point.flow.l_min() * pump.speed,
                    point.head_m.m() * k_s * pump.speed * pump.speed,
                )
            })
            .collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        let slopes = hermite_slopes(&points);
        let head_bar = |q_lpm: f64| -> Option<f64> {
            if points.len() < 2 || q_lpm < points[0].0 || q_lpm > points[points.len() - 1].0 {
                return None;
            }
            for i in 0..points.len() - 1 {
                let (x0, y0) = points[i];
                let (x1, y1) = points[i + 1];
                if q_lpm >= x0 && q_lpm <= x1 {
                    let h = x1 - x0;
                    let t = (q_lpm - x0) / h;
                    let h00 = 2.0 * t.powi(3) - 3.0 * t.powi(2) + 1.0;
                    let h10 = t.powi(3) - 2.0 * t.powi(2) + t;
                    let h01 = -2.0 * t.powi(3) + 3.0 * t.powi(2);
                    let h11 = t.powi(3) - t.powi(2);
                    return Some(
                        h00 * y0 + h10 * h * slopes[i] + h01 * y1 + h11 * h * slopes[i + 1],
                    );
                }
            }
            None
        };
        let mut matched = false;
        let mut best: Option<(String, f64, f64, f64)> = None;
        for pipe in &incident {
            let Some(pipe_result) = results.pipe.get(&pipe.id) else {
                continue;
            };
            let (other_id, pump_side_is_to) = if pipe.from == node_id {
                (&pipe.to, false)
            } else {
                (&pipe.from, true)
            };
            let Some(other_node) = results.node.get(other_id) else {
                continue;
            };
            if !other_node.connected || !node_result.connected {
                continue;
            }
            let q = pipe_result.flow.l_min().abs();
            let Some(head) = head_bar(q) else {
                continue;
            };
            // Rebuild the pipe-end pressure at the pump from the far node and
            // the pipe's own signed loss term.
            let (Some(from_node), Some(to_node)) = (
                project.network.nodes.get(&pipe.from),
                project.network.nodes.get(&pipe.to),
            ) else {
                continue;
            };
            let static_rise = static_bar(to_node.elevation.m() - from_node.elevation.m(), rho);
            let signed_friction = hw_loss_bar(
                hydraulic_length(project, pipe, &inline_valve_extras(project))
                    .map(|l| l.total_m())
                    .unwrap_or(pipe.length.m()),
                pipe_result.flow.l_min(),
                c_factor(project, pipe),
                inner_diameter_mm(project, pipe).unwrap_or(1.0),
            ) * if pipe_result.flow.l_min() < 0.0 {
                -1.0
            } else {
                1.0
            };
            let drop = signed_friction + static_rise; // p_from − p_to
            let pump_end = if pump_side_is_to {
                other_node.pressure.bar() - drop
            } else {
                other_node.pressure.bar() + drop
            };
            let expected = node_result.pressure.bar() + head;
            let diff = (expected - pump_end).abs();
            if best.as_ref().map_or(true, |entry| diff < entry.3) {
                best = Some((pipe_label(pipe), q, expected, diff));
            }
            if diff <= 0.005f64.max(expected.abs() * 0.001) {
                matched = true;
            }
        }
        checked += 1;
        if !matched {
            if let Some((element, q, expected, diff)) = best {
                report.issue(Issue {
                    clause: "pump",
                    element: format!("pump {} at node {}", pump.number, node_label(project, node_id)),
                    expected: format!(
                        "suction + curve head at {q:.2} l/min = {expected:.4} bar ({} points, speed {:.2}, Hermite)",
                        pump.curve.len(),
                        pump.speed
                    ),
                    stored: format!(
                        "pipe-end pressure differs by {diff:.4} bar (closest {element}); suction {:.4} bar",
                        node_result.pressure.bar()
                    ),
                    cause: format!(
                        "pump curve {:?}",
                        pump
                            .curve
                            .iter()
                            .map(|p| (p.flow.l_min(), p.head_m.m()))
                            .collect::<Vec<_>>()
                    ),
                });
            }
        }
    }
    report.tally("pump", checked, skipped);
}

/// Clause 6 — every length/height/elevation in metres for a millimetre drawing.
fn check_units(project: &Project, ctx: &Ctx, report: &mut Report) {
    let (mut checked, mut skipped) = (0, 0);
    let mut mismatched = 0usize;
    for pipe in project.network.pipes.values() {
        let (Some(from), Some(to)) = (
            project.network.nodes.get(&pipe.from),
            project.network.nodes.get(&pipe.to),
        ) else {
            skipped += 1;
            continue;
        };
        let (Some(a), Some(b)) = (from.position, to.position) else {
            skipped += 1;
            continue;
        };
        // Node elevations are hydraulic heights, positions are model metres.
        let dz_a = (a[2] - from.elevation.m()).abs();
        let dz_b = (b[2] - to.elevation.m()).abs();
        if dz_a > 0.005 || dz_b > 0.005 {
            report.issue(Issue {
                clause: "units",
                element: format!(
                    "node {} / {}",
                    node_label(project, pipe.from),
                    node_label(project, pipe.to)
                ),
                expected: format!("elevation = position z ({:.4} / {:.4} m)", a[2], b[2]),
                stored: format!("{:.4} / {:.4} m", from.elevation.m(), to.elevation.m()),
                cause: format!(
                    "{} is between z {:.4} and {:.4}",
                    pipe_label(pipe),
                    a[2],
                    b[2]
                ),
            });
            mismatched += 1;
        }
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let dz = b[2] - a[2];
        let geometric = (dx * dx + dy * dy + dz * dz).sqrt();
        // A zero-length connector into a virtual node is not drawn.
        if geometric < 1e-9 && pipe.length.m() < 1e-9 {
            checked += 1;
            continue;
        }
        let tolerance = 0.01f64.max(geometric * 0.002);
        if (geometric - pipe.length.m()).abs() > tolerance {
            mismatched += 1;
            report.issue(Issue {
                clause: "units",
                element: pipe_label(pipe),
                expected: format!("{geometric:.4} m (drawing vertex distance)"),
                stored: format!("{:.4} m (model length)", pipe.length.m()),
                cause: format!("node positions {a:?} → {b:?}; a mm drawing must divide by 1000"),
            });
        }
        checked += 1;
    }
    // Emitter arm-over / drop heights must be plausible metres, not mm.
    for emitter in project.network.emitters.values() {
        if let Some(connection) = &emitter.connection {
            if connection.height_m.abs() > 10.0 {
                report.issue(Issue {
                    clause: "units",
                    element: format!("sprinkler {} connection height", emitter.number),
                    expected: "|height| ≤ 10 m".to_string(),
                    stored: format!("{:.3} m", connection.height_m),
                    cause: "height looks like millimetres".to_string(),
                });
                mismatched += 1;
            }
            if connection.equivalent_length_m.abs() > 100.0 {
                report.issue(Issue {
                    clause: "units",
                    element: format!("sprinkler {} arm-over length", emitter.number),
                    expected: "|length| ≤ 100 m".to_string(),
                    stored: format!("{:.3} m", connection.equivalent_length_m),
                    cause: "length looks like millimetres".to_string(),
                });
                mismatched += 1;
            }
        }
    }
    report.tally("units", checked, skipped);
    if mismatched > 0 {
        report.notes.push(format!(
            "{} / area {}: {mismatched} unit mismatch(es) on {} checked pipe(s)",
            ctx.drawing, ctx.area, checked
        ));
    }
}

/// Summary consistency: emitter sum = total demand, total supply = demand.
fn check_summary(
    _project: &Project,
    results: &spri_model::Results,
    _ctx: &Ctx,
    report: &mut Report,
) {
    let emitter_sum: f64 = results
        .emitter
        .values()
        .filter(|r| r.connected)
        .map(|r| r.flow.l_min())
        .sum();
    let demand = results.summary.total_demand.l_min();
    if (emitter_sum - demand).abs() > 0.01f64.max(demand.abs() * 1e-5) {
        report.issue(Issue {
            clause: "flow-balance",
            element: "summary.total_demand".to_string(),
            expected: format!("{emitter_sum:.3} l/min (sum of stored emitter flows)"),
            stored: format!("{demand:.3} l/min"),
            cause: format!("{} stored emitter results", results.emitter.len()),
        });
    }
    let supply = results.summary.total_supply.l_min();
    if (supply - demand).abs() > 0.1f64.max(demand.abs() * 1e-5) {
        report.issue(Issue {
            clause: "flow-balance",
            element: "summary.total_supply".to_string(),
            expected: format!("{demand:.3} l/min (same as total demand)"),
            stored: format!("{supply:.3} l/min"),
            cause: "mass balance of the stored run".to_string(),
        });
    }
    report.tally("flow-balance", 2, 0);
}
