//! Calculation results (Ergebnisse) — per node/pipe/emitter maps plus summary,
//! warnings and the settings fingerprint that produced them.

use crate::ids::{DesignAreaId, EmitterId, NodeId, PipeId};
use crate::units::{Flow, Length, Pressure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// `true` for records written before [`NodeResult::connected`] existed: an old
/// result has no floating-island information, so every node was calculated.
fn default_connected() -> bool {
    true
}

/// Result of one node: pressure state at the node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeResult {
    /// Static pressure at the node (Pa).
    ///
    /// Only meaningful when [`Self::connected`] is `true`; a floating node has
    /// no physical pressure.
    pub pressure: Pressure,
    /// Velocity pressure at the node (Pa), when the project enables it
    /// (NFPA "normal pressure" method).
    pub velocity_pressure: Option<Pressure>,
    /// Total head above the datum (m), optional (pressure head + elevation).
    pub head_m: Option<Length>,
    /// Whether the node belongs to the part of the network the calculation
    /// could solve: a component with a path to a supply or an active emitter.
    ///
    /// `false` marks a **floating island**: it has no
    /// defined pressure, so [`Self::pressure`] must be shown blank and the
    /// node excluded from `min_node_pressure`/`max_node_pressure`. Old
    /// records default to `true` (they carried no island information).
    #[serde(default = "default_connected")]
    pub connected: bool,
}

/// Result of one pipe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipeResult {
    /// Volume flow through the pipe (m³/s).
    pub flow: Flow,
    /// Flow velocity (m/s).
    pub velocity_m_s: f64,
    /// Friction loss along the pipe (Pa).
    pub friction_loss: Pressure,
    /// Static (elevation) loss along the pipe (Pa).
    pub static_loss: Pressure,
    /// Total loss along the pipe (Pa) — friction + static + local losses.
    pub total_loss: Pressure,
}

/// Result of one emitter (discharge at the sprinkler/nozzle/hydrant).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmitterResult {
    /// Discharged volume flow (m³/s).
    pub flow: Flow,
    /// Pressure available at the emitter (Pa).
    pub pressure: Pressure,
    /// Whether the emitter has a structural path to a supply (a fixed-head
    /// node, tank or curve reservoir).
    ///
    /// `false` marks an emitter on a **floating island** or on an emitter-only
    /// component with no supply: it
    /// has no defined pressure, so [`Self::flow`] and [`Self::pressure`] are
    /// zero and the inverse modes (required supply, worst sprinkler) must not
    /// rank it. A closed check valve on a structurally connected branch stays
    /// `true`, because it may open at a higher feed. Old records default to
    /// `true` (they carried no island information).
    #[serde(default = "default_connected")]
    pub connected: bool,
}

/// Project-level summary of a solved run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Summary {
    /// Total demand (sum of emitter flows) in m³/s.
    pub total_demand: Flow,
    /// Total supply entering the network in m³/s.
    pub total_supply: Flow,
    /// Lowest node pressure in the network (Pa).
    pub min_node_pressure: Pressure,
    /// Highest node pressure in the network (Pa).
    pub max_node_pressure: Pressure,
    /// Number of solver iterations used, when reported.
    pub iterations: Option<u32>,
    /// Whether the solver converged within tolerance.
    pub converged: bool,
}

/// A non-fatal warning produced during calculation (Warnung).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Warning {
    /// Machine-readable warning code (spec/calc source, e.g. `velocity-high`).
    pub code: String,
    /// Human-readable message (German + English context where applicable).
    pub message: String,
}

/// Water delivery time of a dry/pre-action system as calculated with the run
/// (`spri_calc::delivery`, rigid water columns and venting air).
///
/// Times count from the opening of the heads. The end point is **first
/// water** at each open head; no safety factor is applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct DeliveryRecord {
    /// Why the simulation could not run (English text); every other field
    /// is then empty or zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Pipe volume downstream of the dry valve, m³.
    pub dry_volume_m3: f64,
    /// Dry valve model the run used (plugin setting slug).
    #[serde(default)]
    pub valve: String,
    /// Supervisory air/nitrogen pressure at the start, bar gauge.
    pub air_gauge_bar: f64,
    /// The static pressure lies above the valve table's last row.
    #[serde(default)]
    pub air_beyond_table: bool,
    /// Whether [`DeliveryRecord::air_gauge_bar`] is the valve's minimum
    /// (from its table) rather than a value entered by the user.
    pub air_from_valve: bool,
    /// Static water pressure at the valve used for the trip point, bar gauge.
    pub static_at_valve_bar: f64,
    /// Valve differential trip ratio (water : air) used.
    pub trip_ratio: f64,
    /// Air pressure at which the valve trips, bar gauge.
    pub trip_gauge_bar: f64,
    /// Valve trip time, s (`None` = did not trip within the time limit).
    pub trip_s: Option<f64>,
    /// Whether the accelerator tripped the valve (before the differential).
    pub tripped_by_accelerator: bool,
    /// First water per open head, most remote first.
    pub heads: Vec<DeliveryHead>,
    /// The designer selected the open heads (otherwise the remote-branch-line
    /// rule chose them).
    #[serde(default)]
    pub heads_selected: bool,
    /// Water delivery time (latest first water of the open heads), s.
    pub delivery_s: Option<f64>,
    /// Transit time `delivery − trip`, s.
    pub transit_s: Option<f64>,
    /// Simulated time limit, s (reported when the water did not arrive).
    pub time_limit_s: f64,
}

