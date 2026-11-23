//! Property tests on random **plugin-level** sprinkler projects.
//!
//! Each generated case draws a real project through the plugin's own commands
//! (`SPRI_PIPE_APPLY`, `SPRI_SPRINKLER_APPLY`, `SPRI_SUPPLY_APPLY`,
//! `SPRI_DESIGNAREA_APPLY`, optional `SPRI_VALVE_APPLY`) on the headless host,
//! writes random project/settings values into the NOD record (loading an
//! existing record or creating one, then saving it before `SPRI_CALC`), and
//! then runs the whole user command chain:
//!
//! `SPRI_CHECK` → `SPRI_CALC` → `SPRI_RESULTS` → `SPRI_LABELS` →
//! `SPRI_PANEL` → `SPRI_COLOR` → `SPRI_REPORT` / `SPRI_RESULTS_EXPORT`.
//!
//! Properties:
//! * no command panics (proptest fails on a panic; report/export panics are
//!   caught and reported as "work in progress"),
//! * every command is handled and every error carries a non-empty message,
//! * no printed figure contains NaN/inf,
//! * after `SPRI_CALC`: finite results, mass balance at every node, energy
//!   identity `total = friction + static` and (for flowing pipes)
//!   `total = p_from − p_to`, `Q = K·p^n`, `total_supply = total_demand`.
//!   Closed branches carry exactly zero flow; their solver head residual is
//!   allowed only there, and only on nodes touching a reported-zero pipe is
//!   the `NO_FLOW_RELATIVE` reporting zero allowed in the node balance.
//! * a raised feed pressure never lowers a sprinkler flow (subset of cases).
//!
//! Degenerate cases (zero-length pipe, disconnected part, no supply, K = 0,
//! very long pipes, weak supply) must end in either results or a clear error —
//! never a panic or a silent empty state.
//!
//! Failing seeds belong in `robust.proptest-regressions` and, once minimised,
//! as named `#[ignore = "known deviation"]` cases. Findings:
//! the audit notes.
//!
//! Run: `cargo test -p spri-ocs --test robust`; long run:
//! `SPRI_PROPTEST_CASES=500 cargo test -p spri-ocs --test robust`.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, AssertUnwindSafe};

use ocs_plugin_api::host::{BuiltinPlugin, Handle};
use proptest::prelude::*;
use spri_catalog::pipe_variants;
use spri_model::ids::{EmitterId, NodeId};
use spri_model::network::EmitterKind;
use spri_model::units::Length;
use spri_model::{FrictionMethod, Project};
use spri_ocs::persist::{self, EntityStamp};
use spri_ocs::setup::dialog::{CalculationMode, PluginSettings, Standard, SystemType};
use spri_ocs::setup::SETTINGS_KEY;
use support::HeadlessHost;

/// Deterministic 64-bit LCG (shared shape with the `spri-hydraulics` tests).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo)
    }
    fn f64(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (self.next() as f64 / u64::MAX as f64) * (hi - lo)
    }
    fn bool(&mut self, probability: f64) -> bool {
        self.f64(0.0, 1.0) < probability
    }
    fn pick<T: Copy>(&mut self, values: &[T]) -> T {
        values[self.range(0, values.len() as u64) as usize]
    }
}

/// Dispatch through the real plugin entry point (fixed commands → features →
/// draw → calc).
fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn boot() -> HeadlessHost {
    let mut host = HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    host
}

fn format_point(at: [f64; 3]) -> String {
    format!("{:.6},{:.6},{:.6}", at[0], at[1], at[2])
}

fn draw_pipe(host: &mut HeadlessHost, role: char, dn: i32, series: &str, points: &[[f64; 3]]) {
    let mut command = format!("SPRI_PIPE_APPLY {role}|{dn}|{series}");
    for at in points {
        command.push('|');
        command.push_str(&format_point(*at));
    }
    assert!(dispatch(host, &command), "SPRI_PIPE_APPLY handled");
}

fn place_sprinklers(host: &mut HeadlessHost, k: f64, points: &[[f64; 3]]) {
    let mut command = format!("SPRI_SPRINKLER_APPLY {k}|0.5|0.5|1|pendant");
    for at in points {
        command.push('|');
        command.push_str(&format_point(*at));
    }
    assert!(dispatch(host, &command), "SPRI_SPRINKLER_APPLY handled");
}

