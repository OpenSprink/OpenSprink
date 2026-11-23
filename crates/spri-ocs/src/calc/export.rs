//! Printable hydraulic calculation report (HTML).
//!
//! The report is a self-contained, print-friendly A4 HTML document. All
//! helpers are pure functions over [`Project`]; the one place that writes it
//! is the export dialog (`results_window`, `SPRI_RESULTS_EXPORT`, also opened
//! by `SPRI_REPORT` and the Report buttons), so the rendering is
//! unit-testable without a drawing.
//!
//! Design: task EXPORT-01; the figures and verdict mirror the dock panel
//! (`crate::panel`) and `calc::report`.

use crate::i18n::{t, tf};
use crate::units::{unit_label, Quantity, Units};
use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::emitters::{is_sprinkler, required_emitter_flow};
use super::report_doc::{
    dash, Block, Cell, CoverHead, Figure, Row as DocRow, State, Table as DocTable,
};
use super::report_pages::{
    checkbox, is_pump_pressure, page_plan, vorgabe_label, CoverData, DiagramLabels, PageKind,
    ReportDisplay, ReportOptions,
};

#[cfg(test)]
use spri_catalog::default_equivalent_table;
use spri_hydraulics::pump::PumpCurve;
use spri_model::{
    DesignArea, Emitter, EmitterId, EmitterKind, NodeId, Pipe, Project, Pump, Results, SupplyKind,
    ValveKind, HEAD_BAR_PER_M,
};

/// Program name shown in the report title block.
pub const PROGRAM_NAME: &str = "Open Sprink – Open CAD Studio plugin";

/// Host-side facts a report needs that are not part of [`Project`].
#[derive(Debug, Clone, PartialEq)]
pub struct ReportMeta {
    /// Drawing file name shown in the title block (empty = unknown).
    pub drawing_file: String,
    /// Date/time of the report/calculation, already formatted for display.
    pub generated_at: String,
    /// Pressure available at the supply, bar.
    pub available_bar: Option<f64>,
    /// Pressure required at the supply for the design area, bar (negative =
    /// surplus head; never clamped).
    pub required_bar: Option<f64>,
    /// Volumetric flow at the supply, l/min.
    pub supply_flow_l_min: Option<f64>,
    /// One entry per placed pump (empty without pumps).
    pub pumps: Vec<crate::panel::PumpFigures>,
    /// Valve equivalent-length column used by the calculation.
    pub valve_kind: ValveKind,
    /// Supply/pump diagram (chart, reserves) of the stored results.
    pub diagram: Option<SupplyDiagram>,
}

impl Default for ReportMeta {
    fn default() -> Self {
        Self {
            drawing_file: String::new(),
            generated_at: String::new(),
            available_bar: None,
            required_bar: None,
            supply_flow_l_min: None,
            pumps: Vec::new(),
            valve_kind: ValveKind::WetAlarm,
            diagram: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Figure helpers (the one definition shared by `run_calc` and the report)
// ---------------------------------------------------------------------------

/// Supply figures of a solved project: available and required feed pressure
/// plus the duty figures of every placed pump.
///
/// This is the single source of the verdict for both `SPRI_CALC` (dock panel
/// and command line) and `SPRI_REPORT`; `calc::run_calc` calls it instead of
/// computing the figures itself.
///
/// * `available_bar` — pressure the supply delivers at the solved supply flow:
///   a curve supply at `p(Q)`, a tank at its static level, otherwise the
///   fixed pressure.
/// * `required_bar` — feed pressure the inverse solve needs to hold the
///   maximum prescribed sprinkler pressure
///   (`CalcMode::RequiredSupplyPressure`). It is **not clamped**: a negative
///   value is head surplus (the pump supplies more than the system needs).
/// * `pumps` — per pumped system: duty flow, speed-scaled head `H(Q)`,
///   suction and discharge pressure.
pub(crate) fn supply_figures(project: &Project, results: &Results) -> crate::panel::SupplyFigures {
    let diagram = supply_diagram(project, results, super::valve_kind(project));
    // Everything at the feed point (the pump counts as part of the supply):
    // required = design pressure of the network without pumps (`P hydr`),
    // available = the operating point on the available curve (`P nenn`), so
    // available − required is the reserve everywhere.
    let design = diagram.as_ref().and_then(|diagram| diagram.design);
    let required_bar = design.map(|(_, pressure)| pressure);
    // `n.OK`: no operating point, so no available pressure/reserve figures.
    let no_intersection = diagram
        .as_ref()
        .is_some_and(|diagram| diagram.verdict.is_no_intersection());
    let available_bar = diagram
        .as_ref()
        .filter(|_| !no_intersection)
        .map(|diagram| diagram.operating.1);
    let pumps = pump_figures(project, results, required_bar);
    crate::panel::SupplyFigures {
        available_bar,
        required_bar,
        flow_l_min: Some(design.map_or(results.summary.total_supply.l_min(), |(flow, _)| flow)),
        pumps,
        diagram,
    }
}

/// Why the supply curve has no operating point (`n.OK`).
///
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoIntersectionReason {
    /// Gate A: the curve misses the duty point by at least the 3 % tolerance
    /// (`dev% <= -3.0`).
    #[default]
    Suitability,
    /// Gate B: the curve does not bracket the demand line over its points.
    Bracketing,
    /// Gate C: the bracketed intersection iteration did not converge.
    Convergence,
}

/// Supply verdict (`n.OK`) of a solved project.
///
/// This is the single source for the panel, results window, PDF/XLSX summary
/// and report: on [`SupplyVerdict::NoIntersection`] the operating point and
/// both reserves print `n.OK` and the pump block is marked, while the
/// calculation itself still continues.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SupplyVerdict {
    /// An operating point exists.
    #[default]
    Ok,
    /// No intersection with the pump/supply curve.
    NoIntersection(NoIntersectionReason),
}

impl SupplyVerdict {
    /// `true` when an operating point exists.
    pub fn is_ok(self) -> bool {
        matches!(self, SupplyVerdict::Ok)
    }

    /// `true` when the printed state is `n.OK`.
    pub fn is_no_intersection(self) -> bool {
        matches!(self, SupplyVerdict::NoIntersection(_))
    }

    /// Message key shown on `NoIntersection`.
    pub fn message_key(self) -> Option<&'static str> {
        self.is_no_intersection()
            .then_some("exp.no_intersection_pump_curve")
    }
}

/// Outcome of the supply check — the one verdict the panel, HTML report and
/// PDF/XLSX summary print.
///
/// Every figure comes from the shared [`SupplyDiagram`]: the required pressure
/// and its design flow (`diagram.design`), the available operating pressure
/// (`diagram.operating`) and their reserve. Consumers never compare
/// `reserve >= 0.0` or `available >= required` themselves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SupplyOutcome {
    /// The supply covers the design point; `reserve_bar` is `≥ 0`.
    Sufficient {
        /// Design pressure `P hydr`, bar.
        required_bar: f64,
        /// Operating pressure `P nenn`, bar.
        available_bar: f64,
        /// `P nenn − P hydr`, bar.
        reserve_bar: f64,
    },
    /// The supply misses the design point; `shortfall_bar` is `> 0`.
    Insufficient {
        /// Design pressure `P hydr`, bar.
        required_bar: f64,
        /// Operating pressure `P nenn`, bar.
        available_bar: f64,
        /// `P hydr − P nenn`, bar.
        shortfall_bar: f64,
    },
    /// The curve has no operating point (`n.OK`).
    NoIntersection(NoIntersectionReason),
    /// There is not enough information for a verdict yet.
    Undetermined,
}

/// The one supply verdict of a report figure set.
///
/// `available = P nenn`, `required = P hydr` and the reserve is
/// `P nenn − P hydr` ([`SupplyDiagram::pressure_reserve_bar`]); when no diagram
/// exists the same difference is formed once here.
pub fn supply_outcome(meta: &ReportMeta) -> SupplyOutcome {
    if let Some(reason) = meta
        .diagram
        .as_ref()
        .and_then(|diagram| match diagram.verdict {
            SupplyVerdict::NoIntersection(reason) => Some(reason),
            SupplyVerdict::Ok => None,
        })
    {
        return SupplyOutcome::NoIntersection(reason);
    }
    let (Some(required_bar), Some(available_bar)) = (meta.required_bar, meta.available_bar) else {
        return SupplyOutcome::Undetermined;
    };
    let reserve_bar = meta
        .diagram
        .as_ref()
        .and_then(SupplyDiagram::pressure_reserve_bar)
        .unwrap_or(available_bar - required_bar);
    if reserve_bar >= 0.0 {
        SupplyOutcome::Sufficient {
            required_bar,
            available_bar,
            reserve_bar,
        }
    } else {
        SupplyOutcome::Insufficient {
            required_bar,
            available_bar,
            shortfall_bar: -reserve_bar,
        }
    }
}

/// Supply/pump diagram at the feed point (the supply-curve chart).
/// Everything is referenced to the
/// supply node, so the pump counts as part of the supply:
///
/// * available curve `A(Q) = p_supply(Q) + Σ H_pump(Q)` (affinity-scaled);
/// * design point `(Q_hydr, P_hydr)`: the feed pressure and flow the network
///   **without** the pumps needs so that the governing sprinkler just gets its
///   minimum pressure (inverse solve);
/// * operating point `(Q_op, P_op)`: the solved flow with the real supply and
///   pumps, at `P_op = A(Q_op)`;
/// * system demand line: straight in `Q^exp` through both points (the
///   secant through both points), drawn from `Q = 0`;
/// * reserves: `P_op − P_hydr`, `Q_op − Q_hydr`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SupplyDiagram {
    /// Available curve `(Q l/min, p bar)`, ascending in flow.
    pub available: Vec<(f64, f64)>,
    /// Design point `(Q_hydr, P_hydr)`; `None` without a minimum pressure.
    pub design: Option<(f64, f64)>,
    /// Operating point `(Q_op, P_op)`.
    pub operating: (f64, f64),
    /// Flow exponent of the demand line (friction law).
    pub exponent: f64,
    /// `n.OK` verdict of the three supply gates.
    pub verdict: SupplyVerdict,
    /// failed.
    /// The report/panel shows this as a warning instead
    /// of silently dropping the figure.
    pub design_error: Option<String>,
}

impl SupplyDiagram {
    /// Pressure reserve `P_op − P_hydr`, bar (negative = shortfall).
    pub fn pressure_reserve_bar(&self) -> Option<f64> {
        self.design.map(|(_, required)| self.operating.1 - required)
    }

    /// Flow reserve `Q_op − Q_hydr`, l/min (negative = shortfall).
    pub fn flow_reserve_l_min(&self) -> Option<f64> {
        self.design.map(|(flow, _)| self.operating.0 - flow)
    }

    /// Available pressure at `flow_l_min`, bar.
    pub fn available_at(&self, flow_l_min: f64) -> f64 {
        interpolate_series(&self.available, flow_l_min)
    }

    /// Demand line `p(Q) = b + s·Q^exp` through the design and operating
    /// points: `(b, s)`. With both points at the same flow the line runs
    /// through the origin and the design point.
    pub fn demand_coefficients(&self) -> Option<(f64, f64)> {
        let (q_hydr, p_hydr) = self.design?;
        if q_hydr <= 0.0 {
            return None;
        }
        let x_hydr = q_hydr.powf(self.exponent);
        let x_op = self.operating.0.max(0.0).powf(self.exponent);
        if (x_op - x_hydr).abs() <= 1e-9 * x_hydr {
            return Some((0.0, p_hydr / x_hydr));
        }
        let slope = (self.operating.1 - p_hydr) / (x_op - x_hydr);
        Some((p_hydr - slope * x_hydr, slope))
    }

    /// Demand line pressure at `flow_l_min`, bar.
    pub fn demand_at(&self, flow_l_min: f64) -> Option<f64> {
        let (intercept, slope) = self.demand_coefficients()?;
        Some(intercept + slope * flow_l_min.max(0.0).powf(self.exponent))
    }
}

/// Available feed pressure `p_supply(Q) + Σ H_pump(Q)`, bar.
fn available_feed_bar(project: &Project, flow_l_min: f64) -> Option<f64> {
    let trains = supply_trains(project);
    if trains.len() <= 1 {
        // One supply: its pumps in series (one train) add their heads at the
        // common flow.
        let (supply, pumps) = trains.into_iter().next()?;
        return train_pressure_bar(supply, &pumps, flow_l_min);
    }
    parallel_pressure_bar(&trains, flow_l_min)
}

/// One feed train: a supply and the placed pumps it feeds.
type Train<'a> = (&'a spri_model::Supply, Vec<PumpCurve>);

/// The supplies with their pumps. Each placed pump belongs to the supply
/// nearest to it along the pipes; with one supply every pump is in its train.
/// Two tanks each with a pump are two parallel trains.
fn supply_trains(project: &Project) -> Vec<Train<'_>> {
    let network = &project.network;
    let supplies: Vec<&spri_model::Supply> = network.supplies.values().collect();
    let mut trains: Vec<Train<'_>> = supplies.iter().map(|s| (*s, Vec::new())).collect();
    if trains.is_empty() {
        return trains;
    }
    // Adjacency over the model pipes.
    let mut adjacent: std::collections::BTreeMap<NodeId, Vec<NodeId>> = Default::default();
    for pipe in network.pipes.values() {
        adjacent.entry(pipe.from).or_default().push(pipe.to);
        adjacent.entry(pipe.to).or_default().push(pipe.from);
    }
    for pump in network.pumps.values() {
        let Some(node) = pump.node else { continue };
        let Some(curve) = scaled_pump_curve(pump) else {
            continue;
        };
        let index = if trains.len() == 1 {
            0
        } else {
            nearest_supply(node, &supplies, &adjacent).unwrap_or(0)
        };
        trains[index].1.push(curve);
    }
    trains
}

/// Index of the supply reached first by a breadth-first walk from `start`.
fn nearest_supply(
    start: NodeId,
    supplies: &[&spri_model::Supply],
    adjacent: &std::collections::BTreeMap<NodeId, Vec<NodeId>>,
) -> Option<usize> {
    let mut seen = BTreeSet::from([start]);
    let mut queue = std::collections::VecDeque::from([start]);
    while let Some(node) = queue.pop_front() {
        if let Some(index) = supplies.iter().position(|s| s.node == node) {
            return Some(index);
        }
        for next in adjacent.get(&node).into_iter().flatten() {
            if seen.insert(*next) {
                queue.push_back(*next);
            }
        }
    }
    None
}

/// Pressure a supply provides at `flow_l_min` (without pumps), bar.
fn supply_pressure_bar(supply: &spri_model::Supply, flow_l_min: f64) -> Option<f64> {
    Some(match &supply.kind {
        SupplyKind::FixedPressure(pressure) => pressure.bar(),
        SupplyKind::Tank { level_m } => level_m.m() * HEAD_BAR_PER_M,
        SupplyKind::Curve(points) => {
            // The solver's monotone Hermite curve, not a linear one.
            let mut curve: Vec<(f64, f64)> = points
                .iter()
                .map(|point| (point.flow.l_min(), point.pressure.bar()))
                .collect();
            curve.sort_by(|left, right| left.0.total_cmp(&right.0));
            crate::draw::supply::curve_pressure_bar(&curve, flow_l_min)?
        }
    })
}

/// Pressure of one train at `flow_l_min`: supply plus its pumps' heads (in
/// series, every pump carries the train flow).
fn train_pressure_bar(
    supply: &spri_model::Supply,
    pumps: &[PumpCurve],
    flow_l_min: f64,
) -> Option<f64> {
    let pumps_bar: f64 = pumps.iter().map(|curve| curve.head_bar(flow_l_min)).sum();
    Some(supply_pressure_bar(supply, flow_l_min)? + pumps_bar)
}

/// Largest flow searched on one train: twice its last curve point. A train
/// without pumps (fixed pressure, tank) holds its pressure at any flow: give
/// it a practically unlimited range.
fn train_max_flow(pumps: &[PumpCurve]) -> f64 {
    if pumps.is_empty() {
        return 1.0e7;
    }
    pumps
        .iter()
        .filter_map(|curve| curve.points().last().map(|point| point.0))
        .fold(0.0_f64, f64::max)
        .max(1.0)
        * 2.0
}

/// Flow one train delivers at pressure `p`: its curve is falling, so bisect
/// q in [0, q_max]; 0 when p is above the train's shut-off pressure.
fn train_flow_at(train: &Train<'_>, p: f64) -> Option<f64> {
    let (supply, pumps) = train;
    let hi_q = train_max_flow(pumps);
    if train_pressure_bar(supply, pumps, 0.0)? <= p {
        return Some(0.0);
    }
    if train_pressure_bar(supply, pumps, hi_q)? >= p {
        return Some(hi_q);
    }
    let (mut lo, mut hi) = (0.0, hi_q);
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if train_pressure_bar(supply, pumps, mid)? > p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(0.5 * (lo + hi))
}

