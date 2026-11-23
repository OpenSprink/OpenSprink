//! Automatic fittings derived from the drawn geometry (Formstücke aus der
//! Geometrie).
//!
//! Fittings are not separate drawing objects: they are derived from the
//! hydraulic network. Every degree-2 node gets an elbow, degree-3 a tee and
//! degree-4 a cross. A user fitting at the node wins, and the default database
//! mode skips a node that carries a sprinkler **and** a branch pipe.
//!
//! This module is the pure, CAD-free equivalent. It reads only
//! [`spri_model::Network`] positions/DNs/roles/symbols and returns which pipe
//! carries which fitting. The plugin calls [`apply_to_network`] once from the
//! gather step; manual dialog counts stay in the pipe and are merged with the
//! derived counts (a pipe can switch the automatic part off).
//!
//! # Rules and sources
//!
//! The bullets below describe the standard-based [`FittingConvention::Standard`];
//! the default convention follows the compact calculation rule instead (only
//! 90° turns, joint-size `W`/`B`, flow-oriented tees — see the
//! [`FittingConvention`] docs).
//!
//! * **Elbow (Bogen/Winkel).** Degree-2 node whose two pipe directions are not
//!   straight. Collinear pseudo-nodes are merged before this crate sees them,
//!   so a straight node means "coupling, not priced". We use a
//!   [`STRAIGHT_TOLERANCE_DEG`] = 5° threshold for the drawn geometry.
//! * **45°/90° mapping.** The AEQUIVAL table has no 45° column: only `T_`
//!   (tee), `B_` (90° welded bend) and `W_` (90° screwed elbow). A deflection
//!   in `[5°, 67.5°)` is therefore a **45° bend** and `[67.5°, 180°]` a
//!   **90° elbow**; VdS CEA 4001 F-04 counts direction changes from 45°, while
//!   the 5° straight tolerance covers drawing inaccuracies below that.
//! * **Tee/cross.** The collinear pair is the run; the remaining pipe(s) are
//!   the branch(es). The equivalent length is the `T_` column "flow through
//!   branch", and the fitting is attached to the branch (the smaller-DN
//!   branch for a reducing tee). A cross therefore gets one `T_` length on
//!   each branch-direction pipe (the flow turns into either side), which is
//!   also NFPA 13 §27.2.4.8.1(3) "tee/cross loss is calculated where the flow
//!   direction changes" and (5) "no loss for straight-through flow".
//! * **Which end carries it.** For an elbow with equal DN the **downstream**
//!   pipe (away from the supply, per breadth-first distance) carries it, in
//!   line with the "pipe in flow direction through the branch" rule. With a
//!   DN change the **smaller** pipe is used, as VdS F-04.3 requires the
//!   smaller diameter for both equivalent length and loss.
//! * **Sprinkler tee (Sprinkler-T-Stück).** A sprinkler placed mid-branch
//!   splits the branch pipe into two collinear halves; the head itself is the
//!   tee's branch. The tee is priced when the project setting says so.
//!   Following [`FittingOptions::price_sprinkler_fitting`] (project setting
//!   `Preis am Sprinkler`, default [`SprinklerTee::Never`]) a head directly in
//!   a straight branch line gets no fitting: NFPA 13 28.2.4.8.1(5)/(11) and
//!   VdS G.1.4 only price direction changes ≥ 45°. With `Always` the tee is
//!   priced, except for a branch stub shorter than
//!   [`ZERO_LENGTH_BRANCH_M`]; `AlsoZeroLength` prices that case too. A
//!   sprinkler at an arm-over/drop pipe (real direction change) or at a
//!   degree-3 node is always priced.
//! * **Not counted.** Degree-1 nodes, ideal connectors (not modelled as
//!   pipes) and straight couplings.
//! * **Reducers.** No reducer kind/column exists in `FittingKind`/AEQUIVAL,
//!   so a straight DN change is reported in
//!   [`FittingSummary::reducers_not_priced`] but adds no fitting. A reducing
//!   elbow/tee is priced at the smaller/branch DN as above.
//!
//! Difference from NFPA 13 §27.2.4.8.1(4): at a cross-main/feed-main junction
//! NFPA puts the loss on the cross main, while the compact convention puts it
//! on the pipe in the branch flow direction. This module follows the compact
//! convention; the difference is noted here.
//!
//! Units: positions are metres, nominal diameters millimetres, angles degrees.
#![forbid(unsafe_code)]

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use spri_model::{EmitterKind, FittingCount, FittingKind, Network, NodeId, PipeId};

/// Direction change up to this angle is a straight pipe (coupling, not priced).
pub const STRAIGHT_TOLERANCE_DEG: f64 = 5.0;

/// Upper bound of the "45° bend" class; above it the bend is a 90° elbow.
/// 67.5° is the midpoint between 45° and 90°.
pub const BEND_45_MAX_DEG: f64 = 67.5;

/// A collinear run pair at a tee/cross may deviate this much (the
/// parallel/perpendicular tolerance is 10°).
pub const RUN_COLLINEAR_TOLERANCE_DEG: f64 = 10.0;

/// Geometric classification of one derived fitting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FittingClass {
    /// A bend of 5°–67.5°, priced as a 45° bend (`Bogen`).
    Elbow45,
    /// A bend above 67.5°, priced as a 90° elbow (`Bogen`).
    Elbow90,
    /// Degree-3 junction: one branch pipe carries the tee length.
    Tee,
    /// Degree-4 junction: both branch-direction pipes carry the tee length.
    Cross,
    /// Straight degree-2 junction with a DN change (Reduzierstück).
    Reducer,
}

impl FittingClass {
    /// The AEQUIVAL/variant fitting kind this class is priced as.
    ///
    /// A 45° bend is its **own** kind: NFPA 13 Table 28.2.3.1.1 has a separate
    /// 45° column and the VdS table a separate 45° threaded bend, so pricing
    /// it as a 90° elbow would overstate the loss.
    pub fn kind(self) -> FittingKind {
        match self {
            FittingClass::Elbow45 => FittingKind::Bogen45,
            FittingClass::Elbow90 => FittingKind::Bogen,
            FittingClass::Tee | FittingClass::Cross => FittingKind::TStueck,
            FittingClass::Reducer => FittingKind::Reducer,
        }
    }