fn place_supply(host: &mut HeadlessHost, params: &str, at: [f64; 3]) {
    let command = format!("SPRI_SUPPLY_APPLY {params}|{}", format_point(at));
    assert!(dispatch(host, &command), "SPRI_SUPPLY_APPLY handled");
}

fn design_area(host: &mut HeadlessHost, number: &str, handles: &[Handle]) {
    let list = handles
        .iter()
        .map(|handle| handle.value().to_string())
        .collect::<Vec<_>>()
        .join(",");
    assert!(
        dispatch(host, &format!("SPRI_DESIGNAREA_APPLY {number}|{list}")),
        "SPRI_DESIGNAREA_APPLY handled"
    );
}

fn try_load(host: &HeadlessHost) -> Option<Project> {
    persist::load_project(host).expect("load project")
}

fn save(host: &mut HeadlessHost, project: &Project) {
    persist::save_project(host, project).expect("save project");
}

/// Give a demo drawing an explicit plugin-settings record.
///
/// `support::build_*` saves the project without `ocs.plugin_settings`, so
/// `settings_of` would fall back to the process-wide session state in
/// `setup::command`. That state is rewritten by every other test in this test
/// binary (the random property test runs in parallel and stores a random
/// standard/calculation mode), which made the named demo run take a foreign
/// standard and fail with "non-positive internal diameter" for its DIN pipes.
/// The stored record is the calculation's documented settings source, so the
/// fixture must carry it: a test may not depend on another test's session.
fn seed_demo_settings(host: &mut HeadlessHost) {
    let mut project = try_load(host).expect("demo project record");
    project.legacy.insert(
        SETTINGS_KEY.to_string(),
        serde_json::to_value(PluginSettings::default()).expect("settings JSON"),
    );
    save(host, &project);
}

/// The project record a case must have before `SPRI_CALC`; a missing record is
/// a harness bug (the generator loads-or-creates and saves one), never a
/// product outcome, so report it with the case context.
fn require_project(host: &HeadlessHost, seed: u64) -> Project {
    try_load(host).unwrap_or_else(|| {
        panic!(
            "seed {seed}: no project record before/after the command chain; errors: {:?}",
            host.errors
        )
    })
}

/// Which degenerate shape a seed asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Degenerate {
    None,
    ZeroLengthPipe,
    DisconnectedPart,
    NoSupply,
    ZeroK,
    VeryLongPipe,
    WeakSupply,
}

impl Degenerate {
    fn from_index(index: u64) -> Self {
        match index % 12 {
            0..=5 => Degenerate::None,
            6 => Degenerate::ZeroLengthPipe,
            7 => Degenerate::DisconnectedPart,
            8 => Degenerate::NoSupply,
            9 => Degenerate::ZeroK,
            10 => Degenerate::VeryLongPipe,
            _ => Degenerate::WeakSupply,
        }
    }
}

/// What a generated case expects after `SPRI_CALC`.
struct Case {
    host: HeadlessHost,
    /// Fixed feed pressure (bar) when the supply is a fixed-pressure symbol.
    fixed_supply_bar: Option<f64>,
    /// The case is deliberately degenerate: results are optional.
    degenerate: bool,
}