/// Parallel trains feeding one network: they share the discharge pressure
/// and their flows add (each pump runs further left on its curve; pressures
/// are not added). Returns the common pressure at which the trains together
/// deliver `flow_l_min`.
fn parallel_pressure_bar(trains: &[Train<'_>], flow_l_min: f64) -> Option<f64> {
    let total = |p: f64| -> Option<f64> {
        trains
            .iter()
            .map(|train| train_flow_at(train, p))
            .sum::<Option<f64>>()
    };
    // Bracket: the highest shut-off pressure delivers no flow; lower the
    // pressure until the trains deliver the flow asked for.
    let mut hi = trains
        .iter()
        .filter_map(|(supply, pumps)| train_pressure_bar(supply, pumps, 0.0))
        .fold(f64::NEG_INFINITY, f64::max);
    if !hi.is_finite() {
        return None;
    }
    let mut lo = hi - 1.0;
    let mut guard = 0;
    while total(lo)? < flow_l_min {
        lo -= (hi - lo).max(1.0);
        guard += 1;
        if guard > 60 {
            return None;
        }
    }
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        if total(mid)? >= flow_l_min {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(0.5 * (lo + hi))
}

/// Operating point `(Q_op l/min, P_op bar)`: the solved supply flow on the
/// available curve. Cheap (no solve); the Properties window uses it too.
pub(crate) fn operating_point(project: &Project, results: &Results) -> Option<(f64, f64)> {
    let q_op = results.summary.total_supply.l_min();
    Some((q_op, available_feed_bar(project, q_op)?))
}

/// Head the pumps must add at the design point: `P_hydr − p_supply(Q_hydr)`
/// (supply alone, without pumps), bar. Shared by the pump dialog (A4/A6).
pub(crate) fn required_pump_head_bar(project: &Project, design: (f64, f64)) -> Option<f64> {
    let mut without_pumps = project.clone();
    without_pumps.network.pumps.clear();
    let (flow, pressure) = design;
    Some(pressure - available_feed_bar(&without_pumps, flow)?)
}

/// Required feed pressure and flow of the network without its pumps:
/// `(Q_hydr l/min, P_hydr bar)`, or the reason the inverse solve failed
/// (the caller turns that into a warning).
fn design_point(
    project: &Project,
    results: &Results,
    valve_kind: ValveKind,
) -> (Option<(f64, f64)>, Option<String>) {
    let mut without_pumps = project.clone();
    without_pumps.network.pumps.clear();
    // Emitters on a floating island have no result and cannot be ranked:
    // leave them out of the design point, like the
    // inverse entry points do. The solve's warning names them.
    let active: BTreeSet<EmitterId> = results
        .emitter
        .iter()
        .filter(|(_, result)| result.connected)
        .map(|(id, _)| *id)
        .collect();
    if active.is_empty() {
        return (None, None);
    }
    // The report's feed pressure is the run's *prescribed* pressure. When no
    // active emitter carries one, the model has no target to report: the
    // public inverse entry points still answer with the standard default
    // (`required_supply_solution`), but inventing that
    // number as the run's design point would misstate the report. Keep the
    // "no required pressure" state here.
    let has_prescribed = active.iter().any(|id| {
        project
            .network
            .emitters
            .get(id)
            .and_then(|emitter| emitter.min_pressure)
            .is_some_and(|pressure| pressure.bar().is_finite() && pressure.bar() > 0.0)
    });
    if !has_prescribed {
        return (None, None);
    }
    let mut options = crate::calc::calc_options_for_results(project);
    options.valve_kind = valve_kind;
    match spri_calc::required_supply_solution(&without_pumps, &options, Some(&active)) {
        Ok(Some(solution)) => {
            let Some(pressure) = solution.supply_pressure else {
                return (None, None);
            };
            (
                Some((
                    solution.results.summary.total_supply.l_min(),
                    pressure.bar(),
                )),
                None,
            )
        }
        Ok(None) => (None, None),
        Err(error) => (None, Some(error.to_string())),
    }
}

/// Pressure envelope of the **flowing** emitters: the one min/max/count used
/// by the panel, results window, PDF/XLSX summary and command line
/// (the one pressure-range figure).
///
/// "Flowing" means a solved emitter result with `flow > 0` (l/min); an
/// emitter with a stored pressure but no discharge is not a sprinkler the
/// report's pressure range describes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PressureEnvelope {
    /// Number of flowing emitters.
    pub count: usize,
    /// Lowest pressure among them, bar.
    pub min_bar: f64,
    /// Highest pressure among them, bar.
    pub max_bar: f64,
}

/// [`PressureEnvelope`] from the stored emitter results.
pub(crate) fn pressure_envelope(results: &Results) -> Option<PressureEnvelope> {
    let mut envelope: Option<PressureEnvelope> = None;
    for result in results.emitter.values() {
        if result.flow.l_min() <= 0.0 || !result.pressure.bar().is_finite() {
            continue;
        }
        let pressure = result.pressure.bar();
        envelope = Some(match envelope {
            None => PressureEnvelope {
                count: 1,
                min_bar: pressure,
                max_bar: pressure,
            },
            Some(current) => PressureEnvelope {
                count: current.count + 1,
                min_bar: current.min_bar.min(pressure),
                max_bar: current.max_bar.max(pressure),
            },
        });
    }
    envelope
}

/// Highest stored pipe velocity (m/s), the one figure for panel, results
/// window, PDF/XLSX and command line.
pub(crate) fn max_velocity(results: &Results) -> f64 {
    results
        .pipe
        .values()
        .map(|result| result.velocity_m_s.abs())
        .fold(0.0_f64, f64::max)
}

/// Build the diagram of a solved project (`None` without a supply).
pub(crate) fn supply_diagram(
    project: &Project,
    results: &Results,
    valve_kind: ValveKind,
) -> Option<SupplyDiagram> {
    let (q_op, p_op) = operating_point(project, results)?;
    let (design, design_error) = design_point(project, results, valve_kind);
    // Sample the available curve over the catalog range and beyond both points.
    let mut end = q_op.max(design.map_or(0.0, |(flow, _)| flow));
    for supply in project.network.supplies.values() {
        if let SupplyKind::Curve(points) = &supply.kind {
            for point in points {
                end = end.max(point.flow.l_min());
            }
        }
    }
    for pump in project.network.pumps.values() {
        for point in &pump.curve {
            end = end.max(point.flow.l_min() * pump.speed.max(0.0));
        }
    }
    let end = (end * 1.25).max(1.0);
    let samples = 48;
    let available = (0..=samples)
        .filter_map(|index| {
            let flow = end * f64::from(index) / f64::from(samples);
            available_feed_bar(project, flow).map(|pressure| (flow, pressure))
        })
        .collect();
    let mut diagram = SupplyDiagram {
        available,
        design,
        operating: (q_op, p_op),
        exponent: demand_exponent_of_results(project),
        verdict: SupplyVerdict::Ok,
        design_error,
    };
    diagram.verdict = supply_verdict(project, &diagram);
    Some(diagram)
}

/// Tolerance of gate A in percent.
const DUTY_TOLERANCE_PERCENT: f64 = 3.0;
/// Convergence tolerance of gate C in bar.
const INTERSECTION_TOLERANCE_BAR: f64 = 1.0e-6;
/// Gate B (curve bracketing) has no tolerance.
///
const GATE_B_TOLERANCE_BAR: f64 = 0.0;
/// Maximum passes of the gate C bracket.
const INTERSECTION_MAX_PASSES: usize = 100;

/// Evaluate the three `n.OK` supply gates against the
/// diagram's design point and the one available feed curve.
///
/// * A — suitability: `dev% = (p_curve(Q_hydr) - a)/a·100`; fail iff
///   `dev < 0` **and** `|dev| >= 3.0` (so `dev = -3.0` fails).
/// * B — bracketing of the transformed curve `(W_i, D_i)` against the first
///   demand line `a·(W_i/Q_hydr)^exp`.
/// * C — the bracketed intersection with `|Δp| <= 1e-6 bar` and <= 100 passes.
///
/// The curve is read through [`available_feed_bar`] only (the existing
/// `PumpCurve::head_bar` / [`curve_pressure_bar`](crate::draw::supply::curve_pressure_bar)
/// interpolation); there is no second curve model.
fn supply_verdict(project: &Project, diagram: &SupplyDiagram) -> SupplyVerdict {
    let Some((q_hydr, required_bar)) = diagram.design else {
        return SupplyVerdict::Ok;
    };
    if q_hydr <= 0.0 || !required_bar.is_finite() || required_bar <= 0.0 {
        return SupplyVerdict::Ok;
    }

    // A — curve suitability.
    if let Some(curve_bar) = available_feed_bar(project, q_hydr) {
        let dev_percent = (curve_bar - required_bar) / required_bar * 100.0;
        if dev_percent < 0.0 && dev_percent.abs() >= DUTY_TOLERANCE_PERCENT {
            return SupplyVerdict::NoIntersection(NoIntersectionReason::Suitability);
        }
    }

    // B/C only apply to an actual characteristic curve. A fixed-pressure
    // supply is a horizontal line that brackets every monotone demand line.
    let Some(flows) = curve_flows(project) else {
        return SupplyVerdict::Ok;
    };
    let demand_at =
        |flow_l_min: f64| required_bar * (flow_l_min.max(0.0) / q_hydr).powf(diagram.exponent);
    let Some((&first_flow, &last_flow)) = flows.first().zip(flows.last()) else {
        return SupplyVerdict::Ok;
    };
    // The available feed over all breakpoints, as a curve for the one
    // system-line predicate. Its endpoints and the reference
    // point are breakpoints, so interpolation never invents a figure here.
    let feed_points: Vec<(f64, f64)> = flows
        .iter()
        .filter_map(|&flow| available_feed_bar(project, flow).map(|bar| (flow, bar)))
        .collect();
    let Some(feed_curve) = PumpCurve::new(feed_points).ok() else {
        return SupplyVerdict::Ok;
    };
    // Gate B brackets the endpoints of the design point's
    // system line, with no tolerance; the 3 %
    // duty tolerance belongs to gate A only.
    let brackets = spri_hydraulics::curve_crosses_system_line(
        &feed_curve,
        q_hydr,
        required_bar,
        diagram.exponent,
        GATE_B_TOLERANCE_BAR,
    );
    if !brackets {
        return SupplyVerdict::NoIntersection(NoIntersectionReason::Bracketing);
    }

    // C — bracketed bisection of `curve(Q) - demand(Q)`, 1e-6 bar.
    let difference = |flow_l_min: f64| {
        available_feed_bar(project, flow_l_min).map(|curve| curve - demand_at(flow_l_min))
    };
    let mut low = first_flow;
    let mut high = last_flow;
    for _ in 0..INTERSECTION_MAX_PASSES {
        let middle = 0.5 * (low + high);
        let Some(value) = difference(middle) else {
            return SupplyVerdict::NoIntersection(NoIntersectionReason::Convergence);
        };
        if value.abs() <= INTERSECTION_TOLERANCE_BAR || high - low <= 1.0e-9 {
            return SupplyVerdict::Ok;
        }
        if value > 0.0 {
            low = middle;
        } else {
            high = middle;
        }
    }
    SupplyVerdict::NoIntersection(NoIntersectionReason::Convergence)
}

/// Flows of the characteristic curve(s) that gate B brackets: the speed-scaled
/// pump points and the supply-curve points, ascending and deduplicated.
///
/// `None` when the project has neither a placed pump nor a curve supply.
fn curve_flows(project: &Project) -> Option<Vec<f64>> {
    let mut flows = Vec::new();
    for pump in project
        .network
        .pumps
        .values()
        .filter(|pump| pump.node.is_some())
    {
        if pump.curve.len() < 2 {
            continue;
        }
        let speed = pump.speed.max(0.0);
        flows.extend(pump.curve.iter().map(|point| point.flow.l_min() * speed));
    }
    for supply in project.network.supplies.values() {
        if let SupplyKind::Curve(points) = &supply.kind {
            flows.extend(points.iter().map(|point| point.flow.l_min()));
        }
    }
    if flows.is_empty() {
        return None;
    }
    // Parallel trains share the pressure and add their flows: the combined
    // curve's breakpoints are the total flows at each train's breakpoint
    // pressures. The single-pump flows would end the gate's range at one
    // pump's last point, below a design flow two pumps deliver together.
    let trains = supply_trains(project);
    if trains.len() > 1 {
        let mut pressures = Vec::new();
        for (supply, pumps) in &trains {
            for curve in pumps {
                for point in curve.points() {
                    pressures.extend(train_pressure_bar(supply, pumps, point.0));
                }
            }
        }
        let combined: Vec<f64> = pressures
            .into_iter()
            .filter_map(|p| {
                trains
                    .iter()
                    .map(|train| train_flow_at(train, p))
                    .sum::<Option<f64>>()
            })
            .collect();
        if !combined.is_empty() {
            flows = combined;
        }
    }
    flows.sort_by(|left, right| left.total_cmp(right));
    flows.dedup_by(|left, right| (*left - *right).abs() <= 1.0e-9);
    Some(flows)
}

/// Speed-scaled pump curve in `(flow l/min, head bar)` units.
///
/// Affinity laws: `Q ∝ n`, `H ∝ n²`.
fn scaled_pump_curve(pump: &Pump) -> Option<PumpCurve> {
    if pump.curve.len() < 2 {
        return None;
    }
    let speed = pump.speed.max(0.0);
    let points = pump
        .curve
        .iter()
        .map(|point| {
            (
                point.flow.l_min() * speed,
                point.head_m.m() * HEAD_BAR_PER_M * speed * speed,
            )
        })
        .collect();
    PumpCurve::new(points).ok()
}

/// Duty flow through a pump: the flow of an adjacent real pipe.
///
/// The solver represents the pump as a link between the pump node and a
/// virtual downstream node, so the pump link itself has no model pipe result.
/// A pump sits on a degree-2 node, hence both adjacent pipes carry the
/// pump's flow; the largest reported flow is used.
fn pump_duty_flow_l_min(project: &Project, results: &Results, node: NodeId) -> f64 {
    project
        .network
        .pipes
        .values()
        .filter(|pipe| pipe.from == node || pipe.to == node)
        .filter_map(|pipe| results.pipe.get(&pipe.id))
        .map(super::export_formats::pipe_flow_l_min)
        .fold(0.0_f64, f64::max)
}

/// Duty figures for every placed pump.
fn pump_figures(
    project: &Project,
    results: &Results,
    required_supply_bar: Option<f64>,
) -> Vec<crate::panel::PumpFigures> {
    let mut figures = Vec::new();
    for pump in project.network.pumps.values() {
        let Some(node) = pump.node else {
            continue;
        };
        let Some(curve) = scaled_pump_curve(pump) else {
            continue;
        };
        let flow_l_min = pump_duty_flow_l_min(project, results, node);
        let head_bar = curve.head_bar(flow_l_min);
        let suction_bar = results
            .node
            .get(&node)
            .map(|result| result.pressure.bar())
            .unwrap_or(0.0);
        let label = if pump.label.trim().is_empty() {
            pump.number.clone()
        } else {
            pump.label.clone()
        };
        figures.push(crate::panel::PumpFigures {
            id: pump.id,
            label,
            flow_l_min,
            head_bar,
            suction_bar,
            discharge_bar: suction_bar + head_bar,
            // The design pressure is referenced at the feed node; the pump
            // outlet needs it minus the loss between feed and pump inlet.
            required_outlet_bar: required_supply_bar.map(|required| {
                let feed_bar = project
                    .network
                    .supplies
                    .values()
                    .next()
                    .and_then(|supply| results.node.get(&supply.node))
                    .map_or(suction_bar, |node| node.pressure.bar());
                required - (feed_bar - suction_bar)
            }),
        });
    }
    figures
}

// ---------------------------------------------------------------------------
// Pure formatting: HTML
// ---------------------------------------------------------------------------

/// Escape text taken from the drawing before it enters HTML.
pub(crate) fn html_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

/// A model string for a table cell; empty values become an en dash.
fn text_cell(value: &str) -> String {
    if value.trim().is_empty() {
        "–".to_string()
    } else {
        html_escape(value)
    }
}

/// A positive design quantity with its unit; zero means "not set".
fn positive_quantity(quantity: Quantity, value: f64, decimals: usize) -> String {
    if value > 0.0 {
        crate::units::current().format(quantity, value, decimals)
    } else {
        "–".to_string()
    }
}

/// A positive model value in the display units without the unit symbol;
/// zero means "not set".
fn positive_value(quantity: Quantity, value: f64, decimals: usize) -> String {
    if value > 0.0 {
        crate::units::current().format_value(quantity, value, decimals)
    } else {
        "–".to_string()
    }
}

/// A positive duration in minutes (time is not a display-unit quantity).
fn positive_minutes(value: f64) -> String {
    if value > 0.0 {
        format!("{value:.0} min")
    } else {
        "–".to_string()
    }
}

/// Pressure in bar with three decimals (`–` when absent). The printed value
/// follows the report display rules ([`ReportDisplay`]): below the pressure
/// accuracy threshold it prints as zero, and a printed zero as a blank cell.
fn pressure_cell(display: ReportDisplay, value: Option<f64>) -> String {
    let units = crate::units::current();
    value
        .map(|value| display.format_value(units, Quantity::Pressure, value, 3))
        .unwrap_or_else(|| "–".to_string())
}

/// Pressure loss `Δp` with the printed four decimals.
fn pressure_loss_cell(display: ReportDisplay, value: Option<f64>) -> String {
    let units = crate::units::current();
    value
        .map(|value| display.format_value(units, Quantity::Pressure, value, 4))
        .unwrap_or_else(|| "–".to_string())
}

/// Flow in the display units with one decimal (`–` when absent); the report
/// display rules hide noise-level flows and print a zero as a blank cell.
fn flow_cell(display: ReportDisplay, value: Option<f64>) -> String {
    let units = crate::units::current();
    value
        .map(|value| display.format_value(units, Quantity::Flow, value, 1))
        .unwrap_or_else(|| "–".to_string())
}

/// Velocity in the display units with two decimals (`–` when absent).
fn velocity_cell(display: ReportDisplay, value: Option<f64>) -> String {
    let units = crate::units::current();
    value
        .map(|value| display.format_value(units, Quantity::Velocity, value, 2))
        .unwrap_or_else(|| "–".to_string())
}

/// The verdict line and CSS class, from the one [`supply_verdict_text`].
fn verdict(meta: &ReportMeta) -> (String, &'static str) {
    let class = match supply_outcome(meta) {
        SupplyOutcome::NoIntersection(_) | SupplyOutcome::Insufficient { .. } => "bad",
        SupplyOutcome::Sufficient { .. } => "ok",
        SupplyOutcome::Undetermined => "unknown",
    };
    (supply_verdict_text(meta, VerdictStyle::Detailed), class)
}

/// How much of the supply verdict a caller shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictStyle {
    /// Full sentence with required/available/reserve figures (panel, HTML).
    Detailed,
    /// One-line state for the results window/PDF summary.
    Short,
}

/// The one supply verdict sentence, from the one [`SupplyOutcome`]
/// `Detailed` carries the same figures and rounding in the
/// panel, results window and HTML report; `Short` is the results-window state.
pub fn supply_verdict_text(meta: &ReportMeta, style: VerdictStyle) -> String {
    let units = crate::units::current();
    let flow_l_min = meta.supply_flow_l_min.unwrap_or(0.0);
    let outcome = supply_outcome(meta);
    match style {
        VerdictStyle::Short => match outcome {
            SupplyOutcome::NoIntersection(_) => t("exp.no_intersection_pump_curve").to_string(),
            SupplyOutcome::Sufficient { .. } => t("fmt.supply_sufficient").to_string(),
            SupplyOutcome::Insufficient { .. } => t("fmt.supply_insufficient").to_string(),
            SupplyOutcome::Undetermined => match meta.available_bar {
                Some(available) => tf(
                    "fmt.available_supply_bar_no_required",
                    &[("available", &units.format(Quantity::Pressure, available, 3))],
                ),
                None => t("fmt.no_supply_figures_available").to_string(),
            },
        },
        VerdictStyle::Detailed => match outcome {
            SupplyOutcome::NoIntersection(_) => t("exp.no_intersection_pump_curve").to_string(),
            SupplyOutcome::Sufficient {
                required_bar,
                available_bar,
                reserve_bar,
            } if required_bar < 0.0 => tf(
                "exp.supply_sufficient_surplus_bar_at",
                &[
                    (
                        "required",
                        &units.format(Quantity::Pressure, -required_bar, 2),
                    ),
                    ("flow_l_min", &units.format(Quantity::Flow, flow_l_min, 1)),
                    (
                        "available",
                        &units.format(Quantity::Pressure, available_bar, 2),
                    ),
                    (
                        "required2",
                        &units.format(Quantity::Pressure, reserve_bar, 2),
                    ),
                ],
            ),
            SupplyOutcome::Sufficient {
                required_bar,
                available_bar,
                reserve_bar,
            } => tf(
                "exp.supply_sufficient_bar_required_at",
                &[
                    (
                        "required",
                        &units.format(Quantity::Pressure, required_bar, 2),
                    ),
                    ("flow_l_min", &units.format(Quantity::Flow, flow_l_min, 1)),
                    (
                        "available",
                        &units.format(Quantity::Pressure, available_bar, 2),
                    ),
                    (
                        "required2",
                        &units.format(Quantity::Pressure, reserve_bar, 2),
                    ),
                ],
            ),
            SupplyOutcome::Insufficient {
                required_bar,
                available_bar,
                shortfall_bar,
            } => tf(
                "exp.supply_insufficient_bar_required_at",
                &[
                    (
                        "required",
                        &units.format(Quantity::Pressure, required_bar, 2),
                    ),
                    ("flow_l_min", &units.format(Quantity::Flow, flow_l_min, 1)),
                    (
                        "available",
                        &units.format(Quantity::Pressure, available_bar, 2),
                    ),
                    (
                        "available2",
                        &units.format(Quantity::Pressure, shortfall_bar, 2),
                    ),
                ],
            ),
            SupplyOutcome::Undetermined => match (meta.required_bar, meta.available_bar) {
                (Some(required), None) => tf(
                    "exp.required_supply_pressure_bar_at",
                    &[
                        ("required", &units.format(Quantity::Pressure, required, 2)),
                        ("flow_l_min", &units.format(Quantity::Flow, flow_l_min, 1)),
                    ],
                ),
                (None, Some(available)) => tf(
                    "exp.supply_pressure_available_bar_at",
                    &[
                        ("available", &units.format(Quantity::Pressure, available, 2)),
                        ("flow_l_min", &units.format(Quantity::Flow, flow_l_min, 1)),
                    ],
                ),
                _ => tf(
                    "exp.supply_sufficiency_not_determined_flow",
                    &[("flow_l_min", &units.format(Quantity::Flow, flow_l_min, 1))],
                ),
            },
        },
    }
}

/// Radio/checkbox entries of the cover's `Anlagenart` block, in this order
/// (`Nass`, `Trocken`, `TrockenS`, `TrockenV`, `Tandem`, …).
///
///
/// The ticked entry comes from [`CoverData::system`], which reads the stored
/// run snapshot for a solved record. A dry system with the quick-opener flag
/// is the `Trockenschnellanlage` entry, not a second system type.
fn cover_system_options(cover: &CoverData) -> Vec<(bool, &'static str)> {
    use crate::setup::SystemType;
    let system = cover.system;
    vec![
        (system == SystemType::Wet, t("exp.cover.system_wet")),
        (
            system == SystemType::Dry && !cover.dry_accelerator,
            t("exp.cover.system_dry"),
        ),
        (
            system == SystemType::Dry && cover.dry_accelerator,
            t("exp.cover.system_dry_quick"),
        ),
        (
            system == SystemType::PreAction,
            t("exp.cover.system_pre_action"),
        ),
        (
            system == SystemType::TailEnd,
            t("exp.cover.system_tail_end"),
        ),
        (system == SystemType::Deluge, t("exp.cover.system_deluge")),
        (system == SystemType::Hydrant, t("exp.cover.system_hydrant")),
        (system == SystemType::Foam, t("exp.cover.system_foam")),
    ]
}