    /// English label for messages/reports (German term in parentheses).
    pub fn label(self) -> &'static str {
        match self {
            FittingClass::Elbow45 => "45° bend (Bogen 45°)",
            FittingClass::Elbow90 => "90° elbow (Bogen 90°)",
            FittingClass::Tee => "tee",
            FittingClass::Cross => "cross",
            FittingClass::Reducer => "reducer",
        }
    }
}

/// One fitting found at a node, with the pipe(s) that carry its equivalent
/// length.
#[derive(Debug, Clone, PartialEq)]
pub struct DerivedFitting {
    /// Node where the fitting sits.
    pub node: NodeId,
    /// Geometric class.
    pub class: FittingClass,
    /// Bend deflection in degrees; `0.0` for tees/crosses.
    pub angle_deg: f64,
    /// Pipes that carry the fitting (one for elbow/tee, up to two for a cross;
    /// empty if every candidate pipe has automatic fittings switched off).
    pub pipes: Vec<PipeId>,
}

/// Sprinkler-tee setting (`TStueckSprinkDB` / `TStueckSprinkHyd`).
///
/// The persisted setting is an integer: `0` = never, `1` = always, `2` = also
/// when the sprinkler branch is (near) zero length. Earlier plugin settings
/// stored a boolean and are migrated on load (`false` → `Never`, `true` →
/// `Always`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SprinklerTee {
    /// No tee at a head sitting directly in a branch line (`0`, default).
    #[default]
    Never,
    /// Price the tee, but not when the sprinkler branch is a zero-length stub
    /// (`1`).
    Always,
    /// Price the tee even for a zero-length branch (`2`).
    AlsoZeroLength,
}

impl SprinklerTee {
    /// All settings, in dialog order.
    pub const ALL: [SprinklerTee; 3] = [
        SprinklerTee::Never,
        SprinklerTee::Always,
        SprinklerTee::AlsoZeroLength,
    ];

    /// Position in [`SprinklerTee::ALL`].
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|setting| *setting == self)
            .unwrap_or_default()
    }

    /// Setting from a dialog choice index; unknown indices fall back to never.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }

    /// Whether a sprinkler tee is priced at all.
    pub fn prices(self) -> bool {
        !matches!(self, SprinklerTee::Never)
    }

    /// Whether a zero-length branch still gets a tee.
    pub fn prices_zero_length(self) -> bool {
        matches!(self, SprinklerTee::AlsoZeroLength)
    }
}

impl<'de> serde::Deserialize<'de> for SprinklerTee {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Raw {
            /// Earlier plugin settings stored the setting as a boolean.
            Bool(bool),
            Name(String),
        }
        match Raw::deserialize(deserializer)? {
            Raw::Bool(true) => Ok(SprinklerTee::Always),
            Raw::Bool(false) => Ok(SprinklerTee::Never),
            Raw::Name(name) => match name.as_str() {
                "never" => Ok(SprinklerTee::Never),
                "always" => Ok(SprinklerTee::Always),
                "also-zero-length" => Ok(SprinklerTee::AlsoZeroLength),
                other => Err(serde::de::Error::unknown_variant(
                    other,
                    &["never", "always", "also-zero-length"],
                )),
            },
        }
    }
}

/// Fitting-derivation convention.
///
/// * The default convention follows the compact calculation rule:
///   - only 90° turns (`|angle − 90°| < 10°`) get an elbow; a 45° offset or a
///     straight reducer is not priced;
///   - `Winkel` vs `Bogen` is the **joint size**: the screwed elbow is used
///     when `max(DN₁, DN₂) ≤ 50`, the welded bend above (e.g. `W` at DN
///     25/32/50 and `B` from DN 65);
///   - the elbow sits on the first node entry unless the other pipe has the
///     smaller DN;
///   - tees sit on every pipe whose upstream end is at the node and that has
///     a perpendicular pipe whose downstream end is there (a loop tee node
///     can carry two).
///
/// * [`FittingConvention::Standard`] is the older standard-based counting
///   (tee on the branch pipe only, elbow on the downstream/smaller pipe). It
///   stays selectable for NFPA/FM projects that prefer that counting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FittingConvention {
    /// The default flow-direction convention (VdS default).
    #[default]
    FlowDirection,
    /// Standard-based branch counting (NFPA/FM alternative).
    Standard,
}

impl FittingConvention {
    /// All conventions, in dialog order.
    pub const ALL: [FittingConvention; 2] = [
        FittingConvention::FlowDirection,
        FittingConvention::Standard,
    ];

    /// Convention for a project standard label: VdS/EN and imported drawings
    /// use the flow-turn convention; NFPA/FM keep the standard branch
    /// counting. One source for the gather step and the solver's tee-iteration
    /// (`derive_fittings_with_flow_directions`).
    pub fn for_standard(standard: &str) -> Self {
        let standard = standard.to_ascii_lowercase();
        if standard.contains("nfpa") || standard.contains("fm ") || standard.starts_with("fm") {
            FittingConvention::Standard
        } else {
            FittingConvention::FlowDirection
        }
    }

    /// Position in [`FittingConvention::ALL`].
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|convention| *convention == self)
            .unwrap_or_default()
    }

    /// Convention from a dialog choice index; unknown falls back to the
    /// default.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

impl<'de> serde::Deserialize<'de> for FittingConvention {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Bool(bool),
            Name(String),
        }
        match Raw::deserialize(deserializer)? {
            Raw::Bool(false) => Ok(FittingConvention::Standard),
            Raw::Bool(true) => Ok(FittingConvention::FlowDirection),
            Raw::Name(name) => match name.as_str() {
                "flow-direction" => Ok(FittingConvention::FlowDirection),
                "standard" => Ok(FittingConvention::Standard),
                other => Err(serde::de::Error::unknown_variant(
                    other,
                    &["flow-direction", "standard"],
                )),
            },
        }
    }
}

/// Project settings that change how fittings are derived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FittingOptions {
    /// Which fitting-derivation rule to use (see [`FittingConvention`]).
    pub convention: FittingConvention,
    /// Price the tee/elbow at a sprinkler that sits **directly in a branch
    /// line** (`Preis am Sprinkler`). Only used by
    /// [`FittingConvention::Standard`]; the default convention has no tee at
    /// a straight sprinkler end (`TStueckSprinkDB = 0`).
    pub price_sprinkler_fitting: SprinklerTee,
}

/// A sprinkler branch shorter than this is a "zero-length" branch
/// (`len < 0.0001`).
pub const ZERO_LENGTH_BRANCH_M: f64 = 1e-4;