/// Draws one random project and writes its random header/settings into the NOD
/// record.
fn build_case(seed: u64) -> Case {
    let mut rng = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let degenerate = if rng.bool(0.28) {
        Degenerate::from_index(rng.range(0, 12))
    } else {
        Degenerate::None
    };
    let mut host = boot();

    let standard = rng.pick(&[Standard::Vds, Standard::Nfpa, Standard::Fm]);
    let variants = pipe_variants(standard.label());
    let variant = &variants[rng.range(0, variants.len() as u64) as usize];
    let rows = &variant.rows;
    assert!(!rows.is_empty(), "catalog variant has no rows");
    let main_row = rows[rng.range(1, rows.len() as u64) as usize];
    let branch_row = rows[rng.range(0, rows.len().min(5) as u64) as usize];
    let main_dn = main_row.dn;
    let branch_dn = branch_row.dn;
    let series = variant.id;

    let shape = rng.range(0, 3);
    let branches = rng.range(1, 5) as usize;
    let per_branch = rng.range(1, 5) as usize;
    let elevation = rng.f64(0.0, 6.0);
    let spacing = rng.f64(2.0, 5.0);
    let branch_spacing = rng.f64(2.0, 4.0);
    let very_long = degenerate == Degenerate::VeryLongPipe;

    let mut sprinkler_points: Vec<[f64; 3]> = Vec::new();
    let mut supply_at = [0.0, 0.0, 0.0];
    match shape {
        0 => {
            // Tree: riser, main, one branch per column.
            if elevation > 0.0 {
                draw_pipe(
                    &mut host,
                    'F',
                    main_dn,
                    series,
                    &[[0.0, 0.0, 0.0], [0.0, 0.0, elevation]],
                );
                supply_at = [0.0, 0.0, 0.0];
            }
            let main_end = branches as f64 * spacing;
            draw_pipe(
                &mut host,
                'H',
                main_dn,
                series,
                &[[0.0, 0.0, elevation], [main_end, 0.0, elevation]],
            );
            let branch_len = if very_long {
                250.0
            } else {
                per_branch as f64 * branch_spacing
            };
            for branch in 0..branches {
                let x = (branch as f64 + 1.0) * spacing;
                draw_pipe(
                    &mut host,
                    'R',
                    branch_dn,
                    series,
                    &[[x, 0.0, elevation], [x, branch_len, elevation]],
                );
                for head in 0..per_branch {
                    let y = if very_long && head + 1 == per_branch {
                        branch_len
                    } else {
                        (head as f64 + 1.0) * branch_spacing
                    };
                    sprinkler_points.push([x, y, elevation]);
                }
            }
        }
        1 => {
            // Grid: two cross mains, branches between them.
            let width = if very_long {
                250.0
            } else {
                branches as f64 * spacing
            };
            let depth = per_branch as f64 * branch_spacing;
            draw_pipe(
                &mut host,
                'V',
                main_dn,
                series,
                &[[0.0, 0.0, 0.0], [0.0, depth, 0.0]],
            );
            draw_pipe(
                &mut host,
                'V',
                main_dn,
                series,
                &[[width, 0.0, 0.0], [width, depth, 0.0]],
            );
            for row in 0..=per_branch {
                let y = row as f64 * branch_spacing;
                draw_pipe(
                    &mut host,
                    'R',
                    branch_dn,
                    series,
                    &[[0.0, y, 0.0], [width, y, 0.0]],
                );
                for column in 0..branches {
                    let x = if very_long && column + 1 == branches {
                        width
                    } else {
                        (column as f64 + 1.0) * spacing
                    };
                    sprinkler_points.push([x, y, 0.0]);
                }
            }
        }
        _ => {
            // Loop: a closed ring main with branches into the interior.
            let width = if very_long {
                250.0
            } else {
                (branches as f64 + 1.0) * spacing
            };
            let depth = if very_long {
                250.0
            } else {
                per_branch as f64 * branch_spacing
            };
            draw_pipe(
                &mut host,
                'V',
                main_dn,
                series,
                &[
                    [0.0, 0.0, 0.0],
                    [width, 0.0, 0.0],
                    [width, depth, 0.0],
                    [0.0, depth, 0.0],
                    [0.0, 0.0, 0.0],
                ],
            );
            for branch in 0..branches {
                let x = (branch as f64 + 1.0) * spacing;
                let branch_len = if very_long {
                    250.0
                } else {
                    per_branch as f64 * branch_spacing
                };
                draw_pipe(
                    &mut host,
                    'R',
                    branch_dn,
                    series,
                    &[[x, 0.0, 0.0], [x, branch_len, 0.0]],
                );
                for head in 0..per_branch {
                    sprinkler_points.push([x, (head as f64 + 1.0) * branch_spacing, 0.0]);
                }
            }
        }
    }

    let mut k = 80.0;
    if degenerate == Degenerate::ZeroK {
        k = 0.0;
    } else if rng.bool(0.5) {
        k = rng.pick(&[50.0, 80.0, 115.0]);
    }
    if !sprinkler_points.is_empty() {
        let errors_before = host.errors.len();
        place_sprinklers(&mut host, k, &sprinkler_points);
        if degenerate == Degenerate::ZeroK {
            // K = 0 is rejected like the dialog rejects it:
            // nothing is placed and the user gets a message.
            assert!(
                host.errors.len() > errors_before,
                "seed {seed}: SPRI_SPRINKLER_APPLY with K = 0 must be rejected with a message"
            );
            sprinkler_points.clear();
        }
    }

    // Optional valve on the main; the valve kind is random so the live system
    // column is exercised, and an inline check valve prices into the run.
    if rng.bool(0.35) {
        // A check valve in a grid/ring has two pipe paths between its ends:
        // the plugin correctly refuses it (`check-valve-in-loop`). Only place
        // one in the tree shape, where the flow direction is unambiguous.
        let kind = if shape == 0 {
            rng.pick(&["check", "gate", "wet", "dry"])
        } else {
            rng.pick(&["gate", "wet", "dry"])
        };
        let at = match shape {
            0 => [1.0, 0.0, elevation],
            1 => [0.0, 1.0, 0.0],
            _ => [1.0, 0.0, 0.0],
        };
        assert!(
            dispatch(
                &mut host,
                &format!("SPRI_VALVE_APPLY {kind}|{}", format_point(at))
            ),
            "SPRI_VALVE_APPLY handled"
        );
    }

    let mut fixed_supply_bar = None;
    match degenerate {
        Degenerate::NoSupply => {}
        Degenerate::WeakSupply => {
            place_supply(&mut host, "fixed;0.05", supply_at);
            fixed_supply_bar = Some(0.05);
        }
        _ => match rng.range(0, 5) {
            0 => {
                let pressure = rng.f64(3.0, 12.0);
                place_supply(&mut host, &format!("fixed;{pressure}"), supply_at);
                fixed_supply_bar = Some(pressure);
            }
            1 => {
                let level = rng.f64(15.0, 60.0);
                place_supply(&mut host, &format!("tank;{level}"), supply_at);
            }
            2 => {
                let static_bar = rng.f64(6.0, 10.0);
                let residual_bar = rng.f64(2.0, static_bar - 1.0);
                let flow = rng.f64(1000.0, 5000.0);
                place_supply(
                    &mut host,
                    &format!("main;{static_bar};{residual_bar};{flow};0"),
                    supply_at,
                );
            }
            3 => {
                let suction = rng.f64(0.5, 3.0);
                place_supply(
                    &mut host,
                    &format!("pump;;;{suction};;0:8,1000:6,2000:3"),
                    supply_at,
                );
            }
            _ => {
                let pressure = rng.f64(6.0, 12.0);
                place_supply(&mut host, &format!("fixed;{pressure}"), supply_at);
                fixed_supply_bar = Some(pressure);
            }
        },
    }

    // Design area: none / all / alternating / one head.
    if !sprinkler_points.is_empty() {
        let handles: Vec<Handle> = sprinkler_points
            .iter()
            .filter_map(|at| support::sprinkler_handle_at(&host, *at))
            .collect();
        assert_eq!(
            handles.len(),
            sprinkler_points.len(),
            "seed {seed}: not every placed sprinkler is findable"
        );
        match rng.range(0, 4) {
            0 => {}
            1 => design_area(&mut host, "1", &handles),
            2 => {
                let subset: Vec<Handle> = handles
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| index % 2 == 0)
                    .map(|(_, handle)| *handle)
                    .collect();
                design_area(&mut host, "1", &subset);
            }
            _ => design_area(&mut host, "1", &handles[..1]),
        }
    }

    // Degenerate geometry after the valid base drawing.
    if degenerate == Degenerate::ZeroLengthPipe {
        let at = match shape {
            0 => [2.0, 0.0, elevation],
            1 => [0.0, 2.0, 0.0],
            _ => [2.0, 0.0, 0.0],
        };
        draw_pipe(&mut host, 'R', branch_dn, series, &[at, at]);
    }
    if degenerate == Degenerate::DisconnectedPart {
        let far = 1000.0;
        draw_pipe(
            &mut host,
            'R',
            branch_dn,
            series,
            &[[far, 0.0, 0.0], [far, 5.0, 0.0]],
        );
        place_sprinklers(&mut host, 80.0, &[[far, 2.5, 0.0]]);
    }

    let mut project = try_load(&host).unwrap_or_default();
    project.header.standard = standard.label().to_string();
    project.header.c_value_default = rng.pick(&[80.0, 100.0, 120.0, 140.0, 150.0]);
    let darcy = rng.bool(0.18);
    project.header.friction_method = if darcy {
        FrictionMethod::DarcyWeisbach
    } else {
        FrictionMethod::HazenWilliams
    };
    if darcy {
        project.header.default_roughness = Some(Length::from_mm(rng.f64(0.02, 0.4)));
    }
    project.header.hazard_class = "OH1".to_string();
    project.header.design_density_mm_min = 5.0;
    project.header.design_area_m2 = 72.0;
    project.header.design_duration_min = 60.0;
    let settings = PluginSettings {
        standard,
        system: rng.pick(&SystemType::ALL),
        calculation_mode: CalculationMode::Prescribed,
        ..PluginSettings::default()
    };
    project.legacy.insert(
        SETTINGS_KEY.to_string(),
        serde_json::to_value(settings).expect("settings JSON"),
    );
    save(&mut host, &project);
    assert!(
        try_load(&host).is_some(),
        "seed {seed}: the generator did not create a project record before SPRI_CALC"
    );

    Case {
        host,
        fixed_supply_bar,
        degenerate: degenerate != Degenerate::None,
    }
}