/// The pressure-loss table (Rohrleitungs- und Sprinklerzeilen) of the report:
/// one `pipe-row` per pipe, then one `sprinkler-row` per sprinkler of the
/// report; eighteen columns, numeric cells carry the `num`
/// class. The one producer of these rows: the HTML table pages render the
/// pipe rows through [`super::report_doc::render_html`], and
/// `report_tables().pipes` is this table's plain text (PDF, XLSX, CSV, dock
/// panel and results window).
pub(crate) fn pressure_loss_table(project: &Project) -> DocTable {
    let display = ReportOptions::from_project(project).display();
    let units = crate::units::current();
    let results = project.results.as_ref();
    // One relaxation for the system block/cover and this column
    //
    let flow_arrival_s = crate::features::dry::flow_arrival_times_s(project);
    let flow_floor_m3_s = crate::features::dry::flow_floor_m3_s(project);
    let mut pipes: Vec<&Pipe> = project
        .network
        .pipes
        .values()
        .filter(|pipe| display.prints_pipe(pipe.length.m()))
        .collect();
    let supply_first = display.supply_pipes_first();
    pipes.sort_by(|left, right| {
        let rank =
            |pipe: &Pipe| supply_first && pipe.role != spri_model::network::PipeRole::Zuleitung;
        rank(left)
            .cmp(&rank(right))
            .then_with(|| crate::calc::report_doc::natural_cmp(&left.number, &right.number))
            .then_with(|| left.id.cmp(&right.id))
    });
    // One valve plan per render, not one per pipe.
    let hydraulic_lengths = spri_calc::pipe_hydraulic_lengths(
        project,
        &project.tables,
        &crate::calc::calc_options_for_results(project),
    );
    let pump_nodes: std::collections::BTreeSet<spri_model::NodeId> = project
        .network
        .pumps
        .values()
        .filter_map(|pump| pump.node)
        .collect();
    let mut rows = Vec::new();
    // |Q|, Δp total and v per pipe row, for the percentage tints.
    let mut tint_values: Vec<[Option<f64>; 3]> = Vec::new();
    for pipe in pipes {
        let result = results.and_then(|results| results.pipe.get(&pipe.id));
        // A floating-island node has no pressure: print blank, not the held
        // solver head.
        let node_pressure = |id| {
            results
                .and_then(|results| results.node.get(&id))
                .filter(|node| node.connected)
                .map(|node| node.pressure.bar())
        };
        let mut p_start = node_pressure(pipe.from);
        let mut p_end = node_pressure(pipe.to);
        // A pump splits its node: the stored node pressure is the suction side, and the
        // discharge pipe's end at the pump is at suction + head. Rebuild a pump end from the far
        // end and the pipe's own loss (`p_from − p_to = total_loss`), so the row does not print
        // the pump head as the pipe's Δp. For the suction pipe this gives
        // the same suction pressure.
        if let Some(loss) = result.map(|result| result.total_loss.bar()) {
            match (
                pump_nodes.contains(&pipe.from),
                pump_nodes.contains(&pipe.to),
            ) {
                (true, false) => p_start = p_end.map(|p| p + loss),
                (false, true) => p_end = p_start.map(|p| p - loss),
                _ => {}
            }
        }
        let hydraulic_m = hydraulic_lengths
            .get(&pipe.id)
            .map(spri_calc::PipeHydraulicLength::hydraulic_m);
        let friction_per_m = result.zip(hydraulic_m).and_then(|(result, length)| {
            (length > 0.0).then(|| result.friction_loss.bar() / length)
        });
        let static_head_m = elevation_m(project, pipe.to) - elevation_m(project, pipe.from);
        // The emitter may sit at either end (a branch drawn from the head
        // back to the tee); print its design flow either way.

        let emitter =
            emitter_at_node(project, pipe.from).or_else(|| emitter_at_node(project, pipe.to));
        let sprinkler_flow = emitter
            .and_then(|emitter| results.and_then(|results| results.emitter.get(&emitter.id)))
            .map(|result| result.flow.l_min());
        // Report sign convention: p_beg is the lower pressure, p_end the
        // higher one, Δp total = p_end − p_beg.
        let p_beg = match (p_start, p_end) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (value, None) | (None, value) => value,
        };
        let p_end_hi = match (p_start, p_end) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (value, None) | (None, value) => value,
        };
        let p_drop = p_start.zip(p_end).map(|(a, b)| (a - b).abs());
        tint_values.push([
            result.map(|result| result.flow.l_min().abs()),
            p_drop.or_else(|| result.map(|result| result.total_loss.bar().abs())),
            result.map(|result| result.velocity_m_s.abs()),
        ]);
        rows.push(DocRow {
            class: Some("pipe-row".to_string()),
            cells: vec![
                Cell::text(dash(&pipe.number)),
                Cell::text(dash(&node_text(project, pipe.from))),
                Cell::text(dash(&node_text(project, pipe.to))),
                Cell::num(pressure_cell(display, p_beg)),
                Cell::num(
                    emitter
                        .map(|emitter| {
                            units.format_display(
                                units.k_factor_to_display(
                                    emitter.k_factor.exponent(),
                                    emitter.k_factor.l_min_bar(),
                                ),
                                display.k_decimals(),
                            )
                        })
                        .unwrap_or_else(|| "–".to_string()),
                ),
                Cell::num(flow_cell(display, sprinkler_flow)),
                // Signed flow: `ReportDisplay` decides whether the sign is
                // printed ("always positive" off keeps a real reverse flow),
                //
                Cell::num(flow_cell(display, result.map(|result| result.flow.l_min()))),
                Cell::num(if pipe.nominal_dn > 0 {
                    units.format_value(Quantity::Diameter, f64::from(pipe.nominal_dn), 0)
                } else {
                    "–".to_string()
                }),
                Cell::num(units.format_value(Quantity::Length, pipe.length.m(), 2)),
                Cell::text(dash(&fittings_text(project, pipe))),
                Cell::num(
                    hydraulic_m
                        .map(|value| units.format_value(Quantity::Length, value, 2))
                        .unwrap_or_else(|| "–".to_string()),
                ),
                Cell::num(
                    friction_per_m
                        .map(|value| units.format_value(Quantity::PressureGradient, value, 4))
                        .unwrap_or_else(|| "–".to_string()),
                ),
                Cell::num(units.format_value(Quantity::Length, static_head_m, 2)),
                Cell::num(pressure_loss_cell(
                    display,
                    p_drop.or_else(|| result.map(|result| result.total_loss.bar())),
                )),
                Cell::num(pressure_cell(display, p_end_hi)),
                Cell::num(velocity_cell(
                    display,
                    result.map(|result| result.velocity_m_s),
                )),
                Cell::num(if display.shows_flow_times() {
                    super::export_formats::flow_time_cell(
                        result.map(|result| result.flow.m3_s()),
                        flow_floor_m3_s,
                        pipe,
                        &flow_arrival_s,
                    )
                } else {
                    String::new()
                }),
                Cell::text(dash(&pipe_remark(project, pipe))),
            ],
        });
    }

    apply_percent_tints(&mut rows, &tint_values, display.percent_tints());

    // Sprinkler rows of the pressure-loss table: appended after the pipes.
    // `p_start` is the branch-node pressure; the head pressure is `p_end` when
    // the undrawn connection is a pipe (`arm_over_length_m`), otherwise
    // the two are the same (`p_total` = 0).
    if let Some(results) = results {
        let mut emitters: Vec<&Emitter> = project
            .network
            .emitters
            .values()
            .filter(|emitter| is_sprinkler(emitter))
            .collect();
        emitters.sort_by(|left, right| {
            crate::calc::report_doc::natural_cmp(&left.number, &right.number)
                .then_with(|| left.id.cmp(&right.id))
        });
        for emitter in emitters {
            let result = results.emitter.get(&emitter.id);
            // A sprinkler on a floating island has no result:
            // its row stays blank instead of printing the held head as 0.00 bar.
            let connected = results
                .node
                .get(&emitter.node)
                .is_some_and(|node| node.connected);
            let head_pressure = result
                .filter(|_| connected)
                .map(|result| result.pressure.bar());
            let branch_pressure = results
                .node
                .get(&emitter.node)
                .filter(|node| node.connected)
                .map(|result| result.pressure.bar());
            let drop = branch_pressure
                .zip(head_pressure)
                .map(|(branch, head)| (branch - head).abs())
                .unwrap_or(0.0);
            // Sprinkler rows follow the same `ReportDisplay` rules as the
            // pipe rows (accuracy threshold, zero as space).
            let pressure_text = |value: Option<f64>| pressure_cell(display, value);
            let flow_text = |value: Option<f64>| flow_cell(display, value);
            let diameter = emitter
                .connection
                .as_ref()
                .filter(|connection| connection.nominal_dn > 0)
                .map(|connection| connection.nominal_dn.to_string())
                .unwrap_or_default();
            rows.push(DocRow {
                class: Some("sprinkler-row".to_string()),
                cells: vec![
                    Cell::text(emitter.number.clone()),
                    Cell::text(node_text(project, emitter.node)),
                    Cell::text(node_text(project, emitter.node)),
                    Cell::num(pressure_text(branch_pressure)),
                    Cell::num(units.format_display(
                        units.k_factor_to_display(
                            emitter.k_factor.exponent(),
                            emitter.k_factor.l_min_bar(),
                        ),
                        display.k_decimals(),
                    )),
                    Cell::num(flow_text(
                        result
                            .filter(|_| connected)
                            .map(|result| result.flow.l_min()),
                    )),
                    Cell::num(flow_text(
                        result
                            .filter(|_| connected)
                            .map(|result| result.flow.l_min()),
                    )),
                    Cell::num(diameter),
                    Cell::num(units.format_value(Quantity::Length, 0.0, 2)),
                    Cell::text(String::new()),
                    Cell::num(units.format_value(Quantity::Length, 0.0, 2)),
                    Cell::num(units.format_value(Quantity::PressureGradient, 0.0, 4)),
                    Cell::num(units.format_value(Quantity::Length, 0.0, 2)),
                    Cell::num(pressure_loss_cell(display, Some(drop))),
                    Cell::num(pressure_text(head_pressure)),
                    Cell::num(units.format_value(Quantity::Velocity, 0.0, 2)),
                    Cell::num("–".to_string()),
                    Cell::text(String::new()),
                ],
            });
        }
    }

    DocTable {
        headers: vec![
            t("exp.th.designation").to_string(),
            t("exp.th.start_node").to_string(),
            t("exp.th.end_node").to_string(),
            unit_label("exp.th.p_start", units, Quantity::Pressure),
            t("exp.th.k_factor").to_string(),
            unit_label("exp.th.q_sprinkler", units, Quantity::Flow),
            unit_label("exp.th.q_pipe", units, Quantity::Flow),
            unit_label("exp.th.dn", units, Quantity::Diameter),
            unit_label("exp.th.pipe_length", units, Quantity::Length),
            t("exp.th.fittings").to_string(),
            unit_label("exp.th.hydraulic_length", units, Quantity::Length),
            unit_label("exp.th.friction", units, Quantity::PressureGradient),
            unit_label("exp.th.static_head", units, Quantity::Length),
            unit_label("exp.th.total_loss", units, Quantity::Pressure),
            unit_label("exp.th.p_end", units, Quantity::Pressure),
            unit_label("exp.th.velocity", units, Quantity::Velocity),
            t("exp.th.flow_time").to_string(),
            t("exp.th.remarks").to_string(),
        ],
        rows,
    }
}

/// The sprinkler table: number, node, K, minimum pressure, pressure,
/// flow, required flow and OK/FAIL. The one producer of the HTML report's
/// sprinkler table, the PDF/XLSX/CSV table and the dock panel.
pub(crate) fn sprinkler_table(project: &Project) -> DocTable {
    let display = ReportOptions::from_project(project).display();
    let units = crate::units::current();
    let results = project.results.as_ref();
    let node = |id: NodeId| dash(&node_text(project, id));
    let mut emitters: Vec<&Emitter> = project
        .network
        .emitters
        .values()
        .filter(|emitter| is_sprinkler(emitter))
        .collect();
    emitters.sort_by(|left, right| {
        crate::calc::report_doc::natural_cmp(&left.number, &right.number)
            .then_with(|| left.id.cmp(&right.id))
    });
    let mut rows = Vec::new();
    if emitters.is_empty() {
        rows.push(DocRow::new(vec![Cell::spanning(t("exp.no_sprinklers"), 8)]));
    }
    for emitter in emitters {
        let result = results.and_then(|results| results.emitter.get(&emitter.id));
        let pressure = result.map(|result| result.pressure.bar());
        let flow = result.map(|result| result.flow.l_min());
        let required_flow = required_emitter_flow(project, emitter);
        let minimum = emitter.min_pressure.map(|value| value.bar());
        // Verdict on the emitter's own requirement
        // `q_req = max(K·p_min^n, |q_input|, coverage·density)`
        // (`required_emitter_flow`), the same figure as the
        // required-flow column. The raw `Mindestdruck` alone would certify a
        // density-bound or q_input-bound shortfall as OK.
        let (status, class) = match (flow, required_flow) {
            (Some(flow), Some(required)) if flow + 1e-9 < required => ("✗ FAIL", "num bad"),
            (Some(_), _) => ("OK", "num ok"),
            _ => ("–", "num unknown"),
        };
        rows.push(DocRow {
            class: Some("sprinkler-row".to_string()),
            cells: vec![
                Cell::text(dash(&emitter.number)),
                Cell::text(node(emitter.node)),
                Cell::num(units.format_display(
                    units.k_factor_to_display(
                        emitter.k_factor.exponent(),
                        emitter.k_factor.l_min_bar(),
                    ),
                    display.k_decimals(),
                )),
                Cell::num(pressure_cell(display, minimum)),
                Cell::num(pressure_cell(display, pressure)),
                Cell::num(flow_cell(display, result.map(|result| result.flow.l_min()))),
                Cell::num(flow_cell(display, required_emitter_flow(project, emitter))),
                Cell::with_class(status, class),
            ],
        });
    }
    DocTable {
        headers: vec![
            t("exp.th.no").to_string(),
            t("exp.th.node").to_string(),
            t("exp.th.k_factor").to_string(),
            unit_label("exp.th.min_pressure", units, Quantity::Pressure),
            unit_label("exp.th.pressure", units, Quantity::Pressure),
            unit_label("exp.th.flow", units, Quantity::Flow),
            unit_label("exp.th.required_flow", units, Quantity::Flow),
            t("exp.th.status").to_string(),
        ],
        rows,
    }
}

/// The node table (RSP-06): number, elevation and pressure. The one producer
/// of the HTML report's node table, the PDF/XLSX/CSV table and the dock panel.
pub(crate) fn node_table(project: &Project) -> DocTable {
    let units = crate::units::current();
    let display = ReportOptions::from_project(project).display();
    let results = project.results.as_ref();
    let mut nodes: Vec<&spri_model::Node> = project.network.nodes.values().collect();
    nodes.sort_by(|left, right| {
        crate::calc::report_doc::natural_cmp(&left.number, &right.number)
            .then_with(|| left.id.cmp(&right.id))
    });
    let mut rows = Vec::new();
    if nodes.is_empty() {
        rows.push(DocRow::new(vec![Cell::spanning(t("exp.no_nodes"), 3)]));
    }
    for item in nodes {
        // Floating-island nodes have no physical pressure: blank, not a held
        // head.
        let pressure = results
            .and_then(|results| results.node.get(&item.id))
            .filter(|result| result.connected)
            .map(|result| result.pressure.bar());
        rows.push(DocRow::new(vec![
            Cell::text(dash(if item.number.trim().is_empty() {
                &item.label
            } else {
                &item.number
            })),
            Cell::num(units.format_value(Quantity::Length, item.elevation.m(), 2)),
            Cell::num(pressure_cell(display, pressure)),
        ]));
    }
    DocTable {
        headers: vec![
            t("exp.th.node").to_string(),
            unit_label("exp.th.elevation", units, Quantity::Length),
            unit_label("exp.th.pressure", units, Quantity::Pressure),
        ],
        rows,
    }
}

/// The detail sections after the pressure-loss table (sprinklers, nodes,
/// hydrants, the four design-density sprinklers, warnings) as document blocks:
/// One source for the HTML report and the PDF.
pub(crate) fn detail_blocks(project: &Project) -> Vec<Block> {
    let display = ReportOptions::from_project(project).display();
    let units = crate::units::current();
    let results = project.results.as_ref();
    let node = |id: NodeId| dash(&node_text(project, id));

    // Sprinkler table: node, K, Q, p and OK/FAIL; node table
    // (RSP-06): number, elevation, pressure.
    let mut blocks = vec![
        Block::Heading(t("exp.h2.sprinklers").to_string()),
        Block::Table(sprinkler_table(project)),
        Block::Heading(t("exp.h2.nodes").to_string()),
        Block::Table(node_table(project)),
        // Hydrants: the section is always present so the report
        // structure is stable.
        Block::Heading(t("exp.h2.hydrants").to_string()),
    ];
    let hydrants: Vec<&Emitter> = project
        .network
        .emitters
        .values()
        .filter(|emitter| emitter.kind == EmitterKind::Hydrant)
        .collect();
    if hydrants.is_empty() {
        blocks.push(Block::Text(t("exp.no_hydrants_defined").to_string()));
    } else {
        blocks.push(Block::Table(DocTable {
            headers: vec![
                t("exp.th.hydrant").to_string(),
                t("exp.th.node").to_string(),
                unit_label("exp.th.min_flow", units, Quantity::Flow),
                unit_label("exp.th.min_pressure", units, Quantity::Pressure),
                unit_label("exp.th.flow_2", units, Quantity::Flow),
                unit_label("exp.th.pressure", units, Quantity::Pressure),
                t("exp.th.status").to_string(),
            ],
            rows: hydrants
                .into_iter()
                .map(|hydrant| {
                    let result = results.and_then(|results| results.emitter.get(&hydrant.id));
                    let (status, class) = match result {
                        Some(result) if result.flow.l_min() > 0.0 => (t("exp.status.active"), "ok"),
                        Some(_) => (t("exp.status.inactive"), "unknown"),
                        None => (t("exp.status.not_calculated"), "unknown"),
                    };
                    DocRow {
                        class: Some("hydrant-row".to_string()),
                        cells: vec![
                            Cell::text(dash(&hydrant.number)),
                            Cell::text(node(hydrant.node)),
                            Cell::num(flow_cell(display, Some(hydrant.min_flow.l_min()))),
                            Cell::num(pressure_cell(
                                display,
                                hydrant.min_pressure.map(|value| value.bar()),
                            )),
                            Cell::num(flow_cell(display, result.map(|result| result.flow.l_min()))),
                            Cell::num(pressure_cell(
                                display,
                                result.map(|result| result.pressure.bar()),
                            )),
                            Cell::with_class(status, class),
                        ],
                    }
                })
                .collect(),
        }));
    }

    // Four design-density sprinklers (VdS R-01 d, item 8); the node
    // references and coordinates stand in for the plan positions.
    blocks.push(Block::Heading(
        t("exp.h2.four_design_density_sprinklers").to_string(),
    ));
    let density = density_sprinklers(project, results);
    if density.is_empty() {
        blocks.push(Block::Text(t("exp.no_calculated_sprinklers").to_string()));
    } else {
        blocks.push(Block::Note(t("exp.density_note").to_string()));
        blocks.push(Block::Table(DocTable {
            headers: vec![
                t("exp.th.sprinkler").to_string(),
                t("exp.th.node").to_string(),
                t("exp.th.k_factor").to_string(),
                unit_label("exp.th.q", units, Quantity::Flow),
                unit_label("exp.th.p", units, Quantity::Pressure),
                unit_label("exp.th.position_x_y_z", units, Quantity::Length),
            ],
            rows: density
                .into_iter()
                .map(|emitter| {
                    let result = results.and_then(|results| results.emitter.get(&emitter.id));
                    let position = project
                        .network
                        .nodes
                        .get(&emitter.node)
                        .and_then(|node| node.position)
                        .map(|[x, y, z]| {
                            format!(
                                "{}, {}, {}",
                                units.format_value(Quantity::Length, x, 2),
                                units.format_value(Quantity::Length, y, 2),
                                units.format_value(Quantity::Length, z, 2)
                            )
                        })
                        .unwrap_or_else(|| "–".to_string());
                    DocRow {
                        class: Some("density-row".to_string()),
                        cells: vec![
                            Cell::text(dash(&emitter.number)),
                            Cell::text(node(emitter.node)),
                            Cell::num(units.format_display(
                                units.k_factor_to_display(
                                    emitter.k_factor.exponent(),
                                    emitter.k_factor.l_min_bar(),
                                ),
                                display.k_decimals(),
                            )),
                            Cell::num(flow_cell(display, result.map(|result| result.flow.l_min()))),
                            Cell::num(pressure_cell(
                                display,
                                result.map(|result| result.pressure.bar()),
                            )),
                            Cell::num(position),
                        ],
                    }
                })
                .collect(),
        }));
    }

    // Warnings.
    blocks.push(Block::Heading(t("exp.h2.warnings").to_string()));
    match results {
        Some(results) if !results.warnings.is_empty() => blocks.push(Block::Table(DocTable {
            headers: vec![
                t("exp.col.code").to_string(),
                t("exp.col.message").to_string(),
            ],
            rows: results
                .warnings
                .iter()
                .map(|warning| {
                    DocRow::new(vec![
                        Cell::text(dash(&warning.code)),
                        Cell::text(dash(&warning.message)),
                    ])
                })
                .collect(),
        })),
        _ => blocks.push(Block::Text(t("exp.no_warnings").to_string())),
    }
    blocks
}