/// All fittings derived from one network.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DerivedFittings {
    /// One record per fitting node, in node-id order.
    pub fittings: Vec<DerivedFitting>,
    /// Per-pipe automatic counts (merged into [`spri_model::Pipe::fittings`]).
    pub per_pipe: BTreeMap<PipeId, Vec<FittingCount>>,
    /// Counts for the `SPRI_CHECK` summary.
    pub summary: FittingSummary,
}

/// Summary of the automatic fittings found (used by `SPRI_CHECK`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FittingSummary {
    /// Number of 90° elbows found.
    pub elbows_90: usize,
    /// Number of 45° bends found.
    pub elbows_45: usize,
    /// Number of degree-3 tees found.
    pub tees: usize,
    /// Number of degree-4 crosses found.
    pub crosses: usize,
    /// Straight degree-2 nodes with a DN change; no reducer column exists.
    pub reducers_not_priced: usize,
    /// Nodes skipped because a sprinkler/nozzle is attached.
    pub skipped_at_emitters: usize,
}

/// One pipe end seen from a node: direction points away from the node.
#[derive(Debug, Clone, Copy)]
struct Incident {
    pipe: PipeId,
    to: NodeId,
    direction: [f64; 3],
}

/// Derive the automatic fittings of `network` (pure, deterministic).
///
/// Pipes with [`spri_model::Pipe::automatic_fittings`] `false` are not
/// assigned any derived fitting; their manual counts are untouched.
pub fn derive_fittings(network: &Network) -> DerivedFittings {
    derive_fittings_with_options(network, FittingOptions::default())
}

/// [`derive_fittings`] with explicit project [`FittingOptions`].
pub fn derive_fittings_with_options(network: &Network, options: FittingOptions) -> DerivedFittings {
    derive_fittings_with_directions(network, options, None)
}

/// [`derive_fittings`] with explicit project [`FittingOptions`] and the pipe
/// flow directions of **our** hydraulic solution.
///
/// `flows` holds the signed solved flow per pipe (positive = `from → to`,
/// l/min or any consistent unit; only the sign and the zero test are used).
/// A pipe absent from the map — or with a zero flow — falls back to the supply
/// distance. The tee orientation is the only fitting rule that reads a flow
/// direction, so the direction map only changes which pipe carries a tee.
pub fn derive_fittings_with_flow_directions(
    network: &Network,
    options: FittingOptions,
    flows: &BTreeMap<PipeId, f64>,
) -> DerivedFittings {
    derive_fittings_with_directions(network, options, Some(flows))
}

fn derive_fittings_with_directions(
    network: &Network,
    options: FittingOptions,
    flows: Option<&BTreeMap<PipeId, f64>>,
) -> DerivedFittings {
    let positions: BTreeMap<NodeId, [f64; 3]> = network
        .nodes
        .iter()
        .filter_map(|(id, node)| node.position.map(|position| (*id, position)))
        .collect();
    let mut incidents: BTreeMap<NodeId, Vec<Incident>> = BTreeMap::new();
    for (pipe_id, pipe) in &network.pipes {
        let (Some(from), Some(to)) = (positions.get(&pipe.from), positions.get(&pipe.to)) else {
            continue;
        };
        if let Some(direction) = unit_vector(*to, *from) {
            incidents.entry(pipe.from).or_default().push(Incident {
                pipe: *pipe_id,
                to: pipe.to,
                direction,
            });
        }
        if let Some(direction) = unit_vector(*from, *to) {
            incidents.entry(pipe.to).or_default().push(Incident {
                pipe: *pipe_id,
                to: pipe.from,
                direction,
            });
        }
    }
    for entries in incidents.values_mut() {
        // The fitting rule prices a node entry in calculation order, which the
        // drawing does not store. The import uses the one order it has — the
        // DWG handle order (`Pipe::source_order`) — as the tie-break.
        // Synthesized pipes (`source_order = 0`) fall back to their number so
        // the result stays deterministic.
        entries.sort_by_key(|incident| {
            let pipe = network.pipes.get(&incident.pipe);
            (
                pipe.map_or(0, |pipe| pipe.source_order),
                pipe.map(|pipe| pipe.number.clone()).unwrap_or_default(),
                pipe.map(|pipe| pipe.sub_number.clone()).unwrap_or_default(),
                incident.pipe,
            )
        });
    }

    let levels = supply_levels(network);
    let sprinkler_nodes: BTreeSet<NodeId> = network
        .emitters
        .values()
        .filter(|emitter| matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle))
        .map(|emitter| emitter.node)
        .collect();

    if options.convention == FittingConvention::FlowDirection {
        let mut derived =
            derive_flow_direction(network, &incidents, &levels, &sprinkler_nodes, flows);
        for counts in derived.per_pipe.values_mut() {
            counts.sort_by_key(|count| count.kind);
        }
        return derived;
    }

    let mut derived = DerivedFittings::default();
    for node in network.nodes.keys() {
        let Some(entries) = incidents.get(node) else {
            continue;
        };
        if entries.len() < 2 {
            continue;
        }
        if sprinkler_nodes.contains(node) {
            if !options.price_sprinkler_fitting.prices() {
                // A head sitting directly in a straight branch line gets no
                // fitting (NFPA 13 28.2.4.8.1(5)/(11), VdS G.1.4). A real
                // direction change (arm-over/drop pipe) is still an elbow and
                // a degree-3 node is still a tee.
                if entries.len() == 2 {
                    let deflection = deflection_deg(entries[0].direction, entries[1].direction);
                    if deflection <= STRAIGHT_TOLERANCE_DEG {
                        continue;
                    }
                    derive_elbow(network, *node, entries, &levels, &mut derived);
                    continue;
                }
                if entries.len() == 3 {
                    derive_tee(network, *node, entries, &mut derived);
                    continue;
                }
                derived.summary.skipped_at_emitters += 1;
                continue;
            }
            // The sprinkler is the branch of its tee (mid-branch head or a
            // drawn branch). Degree 2: price the tee on the head-side half.
            if entries.len() == 2 {
                if options.price_sprinkler_fitting == SprinklerTee::Always
                    && has_zero_length_branch(network, entries)
                {
                    // `createTeeLst` returns without a fitting for a branch
                    // shorter than 1e-4 m unless the setting is 2.
                    derived.summary.skipped_at_emitters += 1;
                    continue;
                }
                let pipe = sprinkler_tee_pipe(network, entries, &levels);
                if assign(network, &mut derived, pipe, FittingKind::TStueck) {
                    derived.summary.tees += 1;
                    derived.fittings.push(DerivedFitting {
                        node: *node,
                        class: FittingClass::Tee,
                        angle_deg: 0.0,
                        pipes: vec![pipe],
                    });
                }
                continue;
            }
            if entries.len() == 3 {
                derive_tee(network, *node, entries, &mut derived);
                continue;
            }
            derived.summary.skipped_at_emitters += 1;
            continue;
        }
        match entries.len() {
            2 => derive_elbow(network, *node, entries, &levels, &mut derived),
            3 => derive_tee(network, *node, entries, &mut derived),
            4 => derive_cross(network, *node, entries, &mut derived),
            // A warning is emitted for >4-way nodes; no automatic fitting is
            // derived.
            _ => {}
        }
    }
    for counts in derived.per_pipe.values_mut() {
        counts.sort_by_key(|count| count.kind);
    }
    derived
}

