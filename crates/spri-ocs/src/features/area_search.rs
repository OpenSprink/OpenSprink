//! Automatic design-area search (`SPRI_AREA_SEARCH`) and per-sprinkler
//! active toggle (`SPRI_AREA_TOGGLE`).
//!
//!
//! # Most unfavourable area (ungünstigste Wirkfläche)
//!
//! The design area (Wirkfläche) is the set of sprinklers that flow in one
//! calculation run (`ewirkfl`). The user chooses the *most
//! favourable* or *most unfavourable* area; the
//! engine then calculates only that area.
//!
//!
//! This module implements the explicit search:
//!
//! 1. take the project design area `A` in m² and, for NFPA 13, the rectangle
//!    rule `length parallel to the branch lines ≥ 1.2·√A`
//!    (NFPA 13 §28.2.4.2.1–.2);
//! 2. start at each sprinkler and grow the candidate by the nearest
//!    sprinklers along the branch lines (shortest path through the pipe
//!    graph) until the members' coverage areas sum to ≥ `A` (fractional
//!    sprinklers are whole sprinklers);
//! 3. evaluate each candidate with the engine in the inverse mode
//!    ([`spri_calc::scenario::required_supply_pressure_bar`], the same
//!    calculation as the plugin's verdict);
//! 4. keep the candidate with the **highest** required supply pressure
//!    (`SPRI_AREA_SEARCH`, default) or the **lowest**
//!    (`SPRI_AREA_SEARCH best`), write it as a new `DesignArea` through the
//!    manual command's apply path and stamp its members.
//!
//! To keep the run bounded, at most [`MAX_START_SPRINKLERS`] start
//! sprinklers are evaluated: the hydraulically most remote ones by path
//! length from the supply for the worst area, the nearest ones for the best
//! area. The command line prints the number of candidates and the runtime.
//!
//! # Active toggle (aktiviert)
//!
//! `SPRI_AREA_TOGGLE` selects sprinklers and flips their `aktiviert` flag,
//! exactly like `ewirkfl` (clicking a sprinkler of the current area toggles
//! `aktiviert`). The flag is
//! stored in the emitter's XDATA stamp (`active=0/1`); the calculation's
//! gather step calls [`apply_to_project`], which drops inactive sprinklers
//! from the design areas so they do not flow.
//!
//! # Units
//! Coordinates are metres, areas m², pressures bar at the command line
//! (the model stores SI internally).

use crate::i18n::{t, tf};
use crate::units::Quantity;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::time::Instant;

use ocs_plugin_api::host::{CommandStep, Handle, HostApi, InteractiveCommand};
use spri_model::{EmitterId, NodeId, PipeRole, Project};

use crate::features::{Feature, Group, Tool};
use crate::persist::{self, EntityStamp};

/// Maximum number of start sprinklers evaluated per search.
pub const MAX_START_SPRINKLERS: usize = 30;

/// Design-area search direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchMode {
    /// Most unfavourable area: highest required supply pressure.
    Worst,
    /// Most favourable area: lowest required supply pressure.
    Best,
}

impl SearchMode {
    fn parse(token: Option<&str>) -> Result<Self, AreaSearchError> {
        match token.map(str::to_ascii_lowercase).as_deref() {
            None | Some("worst") | Some("unfavourable") | Some("unguenstigste") => Ok(Self::Worst),
            Some("best") | Some("favourable") | Some("guenstigste") => Ok(Self::Best),
            Some(other) => Err(AreaSearchError::Argument(other.to_string())),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Worst => t("as.most_unfavourable"),
            Self::Best => t("as.most_favourable"),
        }
    }
}