/// The cover page as document blocks: the one source of the
/// cover for the HTML report, the PDF and the results window. Plain text only;
/// the writers escape and lay it out.
pub(crate) fn cover_blocks(project: &Project, meta: &ReportMeta) -> Vec<Block> {
    let display = ReportOptions::from_project(project).display();
    let units = crate::units::current();
    let results = project.results.as_ref();
    let run = crate::features::dry::run_header(project);
    let cover = CoverData::from_project(project);
    let system = crate::features::dry::summary(project);
    let mut blocks = Vec::new();

    // Title block, address blocks (`ERRICHT` + `ANLAGES`),
    // system-type and calculated-for checks, cover fields and the meta grid.
    // Order and labels follow the cover:
    // Errichter, Betreiber, Projekt-Nr., Gebäude.
    let addresses = [
        (t("exp.cover.installer"), &cover.installer),
        (t("exp.cover.client"), &cover.client),
        (t("exp.cover.project_number"), &cover.project_number),
        (t("exp.cover.building"), &cover.building),
    ]
    .into_iter()
    .map(|(heading, lines)| {
        (
            heading.to_string(),
            lines
                .iter()
                .filter(|line| !line.trim().is_empty())
                .cloned()
                .collect(),
        )
    })
    .collect();
    let mut system_checks = vec![t("exp.label.system_type").to_string()];
    for (ticked, label) in cover_system_options(&cover) {
        system_checks.push(format!("{} {label}", checkbox(ticked)));
    }
    system_checks.push(format!(
        "{}: {} {}",
        t("exp.cover.effective_area"),
        checkbox(cover.favourable),
        t("exp.cover.favourable")
    ));
    system_checks.push(format!(
        "{} {}",
        checkbox(cover.unfavourable),
        t("exp.cover.unfavourable")
    ));
    let pump_pressure = is_pump_pressure(project);
    let vorgabe_checks = vec![
        t("exp.cover.vorgabe").to_string(),
        format!(
            "{} {}",
            checkbox(!pump_pressure),
            vorgabe_label(project, false)
        ),
        format!(
            "{} {}",
            checkbox(pump_pressure),
            vorgabe_label(project, true)
        ),
    ];
    let mut fields: Vec<Figure> = [
        (t("exp.label.clerk"), cover.clerk.clone()),
        (t("exp.label.project_date"), cover.date.clone()),
        (
            t("exp.cover.project_management"),
            cover.project_management.clone(),
        ),
        (
            t("exp.cover.c_value"),
            cover
                .c_value
                .map(|value| units.format_display(value, 0))
                .unwrap_or_default(),
        ),
        (t("exp.cover.pipe_standard"), cover.pipe_standard.clone()),
        (
            t("exp.cover.hydrants"),
            cover
                .hydrant_flow_l_min
                .map(|flow| units.format(Quantity::Flow, flow, 0))
                .unwrap_or_default(),
        ),
        (t("exp.cover.hydrant_node"), cover.hydrant_node.clone()),
        (t("exp.cover.branch_no"), cover.branch_no.clone()),
        (t("exp.cover.sprinkler_no"), cover.sprinkler_no.clone()),
    ]
    .into_iter()
    .filter(|(_, value)| !value.trim().is_empty())
    .map(|(label, value)| Figure::new(label, value, ""))
    .collect();
    if cover.system == crate::setup::SystemType::Deluge {
        for (label, value) in [
            (
                t("exp.cover.deluge_description"),
                cover.deluge_description.clone(),
            ),
            (t("exp.cover.deluge_size"), cover.deluge_size.clone()),
        ] {
            if !value.trim().is_empty() {
                fields.push(Figure::new(label, value, ""));
            }
        }
    }
    let mut meta_rows: Vec<(String, String)> = Vec::new();
    let mut meta_row = |label: &str, value: String| meta_rows.push((label.to_string(), value));
    meta_row(t("exp.label.project"), dash(&project.header.object_name));
    meta_row(t("exp.label.project_date"), dash(&project.header.date));
    meta_row(
        t("exp.label.standard"),
        dash(crate::features::dry::run_standard(project).label()),
    );
    meta_row(t("exp.label.system_type"), dash(system.system.label()));
    // The `AnlageS` block labels this stored text `BG :`, printed
    // verbatim.
    meta_row(t("exp.cover.bg"), dash(&cover.bg));
    for (label, value) in [
        (t("fmt.storage_commodity_class"), run.storage_class.clone()),
        (t("fmt.storage_type"), run.storage_type.clone()),
        (
            t("fmt.storage_ceiling_height"),
            crate::units::shown(Quantity::Length, run.storage_ceiling_height_m),
        ),
        (
            t("fmt.storage_height"),
            crate::units::shown(Quantity::Length, run.storage_height_m),
        ),
    ] {
        if !value.trim().is_empty() && value != crate::units::shown(Quantity::Length, 0.0) {
            meta_row(label, dash(&value));
        }
    }
    meta_row(
        t("exp.label.design_density"),
        positive_quantity(Quantity::Density, system.design_density_mm_min, 2),
    );
    meta_row(
        t("exp.label.design_area"),
        positive_quantity(Quantity::Area, system.design_area_m2, 2),
    );
    meta_row(
        t("exp.label.design_duration"),
        positive_minutes(run.design_duration_min),
    );
    meta_row(
        t("exp.label.hose_allowance"),
        positive_quantity(Quantity::Flow, run.hose_allowance_l_min, 0),
    );
    meta_row(
        t("exp.max_protection_area_sprinkler_max"),
        crate::features::dry::design_area_of_results(project)
            .and_then(|area| area_max_protection_area_m2(project, area))
            .or_else(|| max_protection_area_m2(project))
            .map(|value| units.format(Quantity::Area, value, 2))
            .unwrap_or_else(|| "–".to_string()),
    );
    meta_row(
        t("exp.label.sprinkler_pipe_dn"),
        sprinkler_pipe_dn(project).unwrap_or_else(|| "–".to_string()),
    );
    meta_row(
        t("exp.label.elevation_range"),
        elevation_range_m(project)
            .map(|(low, high)| {
                format!(
                    "{} … {}",
                    units.format_value(Quantity::Length, low, 2),
                    units.format(Quantity::Length, high, 2)
                )
            })
            .unwrap_or_else(|| "–".to_string()),
    );
    let friction_method = crate::features::dry::run_friction_method(project);
    meta_row(
        t("exp.label.friction_law"),
        match friction_method {
            spri_model::FrictionMethod::HazenWilliams => t("exp.hazen_williams"),
            spri_model::FrictionMethod::DarcyWeisbach => t("exp.darcy_weisbach_colebrook_white"),
            spri_model::FrictionMethod::PowerLaw => t("exp.power_law_model_metzner_reed"),
        }
        .to_string(),
    );
    if friction_method == spri_model::FrictionMethod::DarcyWeisbach {
        meta_row(
            t("exp.label.pipe_roughness"),
            tf(
                "exp.mm_default_per_pipe_values",
                &[(
                    "mm",
                    &units.format(
                        Quantity::Diameter,
                        run.effective_default_roughness().mm(),
                        3,
                    ),
                )],
            ),
        );
    } else {
        meta_row(
            t("exp.label.c_factor"),
            units.format_display(crate::features::dry::run_c_value_default(project), 0),
        );
    }
    meta_row(
        t("exp.label.pipe_standard"),
        // The run snapshot's standard, not the live header mirror
        // (same rule as the cover).
        dash(&run.pipe_standard),
    );
    meta_row(
        t("exp.label.fluid"),
        format!(
            "{} — ρ {} kg/m³, ν {} mm²/s",
            dash(&run.fluid_name),
            units.format_display(run.fluid_density.kg_m3(), 1),
            units.format_display(run.fluid_viscosity.mm2_s(), 4)
        ),
    );
    // Foam system / premix / concentrate sizing.
    for (label, value) in crate::features::foam::summary_rows(project) {
        meta_row(&label, dash(&value));
    }
    meta_row(t("exp.label.drawing"), dash(&meta.drawing_file));
    meta_row(t("exp.label.calculated"), dash(&meta.generated_at));
    meta_row(
        t("exp.label.program"),
        format!("{PROGRAM_NAME} {}", env!("CARGO_PKG_VERSION")),
    );
    blocks.push(Block::CoverHead(CoverHead {
        title: t("fmt.hydraulic_calculation_report").to_string(),
        subtitle: t("exp.subtitle").to_string(),
        addresses,
        checks: vec![system_checks, vorgabe_checks],
        fields,
        meta: meta_rows,
    }));

    // System type and dry/deluge block. Wet systems keep only the
    // flow-time rows; dry/pre-action show the area increase, volume and
    // delivery time with the standard's limits.
    let flow_time_rows = |figures: &mut Vec<Figure>| {
        if let Some(seconds) = system.flow_time_s {
            figures.push(Figure::new(
                t("exp.label.flow_time"),
                units.format_display(seconds, 1),
                "s",
            ));
        }
        if let Some(node) = system.flow_time_node {
            figures.push(Figure::new(
                t("exp.label.flow_time_node"),
                node_text(project, node),
                "",
            ));
        }
    };
    if !matches!(system.system, crate::setup::SystemType::Wet) {
        blocks.push(Block::Heading(t("exp.h2.system").to_string()));
        let mut figures = vec![
            Figure::new(t("exp.label.system_type"), system.system.label(), ""),
            Figure::new(
                t("exp.label.design_area"),
                format!(
                    "{} × {} = {}",
                    units.format(Quantity::Area, system.design_area_m2, 1),
                    units.format_display(system.area_factor, 2),
                    units.format(Quantity::Area, system.effective_design_area_m2, 1)
                ),
                "",
            ),
        ];
        if let Some(flow) = system.required_design_flow_l_min {
            figures.push(Figure::new(
                t("exp.label.required_design_flow"),
                units.format_value(Quantity::Flow, flow, 0),
                units.unit(Quantity::Flow),
            ));
        }
        if let Some(volume) = &system.volume {
            figures.push(Figure::new(
                t("exp.label.system_volume"),
                units.format_value(Quantity::Volume, volume.volume_m3, 3),
                units.unit(Quantity::Volume),
            ));
            if let Some(limit) = volume.limit_m3 {
                figures.push(Figure::new(
                    t("exp.label.volume_limit"),
                    units.format_value(Quantity::Volume, limit, 2),
                    units.unit(Quantity::Volume),
                ));
            }
        }
        if let Some(delivery) = &system.delivery {
            for (label, value, unit) in [
                (
                    t("exp.label.water_delivery_time"),
                    units.format_display(delivery.delivery_s, 0),
                    "s",
                ),
                (
                    t("exp.label.valve_trip"),
                    units.format_display(delivery.trip_s, 1),
                    "s",
                ),
                (
                    t("exp.label.transit"),
                    units.format_display(delivery.transit_s, 1),
                    "s",
                ),
                (
                    t("exp.label.delivery_time_limit"),
                    units.format_display(delivery.limit_s, 0),
                    "s",
                ),
                (
                    t("exp.label.open_sprinklers"),
                    delivery.open_sprinklers.to_string(),
                    "",
                ),
            ] {
                figures.push(Figure::new(label, value, unit));
            }
        }
        flow_time_rows(&mut figures);
        blocks.push(Block::Figures(figures));
        blocks.push(Block::Note(tf(
            "exp.design_area_basis",
            &[("clause", &system.area_clause)],
        )));
        for note in &system.notes {
            blocks.push(Block::Note(note.clone()));
        }
        for warning in &system.warnings {
            blocks.push(Block::Verdict {
                state: State::Bad,
                text: warning.clone(),
            });
        }
    } else if system.flow_time_s.is_some() {
        // The flow time and its end node are printed for every system, wet
        // included.
        blocks.push(Block::Heading(t("exp.h2.system").to_string()));
        let mut figures = Vec::new();
        flow_time_rows(&mut figures);
        blocks.push(Block::Figures(figures));
    }

    // Verdict.
    let (verdict_text, verdict_class) = verdict(meta);
    blocks.push(Block::Heading(t("exp.h2.verdict").to_string()));
    blocks.push(Block::Verdict {
        state: match verdict_class {
            "ok" => State::Ok,
            "bad" => State::Bad,
            _ => State::Unknown,
        },
        text: verdict_text,
    });
    // `n.OK`: no operating point, so the pump/reserve figures are literal.
    let no_intersection = meta
        .diagram
        .as_ref()
        .is_some_and(|diagram| diagram.verdict.is_no_intersection());
    let n_ok = || t("exp.n_ok").to_string();
    let reserves = reserve_figures(project, meta);
    let operating = |value: String, unit: &str| {
        if no_intersection {
            (n_ok(), String::new())
        } else {
            (value, unit.to_string())
        }
    };
    let (available, available_unit) = operating(
        pressure_cell(display, meta.available_bar),
        units.unit(Quantity::Pressure),
    );
    let (reserve, reserve_unit) = operating(
        pressure_cell(display, reserves.pressure_bar),
        units.unit(Quantity::Pressure),
    );
    let (flow_reserve, flow_reserve_unit) = operating(
        flow_cell(display, reserves.flow_l_min),
        units.unit(Quantity::Flow),
    );
    blocks.push(Block::Figures(vec![
        Figure::new(
            t("exp.label.required_pressure_at_the_supply"),
            pressure_cell(display, meta.required_bar),
            units.unit(Quantity::Pressure),
        ),
        Figure::new(
            t("exp.label.required_flow_at_the_supply"),
            flow_cell(
                display,
                meta.supply_flow_l_min
                    .or_else(|| results.map(|results| results.summary.total_supply.l_min())),
            ),
            units.unit(Quantity::Flow),
        ),
        Figure::new(
            t("exp.label.available_pressure_at_the_supply"),
            available,
            available_unit,
        ),
        Figure::new(t("exp.label.reserve"), reserve, reserve_unit),
        Figure::new(t("exp.label.flow_reserve"), flow_reserve, flow_reserve_unit),
    ]));

    // Cover figures the meta grid does not carry (B4 supply figures,
    // B6 design-area block, B7 worst sprinkler/envelope, network and solver),
    // from the one summary producer, so the HTML, PDF and window show them
    // (the HTML, PDF and window share them).
    let sections = super::export_formats::summary_sections(project, meta);
    for (kind, title) in [
        (
            super::export_formats::SummaryKind::SupplyPoints,
            t("rw.card.supply"),
        ),
        (
            super::export_formats::SummaryKind::DesignArea,
            t("rw.card.design_area"),
        ),
        (
            super::export_formats::SummaryKind::Worst,
            t("rw.card.worst"),
        ),
        (
            super::export_formats::SummaryKind::Network,
            t("rw.card.network"),
        ),
    ] {
        if let Some(section) = sections.iter().find(|section| section.kind == kind) {
            blocks.push(Block::Heading(title.to_string()));
            blocks.push(Block::Figures(
                section
                    .rows
                    .iter()
                    .map(|(label, value)| Figure::new(label.clone(), value.clone(), ""))
                    .collect(),
            ));
        }
    }

    // Standard check (Normprüfung, standard check).
    blocks.push(Block::Heading(t("exp.h2.standard_check").to_string()));
    match crate::calc::design::from_project(project) {
        Some(summary) => {
            blocks.push(Block::Verdict {
                state: if summary.passed {
                    State::Ok
                } else {
                    State::Bad
                },
                text: summary.verdict_line(),
            });
            blocks.push(Block::Plain(vec![
                (
                    t("exp.label.design_density_2").to_string(),
                    summary.density_text.clone(),
                ),
                (
                    t("exp.label.operating_area").to_string(),
                    summary.area_text.clone(),
                ),
                (
                    t("exp.label.minimum_pressure").to_string(),
                    summary
                        .min_pressure_bar
                        .map(|bar| units.format(Quantity::Pressure, bar, 2))
                        .unwrap_or_else(|| "–".to_string()),
                ),
                (
                    t("exp.label.hose_allowance").to_string(),
                    summary
                        .hose_allowance_l_min
                        .map(|flow| units.format(Quantity::Flow, flow, 0))
                        .unwrap_or_else(|| "–".to_string()),
                ),
                (
                    t("exp.label.required_duration").to_string(),
                    summary
                        .duration_min
                        .map(|minutes| format!("{minutes:.0} min"))
                        .unwrap_or_else(|| "–".to_string()),
                ),
                (
                    t("exp.label.required_water_volume").to_string(),
                    units.format(Quantity::Volume, summary.water_volume_m3, 1),
                ),
                (
                    t("exp.label.required_supply_pressure").to_string(),
                    summary
                        .required_pressure_bar
                        .map(|bar| units.format(Quantity::Pressure, bar, 2))
                        .unwrap_or_else(|| "–".to_string()),
                ),
            ]));
            blocks.push(Block::Table(DocTable {
                headers: vec![
                    t("exp.col.requirement").to_string(),
                    t("exp.col.calculated").to_string(),
                    t("exp.col.status").to_string(),
                ],
                rows: summary
                    .checks
                    .iter()
                    .map(|check| DocRow {
                        class: Some(format!("design-{}", dash(&check.id))),
                        cells: vec![
                            // The check carries the English requirement and the
                            // German title.
                            Cell::text(crate::i18n::pick(&check.requirement, &check.title)),
                            Cell::text(check.actual.clone()),
                            Cell::with_class(
                                crate::calc::design::status_symbol(&check.status),
                                match check.status.as_str() {
                                    "pass" => "ok",
                                    "fail" => "bad",
                                    _ => "unknown",
                                },
                            ),
                        ],
                    })
                    .collect(),
            }));
            blocks.push(Block::Note(t("exp.standard_check_disclaimer").to_string()));
        }
        None => blocks.push(Block::Note(t("exp.standard_check_unavailable").to_string())),
    }

    // Pump duty figures (Druck/Water rate at the pump and reserve).
    if !meta.pumps.is_empty() {
        blocks.push(Block::Heading(t("exp.h2.pump").to_string()));
        blocks.push(Block::Table(DocTable {
            headers: [
                "exp.col.pump",
                "exp.col.duty_flow_q",
                "exp.col.head_h",
                "exp.col.suction_p",
                "exp.col.discharge_p",
                "exp.col.required_p",
                "exp.col.reserve",
            ]
            .iter()
            .map(|key| t(key).to_string())
            .collect(),
            rows: meta
                .pumps
                .iter()
                .map(|pump| {
                    let reserve = pump
                        .required_outlet_bar
                        .map(|required| pump.discharge_bar - required);
                    DocRow::new(vec![
                        Cell::text(dash(&pump.label)),
                        Cell::num(units.format(Quantity::Flow, pump.flow_l_min, 1)),
                        Cell::num(units.format(Quantity::Pressure, pump.head_bar, 2)),
                        Cell::num(units.format(Quantity::Pressure, pump.suction_bar, 2)),
                        Cell::num(units.format(Quantity::Pressure, pump.discharge_bar, 2)),
                        Cell::num(pressure_cell(display, pump.required_outlet_bar)),
                        Cell::num(pressure_cell(display, reserve)),
                    ])
                })
                .collect(),
        }));
    }

    // Supply data; the label names the supply, the number is only a
    // fallback (`E0` is not a user-facing name).
    blocks.push(Block::Heading(t("exp.h2.supply_data").to_string()));
    if project.network.supplies.is_empty() {
        blocks.push(Block::Text(t("exp.no_supply_defined").to_string()));
    } else {
        blocks.push(Block::Table(DocTable {
            headers: vec![
                t("exp.col.supply").to_string(),
                t("exp.col.kind").to_string(),
                t("exp.col.data").to_string(),
            ],
            rows: project
                .network
                .supplies
                .values()
                .map(|supply| {
                    let (kind, data) = supply_description(&supply.kind);
                    DocRow::new(vec![
                        Cell::text(dash(&supply_name(supply))),
                        Cell::text(kind),
                        Cell {
                            lines: data,
                            class: None,
                            span: 1,
                            share: None,
                        },
                    ])
                })
                .collect(),
        }));
    }

    // Design areas (name, hazard class, density, area, count, DN,
    // max protection area per sprinkler — VdS R-01 d).
    blocks.push(Block::Heading(t("exp.h2.design_areas").to_string()));
    let sprinkler_count = || {
        project
            .network
            .emitters
            .values()
            .filter(|emitter| is_sprinkler(emitter))
            .count()
    };
    let area_rows = if project.design_areas.is_empty() {
        vec![DocRow::new(vec![
            Cell::text(t("exp.all_sprinklers")),
            Cell::text(dash(&run.hazard_class)),
            Cell::num(positive_value(
                Quantity::Density,
                run.design_density_mm_min,
                2,
            )),
            Cell::num(positive_value(Quantity::Area, run.design_area_m2, 2)),
            Cell::num(sprinkler_count().to_string()),
            Cell::num(sprinkler_pipe_dn(project).unwrap_or_else(|| "–".to_string())),
            Cell::num(
                max_protection_area_m2(project)
                    .map(|value| units.format_display(value, 2))
                    .unwrap_or_else(|| "–".to_string()),
            ),
            Cell::num("–"),
            Cell::num("–"),
        ])]
    } else {
        project
            .design_areas
            .iter()
            .map(|area| {
                let density = if area.target_density_mm_min > 0.0 {
                    area.target_density_mm_min
                } else {
                    run.design_density_mm_min
                };
                let area_m2 = if area.area_m2 > 0.0 {
                    area.area_m2
                } else {
                    run.design_area_m2
                };
                let count = if area.sprinkler_count > 0 {
                    area.sprinkler_count as usize
                } else if area.members.is_empty() {
                    sprinkler_count()
                } else {
                    area.members
                        .iter()
                        .filter(|id| project.network.emitters.get(*id).is_some_and(is_sprinkler))
                        .count()
                };
                DocRow::new(vec![
                    Cell::text(dash(if area.number.trim().is_empty() {
                        &area.label
                    } else {
                        &area.number
                    })),
                    Cell::text(dash(&run.hazard_class)),
                    Cell::num(positive_value(Quantity::Density, density, 2)),
                    Cell::num(positive_value(Quantity::Area, area_m2, 2)),
                    Cell::num(count.to_string()),
                    Cell::num(area_sprinkler_dn(project, area).unwrap_or_else(|| "–".to_string())),
                    Cell::num(
                        area_max_protection_area_m2(project, area)
                            .map(|value| units.format_display(value, 2))
                            .unwrap_or_else(|| "–".to_string()),
                    ),
                    Cell::num(positive_value(Quantity::Length, area.storage_height_m, 2)),
                    Cell::num(positive_value(Quantity::Length, area.max_spacing_m, 2)),
                ])
            })
            .collect()
    };
    blocks.push(Block::Table(DocTable {
        headers: vec![
            t("exp.th.area").to_string(),
            t("exp.th.hazard_class").to_string(),
            unit_label("exp.th.design_density", units, Quantity::Density),
            unit_label("exp.th.design_area", units, Quantity::Area),
            t("exp.th.sprinklers").to_string(),
            unit_label("exp.th.sprinkler_dn", units, Quantity::Diameter),
            unit_label(
                "exp.th.max_protection_area_sprinkler",
                units,
                Quantity::Area,
            ),
            unit_label("exp.th.storage_height", units, Quantity::Length),
            unit_label("exp.th.max_spacing", units, Quantity::Length),
        ],
        rows: area_rows,
    }));
    if let Some(note) = favourability_note(project, results) {
        blocks.push(Block::Note(note));
    }
    // Every report says what it is; a report calculated with an untested
    // method says that too, in the same prominent form as a failed check.
    if run.uses_untested_methods() {
        blocks.push(Block::Verdict {
            state: State::Bad,
            text: t("exp.untested_methods_warning").to_string(),
        });
    }
    blocks.push(Block::Note(t("exp.report_disclaimer").to_string()));
    blocks
}

/// Render the complete self-contained HTML report.
pub fn render_html(project: &Project, meta: &ReportMeta) -> String {
    let units = crate::units::current();
    let mut html = String::with_capacity(40_000);
    let results = project.results.as_ref();
    let options = ReportOptions::from_project(project);
    // The one pressure-loss table: the page plan counts its
    // pipe and sprinkler rows, the table pages render its pipe rows.
    let pressure_loss = pressure_loss_table(project);
    let plan = page_plan(project, &options, pressure_loss.rows.len());
    let total_pages = plan.len();
    let title = if project.header.object_name.trim().is_empty() {
        text_cell(&project.header.project_number)
    } else {
        text_cell(&project.header.object_name)
    };

    let _ = writeln!(
        html,
        "<!DOCTYPE html>\n<html lang=\"{}\">\n<head>",
        crate::i18n::language()
    );
    html.push_str("<meta charset=\"utf-8\">\n");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    let _ = writeln!(
        html,
        "<title>{} – {title}</title>",
        html_escape(t("fmt.hydraulic_calculation_report"))
    );
    html.push_str(
        "<style>\n\
         @page { size: A4; margin: 14mm 14mm 16mm; }\n\
         @page wide { size: A4 landscape; margin: 12mm 14mm 14mm; }\n\
         :root { --ink: #1c2129; --muted: #66707d; --accent: #134d73; --rule: #c7ced8; --stripe: #f3f6f9; --head: #e5edf5; }\n\
         * { box-sizing: border-box; }\n\
         body { font-family: \"Helvetica Neue\", Helvetica, Arial, sans-serif; font-size: 9pt; line-height: 1.35; color: var(--ink); background: #fff; margin: 0 auto; max-width: 277mm; padding: 6mm; }\n\
         h1 { font-size: 20pt; color: var(--accent); margin: 2mm 0 1mm; letter-spacing: -0.01em; }\n\
         h2 { font-size: 11pt; color: var(--accent); margin: 6mm 0 2mm; border-bottom: 1.5px solid var(--accent); padding-bottom: 1mm; break-after: avoid; }\n\
         h3 { font-size: 7.5pt; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); }\n\
         .subtitle { color: var(--muted); margin-bottom: 4mm; }\n\
         .meta { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 0 8mm; margin: 2mm 0 4mm; }\n\
         .meta div { display: flex; justify-content: space-between; gap: 4mm; padding: 1mm 1.5mm; border-bottom: 1px solid var(--stripe); }\n\
         .meta div:nth-child(4n+1), .meta div:nth-child(4n+2) { background: var(--stripe); }\n\
         .meta br { display: none; }\n\
         .label { color: var(--muted); }\n\
         .de { display: block; font-size: 7pt; font-weight: 400; color: var(--muted); }\n\
         .note { color: var(--muted); font-size: 8.5pt; margin: 1mm 0 3mm; }\n\
         table { width: 100%; border-collapse: collapse; margin: 1mm 0 4mm; font-variant-numeric: tabular-nums; }\n\
         th, td { padding: 1mm 1.5mm; text-align: left; vertical-align: top; border-bottom: 1px solid var(--stripe); }\n\
         thead th { background: var(--head); color: var(--ink); font-size: 8pt; vertical-align: bottom; border-bottom: 1px solid var(--rule); }\n\
         tbody tr:nth-child(even) td, tbody tr:nth-child(even) th { background-color: var(--stripe); }\n\
         tbody th { font-weight: 400; color: var(--muted); }\n\
         tr.sprinkler-row td { color: var(--muted); }\n\
         .num { text-align: right; white-space: nowrap; }\n\
         .verdict { font-size: 11.5pt; font-weight: 700; margin: 3mm 0; padding: 3mm 4mm; border-left: 4px solid currentColor; background: #f1f5f2; }\n\
         .verdict.bad { background: #fbf0ef; }\n\
         .verdict.unknown { background: #f2f3f5; }\n\
         .ok { color: #1a7a38; }\n\
         .bad { color: #b3241a; }\n\
         .unknown { color: #61666f; }\n\
         .chart { width: 100%; max-width: 190mm; height: auto; border: 1px solid var(--rule); margin: 2mm 0; }\n\
         tr.page-break { page-break-after: always; break-after: page; }\n\
         section.report-page { page-break-after: always; break-after: page; margin-bottom: 10mm; }\n\
         section.report-page:last-of-type { page-break-after: auto; break-after: auto; }\n\
         section.table-page { page: wide; }\n\
         section.table-page table { font-size: 7.6pt; }\n\
         .page-header { display: flex; justify-content: space-between; gap: 4mm; border-bottom: 1.5px solid var(--accent); padding-bottom: 1.2mm; margin: 0 0 4mm; font-size: 8pt; color: var(--muted); }\n\
         .page-header .page-title { color: var(--accent); font-weight: 700; }\n\
         .page-header .page-no { white-space: nowrap; }\n\
         .cover-blocks { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 3mm; margin: 4mm 0; }\n\
         .address-block { background: var(--stripe); border-top: 2px solid var(--accent); padding: 2mm 2.5mm; min-height: 20mm; }\n\
         .address-block h3 { margin: 0 0 1mm; }\n\
         .address-block div:nth-of-type(1) { font-weight: 700; }\n\
         .cover-checks { display: flex; flex-wrap: wrap; gap: 0.5mm 5mm; margin: 1mm 0; color: var(--muted); }\n\
         .cover-checks span { white-space: nowrap; }\n\
         table:not(:has(thead)) { max-width: 160mm; }\n\
         .cover-checks span:first-child { color: var(--ink); font-weight: 700; }\n\
         footer { margin-top: 6mm; border-top: 1px solid var(--rule); padding-top: 2mm; font-size: 8pt; color: var(--muted); }\n\
         @media (max-width: 700px) { .cover-blocks, .meta { grid-template-columns: 1fr; } }\n\
         @media print {\n\
           body { max-width: none; padding: 0; }\n\
           section.report-page { margin-bottom: 0; }\n\
           thead { display: table-header-group; }\n\
           tr { break-inside: avoid; page-break-inside: avoid; }\n\
         }\n\
         </style>\n</head>\n<body>\n",
    );

    // Cover page (C2). Every printed page
    // starts with the same project/drawing/page header (C1).
    if let Some(page) = plan.first().copied() {
        let _ = writeln!(
            html,
            "<section class=\"report-page cover-page\" data-page=\"{}\">",
            page.number
        );
        write_page_header(&mut html, project, meta, &page, total_pages);
    }

    // The cover's content: the one document model.
    super::report_doc::render_html(&mut html, &cover_blocks(project, meta));
    html.push_str("</section>\n");

    // Pressure-loss table pages (C1): 30 rows per page, header on every page.
    // The rows are the one `pressure_loss_table`; the printed table carries
    // its pipe rows (the sprinklers follow in their own detail table).
    let table_pages: Vec<_> = plan
        .iter()
        .filter(|page| matches!(page.kind, PageKind::Table { .. }))
        .copied()
        .collect();
    let mut table_page_index = 0usize;
    if let Some(page) = table_pages.first().copied() {
        write_table_page_start(&mut html, project, meta, &page, total_pages);
    }
    let pipe_rows: Vec<DocRow> = pressure_loss
        .rows
        .iter()
        .filter(|row| row.class.as_deref() == Some("pipe-row"))
        .cloned()
        .collect();
    if pipe_rows.is_empty() {
        if table_pages.is_empty() {
            // Keep the empty report's closing tags exactly as before.
            html.push_str("</tbody>\n</table>\n");
        } else {
            let empty = DocTable {
                headers: pressure_loss.headers.clone(),
                rows: vec![DocRow::new(vec![Cell::spanning(t("exp.no_pipes"), 18)])],
            };
            super::report_doc::render_html(&mut html, &[Block::Table(empty)]);
        }
    } else {
        for (index, chunk) in pipe_rows
            .chunks(crate::calc::export_formats::PRESSURE_LOSS_PAGE_ROWS)
            .enumerate()
        {
            if index > 0 {
                html.push_str("</section>\n");
                table_page_index += 1;
                if let Some(page) = table_pages.get(table_page_index).copied() {
                    write_table_page_start(&mut html, project, meta, &page, total_pages);
                }
            }
            let page_table = DocTable {
                headers: pressure_loss.headers.clone(),
                rows: chunk.to_vec(),
            };
            super::report_doc::render_html(&mut html, &[Block::Table(page_table)]);
        }
        // A full pipe page ends here; the detail tables continue on the next
        // printed table page.
        if pipe_rows.len() % crate::calc::export_formats::PRESSURE_LOSS_PAGE_ROWS == 0 {
            html.push_str("</section>\n");
            table_page_index += 1;
            if let Some(page) = table_pages.get(table_page_index).copied() {
                let _ = writeln!(
                    html,
                    "<section class=\"report-page table-page\" data-page=\"{}\">",
                    page.number
                );
                write_page_header(&mut html, project, meta, &page, total_pages);
            }
        }
    }

    // Detail sections: the one document model.
    super::report_doc::render_html(&mut html, &detail_blocks(project));

    // The detail tables (nodes, hydrants, density sprinklers, warnings) share
    // the last pressure-loss page; close it before the optional pages.
    if !table_pages.is_empty() {
        html.push_str("</section>\n");
    }

    // Optional pages (C4): equivalent lengths, fitting list, pipe list. Each
    // one is behind its `Flag_n` and appears after the pressure-loss table.
    for page in &plan {
        let table = match page.kind {
            PageKind::EquivalentLengths => {
                Some(super::export_formats::equivalent_length_table(project))
            }
            PageKind::Fittings => Some(super::export_formats::fitting_table(project)),
            PageKind::PipeLengths => Some(super::export_formats::pipe_lengths_table(project)),
            PageKind::PipeList => Some(super::export_formats::pipe_list_table(project)),
            _ => None,
        };
        if let Some(table) = table {
            let _ = writeln!(
                html,
                "<section class=\"report-page optional-page\" data-page=\"{}\">",
                page.number
            );
            write_page_header(&mut html, project, meta, page, total_pages);
            write_report_table(&mut html, &table);
            html.push_str("</section>\n");
        }
    }

    // Diagram page (C1/C3): labels first, then the shared curve chart.
    if let Some(page) = plan
        .iter()
        .find(|page| matches!(page.kind, PageKind::Diagram))
        .copied()
    {
        let labels = DiagramLabels::from_project(project, meta);
        let _ = writeln!(
            html,
            "<section class=\"report-page diagram-page\" data-page=\"{}\">",
            page.number
        );
        write_page_header(&mut html, project, meta, &page, total_pages);
        html.push_str(&format!(
            "<h2>{}</h2>\n",
            t("exp.h2.system_and_supply_curves")
        ));
        html.push_str("<table class=\"diagram-labels\">\n<tbody>\n");
        // One label source for every output (`DiagramLabels::rows`).
        for row in labels.rows(units) {
            let value = if row.unit.is_empty() {
                text_cell(&row.value)
            } else {
                row.value.clone()
            };
            figure_row(&mut html, &row.label, &value, &row.unit);
        }
        html.push_str("</tbody>\n</table>\n");
        html.push_str(&super::chart::render_curve_svg(project, meta));
        // Diagram footer, `DiagramLabels::footer`.
        let footer = labels.footer(units);
        let _ = writeln!(
            html,
            "<p class=\"chart-footer\">{} = {} &nbsp; {} = {} &nbsp; {} = {} &nbsp; {} = {}<br>{} = {} &nbsp; {} = {}</p>",
            footer[0].0,
            footer[0].1,
            footer[1].0,
            footer[1].1,
            footer[2].0,
            footer[2].1,
            footer[3].0,
            footer[3].1,
            footer[4].0,
            footer[4].1,
            footer[5].0,
            footer[5].1,
        );
        let _ = writeln!(
            html,
            "<p class=\"note\">{}</p>",
            html_escape(&tf(
                "exp.diagram.teilung",
                &[("exponent", &units.format_display(labels.exponent, 2))]
            ))
        );
        html.push_str("</section>\n");
    }

    // Footer.
    let iterations = results
        .and_then(|results| results.summary.iterations)
        .map(|iterations| iterations.to_string())
        .unwrap_or_else(|| "–".to_string());
    let converged = match results {
        Some(results) if results.summary.converged => t("exp.yes"),
        Some(_) => t("exp.no"),
        None => "–",
    };
    let _ = writeln!(
        html,
        "<footer>{} · {PROGRAM_NAME} {} · {}</footer>",
        html_escape(&tf(
            "exp.footer",
            &[("iterations", &iterations), ("converged", &converged)]
        )),
        env!("CARGO_PKG_VERSION"),
        html_escape(t("exp.footer_notice"))
    );
    html.push_str("</body>\n</html>\n");
    html
}