/// Count the automatic fittings that are actually applied to enabled pipes.
/// This is what `SPRI_CHECK` prints.
pub fn applied_summary(network: &Network) -> FittingSummary {
    applied_summary_with_options(network, FittingOptions::default())
}

/// [`applied_summary`] with the project's [`FittingOptions`]: the counts the
/// calculation used, not the default convention.
pub fn applied_summary_with_options(network: &Network, options: FittingOptions) -> FittingSummary {
    let derived = derive_fittings_with_options(network, options);
    FittingSummary {
        elbows_90: derived
            .fittings
            .iter()
            .filter(|f| f.class == FittingClass::Elbow90 && !f.pipes.is_empty())
            .count(),
        elbows_45: derived
            .fittings
            .iter()
            .filter(|f| f.class == FittingClass::Elbow45 && !f.pipes.is_empty())
            .count(),
        tees: derived
            .fittings
            .iter()
            .filter(|f| f.class == FittingClass::Tee && !f.pipes.is_empty())
            .count(),
        crosses: derived
            .fittings
            .iter()
            .filter(|f| f.class == FittingClass::Cross && !f.pipes.is_empty())
            .count(),
        ..derived.summary
    }
}

/// Merge the derived counts into each pipe's [`spri_model::Pipe::fittings`].
///
/// The previous automatic share ([`spri_model::Pipe::derived_fittings`]) is
/// removed first, so the call is idempotent; the new share is stored in
/// `derived_fittings` for the read-only Properties/report rows. Manual counts
/// from the pipe dialog are kept and can be combined with the automatic ones.
pub fn apply_to_network(network: &mut Network) -> FittingSummary {
    apply_to_network_with_options(network, FittingOptions::default())
}

/// [`apply_to_network`] with explicit project [`FittingOptions`].
pub fn apply_to_network_with_options(
    network: &mut Network,
    options: FittingOptions,
) -> FittingSummary {
    apply_to_network_with_directions(network, options, None)
}

/// [`apply_to_network`] with the solved flow directions: see
/// [`derive_fittings_with_flow_directions`].
pub fn apply_to_network_with_flow_directions(
    network: &mut Network,
    options: FittingOptions,
    flows: &BTreeMap<PipeId, f64>,
) -> FittingSummary {
    apply_to_network_with_directions(network, options, Some(flows))
}

fn apply_to_network_with_directions(
    network: &mut Network,
    options: FittingOptions,
    flows: Option<&BTreeMap<PipeId, f64>>,
) -> FittingSummary {
    let derived = derive_fittings_with_directions(network, options, flows);
    for (pipe_id, pipe) in network.pipes.iter_mut() {
        let manual = subtract_counts(&pipe.fittings, &pipe.derived_fittings);
        if pipe.automatic_fittings {
            let automatic = derived.per_pipe.get(pipe_id).cloned().unwrap_or_default();
            pipe.fittings = merge_counts(&manual, &automatic);
            pipe.derived_fittings = automatic;
        } else {
            pipe.fittings = manual;
            pipe.derived_fittings.clear();
        }
    }
    // The counts of this derivation, not a re-derivation with the default
    // convention.
    derived.summary
}

// ---------------------------------------------------------------------------
// Degree-2 / degree-3 / degree-4 rules
// ---------------------------------------------------------------------------