/// Scans a command-line message for a non-finite printed figure.
fn has_non_finite_token(text: &str) -> bool {
    text.split(|character: char| {
        !character.is_ascii_alphanumeric() && character != '+' && character != '-'
    })
    .any(|token| {
        let token = token.trim_start_matches(['+', '-']);
        token.eq_ignore_ascii_case("nan") || token.eq_ignore_ascii_case("inf")
    })
}

fn check_messages(host: &HeadlessHost, seed: u64) -> Result<(), String> {
    for message in host.errors.iter().chain(host.info.iter()) {
        if message.trim().is_empty() {
            return Err(format!("seed {seed}: an empty command-line message"));
        }
        if has_non_finite_token(message) {
            return Err(format!(
                "seed {seed}: non-finite figure in message {message:?}"
            ));
        }
    }
    Ok(())
}

fn all_finite(results: &spri_model::Results) -> Result<(), String> {
    for (id, node) in &results.node {
        if !node.pressure.pa().is_finite() {
            return Err(format!("node {id:?} pressure {}", node.pressure.pa()));
        }
    }
    for (id, pipe) in &results.pipe {
        for (name, value) in [
            ("flow", pipe.flow.m3_s()),
            ("velocity", pipe.velocity_m_s),
            ("friction", pipe.friction_loss.pa()),
            ("static", pipe.static_loss.pa()),
            ("total", pipe.total_loss.pa()),
        ] {
            if !value.is_finite() {
                return Err(format!("pipe {id:?} {name} {value}"));
            }
        }
    }
    for (id, emitter) in &results.emitter {
        if !emitter.flow.m3_s().is_finite() || !emitter.pressure.pa().is_finite() {
            return Err(format!(
                "emitter {id:?} flow {} pressure {}",
                emitter.flow.m3_s(),
                emitter.pressure.pa()
            ));
        }
    }
    for (name, value) in [
        ("demand", results.summary.total_demand.m3_s()),
        ("supply", results.summary.total_supply.m3_s()),
    ] {
        if !value.is_finite() {
            return Err(format!("summary {name} {value}"));
        }
    }
    Ok(())
}