/// Elevation of a node in metres (0 when the node is missing).
fn elevation_m(project: &Project, id: NodeId) -> f64 {
    project
        .network
        .nodes
        .get(&id)
        .map(|node| node.elevation.m())
        .unwrap_or(0.0)
}

/// Sprinkler/nozzle sitting exactly on `node` (the sprinkler row of a pipe).
fn emitter_at_node(project: &Project, node: NodeId) -> Option<&Emitter> {
    project
        .network
        .emitters
        .values()
        .find(|emitter| emitter.node == node && is_sprinkler(emitter))
}

/// Remarks of a pipe row: the pipe's own `remark` (Bemerkungen), falling
/// back to the emitter description when the pipe ends at a sprinkler.
pub(crate) fn pipe_remark(project: &Project, pipe: &Pipe) -> String {
    if !pipe.remark.trim().is_empty() {
        return pipe.remark.clone();
    }
    // Either end, so the remark does not depend on the drawn LINE direction
    // so the remark does not depend on the drawn LINE direction.
    emitter_remark(
        emitter_at_node(project, pipe.from).or_else(|| emitter_at_node(project, pipe.to)),
    )
}

/// Remarks text of a pipe row: the emitter description when it ends at one.
fn emitter_remark(emitter: Option<&Emitter>) -> String {
    let Some(emitter) = emitter else {
        return String::new();
    };
    if !emitter.label.trim().is_empty() {
        return emitter.label.clone();
    }
    if let Some(type_name) = emitter.type_name.as_deref() {
        if !type_name.trim().is_empty() {
            return type_name.to_string();
        }
    }
    format!("{} {}", emitter_kind_name(emitter.kind), emitter.number)
}

/// Kind name for remarks.
fn emitter_kind_name(kind: EmitterKind) -> &'static str {
    match kind {
        EmitterKind::Sprinkler => t("exp.kind.sprinkler"),
        EmitterKind::Nozzle => t("exp.kind.nozzle"),
        EmitterKind::Hydrant => t("exp.kind.hydrant"),
        EmitterKind::External => t("exp.kind.external"),
    }
}

/// Short fitting code as the report prints it (`B`, `W`, `T`, `B45`; fitting
/// list and `Installations` column share this mapping).
pub(crate) fn fitting_code(kind: spri_model::FittingKind) -> String {
    match kind {
        spri_model::FittingKind::Bogen45 => "B45".to_string(),
        other => other.legacy_letter().to_string(),
    }
}

/// Fittings as the report prints them in the "Fittings and devices" column
/// (`1T+ 1W`, `2B+ 1S (SL: 0,50)`, `[auto: …]`, plus custom fittings).
///
/// One helper for the HTML report and the PDF/results-window table
/// Returns unescaped text; the HTML caller escapes it.
pub(crate) fn fittings_text(project: &Project, pipe: &Pipe) -> String {
    fn counts(fittings: &[spri_model::FittingCount]) -> Vec<String> {
        fittings
            .iter()
            .filter(|fitting| fitting.count > 0)
            .map(|fitting| format!("{}{}", fitting.count, fitting_code(fitting.kind)))
            .collect()
    }

    // `pipe.fittings` is the merged manual+automatic share
    // (`spri_geom::apply_to_network_with_directions`); print the manual part
    // only and the automatic share once in the `[auto: …]` suffix, like the
    // Properties panel.
    let mut text = counts(&pipe.manual_fittings()).join("+ ");
    if !pipe.derived_fittings.is_empty() {
        let automatic = counts(&pipe.derived_fittings).join("+ ");
        if !automatic.is_empty() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&format!("[auto: {automatic}]"));
        }
    }
    for custom in &pipe.custom_fittings {
        if custom.count == 0 {
            continue;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&format!("{}×{}", custom.count, custom.name));
    }
    // Inline valves are "Einbauten" too; print their legend code and label.
    // A single-node valve
    // (`from = Some(node), to = None`) belongs to the pipe the solver prices it
    // on.
    for valve in project
        .network
        .valves
        .values()
        .filter(|valve| match (valve.from, valve.to) {
            (Some(from), Some(to)) if from != to => {
                (from == pipe.from && to == pipe.to) || (from == pipe.to && to == pipe.from)
            }
            _ => spri_calc::inline_valve_loss_pipe(&project.network, valve) == Some(pipe.id),
        })
    {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&format!("1{}", valve.kind.report_code()));
        if !valve.label.trim().is_empty() {
            text.push_str(&format!(" ({})", valve.label.trim()));
        }
    }
    if pipe.extra_equivalent_length.m() > 0.0 {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&format!(
            "(SL: {})",
            crate::units::current().format_value(
                Quantity::Length,
                pipe.extra_equivalent_length.m(),
                2
            )
        ));
    }
    if text.is_empty() {
        "–".to_string()
    } else {
        text
    }
}

/// Supply name: the label, falling back to the number.
fn supply_name(supply: &spri_model::Supply) -> String {
    if supply.label.trim().is_empty() {
        supply.number.clone()
    } else {
        supply.label.clone()
    }
}

/// Largest max-protection-area of all design areas (m²), else the largest
/// emitter coverage.
fn max_protection_area_m2(project: &Project) -> Option<f64> {
    let from_areas = project
        .design_areas
        .iter()
        .map(|area| area.max_protection_area_m2)
        .fold(0.0, f64::max);
    if from_areas > 0.0 {
        return Some(from_areas);
    }
    project
        .network
        .emitters
        .values()
        .filter(|emitter| is_sprinkler(emitter))
        .filter_map(|emitter| emitter.coverage_area_m2)
        .fold(None, |acc: Option<f64>, value| {
            Some(acc.map_or(value, |current| current.max(value)))
        })
}

/// Max protection area of one design area (m²): the area's own value, else
/// the largest coverage of its members. The one rule for the HTML per-area
/// table and the PDF/XLSX design-area block.
pub(crate) fn area_max_protection_area_m2(project: &Project, area: &DesignArea) -> Option<f64> {
    if area.max_protection_area_m2 > 0.0 {
        return Some(area.max_protection_area_m2);
    }
    let members: Vec<&Emitter> = if area.members.is_empty() {
        project
            .network
            .emitters
            .values()
            .filter(|emitter| is_sprinkler(emitter))
            .collect()
    } else {
        area.members
            .iter()
            .filter_map(|id| project.network.emitters.get(id))
            .filter(|emitter| is_sprinkler(emitter))
            .collect()
    };
    members
        .iter()
        .filter_map(|emitter| emitter.coverage_area_m2)
        .fold(None, |acc: Option<f64>, value| {
            Some(acc.map_or(value, |current| current.max(value)))
        })
}

/// Nominal sprinkler (arm-over) DN as a display string, unique DNs joined by
/// `/`; `None` when no emitter has an arm-over and no branch pipe feeds one.
fn sprinkler_pipe_dn(project: &Project) -> Option<String> {
    let mut dns = BTreeSet::new();
    for emitter in project.network.emitters.values() {
        collect_sprinkler_dn(project, emitter, &mut dns);
    }
    join_dns(&dns)
}

/// Sprinkler DN of one design area.
fn area_sprinkler_dn(project: &Project, area: &DesignArea) -> Option<String> {
    let mut dns = BTreeSet::new();
    if area.members.is_empty() {
        for emitter in project.network.emitters.values() {
            collect_sprinkler_dn(project, emitter, &mut dns);
        }
    } else {
        for emitter in area
            .members
            .iter()
            .filter_map(|id| project.network.emitters.get(id))
        {
            collect_sprinkler_dn(project, emitter, &mut dns);
        }
    }
    join_dns(&dns)
}

/// Add one emitter's sprinkler DN(s) to `dns` (hydrants/externals are skipped).
fn collect_sprinkler_dn(project: &Project, emitter: &Emitter, dns: &mut BTreeSet<i32>) {
    if !is_sprinkler(emitter) {
        return;
    }
    if let Some(connection) = &emitter.connection {
        if connection.nominal_dn > 0 {
            dns.insert(connection.nominal_dn as i32);
            return;
        }
    }
    for pipe in project.network.pipes.values() {
        if pipe.to == emitter.node
            && pipe.nominal_dn > 0
            && pipe.role == spri_model::PipeRole::Strangrohr
        {
            dns.insert(pipe.nominal_dn);
        }
    }
}

/// Join DN values for display.
fn join_dns(dns: &BTreeSet<i32>) -> Option<String> {
    if dns.is_empty() {
        None
    } else {
        Some(
            dns.iter()
                .map(|dn| dn.to_string())
                .collect::<Vec<_>>()
                .join("/"),
        )
    }
}

/// Lowest and highest node elevation (m), `None` without nodes.
fn elevation_range_m(project: &Project) -> Option<(f64, f64)> {
    let mut values = project
        .network
        .nodes
        .values()
        .map(|node| node.elevation.m());
    let first = values.next()?;
    Some(values.fold((first, first), |(low, high), value| {
        (low.min(value), high.max(value))
    }))
}

/// Least/most favourable calculated sprinkler and its node (area plan).
fn favourability_note(project: &Project, results: Option<&Results>) -> Option<String> {
    let units = crate::units::current();
    let results = results?;
    // Ranked by pressure margin, the same as the labels/panel.
    let ranked = |pick_worst: bool| {
        let margins = super::labels::sprinkler_margins(project, results)
            .filter(|(id, _)| project.network.emitters.get(id).is_some_and(is_sprinkler));
        let chosen = if pick_worst {
            margins.min_by(|a, b| a.1.total_cmp(&b.1))
        } else {
            margins.max_by(|a, b| a.1.total_cmp(&b.1))
        }?;
        let emitter = project.network.emitters.get(&chosen.0)?;
        Some((emitter, results.emitter.get(&chosen.0)?.pressure.bar()))
    };
    let (worst, worst_p) = ranked(true)?;
    let (best, best_p) = ranked(false)?;
    // The governing head prints as bare
    // `No. of pipe / Sprinkler-No.` integers, not `R 21- S4 / 8`.
    let bare = |emitter: &Emitter| {
        let number = emitter.number.trim_start_matches(['S', 's']).trim();
        format!("{} / {}", node_text(project, emitter.node), number)
    };
    Some(tf(
        "exp.hydraulically_least_favourable_sprinkler_ung",
        &[
            ("value", &bare(worst)),
            ("value2", &node_text(project, worst.node)),
            ("worst_p", &units.format(Quantity::Pressure, worst_p, 3)),
            ("value3", &bare(best)),
            ("value4", &node_text(project, best.node)),
            ("best_p", &units.format(Quantity::Pressure, best_p, 3)),
        ],
    ))
}

/// Display text of a node (number, else label).
fn node_text(project: &Project, id: NodeId) -> String {
    project
        .network
        .nodes
        .get(&id)
        .map(|node| {
            if node.number.trim().is_empty() {
                node.label.clone()
            } else {
                node.number.clone()
            }
        })
        .unwrap_or_else(|| "–".to_string())
}

/// The four calculated sprinklers with the lowest pressure.
fn density_sprinklers<'a>(project: &'a Project, results: Option<&Results>) -> Vec<&'a Emitter> {
    let Some(results) = results else {
        return Vec::new();
    };
    let calculated: BTreeSet<EmitterId> = results.emitter.keys().copied().collect();
    if calculated.is_empty() {
        return Vec::new();
    }
    // The design area the run used, from the one resolver.
    // Without area members, all calculated sprinklers are the set.
    let members: BTreeSet<EmitterId> = crate::features::dry::design_area_of_results(project)
        .map(|area| {
            area.members
                .iter()
                .copied()
                .filter(|id| calculated.contains(id))
                .collect::<BTreeSet<_>>()
        })
        .filter(|members| !members.is_empty())
        .unwrap_or_else(|| calculated.clone());
    let mut active: Vec<(&Emitter, f64)> = results
        .emitter
        .iter()
        .filter(|(id, _)| members.contains(id))
        .filter_map(|(id, result)| {
            project
                .network
                .emitters
                .get(id)
                .filter(|emitter| is_sprinkler(emitter))
                .map(|emitter| (emitter, result.pressure.bar()))
        })
        .collect();
    active.sort_by(|left, right| {
        left.1
            .total_cmp(&right.1)
            .then_with(|| left.0.number.cmp(&right.0.number))
    });
    active
        .into_iter()
        .take(4)
        .map(|(emitter, _)| emitter)
        .collect()
}

/// Reserve definition: pressure reserve
/// `p_op − p_hydr` and flow reserve `Q_op − Q_hydr`, both **not clamped**.
///
/// `p_op`/`Q_op` are the operating (nominal) point on the available curve —
/// the intersection of the system demand line with the supply/pump curve —
/// while `p_hydr`/`Q_hydr` are the design point. All report, window, chart and
/// panel figures come from here.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct ReserveFigures {
    /// Pressure reserve, bar (negative = shortfall).
    pub pressure_bar: Option<f64>,
    /// Flow reserve, l/min (negative = the demand exceeds the available curve).
    pub flow_l_min: Option<f64>,
    /// Operating pressure `p_op`, bar.
    pub operating_pressure_bar: Option<f64>,
    /// Operating flow `Q_op`, l/min.
    pub operating_flow_l_min: Option<f64>,
    /// Required/design pressure `p_hydr`, bar.
    pub required_pressure_bar: Option<f64>,
    /// Required/design flow `Q_hydr`, l/min.
    pub required_flow_l_min: Option<f64>,
}

/// One shared implementation of the pressure and flow reserves.
pub(crate) fn reserve_figures(project: &Project, meta: &ReportMeta) -> ReserveFigures {
    let computed;
    let diagram = match meta.diagram.as_ref() {
        Some(diagram) => diagram,
        None => {
            let Some(results) = project.results.as_ref() else {
                return ReserveFigures::default();
            };
            let Some(diagram) = supply_diagram(project, results, meta.valve_kind) else {
                return ReserveFigures::default();
            };
            computed = diagram;
            &computed
        }
    };
    if diagram.verdict.is_no_intersection() {
        // `n.OK`: keep the design point, drop the operating point and reserves.
        return ReserveFigures {
            required_pressure_bar: diagram.design.map(|(_, pressure)| pressure),
            required_flow_l_min: diagram.design.map(|(flow, _)| flow),
            ..ReserveFigures::default()
        };
    }
    ReserveFigures {
        pressure_bar: diagram.pressure_reserve_bar(),
        flow_l_min: diagram.flow_reserve_l_min(),
        operating_pressure_bar: Some(diagram.operating.1),
        operating_flow_l_min: Some(diagram.operating.0),
        required_pressure_bar: diagram.design.map(|(_, pressure)| pressure),
        required_flow_l_min: diagram.design.map(|(flow, _)| flow),
    }
}

/// A marked point of the curve chart (SI values) with its tooltip text.
pub(crate) struct ChartPoint {
    /// Flow, l/min.
    pub flow_l_min: f64,
    /// Pressure, bar.
    pub pressure_bar: f64,
    /// Tooltip text in the display units (plain text, not escaped).
    pub tooltip: String,
}

/// Everything the supply/pump curve chart shows, in SI; the HTML report draws
/// it as SVG, the PDF report with lines and text.
pub(crate) struct CurveChart {
    /// Supply and pump curves.
    pub series: Vec<CurveSeries>,
    /// Flow axis maximum, l/min (a round number in the display units).
    pub x_max_l_min: f64,
    /// Pressure axis maximum, bar (a round number in the display units).
    pub y_max_bar: f64,
    /// Exponent of the x-axis scaling `Q^exp` (the `Q^1.85` division).
    ///
    pub demand_exponent: f64,
    /// Required duty points (red circles).
    pub required: Vec<ChartPoint>,
    /// Operating points (blue squares).
    pub operating: Vec<ChartPoint>,
    /// Legend captions in drawing order; the last two
    /// entries describe the required and the operating point.
    pub legend: Vec<String>,
}