/// The default flow-direction fitting convention.
///
/// * Only **degree-2** right-angle turns get an elbow. A turn whose direction
///   change is not within 10° of 90° (`|angle − π/2| < 0.1745`) is rejected,
///   so a 45° offset or a straight reducer is not priced. There is no fitting
///   at a degree-1 node.
/// * `Winkel` vs `Bogen` is a **joint-size** decision, not branch vs main:
///   the rule takes `max(DN₁, DN₂)` and chooses the screwed `Winkel`
///   when it is **≤ DN 50**, the welded `Bogen` above. This is why a reducing
///   bend (DN 65 → DN 32) prints `B` at the small diameter.
/// * Owner: the node's first incident pipe (`common[0]`), unless the second
///   has the smaller DN, in which case the smaller pipe carries the fitting.
///
/// Tees are priced on the perpendicular branch of a degree-2/degree-3 run.
/// Nodes that carry a sprinkler are skipped: with the default setting
/// `TStueckSprinkDB = 0`, a drawing has no calculation node inside a branch
/// line at a head.
fn derive_flow_direction(
    network: &Network,
    incidents: &BTreeMap<NodeId, Vec<Incident>>,
    levels: &BTreeMap<NodeId, usize>,
    sprinkler_nodes: &BTreeSet<NodeId>,
    flows: Option<&BTreeMap<PipeId, f64>>,
) -> DerivedFittings {
    let mut derived = DerivedFittings::default();
    for (&node, entries) in incidents {
        if entries.is_empty() || sprinkler_nodes.contains(&node) {
            if sprinkler_nodes.contains(&node) {
                derived.summary.skipped_at_emitters += 1;
            }
            continue;
        }
        match entries.len() {
            2 => {
                let (first, second) = (entries[0], entries[1]);
                let deflection = deflection_deg(first.direction, second.direction);
                if (deflection - 90.0).abs() >= RIGHT_ANGLE_TOLERANCE_DEG {
                    // Straight coupling, 45° offset or a reducer: not priced.
                    if deflection <= STRAIGHT_TOLERANCE_DEG
                        && network
                            .pipes
                            .get(&first.pipe)
                            .zip(network.pipes.get(&second.pipe))
                            .is_some_and(|(a, b)| a.nominal_dn != b.nominal_dn)
                    {
                        derived.summary.reducers_not_priced += 1;
                    }
                    continue;
                }
                // The first entry carries the fitting unless the second is the
                // smaller pipe. Entries are in `Pipe::source_order` (the
                // import walks the DWG handles).
                let (dn_first, dn_second) = (
                    network.pipes.get(&first.pipe).map_or(0, |p| p.nominal_dn),
                    network.pipes.get(&second.pipe).map_or(0, |p| p.nominal_dn),
                );
                let entry0 = first.pipe;
                let (carrying, dn_max) = if dn_second > 0 && dn_first > dn_second {
                    (second.pipe, dn_first)
                } else if dn_first > 0 && dn_second > dn_first {
                    (first.pipe, dn_second)
                } else {
                    (entry0, dn_first.max(dn_second))
                };
                let kind = if dn_max > 0 && dn_max <= SCREWED_ELBOW_MAX_DN {
                    FittingKind::Winkel
                } else {
                    FittingKind::Bogen
                };
                if assign(network, &mut derived, carrying, kind) {
                    derived.summary.elbows_90 += 1;
                    derived.fittings.push(DerivedFitting {
                        node,
                        class: FittingClass::Elbow90,
                        angle_deg: deflection,
                        pipes: vec![carrying],
                    });
                }
            }
            3 | 4 => {
                // The stem is the entry perpendicular to the two collinear run
                // entries; then **every** entry whose upstream end is at the
                // node (`+1`) gets a tee when a perpendicular entry has its
                // downstream end there (`−1`). A loop tee node can therefore
                // carry two.
                //
                // The flow is the result the calculation writes into the pipe.
                // Derive from the flows this solve produced (`flows`) and use
                // the supply distance only when a pipe has no flow yet.
                let upstream = |pipe: &spri_model::Pipe| {
                    if let Some(flow) = flows.and_then(|flows| flows.get(&pipe.id)) {
                        if *flow > 0.0 {
                            return pipe.from;
                        }
                        if *flow < 0.0 {
                            return pipe.to;
                        }
                    }
                    // Not calculated yet: the endpoint closer to the supply
                    // is upstream.
                    let from = levels.get(&pipe.from).copied().unwrap_or(usize::MAX);
                    let to = levels.get(&pipe.to).copied().unwrap_or(usize::MAX);
                    if from <= to {
                        pipe.from
                    } else {
                        pipe.to
                    }
                };
                let code = |pipe: &spri_model::Pipe| {
                    if upstream(pipe) == node {
                        1
                    } else {
                        -1
                    }
                };
                if entries.len() == 3 {
                    // A tee needs one entry perpendicular to both others. The
                    // other two may be collinear (a normal tee) or
                    // perpendicular (a 3-D corner with a branch).
                    let stem = (0..3).find(|index| {
                        (0..3).filter(|other| other != index).all(|other| {
                            (deflection_deg(entries[*index].direction, entries[other].direction)
                                - 90.0)
                                .abs()
                                < RIGHT_ANGLE_TOLERANCE_DEG
                        })
                    });
                    if stem.is_none() {
                        continue;
                    }
                }
                for (index, start) in entries.iter().enumerate() {
                    let Some(start_pipe) = network.pipes.get(&start.pipe) else {
                        continue;
                    };
                    if code(start_pipe) != 1 {
                        continue;
                    }
                    let perpendicular = entries.iter().enumerate().any(|(other_index, end)| {
                        other_index != index
                            && network
                                .pipes
                                .get(&end.pipe)
                                .is_some_and(|pipe| code(pipe) == -1)
                            && (deflection_deg(start.direction, end.direction) - 90.0).abs()
                                < RIGHT_ANGLE_TOLERANCE_DEG
                    });
                    if !perpendicular {
                        continue;
                    }
                    if assign(network, &mut derived, start.pipe, FittingKind::TStueck) {
                        if entries.len() == 3 {
                            derived.summary.tees += 1;
                        } else {
                            derived.summary.crosses += 1;
                        }
                        derived.fittings.push(DerivedFitting {
                            node,
                            class: if entries.len() == 3 {
                                FittingClass::Tee
                            } else {
                                FittingClass::Cross
                            },
                            angle_deg: 0.0,
                            pipes: vec![start.pipe],
                        });
                    }
                }
            }
            _ => {}
        }
    }
    derived
}

/// Largest nominal DN whose 90° branch fitting is the screwed `Winkel`
/// (`W_`) rather than the welded `Bogen` (`B_`). The rule compares
/// `max(DN₁, DN₂)` against exactly 50.
pub const SCREWED_ELBOW_MAX_DN: i32 = 50;

/// The rule accepts a turn only when `|angle − 90°| < 10°`
/// (`0.17453292519943295` rad).
pub const RIGHT_ANGLE_TOLERANCE_DEG: f64 = 10.0;

fn derive_elbow(
    network: &Network,
    node: NodeId,
    entries: &[Incident],
    levels: &BTreeMap<NodeId, usize>,
    derived: &mut DerivedFittings,
) {
    let deflection = deflection_deg(entries[0].direction, entries[1].direction);
    let (Some(first), Some(second)) = (
        network.pipes.get(&entries[0].pipe),
        network.pipes.get(&entries[1].pipe),
    ) else {
        return;
    };
    if deflection <= STRAIGHT_TOLERANCE_DEG {
        // Straight through: a coupling, not a bend. A DN change is a reducer
        // (Reduzierstück); its catalog equivalent length is 0
        // (NFPA 13 28.2.4.8.1(10), no VdS table row) but it is listed and can
        // be edited. Price it at the smaller diameter (VdS G.1.4.3).
        if first.nominal_dn != second.nominal_dn {
            let pipe = if (first.nominal_dn, first.id) <= (second.nominal_dn, second.id) {
                first.id
            } else {
                second.id
            };
            if assign(network, derived, pipe, FittingKind::Reducer) {
                derived.summary.reducers_not_priced += 1;
                derived.fittings.push(DerivedFitting {
                    node,
                    class: FittingClass::Reducer,
                    angle_deg: deflection,
                    pipes: vec![pipe],
                });
            }
        }
        return;
    }
    let class = if deflection <= BEND_45_MAX_DEG {
        FittingClass::Elbow45
    } else {
        FittingClass::Elbow90
    };
    let pipe = elbow_pipe(
        first.nominal_dn,
        first.id,
        second.nominal_dn,
        second.id,
        entries,
        levels,
    );
    if assign(network, derived, pipe, class.kind()) {
        match class {
            FittingClass::Elbow45 => derived.summary.elbows_45 += 1,
            FittingClass::Elbow90 => derived.summary.elbows_90 += 1,
            FittingClass::Tee | FittingClass::Cross | FittingClass::Reducer => {}
        }
        derived.fittings.push(DerivedFitting {
            node,
            class,
            angle_deg: deflection,
            pipes: vec![pipe],
        });
    }
}