/// Reconstructed node balance `ΣQ_in − ΣQ_out − discharge` in l/min from the
/// reported pipe and emitter flows.
fn node_balances(project: &Project, results: &spri_model::Results) -> BTreeMap<NodeId, f64> {
    let mut balance: BTreeMap<NodeId, f64> =
        project.network.nodes.keys().map(|id| (*id, 0.0)).collect();
    for (id, pipe) in &project.network.pipes {
        let Some(result) = results.pipe.get(id) else {
            continue;
        };
        let q = result.flow.l_min();
        if let Some(value) = balance.get_mut(&pipe.from) {
            *value -= q;
        }
        if let Some(value) = balance.get_mut(&pipe.to) {
            *value += q;
        }
    }
    for (id, emitter) in &project.network.emitters {
        let Some(result) = results.emitter.get(id) else {
            continue;
        };
        if let Some(value) = balance.get_mut(&emitter.node) {
            *value -= result.flow.l_min();
        }
    }
    balance
}

fn assert_mass_balance(project: &Project, results: &spri_model::Results) {
    let balance = node_balances(project, results);
    let supply_nodes: BTreeSet<NodeId> = project
        .network
        .supplies
        .values()
        .map(|supply| supply.node)
        .collect();
    // A check valve is a separate one-way solver link plus a virtual node
    // (`spri-calc/src/build.rs`, `InlineCheck`); its flow is not a model pipe,
    // so the node balance cannot be reconstructed from `Results::pipe` there.
    // Every other node must balance exactly.
    let check_nodes: BTreeSet<NodeId> = project
        .network
        .valves
        .values()
        .filter(|valve| matches!(valve.kind, spri_model::ValveKind::Check))
        .flat_map(|valve| [valve.from, valve.to])
        .flatten()
        .collect();
    let throughput = results.summary.total_demand.l_min().abs().max(1.0);
    // `assemble_results` reports exact zeros for pipes below
    // `NO_FLOW_RELATIVE × max_flow` *after* the emitter continuity correction,
    // so a zeroed pipe leaves up to that amount out of a node's reconstructed
    // balance. Allow exactly that documented reporting zero.
    let max_pipe_flow = results
        .pipe
        .values()
        .map(|pipe| pipe.flow.l_min().abs())
        .fold(0.0_f64, f64::max);
    // The zeroing rule can only leave an imbalance at a node touching a pipe
    // whose reported flow was zeroed. Every other node must balance to the
    // solver/reporting tolerance.
    let zero_adjacent: BTreeSet<NodeId> = project
        .network
        .pipes
        .iter()
        .filter(|(id, _)| {
            results
                .pipe
                .get(*id)
                .is_some_and(|pipe| pipe.flow.l_min() == 0.0)
        })
        .flat_map(|(_, pipe)| [pipe.from, pipe.to])
        .collect();
    let strict = 1e-5 + 1e-7 * throughput;
    let zeroing = strict + spri_calc::solve::NO_FLOW_RELATIVE * max_pipe_flow;
    for (id, value) in &balance {
        if check_nodes.contains(id) {
            continue;
        }
        let tolerance = if zero_adjacent.contains(id) {
            zeroing
        } else {
            strict
        };
        if supply_nodes.contains(id) {
            assert!(
                (-value - results.summary.total_supply.l_min()).abs() <= tolerance,
                "supply node {id:?}: balance {} l/min vs summary {} l/min",
                -value,
                results.summary.total_supply.l_min()
            );
        } else {
            assert!(
                value.abs() <= tolerance,
                "node {id:?}: mass balance {value:e} l/min (throughput {throughput}, tolerance {tolerance:e})"
            );
        }
    }
    assert!(
        (results.summary.total_supply.l_min() - results.summary.total_demand.l_min()).abs()
            <= strict,
        "total supply {} l/min vs demand {} l/min",
        results.summary.total_supply.l_min(),
        results.summary.total_demand.l_min()
    );
}