/// Collect the curve chart of `project` for the display `units`.
pub(crate) fn curve_chart(project: &Project, meta: &ReportMeta, units: Units) -> CurveChart {
    let exponent = demand_exponent_of_results(project);
    let mut chart = CurveChart {
        series: Vec::new(),
        x_max_l_min: 1.0,
        y_max_bar: 1.0,
        demand_exponent: exponent,
        required: Vec::new(),
        operating: Vec::new(),
        legend: Vec::new(),
    };
    let computed;
    let diagram = match meta.diagram.as_ref() {
        Some(diagram) => diagram,
        None => {
            let Some(results) = project.results.as_ref() else {
                return chart;
            };
            let Some(diagram) = supply_diagram(project, results, meta.valve_kind) else {
                return chart;
            };
            computed = diagram;
            &computed
        }
    };
    let has_pumps = project
        .network
        .pumps
        .values()
        .any(|pump| pump.node.is_some());
    let style = if has_pumps {
        "pump"
    } else if project
        .network
        .supplies
        .values()
        .any(|supply| matches!(supply.kind, SupplyKind::Curve(_)))
    {
        "supply"
    } else {
        "fixed"
    };
    let available_name = if has_pumps {
        t("exp.available_pressure_at_the_pump").to_string()
    } else {
        t("exp.supply_curve_versorgungskennlinie").to_string()
    };
    chart.series.push(CurveSeries {
        name: available_name.clone(),
        points: diagram.available.clone(),
        style,
    });
    chart.legend.push(available_name);

    // `n.OK`: no operating point and no demand line.
    let no_intersection = diagram.verdict.is_no_intersection();
    // System demand line from Q = 0 to just past the farther of the design
    // and operating point (the operating point is its intersection with the
    // available curve: Q nominal / P nominal).
    let (q_op, p_op) = diagram.operating;
    if let Some((q_hydr, p_hydr)) = diagram.design {
        if !no_intersection {
            let end = q_op.max(q_hydr) * 1.05;
            let samples = 32;
            let points: Vec<(f64, f64)> = (0..=samples)
                .filter_map(|index| {
                    let flow = end * f64::from(index) / f64::from(samples);
                    diagram.demand_at(flow).map(|pressure| (flow, pressure))
                })
                .collect();
            if !points.is_empty() {
                chart.series.push(CurveSeries {
                    name: t("exp.system_demand_curve").to_string(),
                    points,
                    style: "demand",
                });
                chart.legend.push(t("exp.system_demand_curve").to_string());
            }
        }
        chart.required.push(ChartPoint {
            flow_l_min: q_hydr,
            pressure_bar: p_hydr,
            tooltip: tf(
                "exp.tip.required_point_at",
                &[
                    ("flow", &units.format(Quantity::Flow, q_hydr, 0)),
                    ("pressure", &units.format(Quantity::Pressure, p_hydr, 2)),
                ],
            ),
        });
    }
    if !no_intersection {
        chart.operating.push(ChartPoint {
            flow_l_min: q_op,
            pressure_bar: p_op,
            tooltip: operating_tooltip(units, q_op, p_op),
        });
    }
    chart
        .legend
        .push(t("exp.required_duty_point_q_hydr").to_string());
    if !no_intersection {
        chart
            .legend
            .push(t("exp.operating_point_betriebspunkt_q_nenn").to_string());
    }

    // Axes cover every plotted value, the design point included even when it
    // lies outside the available curve (failed supply: no clamping).
    let mut max_flow = 1.0_f64;
    let mut max_pressure = 0.5_f64;
    for series in &chart.series {
        for &(flow, pressure) in &series.points {
            max_flow = max_flow.max(flow);
            max_pressure = max_pressure.max(pressure);
        }
    }
    for point in chart.required.iter().chain(chart.operating.iter()) {
        max_flow = max_flow.max(point.flow_l_min);
        max_pressure = max_pressure.max(point.pressure_bar);
    }
    let (x_max_l_min, y_max_bar) = chart_axis_max_si(units, max_flow, max_pressure);
    chart.x_max_l_min = x_max_l_min;
    chart.y_max_bar = y_max_bar;
    chart
}

/// Tooltip of an operating point.
fn operating_tooltip(units: Units, flow_l_min: f64, pressure_bar: f64) -> String {
    tf(
        "exp.tip.operating_point",
        &[
            ("flow", &units.format(Quantity::Flow, flow_l_min, 0)),
            (
                "pressure",
                &units.format(Quantity::Pressure, pressure_bar, 2),
            ),
        ],
    )
}

/// Tick labels of one chart axis in display units: `(SI value, label)` for
/// the six ticks 0, 1/5, ..., 1 of the axis maximum.
pub(crate) fn chart_ticks(
    units: Units,
    quantity: Quantity,
    max_si: f64,
    decimals: usize,
) -> Vec<(f64, String)> {
    (0..=5)
        .map(|step| {
            let value = max_si * f64::from(step) / 5.0;
            (value, units.format_value(quantity, value, decimals))
        })
        .collect()
}