fn derive_tee(
    network: &Network,
    node: NodeId,
    entries: &[Incident],
    derived: &mut DerivedFittings,
) {
    // The run is the most collinear pair; the third pipe is the branch.
    let mut best: Option<(usize, usize, f64)> = None;
    for (a, b) in [(0, 1), (0, 2), (1, 2)] {
        let deflection = deflection_deg(entries[a].direction, entries[b].direction);
        if best.map_or(true, |(_, _, current)| deflection < current) {
            best = Some((a, b, deflection));
        }
    }
    let Some((run_a, run_b, deflection)) = best else {
        return;
    };
    if deflection > RUN_COLLINEAR_TOLERANCE_DEG {
        return;
    }
    let branch_index = (0..3)
        .find(|index| *index != run_a && *index != run_b)
        .unwrap_or(0);
    let branch = entries[branch_index].pipe;
    // VdS G.1.4.3 / NFPA 13 28.2.4.8.1(6): the equivalent length is taken at
    // the smaller diameter. When the geometric branch is the larger feed pipe
    // and a run is smaller, price the tee on that smaller run instead.
    let fitting_pipe = network
        .pipes
        .get(&branch)
        .map(|branch_pipe| {
            [run_a, run_b]
                .iter()
                .filter_map(|index| network.pipes.get(&entries[*index].pipe))
                .filter(|pipe| pipe.nominal_dn < branch_pipe.nominal_dn)
                .min_by_key(|pipe| (pipe.nominal_dn, pipe.id))
                .map_or(branch, |pipe| pipe.id)
        })
        .unwrap_or(branch);
    if assign(network, derived, fitting_pipe, FittingKind::TStueck) {
        derived.summary.tees += 1;
        derived.fittings.push(DerivedFitting {
            node,
            class: FittingClass::Tee,
            angle_deg: 0.0,
            pipes: vec![fitting_pipe],
        });
    }
}

fn derive_cross(
    network: &Network,
    node: NodeId,
    entries: &[Incident],
    derived: &mut DerivedFittings,
) {
    // Pair the four ends into two straight runs. The best pairing has the
    // smallest summed deflection and both pairs within the collinearity
    // tolerance.
    type CrossPairing = ((usize, usize), (usize, usize));
    const PAIRINGS: [CrossPairing; 3] = [((0, 1), (2, 3)), ((0, 2), (1, 3)), ((0, 3), (1, 2))];
    let mut best: Option<(CrossPairing, f64)> = None;
    for pairing in PAIRINGS {
        let first = deflection_deg(
            entries[pairing.0 .0].direction,
            entries[pairing.0 .1].direction,
        );
        let second = deflection_deg(
            entries[pairing.1 .0].direction,
            entries[pairing.1 .1].direction,
        );
        if first > RUN_COLLINEAR_TOLERANCE_DEG || second > RUN_COLLINEAR_TOLERANCE_DEG {
            continue;
        }
        let score = first + second;
        if best.map_or(true, |(_, current)| score < current) {
            best = Some((pairing, score));
        }
    }
    let Some((pairing, _)) = best else {
        return;
    };
    let dn = |index: usize| {
        network
            .pipes
            .get(&entries[index].pipe)
            .map(|pipe| pipe.nominal_dn)
            .unwrap_or(0)
    };
    let pair_dn = |pair: (usize, usize)| {
        let a = dn(pair.0);
        let b = dn(pair.1);
        (a.min(b), a.max(b))
    };
    let first_dn = pair_dn(pairing.0);
    let second_dn = pair_dn(pairing.1);
    // The larger-DN pair is the run (main), the other pair the branches.
    let (run_pair, branch_pair) = if (first_dn.0, first_dn.1) >= (second_dn.0, second_dn.1) {
        (pairing.0, pairing.1)
    } else {
        (pairing.1, pairing.0)
    };
    let _ = run_pair;
    let mut pipes = Vec::new();
    for index in [branch_pair.0, branch_pair.1] {
        let pipe = entries[index].pipe;
        if assign(network, derived, pipe, FittingKind::TStueck) {
            pipes.push(pipe);
        }
    }
    if !pipes.is_empty() {
        derived.summary.crosses += 1;
        derived.fittings.push(DerivedFitting {
            node,
            class: FittingClass::Cross,
            angle_deg: 0.0,
            pipes,
        });
    }
}