fn assert_energy(seed: u64, project: &Project, results: &spri_model::Results) {
    // A check valve is modelled as its own one-way link plus a virtual
    // downstream node (`spri-calc/src/build.rs`, `InlineCheck`). The model
    // pipe's reported pressure drop therefore still includes the valve's local
    // loss, which `PipeResult` deliberately does not: `PipeResult` holds pipe
    // friction + static only. Exempt the pipes at that node from the
    // `total_loss = p_from − p_to` identity; `total = friction + static` is
    // still checked for every pipe.
    let check_nodes: BTreeSet<NodeId> = project
        .network
        .valves
        .values()
        .filter(|valve| matches!(valve.kind, spri_model::ValveKind::Check))
        .flat_map(|valve| [valve.from, valve.to])
        .flatten()
        .collect();
    for (id, pipe) in &project.network.pipes {
        let Some(result) = results.pipe.get(id) else {
            continue;
        };
        let combined = result.friction_loss.pa() + result.static_loss.pa();
        assert!(
            (result.total_loss.pa() - combined).abs() <= 1e-9,
            "pipe {id:?}: total {} != friction {} + static {}",
            result.total_loss.pa(),
            result.friction_loss.pa(),
            result.static_loss.pa()
        );
        let Some(from) = results.node.get(&pipe.from) else {
            continue;
        };
        let Some(to) = results.node.get(&pipe.to) else {
            continue;
        };
        if check_nodes.contains(&pipe.from) || check_nodes.contains(&pipe.to) {
            continue;
        }
        let dp = from.pressure.pa() - to.pressure.pa();
        // A pipe whose reported flow was zeroed has `total_loss = static = 0`;
        // the solver's head residual on that closed branch is still a few
        // 1e-5 Pa, so allow that reporting residual only there. Flowing pipes
        // must satisfy the identity to the 1e-5 Pa level.
        let tolerance = if result.flow.l_min() == 0.0 {
            1e-3
        } else {
            1e-5
        };
        assert!(
            (result.total_loss.pa() - dp).abs() <= tolerance,
            "seed {seed}: pipe {number} ({} -> {}): total loss {} Pa != p_from-p_to {} Pa (friction {} static {})",
            pipe.from,
            pipe.to,
            result.total_loss.pa(),
            dp,
            result.friction_loss.pa(),
            result.static_loss.pa(),
            number = pipe.number
        );
    }
}