/// Errors of the area search / toggle.
#[derive(Debug, thiserror::Error)]
pub(crate) enum AreaSearchError {
    #[error("persistence: {0}")]
    Persist(#[from] crate::persist::PersistError),
    #[error("{0}")]
    Gather(#[from] crate::calc::CalcError),
    #[error("topology: {0}")]
    Topology(#[from] spri_geom::TopoError),
    #[error("{}", crate::i18n::tf("as.calculation", &[("v0", &.0)]))]
    Calc(#[from] spri_calc::CalcError),
    #[error("{}", crate::i18n::tf("as.no_sprinklers_in_the_drawing", &[]))]
    NoSprinklers,
    #[error("{}", crate::i18n::tf("as.no_supply_point_in_the", &[]))]
    NoSupply,
    #[error("{}", crate::i18n::tf("as.design_area_is_not_set", &[]))]
    MissingDesignArea,
    #[error("{}", crate::i18n::tf("as.unknown_argument_use_worst_or", &[("v0", &format!("{:?}", .0))]))]
    Argument(String),
    #[error("{}", crate::i18n::tf("as.design_area_already_exists", &[("v0", &format!("{:?}", .0))]))]
    DuplicateNumber(String),
    #[error("{}", crate::i18n::tf("as.the_design_area_could_not", &[]))]
    Store,
    #[error("{}", crate::i18n::tf("as.no_candidate_area_could_be", &[]))]
    NoCandidate,
}

/// One candidate area and its engine result.
struct Candidate {
    members: BTreeSet<EmitterId>,
    covered_m2: f64,
    required_bar: f64,
}

/// The gathered model plus the CAD handle of every active emitter.
struct Gathered {
    project: Project,
    handles: BTreeMap<EmitterId, Handle>,
}

/// Feature registration.
pub static FEATURE: Feature = Feature {
    name: "area_search",
    commands: &[
        "SPRI_AREA_SEARCH",
        "SPRI_AREA_TOGGLE",
        "SPRI_AREA_TOGGLE_APPLY",
    ],
    dispatch,
    tools: &[Tool {
        group: Group::Calculate,
        command: "SPRI_AREA_SEARCH",
        label: "ribbon.area_search",
        icon: include_bytes!("../../icons/calc.svg"),
        large: false,
    }],
};

/// Dispatch this feature's commands.
fn dispatch(host: &mut dyn HostApi, cmd: &str) -> bool {
    let mut parts = cmd.split_whitespace();
    match parts.next() {
        Some("SPRI_AREA_SEARCH") => {
            let mode = parts.next();
            let number = parts.next();
            if let Err(error) = run_search(host, mode, number) {
                host.push_error(&format!("SPRI_AREA_SEARCH: {error}"));
            }
            true
        }
        Some("SPRI_AREA_TOGGLE") => {
            crate::interactive::start(host, Box::new(ToggleCommand::default()));
            true
        }
        Some("SPRI_AREA_TOGGLE_APPLY") => {
            let rest = parts.collect::<Vec<_>>().join(" ");
            if let Err(error) = apply_toggle(host, &rest) {
                host.push_error(&format!("SPRI_AREA_TOGGLE: {error}"));
            }
            true
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Automatic area search
// ---------------------------------------------------------------------------

/// Run one search and store the winning design area.
/// Whether the project follows NFPA 13 — read from the one settings source
/// `header.standard` is only the dialog's mirror and may be
/// stale.
fn is_nfpa(project: &Project) -> bool {
    crate::setup::command::settings_of(project).standard == crate::setup::Standard::Nfpa
}

fn run_search(
    host: &mut dyn HostApi,
    mode_token: Option<&str>,
    number_token: Option<&str>,
) -> Result<(), AreaSearchError> {
    let mode = SearchMode::parse(mode_token)?;
    search_with_mode_and_number(host, mode, number_token)?;
    Ok(())
}

/// Run one area search and store the winning area; returns its number.
fn search_with_mode_and_number(
    host: &mut dyn HostApi,
    mode: SearchMode,
    number_token: Option<&str>,
) -> Result<String, AreaSearchError> {
    let units = crate::units::current();
    let gathered = gather(host)?;
    let project = &gathered.project;
    if project.network.emitters.is_empty() {
        return Err(AreaSearchError::NoSprinklers);
    }
    let required_area_m2 = project.header.design_area_m2;
    if !(required_area_m2.is_finite() && required_area_m2 > 0.0) {
        return Err(AreaSearchError::MissingDesignArea);
    }
    let supply_node = project
        .network
        .supplies
        .values()
        .next()
        .map(|supply| supply.node)
        .ok_or(AreaSearchError::NoSupply)?;

    let nfpa = is_nfpa(project);

    let positions = emitter_positions(project);
    let directions = branch_directions(project, &positions);
    let coverage = coverage_areas(project, &positions, &directions);

    // Starting sprinklers: hydraulically most remote (worst) or nearest
    // (best) by path length from the supply; bounded for performance.
    let from_supply = dijkstra(project, supply_node);
    let mut starts: Vec<(EmitterId, f64)> = project
        .network
        .emitters
        .values()
        .map(|emitter| {
            (
                emitter.id,
                from_supply
                    .get(&emitter.node)
                    .copied()
                    .unwrap_or(f64::INFINITY),
            )
        })
        .collect();
    starts.sort_by(|a, b| match mode {
        SearchMode::Worst => b.1.total_cmp(&a.1),
        SearchMode::Best => a.1.total_cmp(&b.1),
    });
    starts.truncate(MAX_START_SPRINKLERS);

    let started = Instant::now();
    let options = crate::calc::calc_options_live(project);
    let mut winner: Option<(Candidate, EmitterId)> = None;
    let mut evaluated = 0usize;
    for (start, _) in &starts {
        let Some(mut candidate) = grow_candidate(
            project,
            *start,
            required_area_m2,
            nfpa,
            &positions,
            &directions,
            &coverage,
        ) else {
            continue;
        };
        let required_bar = match spri_calc::scenario::required_supply_pressure_bar(
            project,
            &options,
            Some(&candidate.members),
            spri_calc::scenario::DEFAULT_MIN_SPRINKLER_PRESSURE_BAR,
        ) {
            Ok(value) => value,
            // An unreachable target (no feed pressure up to the engine's
            // bound can reach it) is the most unfavourable candidate possible.
            Err(spri_calc::CalcError::TargetUnreachable { .. }) => f64::INFINITY,
            Err(spri_calc::CalcError::NoFixedSupply) => {
                return Err(AreaSearchError::Calc(spri_calc::CalcError::NoFixedSupply));
            }
            Err(_) => continue,
        };
        if required_bar.is_nan() {
            continue;
        }
        candidate.required_bar = required_bar;
        evaluated += 1;
        winner = match winner {
            None => Some((candidate, *start)),
            Some((current, current_start)) => {
                let better = match mode {
                    SearchMode::Worst => required_bar > current.required_bar,
                    SearchMode::Best => required_bar < current.required_bar,
                };
                if better {
                    Some((candidate, *start))
                } else {
                    Some((current, current_start))
                }
            }
        };
    }
    let elapsed = started.elapsed();
    let (winner, _) = winner.ok_or(AreaSearchError::NoCandidate)?;

    let number = unique_number(project, number_token)?;
    let handles: Vec<Handle> = winner
        .members
        .iter()
        .filter_map(|id| gathered.handles.get(id).copied())
        .collect();
    if handles.len() != winner.members.len() {
        return Err(AreaSearchError::Store);
    }
    let list = handles
        .iter()
        .map(|handle| handle.value().to_string())
        .collect::<Vec<_>>()
        .join(",");
    // Reuse the manual command's apply path (stamps members, boundary and
    // saves the project record).
    if !crate::draw::dispatch(host, &format!("SPRI_DESIGNAREA_APPLY {number}|{list}")) {
        return Err(AreaSearchError::Store);
    }

    // The gather above is not persisted; write the candidate's computed area
    // and the mode label onto the record the apply command just stored.
    let mut stored = persist::load_project(host)?.ok_or(AreaSearchError::Store)?;
    let area = stored
        .design_areas
        .iter_mut()
        .find(|area| area.number == number)
        .ok_or(AreaSearchError::Store)?;
    area.area_m2 = winner.covered_m2;
    area.sprinkler_count = winner.members.len() as i32;
    area.label = tf("as.area", &[("label", &mode.label())]);
    persist::save_project(host, &stored)?;

    crate::calc::refresh_panel_from_record(host);
    host.push_info(&tf(
        "as.area_with_sprinkler_s_m",
        &[
            ("label", &mode.label()),
            ("number", &number),
            ("count", &winner.members.len()),
            (
                "covered_m2",
                &units.format(Quantity::Area, winner.covered_m2, 1),
            ),
            (
                "required_bar",
                &units.format(Quantity::Pressure, winner.required_bar, 2),
            ),
            ("evaluated", &evaluated),
            ("as_millis", &elapsed.as_millis()),
            ("count2", &starts.len()),
        ],
    ));
    Ok(number)
}

/// Build the candidate starting at `start` by growing along the pipe graph
/// (nearest sprinklers on the branch lines first) until the coverage reaches
/// `required_area_m2`; then, for NFPA 13, extend it until the branch-parallel
/// span reaches `1.2·√A`.
fn grow_candidate(
    project: &Project,
    start: EmitterId,
    required_area_m2: f64,
    nfpa: bool,
    positions: &BTreeMap<EmitterId, [f64; 3]>,
    directions: &BTreeMap<EmitterId, [f64; 2]>,
    coverage: &BTreeMap<EmitterId, f64>,
) -> Option<Candidate> {
    let start_node = project.network.emitters.get(&start)?.node;
    let distances = dijkstra(project, start_node);
    let mut order: Vec<(EmitterId, f64)> = project
        .network
        .emitters
        .values()
        .map(|emitter| {
            (
                emitter.id,
                distances
                    .get(&emitter.node)
                    .copied()
                    .unwrap_or(f64::INFINITY),
            )
        })
        .filter(|(_, distance)| distance.is_finite())
        .collect();
    order.sort_by(|a, b| a.1.total_cmp(&b.1));

    let direction = directions.get(&start).copied().unwrap_or([1.0, 0.0]);
    let nfpa_span = if nfpa {
        1.2 * required_area_m2.sqrt()
    } else {
        0.0
    };
    let mut members = BTreeSet::new();
    let mut covered = 0.0_f64;
    for (id, _) in order {
        if !members.insert(id) {
            continue;
        }
        covered += coverage.get(&id).copied().unwrap_or(0.0);
        if covered >= required_area_m2
            && (!nfpa || span_along(&members, positions, direction) >= nfpa_span)
        {
            return Some(Candidate {
                members,
                covered_m2: covered,
                required_bar: 0.0,
            });
        }
    }
    (covered >= required_area_m2).then_some(Candidate {
        members,
        covered_m2: covered,
        required_bar: 0.0,
    })
}

/// Extent of `members` along the unit direction `direction`, in metres.
fn span_along(
    members: &BTreeSet<EmitterId>,
    positions: &BTreeMap<EmitterId, [f64; 3]>,
    direction: [f64; 2],
) -> f64 {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for id in members {
        let Some([x, y, _]) = positions.get(id).copied() else {
            continue;
        };
        let projection = x * direction[0] + y * direction[1];
        min = min.min(projection);
        max = max.max(projection);
    }
    if min.is_finite() && max.is_finite() {
        max - min
    } else {
        0.0
    }
}

/// Emitter positions from the gathered network, metres.
fn emitter_positions(project: &Project) -> BTreeMap<EmitterId, [f64; 3]> {
    project
        .network
        .emitters
        .values()
        .filter_map(|emitter| {
            project
                .network
                .nodes
                .get(&emitter.node)
                .and_then(|node| node.position)
                .map(|position| (emitter.id, position))
        })
        .collect()
}

/// Unit direction of the branch line (Strangrohr) at each emitter, XY plane.
fn branch_directions(
    project: &Project,
    positions: &BTreeMap<EmitterId, [f64; 3]>,
) -> BTreeMap<EmitterId, [f64; 2]> {
    let mut directions = BTreeMap::new();
    for emitter in project.network.emitters.values() {
        for pipe in project.network.pipes.values() {
            if pipe.role != PipeRole::Strangrohr {
                continue;
            }
            if pipe.from != emitter.node && pipe.to != emitter.node {
                continue;
            }
            let Some(a) = project
                .network
                .nodes
                .get(&pipe.from)
                .and_then(|node| node.position)
            else {
                continue;
            };
            let Some(b) = project
                .network
                .nodes
                .get(&pipe.to)
                .and_then(|node| node.position)
            else {
                continue;
            };
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let length = dx.hypot(dy);
            if length <= 1e-9 {
                continue;
            }
            directions.insert(emitter.id, [dx / length, dy / length]);
            break;
        }
    }
    // Emitters not sitting on a branch pipe (e.g. a stand-alone test grid)
    // keep the drawing's dominant branch direction, else +x.
    let fallback = dominant_branch_direction(project);
    let fallback = fallback.unwrap_or([1.0, 0.0]);
    for id in positions.keys() {
        directions.entry(*id).or_insert(fallback);
    }
    directions
}

/// Direction of the longest Strangrohr pipe in the network, XY plane.
fn dominant_branch_direction(project: &Project) -> Option<[f64; 2]> {
    let mut best: Option<(f64, [f64; 2])> = None;
    for pipe in project.network.pipes.values() {
        if pipe.role != PipeRole::Strangrohr {
            continue;
        }
        let a = project
            .network
            .nodes
            .get(&pipe.from)
            .and_then(|node| node.position)?;
        let b = project
            .network
            .nodes
            .get(&pipe.to)
            .and_then(|node| node.position)?;
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let length = dx.hypot(dy);
        if length <= 1e-9 {
            continue;
        }
        if best.map_or(true, |(current, _)| length > current) {
            best = Some((length, [dx / length, dy / length]));
        }
    }
    best.map(|(_, direction)| direction)
}

/// Coverage area per emitter in m²: the model value when present, else an
/// estimate from the local sprinkler spacing along/between the branch lines
/// (`area per sprinkler = spacing × branch distance`).
fn coverage_areas(
    project: &Project,
    positions: &BTreeMap<EmitterId, [f64; 3]>,
    directions: &BTreeMap<EmitterId, [f64; 2]>,
) -> BTreeMap<EmitterId, f64> {
    let mut areas = BTreeMap::new();
    for emitter in project.network.emitters.values() {
        let area = emitter
            .coverage_area_m2
            .filter(|value| value.is_finite() && *value > 0.0)
            .or_else(|| estimate_coverage_m2(emitter.id, positions, directions))
            .unwrap_or(0.0);
        areas.insert(emitter.id, area);
    }
    areas
}

/// Estimate one sprinkler's coverage (Schutzfläche) from its neighbours.
fn estimate_coverage_m2(
    id: EmitterId,
    positions: &BTreeMap<EmitterId, [f64; 3]>,
    directions: &BTreeMap<EmitterId, [f64; 2]>,
) -> Option<f64> {
    let origin = positions.get(&id)?;
    let direction = directions.get(&id).copied().unwrap_or([1.0, 0.0]);
    let perpendicular = [-direction[1], direction[0]];
    let mut along = f64::INFINITY;
    let mut across = f64::INFINITY;
    let mut nearest = f64::INFINITY;
    for (other, point) in positions {
        if *other == id {
            continue;
        }
        let dx = point[0] - origin[0];
        let dy = point[1] - origin[1];
        let distance = dx.hypot(dy);
        nearest = nearest.min(distance);
        let parallel = dx * direction[0] + dy * direction[1];
        let normal = dx * perpendicular[0] + dy * perpendicular[1];
        if parallel.abs() > 1e-6 && normal.abs() <= 0.5 * parallel.abs() {
            along = along.min(parallel.abs());
        }
        if normal.abs() > 1e-6 && parallel.abs() <= 0.5 * normal.abs() {
            across = across.min(normal.abs());
        }
    }
    if along.is_finite() && across.is_finite() && along > 0.0 && across > 0.0 {
        Some(along * across)
    } else if nearest.is_finite() && nearest > 0.0 {
        Some(nearest * nearest)
    } else {
        None
    }
}

/// Shortest path lengths through the pipe graph from `start`, metres.
fn dijkstra(project: &Project, start: NodeId) -> BTreeMap<NodeId, f64> {
    #[derive(PartialEq)]
    struct Entry {
        cost: f64,
        node: NodeId,
    }
    impl Eq for Entry {}
    impl PartialOrd for Entry {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Entry {
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            // Min-heap: reverse the cost ordering.
            other.cost.total_cmp(&self.cost)
        }
    }

    let mut adjacency: BTreeMap<NodeId, Vec<(NodeId, f64)>> = BTreeMap::new();
    for pipe in project.network.pipes.values() {
        let length = pipe.length.m().max(0.0);
        adjacency
            .entry(pipe.from)
            .or_default()
            .push((pipe.to, length));
        adjacency
            .entry(pipe.to)
            .or_default()
            .push((pipe.from, length));
    }

    let mut distances: BTreeMap<NodeId, f64> = BTreeMap::new();
    distances.insert(start, 0.0);
    let mut heap = BinaryHeap::new();
    heap.push(Entry {
        cost: 0.0,
        node: start,
    });
    while let Some(Entry { cost, node }) = heap.pop() {
        if distances.get(&node).is_some_and(|known| cost > *known) {
            continue;
        }
        for (next, length) in adjacency.get(&node).into_iter().flatten() {
            let candidate = cost + length;
            if distances.get(next).map_or(true, |known| candidate < *known) {
                distances.insert(*next, candidate);
                heap.push(Entry {
                    cost: candidate,
                    node: *next,
                });
            }
        }
    }
    distances
}

/// Next unique design-area number: the user's token when free, else `max + 1`.
fn unique_number(project: &Project, requested: Option<&str>) -> Result<String, AreaSearchError> {
    if let Some(number) = requested.map(str::trim).filter(|number| !number.is_empty()) {
        if project
            .design_areas
            .iter()
            .any(|area| area.number.trim().eq_ignore_ascii_case(number))
        {
            return Err(AreaSearchError::DuplicateNumber(number.to_string()));
        }
        return Ok(number.to_string());
    }
    let mut candidate = project
        .design_areas
        .iter()
        .filter_map(|area| area.number.trim().parse::<usize>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    while project
        .design_areas
        .iter()
        .any(|area| area.number.trim() == candidate.to_string())
    {
        candidate += 1;
    }
    Ok(candidate.to_string())
}

// ---------------------------------------------------------------------------
// Gather: the calculation's own drawing → model step
// ---------------------------------------------------------------------------

/// Gather the drawing exactly as `SPRI_CALC` does (`calc::gather`), then drop
/// switched-off sprinklers: a search never selects a closed head.
fn gather(host: &mut dyn HostApi) -> Result<Gathered, AreaSearchError> {
    let gathered = crate::calc::gather(host)?;
    let mut project = gathered.project;
    let mut handles = BTreeMap::new();
    for (id, raw) in &gathered.entity_map.emitter_entity {
        let handle = Handle::new(*raw);
        let switched_off = matches!(
            persist::read_stamp(host, handle),
            Ok(Some(EntityStamp::Emitter(stamp))) if stamp.active == Some(false)
        );
        if switched_off {
            project.network.emitters.remove(id);
        } else {
            handles.insert(*id, handle);
        }
    }
    Ok(Gathered { project, handles })
}

// ---------------------------------------------------------------------------
// Active toggle
// ---------------------------------------------------------------------------

/// Interactive selection command for `SPRI_AREA_TOGGLE`.
#[derive(Default)]
struct ToggleCommand {
    selected: Vec<Handle>,
}

impl InteractiveCommand for ToggleCommand {
    fn prompt(&self) -> String {
        t("as.select_sprinklers_to_switch_active").to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn needs_object_pick(&self) -> bool {
        false
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn accepts_drag_selection(&self) -> bool {
        true
    }

    fn selection_rejects_locked_layers(&self) -> bool {
        true
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        self.selected = handles;
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        if self.selected.is_empty() {
            return CommandStep::Done;
        }
        let list = self
            .selected
            .iter()
            .map(|handle| handle.value().to_string())
            .collect::<Vec<_>>()
            .join(",");
        crate::command_line::dispatch(format!("SPRI_AREA_TOGGLE_APPLY {list}"))
    }
}

/// Add or remove the selected sprinklers from the current design area.
///
/// The command is a membership toggle, not an "enable" switch: a sprinkler
/// that is **not** in the area is added (it becomes a flowing member), and a
/// member is removed (`active=0`, dropped from every area by
/// [`sync_area_members`]). This is the "add/remove sprinkler from area"
/// behaviour the expert test asked for; a head that was never in the area can
/// now be added.
fn apply_toggle(host: &mut dyn HostApi, payload: &str) -> Result<(), AreaSearchError> {
    let handles = crate::draw::pipes::parse_handles(payload).map_err(|error| {
        AreaSearchError::Argument(tf("as.invalid_selection", &[("error", &error)]))
    })?;
    if handles.is_empty() {
        return Ok(());
    }

    // Current area: the first design area, or a fresh one when the drawing has
    // none yet (adding a sprinkler must always have a target).
    let mut project = persist::load_project(host)?.unwrap_or_default();
    if project.design_areas.is_empty() {
        let mut area = spri_model::DesignArea::new(
            spri_model::DesignAreaId::new(),
            "1",
            project.header.design_density_mm_min,
            project.header.design_area_m2,
        );
        area.label = t("as.design_area_1").to_string();
        project.design_areas.push(area);
        persist::save_project(host, &project)?;
    }
    // The area the user is editing: the next-calculation choice,
    // F-03), never the area a stale run snapshot happens to describe.
    let area_index = crate::features::dry::area_for_calculation(&project).unwrap_or(0);
    let area_number = project.design_areas[area_index].number.clone();
    let members: BTreeSet<EmitterId> = project.design_areas[area_index]
        .members
        .iter()
        .copied()
        .collect();

    let mut added = 0usize;
    let mut removed = 0usize;
    let mut removed_ids: BTreeSet<EmitterId> = BTreeSet::new();
    crate::undo::begin(host, t("as.toggle_sprinkler"));
    let result = (|| -> Result<(), AreaSearchError> {
        for &handle in &handles {
            let Some(EntityStamp::Emitter(mut stamp)) = persist::read_stamp(host, handle)? else {
                continue;
            };
            // A head can be in several areas; the stamp names only one of them.
            let is_member = members.contains(&stamp.id);
            if is_member {
                // Remove from this area only: the head stays active for other areas and runs.
                // (Deactivating it here dropped it from every area, so a re-picked area
                // emptied itself on the next calculation.) The stamp names another area
                // the head is still in, or none.
                stamp.design_area_number = project
                    .design_areas
                    .iter()
                    .enumerate()
                    .find(|(index, area)| *index != area_index && area.members.contains(&stamp.id))
                    .map(|(_, area)| area.number.trim().to_string());
                removed_ids.insert(stamp.id);
                removed += 1;
            } else {
                // Add: active head with the target area number.
                stamp.active = Some(true);
                stamp.design_area_number = Some(area_number.clone());
                added += 1;
            }
            persist::write_stamp(host, handle, &EntityStamp::Emitter(stamp))?;
        }
        sync_area_members(host)?;
        // The area's member list wins over the stamp number: take the removed
        // heads out of it too, or they stayed members (tests/area.rs).
        if !removed_ids.is_empty() {
            if let Some(mut project) = persist::load_project(host)? {
                if let Some(area) = project.design_areas.get_mut(area_index) {
                    area.members.retain(|id| !removed_ids.contains(id));
                    area.sprinkler_count = area.members.len() as i32;
                }
                persist::save_project(host, &project)?;
            }
        }
        Ok(())
    })();
    crate::undo::end(host);
    result?;

    crate::calc::refresh_panel_from_record(host);
    host.push_info(&tf(
        "as.sprinkler_s_added_to_removed",
        &[("added", &added), ("removed", &removed)],
    ));
    Ok(())
}

/// Rewrite every design area's member list from the emitter stamps:
/// inactive sprinklers leave the area; re-activated ones with a matching
/// area number return. Legacy members without an area stamp are preserved
/// while they are not inactive.
fn sync_area_members(host: &mut dyn HostApi) -> Result<(), AreaSearchError> {
    let Some(mut project) = persist::load_project(host)? else {
        return Ok(());
    };
    let found = persist::find_stamped_entities(host)?;
    let mut active: BTreeMap<EmitterId, bool> = BTreeMap::new();
    let mut area_of: BTreeMap<EmitterId, String> = BTreeMap::new();
    for item in &found {
        let EntityStamp::Emitter(stamp) = &item.stamp else {
            continue;
        };
        active.insert(stamp.id, stamp.active.unwrap_or(true));
        if let Some(number) = &stamp.design_area_number {
            area_of.insert(stamp.id, number.trim().to_string());
        }
    }
    for area in &mut project.design_areas {
        area.members
            .retain(|id| active.get(id).copied().unwrap_or(true));
        for (id, number) in &area_of {
            if number == area.number.trim()
                && active.get(id).copied().unwrap_or(true)
                && !area.members.contains(id)
            {
                area.members.push(*id);
            }
        }
        area.sprinkler_count = area.members.len() as i32;
    }
    persist::save_project(host, &project)?;
    Ok(())
}

/// Calculation gather hook: drop inactive sprinklers (`active=0`) from the
/// design areas so they do not flow in a run.
///
/// Called from `calc::gather` after the stamps have become a [`Project`].
pub fn apply_to_project(host: &mut dyn HostApi, project: &mut Project) {
    let Ok(found) = persist::find_stamped_entities(host) else {
        return;
    };
    let inactive: BTreeSet<EmitterId> = found
        .iter()
        .filter_map(|item| match &item.stamp {
            EntityStamp::Emitter(stamp) if stamp.active == Some(false) => Some(stamp.id),
            _ => None,
        })
        .collect();
    if inactive.is_empty() {
        return;
    }
    for area in &mut project.design_areas {
        area.members.retain(|id| !inactive.contains(id));
        area.sprinkler_count = area.members.len() as i32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_span_uses_the_branch_direction() {
        let a = EmitterId::new();
        let b = EmitterId::new();
        let mut members = BTreeSet::new();
        members.insert(a);
        members.insert(b);
        let mut positions = BTreeMap::new();
        positions.insert(a, [0.0, 0.0, 0.0]);
        positions.insert(b, [0.0, 4.0, 0.0]);
        assert!((span_along(&members, &positions, [0.0, 1.0]) - 4.0).abs() < 1e-12);
        assert!(span_along(&members, &positions, [1.0, 0.0]).abs() < 1e-12);
    }

    #[test]
    fn nfpa_comes_from_the_settings_not_the_header_mirror() {
        // The report/calc limits use `settings.standard`, so the
        // area search must not read the (possibly stale) header copy.
        let mut project = Project::new();
        project.header.standard = "VdS CEA 4001".to_string();
        let settings = crate::setup::PluginSettings {
            standard: crate::setup::Standard::Nfpa,
            ..Default::default()
        };
        project.legacy.insert(
            crate::setup::SETTINGS_KEY.to_string(),
            serde_json::to_value(settings).expect("settings"),
        );
        assert!(is_nfpa(&project));
        let settings = crate::setup::PluginSettings {
            standard: crate::setup::Standard::Vds,
            ..Default::default()
        };
        project.legacy.insert(
            crate::setup::SETTINGS_KEY.to_string(),
            serde_json::to_value(settings).expect("settings"),
        );
        project.header.standard = "NFPA 13".to_string();
        assert!(!is_nfpa(&project));
    }

    #[test]
    fn search_mode_parses_both_directions() {
        assert_eq!(SearchMode::parse(None).expect("default"), SearchMode::Worst);
        assert_eq!(
            SearchMode::parse(Some("best")).expect("best"),
            SearchMode::Best
        );
        assert_eq!(
            SearchMode::parse(Some("worst")).expect("worst"),
            SearchMode::Worst
        );
        assert!(SearchMode::parse(Some("sideways")).is_err());
    }
}