/// One initially open head of a [`DeliveryRecord`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeliveryHead {
    /// The emitter.
    pub emitter: EmitterId,
    /// K-factor used, l/min/bar^0.5.
    pub k_l_min_bar: f64,
    /// First water, s (`None` = not reached).
    pub first_water_s: Option<f64>,
}

/// What one calculation run used, stored with its [`Results`] so every output
/// describes the run instead of the settings that happen to be live now.
///
/// Enums of the plugin (`CalculationMode`, `SystemType`, `Standard`) are kept
/// as their stable serde slugs: `spri-model` must not depend on `spri-ocs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct RunSnapshot {
    /// Plugin calculation mode slug (`prescribed`, `worst-sprinkler`).
    #[serde(default)]
    pub calculation_mode: String,
    /// System type slug (`wet`, `dry`, `pre-action`, `deluge`, …).
    #[serde(default)]
    pub system_type: String,
    /// Valve column the solver priced (`None` on records written before the
    /// snapshot existed).
    #[serde(default)]
    pub valve_kind: Option<crate::network::ValveKind>,
    /// Dry/pre-action quick-opener/accelerator flag the run used
    /// (`Trockenschnellanlage` vs `Trockenanlage`); `None` on records written
    /// before the snapshot existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry_accelerator: Option<bool>,
    /// Legacy: supervisory air pressure of the old trip-time estimate,
    /// bar(a). No longer written; the delivery time stores its own
    /// inputs in [`Results::delivery`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry_air_pressure_bar: Option<f64>,
    /// Standard slug (`vds`, `nfpa`, `fm`).
    #[serde(default)]
    pub standard: String,
    /// Design area the run solved, by stable id.
    #[serde(default)]
    pub active_area_id: Option<DesignAreaId>,
    /// Presentation number of that area (for old records without an id).
    #[serde(default)]
    pub active_area_number: String,
    /// Index of that area in [`crate::project::Project::design_areas`].
    #[serde(default)]
    pub active_area_index: Option<usize>,
    /// The project header exactly as the run read it: hazard class, design
    /// density/area, duration, hose allowance, fluid, friction law, C value …
    /// Every output of the stored results reads its calculation inputs from
    /// here, so a dialog edit after the run cannot change them.
    /// `None` on records written before the snapshot carried it; those fall
    /// back to the live header once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<crate::project::ProjectHeader>,
    /// Hash of the project-owned table data the run used
    /// (`ProjectTables::content_hash`). `None` on records written before the
    /// project carried table snapshots. A different current hash means the
    /// results are stale, not wrong: they still describe the old tables.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tables_hash: Option<String>,
}

/// One pipe's `(fittings, derived_fittings)` in a solved network ([`Results::solved_fittings`]).
pub type SolvedFittings = (
    Vec<crate::network::FittingCount>,
    Vec<crate::network::FittingCount>,
);

/// All results of one calculation run, tagged with the model settings that
/// produced it (reproducibility).
///
/// Maps are `BTreeMap` so serialized output has deterministic order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Results {
    /// Per-node results keyed by node id.
    pub node: BTreeMap<NodeId, NodeResult>,
    /// Per-pipe results keyed by pipe id.
    pub pipe: BTreeMap<PipeId, PipeResult>,
    /// Per-emitter results keyed by emitter id.
    pub emitter: BTreeMap<EmitterId, EmitterResult>,
    /// Project-level summary.
    pub summary: Summary,
    /// Warnings collected during the run (code + message).
    pub warnings: Vec<Warning>,
    /// Settings and design area the run used. `None` on
    /// records written before the snapshot existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunSnapshot>,
    /// Water delivery time of a dry/pre-action run (transient simulation);
    /// `None` for other systems and for records written before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<DeliveryRecord>,
    /// Fingerprint of the model settings (compat profile, friction law,
    /// tolerances, catalog versions …) that produced these results, so a
    /// result can be reproduced years later.
    pub settings_fingerprint: String,
    /// The fittings of the network these results were solved with, per model pipe as
    /// `(Pipe::fittings, Pipe::derived_fittings)` (all counts, automatic share), when the solver re-placed the flow-oriented tees
    /// (the flow-direction convention). In memory only: the caller copies them onto its model
    /// ([`Results::take_solved_fittings`]) so the stored fittings are the ones the stored
    /// pressures and losses belong to.
    #[serde(skip)]
    pub solved_fittings: Option<BTreeMap<PipeId, SolvedFittings>>,
}

impl Results {
    /// Removes and returns [`Results::solved_fittings`] (before the results are stored).
    pub fn take_solved_fittings(&mut self) -> Option<BTreeMap<PipeId, SolvedFittings>> {
        self.solved_fittings.take()
    }

    /// New empty result set with the given settings fingerprint.
    pub fn new(settings_fingerprint: impl Into<String>) -> Self {
        Self {
            settings_fingerprint: settings_fingerprint.into(),
            ..Self::default()
        }
    }
}