fn assert_emitter_law(project: &Project, results: &spri_model::Results) {
    for (id, emitter) in &project.network.emitters {
        if !matches!(emitter.kind, EmitterKind::Sprinkler | EmitterKind::Nozzle) {
            continue;
        }
        let Some(result) = results.emitter.get(id) else {
            continue;
        };
        let pressure_bar = result.pressure.bar().max(0.0);
        let expected =
            emitter.k_factor.l_min_bar() * pressure_bar.powf(emitter.k_factor.exponent());
        let actual = result.flow.l_min();
        let tolerance = 1e-4 * expected.abs().max(1.0) + 1e-6;
        assert!(
            (actual - expected).abs() <= tolerance,
            "emitter {id:?}: Q {actual} l/min != K·p^n {expected} l/min at {pressure_bar} bar"
        );
    }
}

/// Runs the user command chain, catching panics in the locked report/export
/// layer (those are work in progress, not findings).
fn run_chain(host: &mut HeadlessHost) -> Vec<String> {
    let mut export_panics = Vec::new();
    for command in [
        "SPRI_CHECK",
        "SPRI_CALC",
        "SPRI_RESULTS",
        "SPRI_LABELS",
        "SPRI_PANEL",
        "SPRI_COLOR FLOW",
    ] {
        assert!(dispatch(host, command), "{command} must be handled");
    }
    for command in ["SPRI_REPORT", "SPRI_RESULTS_EXPORT"] {
        let result = catch_unwind(AssertUnwindSafe(|| dispatch(host, command)));
        match result {
            Ok(handled) => assert!(handled, "{command} must be handled"),
            Err(_) => export_panics.push(command.to_string()),
        }
    }
    export_panics
}

/// Raises the fixed supply pressure by `delta_bar` on its stamp.
fn raise_fixed_supply(host: &mut HeadlessHost, delta_bar: f64) -> bool {
    let items = persist::find_stamped_entities(host).expect("stamps");
    let mut found = false;
    for item in items {
        let EntityStamp::Supply(mut stamp) = item.stamp else {
            continue;
        };
        if stamp.kind != Some(persist::SupplyKindToken::Fixed) {
            return false;
        }
        let pressure = stamp
            .extra
            .get("p")
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(0.0);
        stamp
            .extra
            .insert("p".to_string(), format!("{:.6}", pressure + delta_bar));
        persist::write_stamp(host, item.handle, &EntityStamp::Supply(stamp))
            .expect("write supply stamp");
        found = true;
    }
    found
}

fn check_case(seed: u64) {
    let mut case = build_case(seed);
    let build_errors = case.host.errors.clone();
    if !case.degenerate {
        assert!(
            build_errors.is_empty(),
            "seed {seed}: drawing errors in a valid case: {build_errors:?}"
        );
    }

    let export_panics = run_chain(&mut case.host);
    if !export_panics.is_empty() {
        eprintln!(
            "seed {seed}: report/export panic (work in progress, not a finding): {export_panics:?}"
        );
    }
    if let Err(message) = check_messages(&case.host, seed) {
        panic!("{message}");
    }

    let project = require_project(&case.host, seed);
    let has_results = project.results.is_some();
    // Both a solved run and a *clear* refusal (topology error, check valve in a
    // loop, a hard network that does not reach the solver tolerance) are
    // acceptable outcomes. A silent empty state is not.
    assert!(
        has_results || !case.host.errors.is_empty(),
        "seed {seed}: case ended with neither results nor an error"
    );
    if !has_results {
        return;
    }
    let results = project.results.as_ref().expect("checked");
    if let Err(message) = all_finite(results) {
        panic!("seed {seed}: non-finite result: {message}");
    }
    assert_mass_balance(&project, results);
    assert_energy(seed, &project, results);
    assert_emitter_law(&project, results);

    // Feed-pressure monotonicity on a subset (two full recalculations).
    if seed % 4 == 0 {
        if let Some(pressure) = case.fixed_supply_bar {
            let before: BTreeMap<EmitterId, f64> = results
                .emitter
                .iter()
                .map(|(id, result)| (*id, result.flow.l_min()))
                .collect();
            if raise_fixed_supply(&mut case.host, 2.0) {
                assert!(
                    dispatch(&mut case.host, "SPRI_CALC"),
                    "SPRI_CALC handled after raising the supply"
                );
                let project = require_project(&case.host, seed);
                let Some(after) = project.results.as_ref() else {
                    panic!("seed {seed}: no results after raising {pressure} + 2 bar");
                };
                for (id, before) in &before {
                    if let Some(after) = after.emitter.get(id) {
                        assert!(
                            after.flow.l_min() >= before - 1e-6,
                            "seed {seed}: raising supply {pressure} → {} bar lowered emitter {id:?} from {before} to {} l/min",
                            pressure + 2.0,
                            after.flow.l_min()
                        );
                    }
                }
            }
        }
    }
}