/// Geometric length of `pipe` from its node positions; falls back to the
/// stored length when a node position is missing.
fn pipe_length_m(network: &Network, pipe: &spri_model::Pipe) -> f64 {
    let from = network.nodes.get(&pipe.from).and_then(|node| node.position);
    let to = network.nodes.get(&pipe.to).and_then(|node| node.position);
    match (from, to) {
        (Some(from), Some(to)) => {
            let delta = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
            (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt()
        }
        _ => pipe.length.m(),
    }
}

/// Whether any pipe incident at the sprinkler node is a zero-length stub
/// (`< 1e-4 m`).
///
/// The drawing model has no separate sprinkler branch object; the stub is the
/// short pipe segment at the head, checked as one of the three incident
/// branches.
fn has_zero_length_branch(network: &Network, entries: &[Incident]) -> bool {
    entries.iter().any(|incident| {
        network
            .pipes
            .get(&incident.pipe)
            .is_some_and(|pipe| pipe_length_m(network, pipe) < ZERO_LENGTH_BRANCH_M)
    })
}

/// Pipe that carries a sprinkler tee: the head-side (smaller-DN) half when a
/// reducer sits at the head, otherwise the downstream half.
///
/// The fitting is booked on the perpendicular sprinkler branch; with two
/// collinear halves the head side is the smaller pipe of a reducing pair
/// (VdS F-04.3).
fn sprinkler_tee_pipe(
    network: &Network,
    entries: &[Incident],
    levels: &BTreeMap<NodeId, usize>,
) -> PipeId {
    let first = network.pipes.get(&entries[0].pipe);
    let second = network.pipes.get(&entries[1].pipe);
    if let (Some(first), Some(second)) = (first, second) {
        if first.nominal_dn > 0 && second.nominal_dn > 0 && first.nominal_dn != second.nominal_dn {
            return if first.nominal_dn < second.nominal_dn {
                first.id
            } else {
                second.id
            };
        }
    }
    downstream_pipe(entries, levels)
}

/// Pick the pipe that carries an elbow: the smaller DN when the diameters
/// differ (VdS F-04.3), otherwise the downstream pipe.
fn elbow_pipe(
    dn_a: i32,
    pipe_a: PipeId,
    dn_b: i32,
    pipe_b: PipeId,
    entries: &[Incident],
    levels: &BTreeMap<NodeId, usize>,
) -> PipeId {
    let (small_dn, small_pipe, other_dn) = if dn_a <= dn_b {
        (dn_a, pipe_a, dn_b)
    } else {
        (dn_b, pipe_b, dn_a)
    };
    if small_dn > 0 && other_dn > 0 && small_dn != other_dn {
        return small_pipe;
    }
    downstream_pipe(entries, levels)
}

/// The incident pipe whose far end is farthest from the supply; ties (and
/// drawings without a supply) fall back to the lowest [`PipeId`], which is
/// deterministic.
fn downstream_pipe(entries: &[Incident], levels: &BTreeMap<NodeId, usize>) -> PipeId {
    let mut sorted: Vec<&Incident> = entries.iter().collect();
    sorted.sort_by_key(|incident| {
        (
            Reverse(levels.get(&incident.to).copied().unwrap_or(0)),
            incident.pipe,
        )
    });
    sorted
        .first()
        .map(|incident| incident.pipe)
        .unwrap_or(entries[0].pipe)
}

/// Add one fitting count to `pipe`, unless automatic fittings are off there.
fn assign(
    network: &Network,
    derived: &mut DerivedFittings,
    pipe: PipeId,
    kind: FittingKind,
) -> bool {
    let enabled = network
        .pipes
        .get(&pipe)
        .is_some_and(|pipe| pipe.automatic_fittings);
    if !enabled {
        return false;
    }
    let counts = derived.per_pipe.entry(pipe).or_default();
    match counts.iter_mut().find(|count| count.kind == kind) {
        Some(count) => count.count += 1,
        None => counts.push(FittingCount::new(kind, 1)),
    }
    true
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Breadth-first distance from every supply node; absent when no supply is
/// placed or the node is unreachable.
fn supply_levels(network: &Network) -> BTreeMap<NodeId, usize> {
    // Adjacency once, so the search is O(V + E) on large networks.
    let mut neighbours: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for pipe in network.pipes.values() {
        neighbours.entry(pipe.from).or_default().push(pipe.to);
        neighbours.entry(pipe.to).or_default().push(pipe.from);
    }
    let mut levels = BTreeMap::new();
    let mut queue = VecDeque::new();
    for supply in network.supplies.values() {
        if levels.insert(supply.node, 0).is_none() {
            queue.push_back(supply.node);
        }
    }
    while let Some(node) = queue.pop_front() {
        let level = levels.get(&node).copied().unwrap_or(0);
        for &other in neighbours.get(&node).map(Vec::as_slice).unwrap_or_default() {
            if levels.contains_key(&other) {
                continue;
            }
            levels.insert(other, level + 1);
            queue.push_back(other);
        }
    }
    levels
}

/// Unit vector from `from` to `to`, or `None` for coincident points.
fn unit_vector(to: [f64; 3], from: [f64; 3]) -> Option<[f64; 3]> {
    let delta = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let length = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
    if !length.is_finite() || length <= 1e-12 {
        return None;
    }
    Some([delta[0] / length, delta[1] / length, delta[2] / length])
}

/// Direction change between two outgoing directions, in degrees (0 = straight).
fn deflection_deg(first: [f64; 3], second: [f64; 3]) -> f64 {
    let dot = first[0] * second[0] + first[1] * second[1] + first[2] * second[2];
    (-dot).clamp(-1.0, 1.0).acos().to_degrees()
}

/// Combine two count lists by kind (saturating addition).
fn merge_counts(base: &[FittingCount], extra: &[FittingCount]) -> Vec<FittingCount> {
    let mut totals: BTreeMap<FittingKind, u32> = BTreeMap::new();
    for fitting in base.iter().chain(extra) {
        if fitting.count > 0 {
            *totals.entry(fitting.kind).or_default() += fitting.count;
        }
    }
    totals
        .into_iter()
        .map(|(kind, count)| FittingCount::new(kind, count))
        .collect()
}

/// Remove the automatic share from a merged count list (saturating).
fn subtract_counts(base: &[FittingCount], remove: &[FittingCount]) -> Vec<FittingCount> {
    let mut totals: BTreeMap<FittingKind, u32> = BTreeMap::new();
    for fitting in base {
        if fitting.count > 0 {
            *totals.entry(fitting.kind).or_default() += fitting.count;
        }
    }
    for fitting in remove {
        if let Some(total) = totals.get_mut(&fitting.kind) {
            *total = total.saturating_sub(fitting.count);
        }
    }
    totals
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(kind, count)| FittingCount::new(kind, count))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deflection_is_zero_for_opposite_and_ninety_for_perpendicular() {
        assert!((deflection_deg([1.0, 0.0, 0.0], [-1.0, 0.0, 0.0])).abs() < 1e-9);
        assert!((deflection_deg([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]) - 90.0).abs() < 1e-9);
        assert!((deflection_deg([1.0, 0.0, 0.0], [0.0, -1.0, 0.0]) - 90.0).abs() < 1e-9);
        assert!((deflection_deg([0.0, 0.0, 1.0], [0.0, 0.0, -1.0])).abs() < 1e-9);
    }

    fn line_network(sprinkler_at_mid_branch: bool) -> Network {
        line_network_with_dns(sprinkler_at_mid_branch, [25, 25])
    }

    /// Collinear mid-branch head with the two halves' DNs and the right half's
    /// length in metres.
    fn line_network_with_dns(sprinkler_at_mid_branch: bool, dns: [i32; 2]) -> Network {
        use spri_model::ids::{EmitterId, NodeId, PipeId};
        use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole};
        use spri_model::units::Length;
        let mut network = Network::new();
        let positions = if sprinkler_at_mid_branch {
            [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (2.0, 0.0, 0.0)]
        } else {
            [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (1.0, 0.0, 1.0)]
        };
        let mut ids = Vec::new();
        for (index, position) in positions.iter().enumerate() {
            let id = NodeId::new();
            let mut node = Node::new(id, format!("N{index}"));
            node.position = Some([position.0, position.1, position.2]);
            network.insert_node(node);
            ids.push(id);
        }
        for index in 0..2 {
            let mut pipe = Pipe::new(
                PipeId::new(),
                format!("P{index}"),
                ids[index],
                ids[index + 1],
                PipeRole::Strangrohr,
            );
            pipe.nominal_dn = dns[index];
            pipe.inner_diameter = Length::from_mm(f64::from(dns[index]));
            network.insert_pipe(pipe);
        }
        network.insert_emitter(Emitter::new(
            EmitterId::new(),
            "S1",
            EmitterKind::Sprinkler,
            ids[1],
        ));
        network
    }

    /// [`line_network`] with the right (downstream) half shortened to `length_m`.
    fn line_network_with_stub(length_m: f64) -> Network {
        let mut network = line_network(true);
        let sprinkler_node = network.emitters.values().next().expect("sprinkler").node;
        let base_x = network.nodes[&sprinkler_node].position.expect("position")[0];
        let far = network
            .pipes
            .values()
            .filter_map(|pipe| {
                if pipe.from == sprinkler_node {
                    Some(pipe.to)
                } else if pipe.to == sprinkler_node {
                    Some(pipe.from)
                } else {
                    None
                }
            })
            .find(|node| {
                network.nodes[node]
                    .position
                    .is_some_and(|position| position[0] > base_x)
            })
            .expect("right half");
        network.nodes.get_mut(&far).expect("node").position = Some([base_x + length_m, 0.0, 0.0]);
        network
    }

    #[test]
    fn sprinkler_directly_in_the_branch_gets_no_fitting_by_default() {
        let network = line_network(true);
        let default = derive_fittings(&network);
        assert_eq!(
            default.summary.tees, 0,
            "no tee at a head in the branch line"
        );
        assert_eq!(default.summary.elbows_90, 0);
        let priced = derive_fittings_with_options(
            &network,
            FittingOptions {
                convention: FittingConvention::Standard,
                price_sprinkler_fitting: SprinklerTee::Always,
            },
        );
        assert_eq!(priced.summary.tees, 1, "project setting prices the tee");
    }

    #[test]
    fn zero_length_branch_gets_a_tee_only_with_also_zero_length() {
        let network = line_network_with_stub(0.00005);
        let always = derive_fittings_with_options(
            &network,
            FittingOptions {
                convention: FittingConvention::Standard,
                price_sprinkler_fitting: SprinklerTee::Always,
            },
        );
        assert_eq!(
            always.summary.tees, 0,
            "Always skips a branch shorter than 1e-4 m (createTeeLst gate)"
        );
        assert_eq!(always.summary.skipped_at_emitters, 1);
        let also = derive_fittings_with_options(
            &network,
            FittingOptions {
                convention: FittingConvention::Standard,
                price_sprinkler_fitting: SprinklerTee::AlsoZeroLength,
            },
        );
        assert_eq!(
            also.summary.tees, 1,
            "setting 2 prices the tee even for a zero-length branch"
        );
    }

    #[test]
    fn sprinkler_tee_is_booked_on_the_smaller_head_side_half() {
        // Reducer at the head: the left half is the DN25 head connection, the
        // right half the DN50 run. The old code always used the downstream
        // half; the tee belongs on the sprinkler-side DN25 pipe.
        let network = line_network_with_dns(true, [25, 50]);
        let derived = derive_fittings_with_options(
            &network,
            FittingOptions {
                convention: FittingConvention::Standard,
                price_sprinkler_fitting: SprinklerTee::Always,
            },
        );
        assert_eq!(derived.summary.tees, 1);
        let tee = derived
            .fittings
            .iter()
            .find(|fitting| fitting.class == FittingClass::Tee)
            .expect("tee");
        let carried = &tee.pipes[0];
        assert_eq!(
            network.pipes[carried].nominal_dn, 25,
            "the tee belongs on the sprinkler-side (smaller) half, not the DN50 run"
        );
    }

    #[test]
    fn sprinkler_tee_setting_migrates_the_old_boolean() {
        use serde::de::value::Error as ValueError;
        use serde::de::IntoDeserializer;
        use serde::Deserialize;
        let never = SprinklerTee::deserialize(
            <bool as IntoDeserializer<ValueError>>::into_deserializer(false),
        )
        .expect("old false");
        assert_eq!(never, SprinklerTee::Never);
        let always = SprinklerTee::deserialize(
            <bool as IntoDeserializer<ValueError>>::into_deserializer(true),
        )
        .expect("old true");
        assert_eq!(always, SprinklerTee::Always);
        let also = SprinklerTee::deserialize(
            <&str as IntoDeserializer<ValueError>>::into_deserializer("also-zero-length"),
        )
        .expect("new value");
        assert_eq!(also, SprinklerTee::AlsoZeroLength);
    }

    #[test]
    fn sprinkler_at_a_real_direction_change_is_still_priced() {
        let network = line_network(false); // second pipe drops vertically
                                           // The standard-based counting prices the physical bend at the head.
                                           // (The default convention has no calculation node at a sprinkler,
                                           // `TStueckSprinkDB = 0`, so it prices nothing there.)
        let derived = derive_fittings_with_options(
            &network,
            FittingOptions {
                convention: FittingConvention::Standard,
                ..FittingOptions::default()
            },
        );
        assert_eq!(derived.summary.elbows_90, 1, "drop pipe is a real bend");
        assert_eq!(derived.summary.tees, 0);
    }

    #[test]
    fn merge_and_subtract_round_trip() {
        let base = vec![
            FittingCount::new(FittingKind::Bogen, 1),
            FittingCount::new(FittingKind::TStueck, 2),
        ];
        let extra = vec![FittingCount::new(FittingKind::Bogen, 2)];
        let merged = merge_counts(&base, &extra);
        assert_eq!(
            merged,
            vec![
                FittingCount::new(FittingKind::Bogen, 3),
                FittingCount::new(FittingKind::TStueck, 2)
            ]
        );
        assert_eq!(subtract_counts(&merged, &extra), base);
    }
}