/// Flow gridlines of the `Q^exp`-scaled x axis.
///
/// The six divisions are equal in `Q^exp` (so the system demand line is a
/// straight line, the "Division = Q^1.85" scaling), while the labels are
/// the corresponding flows in l/min.
pub(crate) fn chart_flow_ticks(
    units: Units,
    max_flow_l_min: f64,
    exponent: f64,
) -> Vec<(f64, String)> {
    // Round flow values in display units (in 500 l/min steps),
    // placed at their `Q^exp` position; a label too close to the previous one
    // on the scaled axis is skipped so the crowded low end stays readable.
    let max_display = units.to_display(Quantity::Flow, max_flow_l_min.max(0.0));
    if max_display <= 0.0 {
        return vec![(0.0, units.format_value(Quantity::Flow, 0.0, 0))];
    }
    let raw_step = max_display / 10.0;
    let magnitude = 10f64.powf(raw_step.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .iter()
        .map(|factor| factor * magnitude)
        .find(|candidate| *candidate >= raw_step)
        .unwrap_or(10.0 * magnitude);
    let max_scaled = max_flow_l_min.powf(exponent);
    let mut ticks = vec![(0.0, units.format_value(Quantity::Flow, 0.0, 0))];
    let mut last_position = 0.0_f64;
    let mut value = step;
    while value <= max_display * (1.0 + 1e-9) {
        let flow = units.from_display(Quantity::Flow, value);
        let position = flow.powf(exponent) / max_scaled;
        if position - last_position >= 0.06 {
            ticks.push((flow, units.format_value(Quantity::Flow, flow, 0)));
            last_position = position;
        }
        value += step;
    }
    ticks
}

/// Inline SVG chart of the supply/pump curve and the system demand point
/// Inline SVG chart of the supply/pump curve and the system demand point.
/// Flow exponent of one friction law (Hazen–Williams 1.85, Darcy–Weisbach
/// 2.0, power-law premix 1.0). One mapping for the live and the
/// stored-results callers.
fn friction_method_exponent(method: spri_model::FrictionMethod) -> f64 {
    match method {
        spri_model::FrictionMethod::HazenWilliams => 1.85,
        spri_model::FrictionMethod::DarcyWeisbach => 2.0,
        spri_model::FrictionMethod::PowerLaw => 1.0,
    }
}

/// Exponent of the system demand line in `Q` for a **live** calculation (the
/// pump dialog's matching list, `features/pump.rs`): the current project
/// header's friction law.
pub(crate) fn demand_exponent(project: &Project) -> f64 {
    friction_method_exponent(project.header.friction_method)
}

/// Exponent of the system demand line in `Q` for **stored results** (the
/// supply/pump diagram, its `n.OK` gates and the report chart): the friction
/// law the run used, else the header once.
pub(crate) fn demand_exponent_of_results(project: &Project) -> f64 {
    friction_method_exponent(crate::features::dry::run_friction_method(project))
}

/// Linear interpolation of a plotted series (bar) at `flow_l_min`.
fn interpolate_series(points: &[(f64, f64)], flow_l_min: f64) -> f64 {
    match points {
        [] => 0.0,
        [(_, value)] => *value,
        _ => {
            let first = points[0];
            let last = points[points.len() - 1];
            if flow_l_min <= first.0 {
                return first.1;
            }
            if flow_l_min >= last.0 {
                // Extend with the last segment's slope (same as PumpCurve).
                let before = points[points.len() - 2];
                let slope = (last.1 - before.1) / (last.0 - before.0);
                return last.1 + slope * (flow_l_min - last.0);
            }
            for pair in points.windows(2) {
                let (x0, y0) = pair[0];
                let (x1, y1) = pair[1];
                if flow_l_min >= x0 && flow_l_min <= x1 {
                    let fraction = (flow_l_min - x0) / (x1 - x0);
                    return y0 + (y1 - y0) * fraction;
                }
            }
            last.1
        }
    }
}

/// One plotted series of the curve chart.
pub(crate) struct CurveSeries {
    /// Legend caption.
    pub name: String,
    /// (flow l/min, pressure bar) points, ascending in flow.
    pub points: Vec<(f64, f64)>,
    /// CSS class selecting the stroke style (`supply`, `pump`, `fixed`).
    pub style: &'static str,
}

/// Axis maxima (flow l/min, pressure bar) of the curve chart for the largest
/// plotted values. The maxima are rounded up in the display units so that the
/// five ticks read as round numbers (100 l/min and 0.5 bar steps in metric,
/// 25 gpm and 5 psi in US units) and are returned as SI for scaling.
fn chart_axis_max_si(units: Units, max_flow_l_min: f64, max_pressure_bar: f64) -> (f64, f64) {
    let (flow_step, pressure_step) = match units {
        Units::Metric => (100.0, 0.5),
        Units::Us => (25.0, 5.0),
    };
    let flow_display = nice_max(
        units.to_display(Quantity::Flow, max_flow_l_min * 1.1),
        flow_step,
    );
    let pressure_display = nice_max(
        units.to_display(Quantity::Pressure, max_pressure_bar * 1.15),
        pressure_step,
    );
    (
        units.from_display(Quantity::Flow, flow_display),
        units.from_display(Quantity::Pressure, pressure_display),
    )
}

/// Round an axis maximum up to a readable multiple of `step`.
fn nice_max(value: f64, step: f64) -> f64 {
    let value = if value.is_finite() && value > 0.0 {
        value
    } else {
        step
    };
    ((value / step).ceil() * step).max(step)
}

/// One label/value pair of the title block.
/// One printed page header (C1): title, project, drawing and `Page n of m`.
fn write_page_header(
    html: &mut String,
    project: &Project,
    meta: &ReportMeta,
    page: &super::report_pages::PlannedPage,
    total_pages: usize,
) {
    // Section title, then project and drawing when they are known; the page number has its
    // own span (the shared `page_header` line repeats it and prints "–" for blanks).
    let subject = if project.header.object_name.trim().is_empty() {
        project.header.project_number.trim().to_string()
    } else {
        project.header.object_name.trim().to_string()
    };
    let mut parts = vec![super::report_pages::page_title(page.kind).to_string()];
    if !subject.is_empty() {
        parts.push(tf("exp.pages.header_project", &[("value", &subject)]));
    }
    let drawing = meta.drawing_file.trim();
    if !drawing.is_empty() {
        parts.push(tf("exp.pages.header_drawing", &[("value", &drawing)]));
    }
    let line = parts.join("  ·  ");
    let _ = writeln!(
        html,
        "<div class=\"page-header\"><span class=\"page-title\">{}</span>\
         <span class=\"page-no\">{}</span></div>",
        html_escape(&line),
        html_escape(&tf(
            "exp.pages.page_of",
            &[
                ("page", &page.number.to_string()),
                ("total", &total_pages.to_string())
            ]
        )),
    );
}

/// Open one printed pressure-loss table page: section, page header and the
/// table heading. The table itself (with its repeating header row) is rendered
/// from the one pressure-loss document table.
fn write_table_page_start(
    html: &mut String,
    project: &Project,
    meta: &ReportMeta,
    page: &super::report_pages::PlannedPage,
    total_pages: usize,
) {
    let _ = writeln!(
        html,
        "<section class=\"report-page table-page\" data-page=\"{}\">",
        page.number
    );
    write_page_header(html, project, meta, page, total_pages);
    html.push_str(&format!("<h2>{}</h2>\n", t("exp.h2.pipes")));
}

/// Start a report table with its header row.
fn write_table_head(html: &mut String, headers: &[String]) {
    html.push_str("<table>\n<thead><tr>");
    for header in headers {
        let _ = write!(html, "<th>{header}</th>");
    }
    html.push_str("</tr></thead>\n<tbody>\n");
}

/// Render a generic [`super::export_formats::ReportTable`].
fn write_report_table(html: &mut String, table: &super::export_formats::ReportTable) {
    let _ = writeln!(html, "<h2>{}</h2>", html_escape(&table.title));
    write_table_head(html, &table.headers);
    for row in &table.rows {
        html.push_str("<tr>");
        for cell in row {
            let _ = write!(html, "<td>{}</td>", html_escape(cell));
        }
        html.push_str("</tr>\n");
    }
    html.push_str("</tbody>\n</table>\n");
}

/// One figure row of the verdict table.
fn figure_row(html: &mut String, label: &str, value: &str, unit: &str) {
    let _ = writeln!(
        html,
        "<tr><th>{}</th><td class=\"num\">{value} {}</td></tr>",
        html_escape(label),
        html_escape(unit)
    );
}

/// Supply kind plus the kind-specific data cell.
fn supply_description(kind: &SupplyKind) -> (&'static str, Vec<String>) {
    let units = crate::units::current();
    match kind {
        SupplyKind::FixedPressure(pressure) => (
            t("exp.fixed_pressure"),
            vec![crate::units::current().format(Quantity::Pressure, pressure.bar(), 2)],
        ),
        SupplyKind::Curve(points) if points.is_empty() => {
            (t("exp.supply_curve"), vec![t("exp.no_points").to_string()])
        }
        SupplyKind::Curve(points) => {
            let text = points
                .iter()
                .map(|point| {
                    tf(
                        "exp.l_min_bar",
                        &[
                            ("flow", &units.format(Quantity::Flow, point.flow.l_min(), 1)),
                            (
                                "pressure",
                                &units.format(Quantity::Pressure, point.pressure.bar(), 2),
                            ),
                        ],
                    )
                })
                .collect::<Vec<_>>();
            (t("exp.supply_curve"), text)
        }
        SupplyKind::Tank { level_m } => (
            t("exp.tank"),
            vec![tf(
                "exp.water_level_m_above_the",
                &[("level_m", &units.format(Quantity::Length, level_m.m(), 2))],
            )],
        ),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// Columns of the pipe table that carry a percentage tint: Q_Strang, Δp total, v.
const TINT_COLUMNS: [usize; 3] = [6, 13, 15];

/// Tint the flow, pressure-loss and velocity cells of the first `values.len()` rows by their
/// share of the column's largest value ("Colour in the report"), for the columns
/// `enabled` switches on.
fn apply_percent_tints(rows: &mut [DocRow], values: &[[Option<f64>; 3]], enabled: [bool; 3]) {
    for (slot, column) in TINT_COLUMNS.iter().enumerate() {
        if !enabled[slot] {
            continue;
        }
        let max = values
            .iter()
            .filter_map(|row| row[slot])
            .filter(|value| value.is_finite())
            .fold(0.0_f64, f64::max);
        if max <= 0.0 {
            continue;
        }
        for (row, value) in rows.iter_mut().zip(values) {
            if let (Some(cell), Some(value)) = (row.cells.get_mut(*column), value[slot]) {
                cell.share = Some((value / max).clamp(0.0, 1.0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spri_calc::CalcOptions;
    use spri_hydraulics::CompatProfile;
    use spri_model::{
        DesignAreaId, EmitterConnection, EmitterId, EmitterKind, EmitterResult, Flow, KFactor,
        Length, Node, NodeId, PipeId, PipeResult, PipeRole, Pressure, Results, Summary, Supply,
        SupplyId,
    };

    /// Two tanks each with the same pump feed in parallel: the trains share
    /// the pressure and split the flow, so 2·Q costs what one train gives at
    /// Q. Adding both heads at the total flow (the old rule) overstated the
    /// available pressure.
    #[test]
    fn parallel_pump_trains_share_the_flow_not_the_pressure() {
        let curve = vec![
            spri_model::CurvePoint {
                flow: Flow::from_l_min(0.0),
                head_m: Length::from_m(110.0),
            },
            spri_model::CurvePoint {
                flow: Flow::from_l_min(3000.0),
                head_m: Length::from_m(100.0),
            },
            spri_model::CurvePoint {
                flow: Flow::from_l_min(6000.0),
                head_m: Length::from_m(70.0),
            },
        ];
        let mut single = Project::new();
        let mut double = Project::new();
        for (project, count) in [(&mut single, 1), (&mut double, 2)] {
            for index in 0..count {
                let node = NodeId::new();
                let mut supply = Supply::new(SupplyId::new(), format!("E{index}"), node);
                supply.kind = SupplyKind::Tank {
                    level_m: Length::from_m(1.0),
                };
                project.network.supplies.insert(supply.id, supply);
                let mut pump = Pump::new(spri_model::PumpId::new(), format!("P{index}"));
                pump.node = Some(node);
                pump.curve = curve.clone();
                project.network.pumps.insert(pump.id, pump);
            }
        }
        let one = available_feed_bar(&single, 2000.0).expect("single");
        let two = available_feed_bar(&double, 4000.0).expect("double");
        assert!(
            (one - two).abs() < 1e-6,
            "one train at Q {one} vs two at 2Q {two}"
        );
        // Not the sum of both heads at the total flow.
        let summed = 1.0 * HEAD_BAR_PER_M
            + 2.0
                * scaled_pump_curve(double.network.pumps.values().next().unwrap())
                    .unwrap()
                    .head_bar(4000.0);
        assert!(two < summed - 5.0, "{two} vs summed {summed}");
    }

    /// Two parallel trains deliver together more than one pump's last curve
    /// point. A design flow beyond that point (but well inside the combined
    /// curve) must not fail the bracketing gate as "no intersection".
    #[test]
    fn parallel_trains_bracket_a_design_flow_beyond_one_pump() {
        let curve = vec![
            spri_model::CurvePoint {
                flow: Flow::from_l_min(0.0),
                head_m: Length::from_m(110.0),
            },
            spri_model::CurvePoint {
                flow: Flow::from_l_min(3000.0),
                head_m: Length::from_m(100.0),
            },
            spri_model::CurvePoint {
                flow: Flow::from_l_min(6000.0),
                head_m: Length::from_m(70.0),
            },
        ];
        let mut project = Project::new();
        for index in 0..2 {
            let node = NodeId::new();
            let mut supply = Supply::new(SupplyId::new(), format!("E{index}"), node);
            supply.kind = SupplyKind::Tank {
                level_m: Length::from_m(0.5),
            };
            project.network.supplies.insert(supply.id, supply);
            let mut pump = Pump::new(spri_model::PumpId::new(), format!("P{index}"));
            pump.node = Some(node);
            pump.curve = curve.clone();
            project.network.pumps.insert(pump.id, pump);
        }
        // 7000 l/min is past one pump's 6000 l/min point; both pumps give
        // ~9.4 bar there, well above the 7 bar demand.
        let available = available_feed_bar(&project, 7000.0).expect("available");
        assert!(available > 9.0, "available {available}");
        let flows = curve_flows(&project).expect("flows");
        assert!(
            *flows.last().unwrap() > 7000.0,
            "combined range ends at {:?}",
            flows.last()
        );
        let diagram = SupplyDiagram {
            available: Vec::new(),
            design: Some((7000.0, 7.0)),
            operating: (8000.0, available_feed_bar(&project, 8000.0).unwrap()),
            exponent: 1.85,
            verdict: SupplyVerdict::Ok,
            design_error: None,
        };
        assert_eq!(supply_verdict(&project, &diagram), SupplyVerdict::Ok);
    }

    fn sample_project() -> Project {
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        project.header.project_number = "P-42".to_string();
        project.header.object_name = "<script>alert('x')</script>".to_string();
        project.header.standard = "VdS CEA 4001".to_string();
        project.header.hazard_class = "OH1".to_string();
        project.header.design_density_mm_min = 5.0;
        project.header.design_area_m2 = 72.0;

        let supply_node = NodeId::new();
        let sprinkler_node = NodeId::new();
        let mut supply_node_model = Node::new(supply_node, "E0");
        supply_node_model.elevation = Length::from_m(0.0);
        project.network.insert_node(supply_node_model);
        let mut sprinkler_node_model = Node::new(sprinkler_node, "N1");
        sprinkler_node_model.elevation = Length::from_m(4.0);
        project.network.insert_node(sprinkler_node_model);

        let mut pipe = Pipe::new(
            PipeId::new(),
            "P1",
            supply_node,
            sprinkler_node,
            PipeRole::Strangrohr,
        );
        pipe.nominal_dn = 50;
        pipe.inner_diameter = Length::from_mm(52.0);
        pipe.length = Length::from_m(12.0);
        let pipe_id = pipe.id;
        project.network.insert_pipe(pipe);

        let mut emitter = Emitter::new(
            EmitterId::new(),
            "S1",
            EmitterKind::Sprinkler,
            sprinkler_node,
        );
        emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        emitter.min_pressure = Some(Pressure::from_bar(0.5));
        emitter.coverage_area_m2 = Some(12.0);
        emitter.connection = Some(EmitterConnection {
            equivalent_length_m: 0.5,
            nominal_dn: 25,
            c_factor: None,
            height_m: 0.0,
            elbow_count: 0,
            series: None,
        });
        let emitter_id = emitter.id;
        project.network.insert_emitter(emitter);

        let mut supply = Supply::new(SupplyId::new(), "E0", supply_node);
        supply.label = "Public main (öffentliches Netz)".to_string();
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(5.0));
        project.network.insert_supply(supply);

        let mut area = DesignArea::new(DesignAreaId::new(), "1", 5.0, 72.0);
        area.members = vec![emitter_id];
        project.design_areas.push(area);

        let mut results = Results::default();
        results.node.insert(
            supply_node,
            spri_model::NodeResult {
                pressure: Pressure::from_bar(5.0),
                velocity_pressure: None,
                head_m: None,
                connected: true,
            },
        );
        results.node.insert(
            sprinkler_node,
            spri_model::NodeResult {
                pressure: Pressure::from_bar(4.5),
                velocity_pressure: None,
                head_m: None,
                connected: true,
            },
        );
        results.pipe.insert(
            pipe_id,
            PipeResult {
                flow: spri_model::Flow::from_l_min(100.0),
                velocity_m_s: 1.23,
                friction_loss: Pressure::from_bar(0.2),
                static_loss: Pressure::from_bar(0.05),
                total_loss: Pressure::from_bar(0.25),
            },
        );
        results.emitter.insert(
            emitter_id,
            spri_model::EmitterResult {
                flow: spri_model::Flow::from_l_min(100.0),
                pressure: Pressure::from_bar(4.5),
                connected: true,
            },
        );
        results.summary = Summary {
            total_demand: spri_model::Flow::from_l_min(100.0),
            total_supply: spri_model::Flow::from_l_min(100.0),
            iterations: Some(7),
            converged: true,
            ..Summary::default()
        };
        project.results = Some(results);
        project
    }

    fn sample_meta() -> ReportMeta {
        ReportMeta {
            drawing_file: "demo_tree.dxf".to_string(),
            generated_at: "2026-11-09 12:00:00 UTC".to_string(),
            available_bar: Some(5.0),
            required_bar: Some(4.0),
            supply_flow_l_min: Some(100.0),
            pumps: Vec::new(),
            valve_kind: ValveKind::WetAlarm,
            diagram: None,
        }
    }

    #[test]
    fn one_supply_outcome_drives_html_summary_and_panel() {
        // Sufficient/insufficient is decided once; the
        // report's design flow is the `Q hydr` of the diagram, never the
        // solved supply flow.
        let mut meta = sample_meta();
        meta.available_bar = Some(3.5);
        meta.required_bar = Some(4.0);
        meta.supply_flow_l_min = Some(256.48);
        let outcome = supply_outcome(&meta);
        let SupplyOutcome::Insufficient {
            required_bar,
            available_bar,
            shortfall_bar,
        } = outcome
        else {
            panic!("expected an insufficient verdict, got {outcome:?}");
        };
        assert!((required_bar - 4.0).abs() < 1e-12);
        assert!((available_bar - 3.5).abs() < 1e-12);
        assert!((shortfall_bar - 0.5).abs() < 1e-12);
        assert_eq!(
            supply_verdict_text(&meta, VerdictStyle::Short),
            t("fmt.supply_insufficient")
        );
        let (html_verdict, class) = verdict(&meta);
        assert_eq!(class, "bad");
        assert!(html_verdict.contains("256.5"), "{html_verdict}");
        assert!(html_verdict.contains("4"), "{html_verdict}");

        // Exact equality is sufficient, with a zero reserve.
        meta.available_bar = Some(4.0);
        assert!(matches!(
            supply_outcome(&meta),
            SupplyOutcome::Sufficient { reserve_bar, .. } if reserve_bar == 0.0
        ));
    }

    #[test]
    fn html_has_every_section_and_escapes_drawing_text() {
        let project = sample_project();
        let html = render_html(&project, &sample_meta());
        for section in [
            "Hydraulic calculation report",
            "<h2>Verdict</h2>",
            "<h2>Water supply</h2>",
            "<h2>Design areas</h2>",
            "<h2>Water supply and system demand</h2>",
            "<h2>Pipes</h2>",
            "<h2>Sprinklers</h2>",
            "<h2>Nodes</h2>",
            "<h2>Hydrants</h2>",
            "<h2>Four most demanding sprinklers (density check)</h2>",
            "<h2>Warnings</h2>",
        ] {
            assert!(html.contains(section), "missing section {section}");
        }
        assert!(html.contains("Water supply adequate"));
        assert!(html.contains("&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;"));
        assert!(!html.contains("<script>alert"));
        assert!(html.contains("@page { size: A4;"));
        assert!(html.contains("thead { display: table-header-group; }"));
        assert_eq!(html.matches("class=\"pipe-row\"").count(), 1);
        assert_eq!(html.matches("class=\"sprinkler-row\"").count(), 1);
        assert_eq!(html.matches("class=\"density-row\"").count(), 1);
        assert!(html.contains("7"));
        assert!(html.contains("Converged: yes"));

        // Header fields and columns.
        assert!(html.contains("Max. area per sprinkler"));
        assert!(html.contains("Sprinkler pipe size"));
        assert!(html.contains(t("exp.label.hazard_class")));
        assert!(html.contains("Elevation change (m)"));

        // inline SVG chart with the operating point.
        assert!(html.contains("<svg class=\"chart\""));
        assert!(html.contains("class=\"operating-point\""));
        assert!(html.contains("Operating point:"));

        // The supply label, not the number.
        assert!(html.contains("Public main (öffentliches Netz)"));
    }

    #[test]
    fn wet_report_prints_the_flow_time_and_its_end_node() {
        // The flow time and its end node print without a
        // system-type gate. The sample is a wet system.
        let mut project = sample_project();
        let settings = crate::setup::PluginSettings {
            standard: crate::setup::Standard::Vds,
            system: crate::setup::SystemType::Wet,
            ..Default::default()
        };
        project.legacy.insert(
            crate::setup::SETTINGS_KEY.to_string(),
            serde_json::to_value(settings).expect("settings"),
        );
        assert_eq!(
            crate::features::dry::summary(&project).system,
            crate::setup::SystemType::Wet
        );
        let html = render_html(&project, &sample_meta());
        let label = t("exp.label.flow_time");
        let marker = format!("<th>{label}</th><td class=\"num\">");
        let start = html.find(&marker).expect("flow-time row in the wet report") + marker.len();
        let cell = &html[start..html[start..].find("</td>").expect("cell end") + start];
        let seconds: f64 = cell
            .split_whitespace()
            .next()
            .expect("value")
            .parse()
            .expect("number");
        // 12 m at 1.23 m/s.
        let expected = 12.0 / 1.23;
        assert!(
            (seconds - expected).abs() < 0.05,
            "flow time {seconds} s, expected {expected} s"
        );
        assert!(html.contains(t("exp.label.flow_time_node")));
        assert!(html.contains(t("exp.th.flow_time")));
    }

    #[test]
    fn supply_figures_match_the_report_meta() {
        let project = sample_project();
        let results = project.results.as_ref().expect("results");
        let figures = supply_figures(&project, results);
        assert_eq!(figures.available_bar, Some(5.0));
        assert!(
            figures.required_bar.is_some(),
            "the inverse solve must find a required pressure"
        );
    }

    #[test]
    fn hydrants_are_reported_separately_from_sprinklers() {
        let mut project = sample_project();
        let hydrant_node = NodeId::new();
        project.network.insert_node(Node::new(hydrant_node, "H1"));
        let mut hydrant = Emitter::new(EmitterId::new(), "H1", EmitterKind::Hydrant, hydrant_node);
        hydrant.min_flow = Flow::from_l_min(300.0);
        hydrant.min_pressure = Some(Pressure::from_bar(1.5));
        let hydrant_id = hydrant.id;
        project.network.insert_emitter(hydrant);
        project.results.as_mut().expect("results").emitter.insert(
            hydrant_id,
            EmitterResult {
                flow: Flow::from_l_min(300.0),
                pressure: Pressure::from_bar(2.0),
                connected: true,
            },
        );

        let html = render_html(&project, &sample_meta());
        assert_eq!(
            html.matches("class=\"sprinkler-row\"").count(),
            1,
            "the hydrant must not appear in the sprinkler table"
        );
        assert_eq!(
            html.matches("class=\"hydrant-row\"").count(),
            1,
            "the hydrant must appear in the hydrant table"
        );
        assert_eq!(
            html.matches("class=\"density-row\"").count(),
            1,
            "the hydrant must not be one of the four density sprinklers"
        );
    }

    #[test]
    fn sprinkler_row_status_uses_the_effective_requirement() {
        // The OK/FAIL verdict is on
        // `q_req = max(K·p_min^n, |q_input|, area·density)`, not on the raw
        // `Mindestdruck`. 10 mm/min × 12 m² = 120 l/min while the solved flow
        // is 100 l/min at 4.5 bar (> the 0.5 bar minimum): the row must FAIL.
        let mut project = sample_project();
        project.header.design_density_mm_min = 10.0;
        let table = sprinkler_table(&project);
        let row = table.rows.first().expect("sprinkler row");
        assert!(
            row.cells[6].joined().starts_with("120"),
            "required flow {}",
            row.cells[6].joined()
        );
        assert!(
            row.cells[7].joined().contains("FAIL"),
            "density-bound shortfall must fail, got {}",
            row.cells[7].joined()
        );

        // 5 mm/min × 12 m² = 60 l/min: the same 100 l/min passes.
        project.header.design_density_mm_min = 5.0;
        let table = sprinkler_table(&project);
        let row = table.rows.first().expect("sprinkler row");
        assert!(
            row.cells[7].joined().contains("OK"),
            "60 l/min requirement must pass, got {}",
            row.cells[7].joined()
        );
    }

    #[test]
    fn chart_axis_maxima_round_in_display_units() {
        let (flow, pressure) = chart_axis_max_si(Units::Metric, 420.0, 6.0);
        assert!((flow - 500.0).abs() < 1e-9);
        assert!((pressure - 7.0).abs() < 1e-9);
        // 1000 l/min = 264 gpm -> 1.1x = 290.6 -> 300 gpm; 10 bar = 145 psi.
        let (flow, pressure) = chart_axis_max_si(Units::Us, 1000.0, 10.0);
        assert!((Units::Us.to_display(Quantity::Flow, flow) - 300.0).abs() < 1e-9);
        assert!((Units::Us.to_display(Quantity::Pressure, pressure) - 170.0).abs() < 1e-9);
    }

    #[test]
    fn pump_on_supply_outlet_adds_supply_and_pump_pressure() {
        use spri_model::{CurvePoint, Pump, PumpId, SupplyKind};

        // Public main: 3 bar static at the feed node. The fire pump sits on
        // that same node and adds 5 bar at the duty flow. The pump outlet is
        // therefore ≈ 8 bar (minus any suction-line loss, none here).
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        let feed = NodeId::new();
        let sprinkler_node = NodeId::new();
        project.network.insert_node(Node::new(feed, "E0"));
        project.network.insert_node(Node::new(sprinkler_node, "N1"));
        let mut main = Pipe::new(
            PipeId::new(),
            "R 1-2",
            feed,
            sprinkler_node,
            PipeRole::Strangrohr,
        );
        main.nominal_dn = 80;
        main.inner_diameter = Length::from_mm(80.0);
        main.length = Length::from_m(30.0);
        project.network.insert_pipe(main);
        let mut emitter = Emitter::new(
            EmitterId::new(),
            "S1",
            EmitterKind::Sprinkler,
            sprinkler_node,
        );
        emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        emitter.min_pressure = Some(Pressure::from_bar(0.5));
        project.network.insert_emitter(emitter);
        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(3.0));
        project.network.insert_supply(supply);
        let mut pump = Pump::new(PumpId::new(), "P1");
        pump.node = Some(feed);
        pump.curve = [(0.0, 5.0), (5000.0, 4.999)]
            .iter()
            .map(|(flow, head)| CurvePoint {
                flow: Flow::from_l_min(*flow),
                head_m: Length::from_m(*head / HEAD_BAR_PER_M),
            })
            .collect();
        project.network.insert_pump(pump);

        let options = CalcOptions {
            profile: CompatProfile::Classic2009,
            valve_kind: ValveKind::WetAlarm,
            apply_c_correction: true,

            standard: None,
            friction_method: None,
            c_value_default: None,
        };
        let results =
            spri_calc::solve_project_with_table(&project, &default_equivalent_table(), &options)
                .expect("solve");
        let figures = supply_figures(&project, &results);
        project.results = Some(results.clone());
        // 3 bar supply + 5 bar pump = 8 bar at the pump outlet.
        let available = figures.available_bar.expect("pump outlet pressure");
        assert!((available - 8.0).abs() < 0.01, "{available}");
        let pump_figure = figures.pumps.first().expect("pump figures");
        assert!((pump_figure.suction_bar - 3.0).abs() < 1e-9);
        assert!((pump_figure.discharge_bar - 8.0).abs() < 0.01);
        // The required pressure is reported at the same point, so the reserve
        // is the genuine supply-side surplus.
        let required = figures.required_bar.expect("required pressure");
        assert!(
            (required - (pump_figure.discharge_bar - figures.reserve_bar().expect("reserve")))
                .abs()
                < 1e-6
        );
        let meta = ReportMeta {
            available_bar: figures.available_bar,
            required_bar: figures.required_bar,
            supply_flow_l_min: figures.flow_l_min,
            pumps: figures.pumps.clone(),
            diagram: figures.diagram.clone(),
            ..ReportMeta::default()
        };
        let reserves = reserve_figures(&project, &meta);
        assert!(reserves.pressure_bar.is_some());
    }

    #[test]
    fn chart_shows_the_demand_line_and_theoretical_flow() {
        use spri_model::{CurvePoint, Pump, PumpId, SupplyKind};

        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        let feed = NodeId::new();
        let sprinkler_node = NodeId::new();
        project.network.insert_node(Node::new(feed, "E0"));
        project.network.insert_node(Node::new(sprinkler_node, "N1"));
        let mut main = Pipe::new(
            PipeId::new(),
            "R 1-2",
            feed,
            sprinkler_node,
            PipeRole::Strangrohr,
        );
        main.nominal_dn = 80;
        main.inner_diameter = Length::from_mm(80.0);
        main.length = Length::from_m(30.0);
        project.network.insert_pipe(main);
        let mut emitter = Emitter::new(
            EmitterId::new(),
            "S1",
            EmitterKind::Sprinkler,
            sprinkler_node,
        );
        emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        emitter.min_pressure = Some(Pressure::from_bar(3.0));
        project.network.insert_emitter(emitter);
        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(1.0));
        project.network.insert_supply(supply);
        let mut pump = Pump::new(PumpId::new(), "P1");
        pump.node = Some(feed);
        pump.curve = [(0.0, 3.0), (1000.0, 2.5), (2000.0, 1.5)]
            .iter()
            .map(|(flow, head)| CurvePoint {
                flow: Flow::from_l_min(*flow),
                head_m: Length::from_m(*head / HEAD_BAR_PER_M),
            })
            .collect();
        project.network.insert_pump(pump);

        let options = CalcOptions {
            profile: CompatProfile::Classic2009,
            valve_kind: ValveKind::WetAlarm,
            apply_c_correction: true,

            standard: None,
            friction_method: None,
            c_value_default: None,
        };
        let results =
            spri_calc::solve_project_with_table(&project, &default_equivalent_table(), &options)
                .expect("solve");
        let figures = supply_figures(&project, &results);
        project.results = Some(results.clone());
        let meta = ReportMeta {
            available_bar: figures.available_bar,
            required_bar: figures.required_bar,
            supply_flow_l_min: figures.flow_l_min,
            pumps: figures.pumps.clone(),
            diagram: figures.diagram.clone(),
            ..ReportMeta::default()
        };
        let chart = curve_chart(&project, &meta, crate::units::Units::Metric);
        let pump_series = chart
            .series
            .iter()
            .find(|series| series.style == "pump")
            .expect("available curve");
        let demand = chart
            .series
            .iter()
            .find(|series| series.style == "demand")
            .expect("system demand line");
        // The demand line starts at Q = 0 and passes through the design and
        // the operating point (the secant in Q^1.85).
        assert_eq!(demand.points[0].0, 0.0);
        let diagram = meta.diagram.as_ref().expect("diagram");
        let (q_hydr, p_hydr) = diagram.design.expect("design point");
        let (q_op, p_op) = diagram.operating;
        assert!((diagram.demand_at(q_hydr).expect("line") - p_hydr).abs() < 1e-9);
        assert!((diagram.demand_at(q_op).expect("line") - p_op).abs() < 1e-9);
        // The operating point lies on the available curve (= the
        // intersection, theoretical flow) and is the solved flow.
        assert!((interpolate_series(&pump_series.points, q_op) - p_op).abs() < 0.02);
        assert!((q_op - results.summary.total_supply.l_min()).abs() < 1e-9);
        assert_eq!(chart.operating.len(), 1);
        assert_eq!(chart.required.len(), 1);
    }

    #[test]
    fn stored_demand_exponent_uses_the_run_friction_law() {
        // The diagram/gates of stored results use the law the
        // run solved with; the live pump dialog keeps the header law.
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        project.header.friction_method = spri_model::FrictionMethod::DarcyWeisbach;
        project.results = Some(spri_model::Results {
            run: Some(spri_model::RunSnapshot {
                header: Some(spri_model::ProjectHeader {
                    friction_method: spri_model::FrictionMethod::HazenWilliams,
                    ..project.header.clone()
                }),
                ..spri_model::RunSnapshot::default()
            }),
            ..spri_model::Results::default()
        });
        assert_eq!(demand_exponent(&project), 2.0);
        assert_eq!(demand_exponent_of_results(&project), 1.85);
    }

    #[test]
    fn pump_supply_figures_are_meaningful() {
        use spri_model::{CurvePoint, Pump, PumpId};

        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        let tank_node = NodeId::new();
        let pump_node = NodeId::new();
        let sprinkler_node = NodeId::new();
        for (id, number) in [(tank_node, "1"), (pump_node, "2"), (sprinkler_node, "3")] {
            project.network.insert_node(Node::new(id, number));
        }
        let mut suction = Pipe::new(
            PipeId::new(),
            "Z 1-2",
            tank_node,
            pump_node,
            PipeRole::Zuleitung,
        );
        suction.nominal_dn = 80;
        suction.inner_diameter = Length::from_mm(80.0);
        suction.length = Length::from_m(10.0);
        project.network.insert_pipe(suction);
        let mut main = Pipe::new(
            PipeId::new(),
            "R 2-3",
            pump_node,
            sprinkler_node,
            PipeRole::Strangrohr,
        );
        main.nominal_dn = 50;
        main.inner_diameter = Length::from_mm(53.0);
        main.length = Length::from_m(20.0);
        project.network.insert_pipe(main);

        let mut emitter = Emitter::new(
            EmitterId::new(),
            "S1",
            EmitterKind::Sprinkler,
            sprinkler_node,
        );
        emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        emitter.min_pressure = Some(Pressure::from_bar(0.5));
        project.network.insert_emitter(emitter);

        let mut supply = Supply::new(SupplyId::new(), "E0", tank_node);
        supply.kind = SupplyKind::Tank {
            level_m: Length::from_m(2.0),
        };
        project.network.insert_supply(supply);

        let mut pump = Pump::new(PumpId::new(), "P1");
        pump.node = Some(pump_node);
        pump.curve = [(0.0, 6.0), (1000.0, 5.0), (2000.0, 3.0)]
            .iter()
            .map(|(flow, head)| CurvePoint {
                flow: Flow::from_l_min(*flow),
                head_m: Length::from_m(*head / HEAD_BAR_PER_M),
            })
            .collect();
        project.network.insert_pump(pump);

        let options = CalcOptions {
            profile: CompatProfile::Classic2009,
            valve_kind: ValveKind::WetAlarm,
            apply_c_correction: true,

            standard: None,
            friction_method: None,
            c_value_default: None,
        };
        let catalog = spri_catalog::default_equivalent_table();
        let results =
            spri_calc::solve_project_with_table(&project, &catalog, &options).expect("solve");
        let figures = supply_figures(&project, &results);
        project.results = Some(results.clone());

        // Available = supply + pump curve at the operating point, at the feed.
        let available = figures.available_bar.expect("available pressure");
        let pump_figure = figures.pumps.first().expect("pump figures");
        let diagram = figures.diagram.as_ref().expect("diagram");
        let (q_op, _) = diagram.operating;
        assert!((available - diagram.operating.1).abs() < 1e-9);
        assert!((available - diagram.available_at(q_op)).abs() < 0.05);
        assert!(available > 2.0 * HEAD_BAR_PER_M, "{available}");
        let required = figures.required_bar.expect("inverse solve");
        assert!(
            required.abs() > 1e-3,
            "required pressure must not be 0, got {required}"
        );

        // Required = feed pressure of the network without the pump.
        let active: BTreeSet<EmitterId> = results.emitter.keys().copied().collect();
        let mut without_pump = project.clone();
        without_pump.network.pumps.clear();
        let inverse = spri_calc::required_supply_pressure_bar_with_table(
            &without_pump,
            &catalog,
            &options,
            Some(&active),
            0.5,
        )
        .expect("inverse solve matches");
        assert!((required - inverse).abs() < 1e-6, "{required} vs {inverse}");
        let meta = ReportMeta {
            available_bar: figures.available_bar,
            required_bar: figures.required_bar,
            supply_flow_l_min: figures.flow_l_min,
            pumps: figures.pumps.clone(),
            diagram: figures.diagram.clone(),
            ..ReportMeta::default()
        };
        let reserves = reserve_figures(&project, &meta);
        let reserve = reserves.pressure_bar.expect("reserve");
        // Expert definition: p_op − p_hydr, unclamped.
        assert!(
            (reserve - (reserves.operating_pressure_bar.expect("p_op") - required)).abs() < 1e-9
        );
        assert!(reserves.operating_pressure_bar.expect("p_op").is_finite());

        assert!(pump_figure.flow_l_min > 0.0);
        assert!(pump_figure.head_bar > 0.0);
        assert!(
            (pump_figure.discharge_bar - (pump_figure.suction_bar + pump_figure.head_bar)).abs()
                < 1e-9
        );
        assert!(pump_figure.required_outlet_bar.is_some());
    }

    #[test]
    fn pump_chart_scales_flow_by_speed_and_head_by_speed_squared() {
        use spri_model::{CurvePoint, Pump, PumpId};

        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        let node = NodeId::new();
        project.network.insert_node(Node::new(node, "2"));
        let mut pump = Pump::new(PumpId::new(), "P1");
        pump.node = Some(node);
        pump.speed = 0.9;
        pump.curve = [(0.0, 6.0), (1000.0, 5.0), (2000.0, 3.0)]
            .iter()
            .map(|(flow, head)| CurvePoint {
                flow: Flow::from_l_min(*flow),
                head_m: Length::from_m(*head / HEAD_BAR_PER_M),
            })
            .collect();
        project.network.insert_pump(pump);
        let mut results = Results::default();
        results.node.insert(
            node,
            spri_model::NodeResult {
                pressure: Pressure::zero(),
                velocity_pressure: None,
                head_m: None,
                connected: true,
            },
        );
        project.results = Some(results);

        let curve = super::scaled_pump_curve(project.network.pumps.values().next().expect("pump"))
            .expect("scaled pump curve");
        let points = curve.points();
        assert_eq!(points[1].0, 900.0);
        assert!((points[1].1 - 5.0 * 0.81).abs() < 1e-9, "{:?}", points);
        assert_eq!(points[2].0, 1800.0);
        assert!((points[2].1 - 3.0 * 0.81).abs() < 1e-9);
    }
    #[test]
    fn failed_supply_chart_keeps_the_design_point_outside_the_curve() {
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        let feed = NodeId::new();
        project.network.insert_node(Node::new(feed, "E0"));
        let supply = Supply::new(SupplyId::new(), "E0", feed);
        project.network.insert_supply(supply);
        let supply = project
            .network
            .supplies
            .values_mut()
            .next()
            .expect("supply");
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(0.1));
        let meta = ReportMeta {
            available_bar: Some(0.1),
            required_bar: Some(5.0),
            supply_flow_l_min: Some(1000.0),
            diagram: Some(SupplyDiagram {
                available: vec![(0.0, 0.1), (1000.0, 0.1)],
                design: Some((1000.0, 5.0)),
                operating: (0.0, 0.1),
                exponent: 1.85,
                verdict: SupplyVerdict::Ok,
                design_error: None,
            }),
            ..ReportMeta::default()
        };
        let chart = curve_chart(&project, &meta, crate::units::Units::Metric);
        let design = chart.required.first().expect("required/design point");
        assert!((design.flow_l_min - 1000.0).abs() < 1e-9);
        assert!((design.pressure_bar - 5.0).abs() < 1e-9);
        // Axes extend to the design point instead of clamping it away.
        assert!(chart.x_max_l_min >= 1000.0, "{}", chart.x_max_l_min);
        assert!(chart.y_max_bar >= 5.0, "{}", chart.y_max_bar);
        // The demand line still starts at the static inlet pressure.
        let demand = chart
            .series
            .iter()
            .find(|series| series.style == "demand")
            .expect("demand line");
        assert!((demand.points[0].1 - 0.1).abs() < 1e-9);

        // Expert reserve definition (item 17): p_op − p_hydr, shown negative
        // instead of clamped to 0.
        let reserves = reserve_figures(&project, &meta);
        let pressure_reserve = reserves.pressure_bar.expect("pressure reserve");
        assert!(
            pressure_reserve < 0.0,
            "negative reserve must be shown: {pressure_reserve}"
        );
        assert!(
            (pressure_reserve - (reserves.operating_pressure_bar.expect("p_op") - 5.0)).abs()
                < 1e-9
        );
    }
    #[test]
    fn golden_demand_line_matches_engine() {
        use spri_model::{CurvePoint, Pump, PumpId, SupplyKind};

        // Example: P hydr 5.631 bar at
        // Q hydr 7683.7 l/min; P nominal 8.489 bar at Q nominal 9852.2 l/min;
        // the demand line meets Q = 0 at 0.736 bar.
        let (ph, qh, pn, qn) = (5.631, 7683.7, 8.489, 9852.2);
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        let feed = NodeId::new();
        let head = NodeId::new();
        project.network.insert_node(Node::new(feed, "E0"));
        project.network.insert_node(Node::new(head, "N1"));
        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(0.7364));
        project.network.insert_supply(supply);
        let mut pump = Pump::new(PumpId::new(), "P1");
        pump.node = Some(feed);
        // Outlet head 7.753 bar at Q nominal, 12 bar at Q = 0.
        pump.curve = [(0.0, 12.0), (qn, 7.753), (15000.0, 6.0)]
            .iter()
            .map(|(flow, head)| CurvePoint {
                flow: Flow::from_l_min(*flow),
                head_m: Length::from_m(*head / super::HEAD_BAR_PER_M),
            })
            .collect();
        project.network.insert_pump(pump);

        let meta = ReportMeta {
            available_bar: Some(pn),
            required_bar: Some(ph),
            supply_flow_l_min: Some(qh),
            diagram: Some(SupplyDiagram {
                available: vec![(0.0, 0.7364 + 12.0), (qn, pn), (15000.0, 0.7364 + 6.0)],
                design: Some((qh, ph)),
                operating: (qn, pn),
                exponent: 1.85,
                verdict: SupplyVerdict::Ok,
                design_error: None,
            }),
            ..ReportMeta::default()
        };
        let chart = curve_chart(&project, &meta, crate::units::Units::Metric);
        assert_eq!(chart.demand_exponent, 1.85);

        let demand = chart
            .series
            .iter()
            .find(|series| series.style == "demand")
            .expect("demand line");
        assert!((demand.points[0].1 - 0.7364).abs() < 1e-3);
        let design = chart.required.first().expect("design point");
        assert!((design.flow_l_min - qh).abs() < 0.1);
        assert!((design.pressure_bar - ph).abs() < 1e-9);

        let nominal = chart
            .operating
            .iter()
            .max_by(|a, b| a.flow_l_min.total_cmp(&b.flow_l_min))
            .expect("nominal operating point");
        assert!(
            (nominal.flow_l_min - qn).abs() < 1.0,
            "Q nominal {}",
            nominal.flow_l_min
        );
        assert!(
            (nominal.pressure_bar - pn).abs() < 1e-2,
            "P nominal {}",
            nominal.pressure_bar
        );

        // Round l/min labels at their Q^1.85 positions, ascending, up to the
        // axis end beyond Q nominal.
        let ticks = chart_flow_ticks(crate::units::Units::Metric, chart.x_max_l_min, 1.85);
        assert!(ticks.len() >= 4, "{ticks:?}");
        for pair in ticks.windows(2) {
            assert!(pair[1].0 > pair[0].0);
            let label = pair[1].1.parse::<f64>().expect("flow label");
            assert!((label % 100.0).abs() < 1e-9, "round label {label}");
        }
        assert!(chart.x_max_l_min >= qn);
    }
    #[test]
    fn report_html_has_the_cover_table_optional_and_diagram_pages() {
        let project = sample_project();
        let html = render_html(&project, &sample_meta());
        // C1: one page per planned page, each with project/drawing/page header.
        assert!(html.contains("class=\"report-page cover-page\""));
        assert!(html.contains("class=\"report-page table-page\""));
        assert!(html.contains("class=\"report-page optional-page\""));
        assert!(html.contains("class=\"report-page diagram-page\""));
        assert!(html.contains("Page 1 of 7"), "page header missing");
        assert!(html.contains("Drawing: demo_tree.dxf"));
        assert_eq!(
            html.matches("class=\"report-page").count(),
            7,
            "one section per planned page"
        );
        // C4: shipped flags select equivalent lengths, fittings and pipe list.
        assert!(html.contains("Equivalent-length table"));
        assert!(html.contains("Fittings list"));
        assert!(html.contains("Pipe lengths"));
        assert!(html.contains("Pipe list"));
    }

    #[test]
    fn cover_system_block_and_bg_come_from_the_stored_run() {
        // The `Anlagenart` radio block follows the
        // system type of the run snapshot (not the live dialog), and `BG`
        // prints the stored text verbatim.
        let mut project = sample_project();
        project.header.hazard_class = "BG 4.X".to_string();
        // The live dialog has since been switched to wet; the run was dry with
        // the quick opener (`Trockenschnellanlage`).
        project.legacy.insert(
            "ocs.plugin_settings".to_string(),
            serde_json::json!({ "system": "wet", "dry_accelerator": false }),
        );
        project.results.as_mut().expect("results").run = Some(spri_model::RunSnapshot {
            system_type: "dry".to_string(),
            dry_accelerator: Some(true),
            ..spri_model::RunSnapshot::default()
        });

        let html = render_html(&project, &sample_meta());
        assert!(
            html.contains(&format!("☒ {}", t("exp.cover.system_dry_quick"))),
            "run's dry + accelerator must tick Trockenschnellanlage"
        );
        assert!(
            html.contains(&format!("☐ {}", t("exp.cover.system_wet"))),
            "the live wet setting must not tick the cover"
        );
        assert!(
            html.contains(&format!("☐ {}", t("exp.cover.system_dry"))),
            "plain dry and dry-with-quick-opener are separate entries"
        );
        assert!(
            html.contains(">Hazard class<") && html.contains("BG 4.X"),
            "the cover must label the stored Brandgefahr as BG"
        );
    }

    #[test]
    fn optional_pages_disappear_when_their_flags_are_off() {
        let mut project = sample_project();
        project.legacy.insert(
            "ocs.report.pages".to_string(),
            serde_json::json!([true, true, false, false, false, true, false, false, false, false]),
        );
        let html = render_html(&project, &sample_meta());
        assert!(!html.contains("Equivalent-length table"));
        assert!(!html.contains("Fittings list"));
        assert!(!html.contains("Pipe list"));
        assert!(html.contains("class=\"report-page diagram-page\""));
    }

    #[test]
    fn cover_page_prints_the_four_header_blocks_in_import_order() {
        let mut project = sample_project();
        project.header.set_operator_lines([
            "Example Client GmbH".to_string(),
            "Client Street 2".to_string(),
            "11111 Client City".to_string(),
        ]);
        project.header.set_installer_lines([
            "Example Installer Ltd".to_string(),
            "Installer Street 1".to_string(),
            "22222 Installer City".to_string(),
        ]);
        project.header.set_building_lines([
            "Example Building".to_string(),
            "Level 2".to_string(),
            "Wing C".to_string(),
        ]);
        project.header.set_project_number_lines([
            "P-1".to_string(),
            "Lot 2".to_string(),
            "Section 3".to_string(),
        ]);
        project.header.project_management = "Project management line".to_string();
        let html = render_html(&project, &sample_meta());
        for text in [
            "Installing contractor",
            "Example Installer Ltd",
            "Installer Street 1",
            "22222 Installer City",
            "Owner / occupant",
            "Example Client GmbH",
            "Client Street 2",
            "11111 Client City",
            "Project number",
            "P-1",
            "Lot 2",
            "Section 3",
            "Building",
            "Example Building",
            "Level 2",
            "Wing C",
            "Project manager",
            "Project management line",
        ] {
            assert!(html.contains(text), "cover HTML misses {text:?}");
        }
        // Cover order: Errichter, Betreiber, Projekt-Nr., Gebäude.
        let position = |needle: &str| html.find(needle).expect("cover text");
        assert!(position("Example Installer Ltd") < position("Example Client GmbH"));
        assert!(position("Example Client GmbH") < position("Lot 2"));
        assert!(position("Lot 2") < position("Example Building"));
        assert!(html.contains("Calculated for"));
        assert!(html.contains("required pressure at the sprinkler"));
        assert!(html.contains("available pump pressure"));
        assert!(html.contains("☒") && html.contains("☐"));
    }

    #[test]
    fn cover_blocks_carry_every_header_line_for_pdf_and_xlsx() {
        // The PDF and XLSX writers print `CoverHead.addresses` verbatim, so the
        // block model itself is the PDF/XLSX text source.
        let mut project = sample_project();
        project.header.set_installer_lines([
            "Installer 1".to_string(),
            "Installer 2".to_string(),
            "Installer 3".to_string(),
        ]);
        project.header.set_operator_lines([
            "Operator 1".to_string(),
            "Operator 2".to_string(),
            "Operator 3".to_string(),
        ]);
        project.header.set_project_number_lines([
            "Number 1".to_string(),
            "Number 2".to_string(),
            "Number 3".to_string(),
        ]);
        project.header.set_building_lines([
            "Building 1".to_string(),
            "Building 2".to_string(),
            "Building 3".to_string(),
        ]);
        let blocks = cover_blocks(&project, &sample_meta());
        let Some(Block::CoverHead(head)) = blocks.first() else {
            panic!("first block is the cover head");
        };
        let headings: Vec<&str> = head.addresses.iter().map(|(h, _)| h.as_str()).collect();
        assert_eq!(
            headings,
            [
                "Installing contractor",
                "Owner / occupant",
                "Project number",
                "Building"
            ]
        );
        assert_eq!(head.addresses[2].1, ["Number 1", "Number 2", "Number 3"]);
        assert_eq!(
            head.addresses[3].1,
            ["Building 1", "Building 2", "Building 3"]
        );
    }

    #[test]
    fn diagram_page_labels_come_from_the_shared_supply_diagram() {
        let mut project = sample_project();
        let mut pump = Pump::new(spri_model::PumpId::new(), "P1");
        pump.label = "Demo pump".to_string();
        project.network.insert_pump(pump);
        project.design_areas[0].number = "7".to_string();
        project.header.report_floor = "1".to_string();
        let meta = ReportMeta {
            diagram: Some(SupplyDiagram {
                available: vec![(0.0, 5.0), (200.0, 4.0)],
                design: Some((100.0, 4.0)),
                operating: (110.0, 4.5),
                exponent: 1.85,
                verdict: SupplyVerdict::Ok,
                design_error: None,
            }),
            ..sample_meta()
        };
        let html = render_html(&project, &meta);
        let approval = crate::i18n::t("exp.diagram.approval");
        for label in [
            "Pump type",
            approval,
            "Floor",
            "Design area no.",
            "Q demand",
            "P demand",
            "Q operating",
            "P operating",
            "Q^1.85",
        ] {
            assert!(html.contains(label), "diagram label {label} missing");
        }
        assert!(html.contains("Demo pump"));
        assert!(html.contains("4.000"), "P demand");
        assert!(html.contains("110.0"), "Q operating");
        assert!(html.contains("4.500"), "P operating");
    }
    #[test]
    fn pipe_remark_is_printed_before_the_emitter_fallback() {
        let mut project = sample_project();
        let pipe_id = *project.network.pipes.keys().next().expect("pipe");
        {
            let pipe = project.network.pipes.get_mut(&pipe_id).expect("pipe");
            pipe.remark = "Druckleitung".to_string();
        }
        let html = render_html(&project, &sample_meta());
        assert!(html.contains("Druckleitung"), "HTML remarks column");
        let tables = crate::calc::export_formats::report_tables(&project);
        assert_eq!(
            tables.pipes.rows[0].last().map(String::as_str),
            Some("Druckleitung"),
            "PDF/results-window remarks column"
        );

        // Empty remark falls back to the emitter description (S1).
        project
            .network
            .pipes
            .get_mut(&pipe_id)
            .expect("pipe")
            .remark
            .clear();
        let tables = crate::calc::export_formats::report_tables(&project);
        let fallback = tables.pipes.rows[0].last().expect("remarks cell");
        assert!(!fallback.is_empty(), "emitter fallback missing");
    }

    /// Project with one supply node and one supply of `kind`.
    fn project_with_supply(kind: SupplyKind) -> Project {
        let mut project = Project::new();
        project.tables = spri_catalog::project_tables::native_default_tables();
        let node = NodeId::new();
        project.network.insert_node(Node::new(node, "E0"));
        let mut supply = Supply::new(SupplyId::new(), "E0", node);
        supply.kind = kind;
        project.network.insert_supply(supply);
        project
    }

    /// Run the three gates against a diagram with `design` and `exponent`.
    fn verdict_for(project: &Project, design: (f64, f64), exponent: f64) -> SupplyVerdict {
        let diagram = SupplyDiagram {
            available: Vec::new(),
            design: Some(design),
            operating: design,
            exponent,
            verdict: SupplyVerdict::Ok,
            design_error: None,
        };
        supply_verdict(project, &diagram)
    }

    #[test]
    fn gate_a_accepts_a_curve_within_three_percent_of_the_duty_point() {
        // Required a = 10 bar at Q_hydr; the curve gives 9.71 bar -> dev -2.9 %.
        let project = project_with_supply(SupplyKind::FixedPressure(Pressure::from_bar(9.71)));
        assert_eq!(
            verdict_for(&project, (100.0, 10.0), 1.85),
            SupplyVerdict::Ok
        );
    }

    #[test]
    fn gate_a_fails_at_minus_three_percent_and_is_asymmetric() {
        // dev = (9.70 - 10)/10·100 = -3.0 % -> fails (tol <= |dev|).
        let weak = project_with_supply(SupplyKind::FixedPressure(Pressure::from_bar(9.7)));
        assert_eq!(
            verdict_for(&weak, (100.0, 10.0), 1.85),
            SupplyVerdict::NoIntersection(NoIntersectionReason::Suitability)
        );

        // A curve stronger by 30 % never fails gate A (positive dev).
        let strong = project_with_supply(SupplyKind::FixedPressure(Pressure::from_bar(13.0)));
        assert_eq!(verdict_for(&strong, (100.0, 10.0), 1.85), SupplyVerdict::Ok);
    }

    #[test]
    fn gate_b_fails_when_the_curve_stays_above_the_demand_line() {
        // Curve 10 -> 9.9 bar over 0..100 l/min; demand at 100 l/min is 1 bar,
        // so D_last > a·(W_last/Q_hydr)^exp: no bracket.
        let project = project_with_supply(SupplyKind::Curve(vec![
            spri_model::SupplyPoint {
                flow: Flow::from_l_min(0.0),
                pressure: Pressure::from_bar(10.0),
            },
            spri_model::SupplyPoint {
                flow: Flow::from_l_min(100.0),
                pressure: Pressure::from_bar(9.9),
            },
        ]));
        assert_eq!(
            verdict_for(&project, (100.0, 1.0), 1.85),
            SupplyVerdict::NoIntersection(NoIntersectionReason::Bracketing)
        );
    }

    #[test]
    fn gate_c_converges_a_bracketed_curve() {
        // Curve 10 -> 0 bar over 0..200 l/min, demand 5 bar at 100 l/min:
        // f(0) = 10 > 0, f(200) = -18.1 < 0 -> bracketed root.
        let project = project_with_supply(SupplyKind::Curve(vec![
            spri_model::SupplyPoint {
                flow: Flow::from_l_min(0.0),
                pressure: Pressure::from_bar(10.0),
            },
            spri_model::SupplyPoint {
                flow: Flow::from_l_min(200.0),
                pressure: Pressure::from_bar(0.0),
            },
        ]));
        assert_eq!(verdict_for(&project, (100.0, 5.0), 1.85), SupplyVerdict::Ok);
    }

    #[test]
    fn no_intersection_chart_draws_no_demand_line_or_operating_point() {
        let project = project_with_supply(SupplyKind::FixedPressure(Pressure::from_bar(1.0)));
        let meta = ReportMeta {
            available_bar: None,
            required_bar: Some(5.0),
            supply_flow_l_min: Some(100.0),
            diagram: Some(SupplyDiagram {
                available: vec![(0.0, 1.0), (200.0, 1.0)],
                design: Some((100.0, 5.0)),
                operating: (100.0, 1.0),
                exponent: 1.85,
                verdict: SupplyVerdict::NoIntersection(NoIntersectionReason::Suitability),
                design_error: None,
            }),
            ..ReportMeta::default()
        };
        let chart = curve_chart(&project, &meta, crate::units::Units::Metric);
        assert!(
            !chart.series.iter().any(|series| series.style == "demand"),
            "no demand line on n.OK"
        );
        assert!(chart.operating.is_empty(), "no operating point on n.OK");
        assert_eq!(chart.required.len(), 1, "design point stays visible");
    }

    #[test]
    fn fittings_column_prints_inline_valves_with_their_legend_code() {
        use spri_model::{Valve, ValveId, ValveKind};
        let mut project = sample_project();
        let pipe = project.network.pipes.values().next().expect("pipe").clone();
        let mut valve = Valve::new(ValveId::new(), "V1", ValveKind::WetAlarm);
        valve.label = "Main alarm valve".to_string();
        valve.from = Some(pipe.from);
        valve.to = Some(pipe.to);
        project.network.insert_valve(valve);
        let mut gate = Valve::new(ValveId::new(), "V2", ValveKind::Gate);
        gate.from = Some(pipe.from);
        gate.to = Some(pipe.to);
        project.network.insert_valve(gate);

        let text = fittings_text(&project, &pipe);
        assert!(text.contains("1NAV (Main alarm valve)"), "{text}");
        assert!(text.contains("1S"), "{text}");
        let tables = crate::calc::export_formats::report_tables(&project);
        let installations = &tables.pipes.rows[0][9];
        assert!(installations.contains("1NAV"), "{installations}");
    }

    #[test]
    fn fittings_column_prints_the_automatic_share_once() {
        // `pipe.fittings` already holds manual + automatic;
        // the main text must be the manual part and `[auto: …]` the automatic
        // part, not both repeated.
        use spri_model::{FittingCount, FittingKind};
        let mut project = sample_project();
        let pipe_id = *project.network.pipes.keys().next().expect("pipe");
        let automatic = vec![
            FittingCount::new(FittingKind::TStueck, 1),
            FittingCount::new(FittingKind::Winkel, 2),
        ];
        {
            let pipe = project.network.pipes.get_mut(&pipe_id).expect("pipe");
            pipe.fittings = vec![
                FittingCount::new(FittingKind::TStueck, 2),
                FittingCount::new(FittingKind::Winkel, 4),
            ];
            pipe.derived_fittings = automatic;
        }
        let text = fittings_text(&project, &project.network.pipes[&pipe_id]);
        assert_eq!(text, "1T+ 2W [auto: 1T+ 2W]");
    }

    #[test]
    fn report_options_order_filter_and_flow_time_column() {
        let mut project = sample_project();
        let first = *project.network.pipes.keys().next().expect("pipe");
        let (from, to) = {
            let pipe = &project.network.pipes[&first];
            (pipe.from, pipe.to)
        };
        // A supply pipe numbered after the others and a 1 cm stub.
        let mut supply = Pipe::new(
            spri_model::PipeId::new(),
            "Z 9-9",
            from,
            to,
            spri_model::network::PipeRole::Zuleitung,
        );
        supply.length = spri_model::units::Length::from_m(5.0);
        project.network.insert_pipe(supply);
        let mut stub = Pipe::new(
            spri_model::PipeId::new(),
            "A 0-0",
            from,
            to,
            spri_model::network::PipeRole::Strangrohr,
        );
        stub.length = spri_model::units::Length::from_m(0.01);
        project.network.insert_pipe(stub);
        let pipe_rows = |project: &Project| {
            pressure_loss_table(project)
                .rows
                .into_iter()
                .filter(|row| row.class.as_deref() == Some("pipe-row"))
                .collect::<Vec<_>>()
        };
        let before = pipe_rows(&project);
        assert_ne!(before[0].cells[0].joined(), "Z 9-9");

        let mut options = ReportOptions::default();
        let mut display = options.display();
        display.set_supply_pipes_first(true);
        display.set_suppresses_short_pipes(true);
        display.set_min_pipe_length_m(0.05);
        display.set_shows_flow_times(false);
        options.set_display(display);
        options.store_in_project(&mut project);
        // The options survive the project record.
        assert_eq!(ReportOptions::from_project(&project).display(), display);
        let after = pipe_rows(&project);
        assert_eq!(after.len(), before.len() - 1, "the 1 cm stub is left out");
        assert!(
            after[0].cells[0].joined().contains("Z 9-9"),
            "supply pipe first"
        );
        assert!(
            after.iter().all(|row| row.cells[16].joined().is_empty()),
            "flow-time column blank"
        );
    }

    #[test]
    fn pipe_flow_column_keeps_a_reverse_flow_sign() {
        // The pipe flow cell passes the signed flow so the
        // "always positive" display rule decides, instead of always hiding a
        // reverse flow.
        let mut project = sample_project();
        let pipe_id = *project.network.pipes.keys().next().expect("pipe");
        project
            .results
            .as_mut()
            .expect("results")
            .pipe
            .get_mut(&pipe_id)
            .expect("pipe result")
            .flow = spri_model::Flow::from_l_min(-11.0);
        let table = pressure_loss_table(&project);
        let flow = &table.rows[0].cells[6];
        let text = flow.joined();
        assert!(text.contains('-'), "reverse flow prints negative: {text}");

        let mut options = ReportOptions::default();
        let mut display = options.display();
        display.set_prints_positively(true);
        options.set_display(display);
        options.store_in_project(&mut project);
        let table = pressure_loss_table(&project);
        let text = table.rows[0].cells[6].joined();
        assert!(
            !text.contains('-') && text.contains("11"),
            "always-positive drops the sign: {text}"
        );
    }

    #[test]
    fn sprinkler_rows_use_the_display_rules_and_either_pipe_end() {
        // The sprinkler flow is printed whichever end the
        // emitter sits on, and the sprinkler pressure/flow cells follow the
        // same `ReportDisplay` rules as the pipe rows.
        let mut project = sample_project();
        let pipe_id = *project.network.pipes.keys().next().expect("pipe");
        {
            let pipe = project.network.pipes.get_mut(&pipe_id).expect("pipe");
            std::mem::swap(&mut pipe.from, &mut pipe.to);
        }
        let table = pressure_loss_table(&project);
        let row = table
            .rows
            .iter()
            .find(|row| row.class.as_deref() == Some("pipe-row"))
            .expect("pipe row");
        assert_eq!(
            row.cells[5].joined(),
            "100.0",
            "q_sprinkler shown with the emitter at pipe.from"
        );

        // A zero pressure prints as a space on the sprinkler row, exactly as
        // on the pipe rows (default "0.0 as space").
        let emitter_id = *project.network.emitters.keys().next().expect("emitter");
        let emitter_node = project.network.emitters[&emitter_id].node;
        project
            .results
            .as_mut()
            .expect("results")
            .emitter
            .get_mut(&emitter_id)
            .expect("emitter result")
            .pressure = Pressure::zero();
        project
            .results
            .as_mut()
            .expect("results")
            .node
            .get_mut(&emitter_node)
            .expect("node result")
            .pressure = Pressure::zero();
        let table = pressure_loss_table(&project);
        let row = table
            .rows
            .iter()
            .find(|row| row.class.as_deref() == Some("sprinkler-row"))
            .expect("sprinkler row");
        assert_eq!(row.cells[3].joined(), "", "zero branch pressure is a space");
        assert_eq!(row.cells[14].joined(), "", "zero head pressure is a space");
    }
}