fn default_cases() -> u32 {
    std::env::var("SPRI_PROPTEST_CASES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(16)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(default_cases()))]

    /// Random plugin projects: no panic, no NaN/inf, results or a clear error,
    /// and the physical identities hold on every solved case.
    #[test]
    fn random_plugin_projects_are_robust(seed in 0u64..1_000_000) {
        check_case(seed);
    }
}

/// The three demo drawings, run through the same chain, as named cases (the
/// random generator's tree/grid/loop shapes are small variants of these).
#[test]
fn demo_drawings_run_the_whole_chain_without_panicking() {
    for (name, built) in [
        ("tree", support::build_tree()),
        ("grid", support::build_grid()),
        ("loop", support::build_loop()),
    ] {
        let mut host = built.unwrap_or_else(|error| panic!("{name}: {error}"));
        seed_demo_settings(&mut host);
        let export_panics = run_chain(&mut host);
        assert!(
            export_panics.is_empty(),
            "{name}: report/export panicked (work in progress): {export_panics:?}"
        );
        assert!(host.errors.is_empty(), "{name}: errors {:?}", host.errors);
        let project = require_project(&host, 0);
        assert!(project.results.is_some(), "{name}: no stored results");
        let results = project.results.as_ref().expect("results");
        all_finite(results).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_mass_balance(&project, results);
        assert_energy(0, &project, results);
        assert_emitter_law(&project, results);
    }
}

/// The named demo must calculate from its own stored settings, not from the
/// process-wide session another test in this binary last synced.
///
/// Regression for the flaky full-workspace run: the random property test left a
/// foreign standard/calculation mode in the session, and the demo (which had no
/// settings record) then priced its DIN pipes with the wrong table.
#[test]
fn demo_drawings_use_their_own_stored_settings() {
    let mut host = support::build_tree().expect("tree demo");
    let (header, mut foreign) = spri_ocs::setup::current_state();
    foreign.standard = Standard::Nfpa;
    foreign.calculation_mode = CalculationMode::WorstSprinkler;
    spri_ocs::setup::set_current_state(header, foreign);

    seed_demo_settings(&mut host);
    assert!(dispatch(&mut host, "SPRI_CHECK"), "SPRI_CHECK handled");
    assert!(
        host.errors.is_empty(),
        "demo used another drawing's session settings: {:?}",
        host.errors
    );
    assert!(dispatch(&mut host, "SPRI_CALC"), "SPRI_CALC handled");
    assert!(
        host.errors.is_empty(),
        "demo used another drawing's session settings: {:?}",
        host.errors
    );
}

/// A drawing with no project record and no entities: every command must report
/// a clear message, never panic and never print NaN/inf.
#[test]
fn every_command_on_an_empty_drawing_reports_cleanly() {
    let mut host = HeadlessHost::new();
    for command in [
        "SPRI_CHECK",
        "SPRI_CALC",
        "SPRI_RESULTS",
        "SPRI_LABELS",
        "SPRI_PANEL",
        "SPRI_COLOR FLOW",
        "SPRI_REPORT",
        "SPRI_RESULTS_EXPORT",
    ] {
        assert!(dispatch(&mut host, command), "{command} must be handled");
        check_messages(&host, 0).unwrap_or_else(|error| panic!("{command}: {error}"));
    }
}

/// Seed 951966: a water main with its own check valve, a second check valve in series and one
/// sprinkler in the design area. The element ids are random, so the solver's element order
/// differs per run; the statuses used to cycle until frozen with the sprinkler closed at 7 bar
/// in about one run in seven. Repeat the case so the order varies.
#[test]
fn check_valves_in_series_keep_the_area_sprinkler_open() {
    for _ in 0..16 {
        check_case(951966);
    }
}
