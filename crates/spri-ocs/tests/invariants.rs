//! An independent first-principles checker of every number
//! `SPRI_CALC` stores.
//!
//! The checker lives in [`check`] (next to this file). It rebuilds each pipe's
//! hydraulic length from the pipe's fittings and the project's own
//! equivalent-length table, re-resolves the inner diameter, applies the
//! standard Hazen–Williams law `Δp = 6.05e5·L·Q^1.85/(C^1.85·d^4.87)`, the
//! static head `ρgΔz`, the emitter law `Q = K·p^n`, the velocity `Q/A` and the
//! pump curve — with its own arithmetic, never `spri-calc`/`spri-hydraulics` —
//! and compares with the stored `Project::results`.
//!
//! Run the synthetic suite:
//!
//! ```text
//! cargo test -p spri-ocs --test invariants
//! ```

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

#[path = "invariants/check.rs"]
mod check;

use std::collections::{BTreeMap, BTreeSet};

use ocs_plugin_api::host::{BuiltinPlugin, Handle};
use spri_model::network::SupplyKind;
use spri_model::{NodeId, Pressure, Project, Supply, SupplyId};
use spri_ocs::calc::{export_formats, ReportMeta};
use spri_ocs::persist::{self, EntityStamp};

use check::{hw_loss_bar, Ctx, Issue};
use support::HeadlessHost;

// ---------------------------------------------------------------------------
// Infrastructure
// ---------------------------------------------------------------------------

fn dispatch(host: &mut HeadlessHost, command: &str) -> Result<(), String> {
    let before = host.errors.len();
    if !spri_ocs::draw::dispatch(host, command) && !spri_ocs::calc::dispatch(host, command) {
        return Err(format!("unhandled plugin command {command:?}"));
    }
    let errors = host.errors[before..].join("; ");
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn boot() -> HeadlessHost {
    let mut host = HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    host
}

fn load(host: &HeadlessHost) -> Project {
    persist::load_project(host)
        .expect("load project")
        .expect("project record")
}

fn save(host: &mut HeadlessHost, project: &Project) {
    persist::save_project(host, project).expect("save project");
}

fn point(point: [f64; 3]) -> String {
    format!("{:.6},{:.6},{:.6}", point[0], point[1], point[2])
}

/// `SPRI_PIPE_APPLY role|dn|series|p1|p2|…`
fn pipe(host: &mut HeadlessHost, role: &str, dn: i32, points: &[[f64; 3]]) -> Result<(), String> {
    let mut command = format!("SPRI_PIPE_APPLY {role}|{dn}|DIN");
    for p in points {
        command.push('|');
        command.push_str(&point(*p));
    }
    dispatch(host, &command)
}

/// `SPRI_SPRINKLER_APPLY K|p_min|?|active|kind|p…`
fn sprinklers(
    host: &mut HeadlessHost,
    k: f64,
    p_min: f64,
    points: &[[f64; 3]],
) -> Result<(), String> {
    let mut command = format!("SPRI_SPRINKLER_APPLY {k}|{p_min}|{p_min}|1|pendant");
    for p in points {
        command.push('|');
        command.push_str(&point(*p));
    }
    dispatch(host, &command)
}

fn emitter_handles(host: &HeadlessHost) -> Vec<Handle> {
    host.doc
        .entities()
        .filter_map(|entity| {
            if matches!(
                persist::read_stamp(host, entity.common().handle),
                Ok(Some(EntityStamp::Emitter(_)))
            ) {
                Some(entity.common().handle)
            } else {
                None
            }
        })
        .collect()
}

fn design_area(host: &mut HeadlessHost, number: &str, handles: &[Handle]) -> Result<(), String> {
    let list = handles
        .iter()
        .map(|handle| handle.value().to_string())
        .collect::<Vec<_>>()
        .join(",");
    dispatch(host, &format!("SPRI_DESIGNAREA_APPLY {number}|{list}"))
}

/// Write the fixed-pressure supply into the project record (the stamp alone is
/// not authoritative, exactly like the support builders do).
fn fixed_supply(host: &mut HeadlessHost, bar: f64) -> Result<(), String> {
    dispatch(
        host,
        &format!("SPRI_SUPPLY_APPLY {bar}|{}", point([0.0, 0.0, 0.0])),
    )?;
    let id: SupplyId = host
        .doc
        .entities()
        .find_map(
            |entity| match persist::read_stamp(host, entity.common().handle) {
                Ok(Some(EntityStamp::Supply(stamp))) => Some(stamp.id),
                _ => None,
            },
        )
        .ok_or("supply stamp missing")?;
    let mut project = load(host);
    let node = project
        .network
        .nodes
        .values()
        .next()
        .map(|node| node.id)
        .unwrap_or_else(NodeId::new);
    let mut supply = Supply::new(id, "E0", node);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(bar));
    project.network.insert_supply(supply);
    save(host, &project);
    Ok(())
}

/// Run the plugin's calculation for one design-area index and return the
/// stored project.
fn solve(host: &mut HeadlessHost, area_index: usize) -> Project {
    let plugin = spri_ocs::SpriPlugin::new();
    host.errors.clear();
    assert!(
        plugin.dispatch(host, &format!("SPRI_CALC_APPLY {area_index}")),
        "SPRI_CALC_APPLY dispatched"
    );
    assert!(
        host.errors.is_empty(),
        "SPRI_CALC_APPLY {area_index} errors: {:?}",
        host.errors
    );
    let project = load(host);
    assert!(project.results.is_some(), "results stored");
    project
}

/// Full synthetic fixture: one pipe run, one sprinkler at the end, a design
/// area and a fixed supply.
fn single_branch(
    supply_bar: f64,
    pipe_m: f64,
    dn: i32,
    z_start: f64,
    z_end: f64,
) -> (HeadlessHost, Project) {
    let mut host = boot();
    pipe(
        &mut host,
        "Z",
        dn,
        &[[0.0, 0.0, z_start], [pipe_m, 0.0, z_end]],
    )
    .expect("pipe");
    sprinklers(&mut host, 80.0, 0.5, &[[pipe_m, 0.0, z_end]]).expect("sprinkler");
    let handles = emitter_handles(&host);
    design_area(&mut host, "1", &handles).expect("area");
    fixed_supply(&mut host, supply_bar).expect("supply");
    let project = solve(&mut host, 0);
    (host, project)
}

fn assert_no_violations(project: &Project, drawing: &str, expected_area: &str) {
    let ctx = Ctx {
        drawing: drawing.to_string(),
        area: expected_area.to_string(),
    };
    let report = check::audit(project, &ctx);
    if !report.issues.is_empty() {
        let mut text = String::new();
        for issue in &report.issues {
            text.push_str(&format!(
                "  [{}] {}: expected {}, stored {} — {}\n",
                issue.clause, issue.element, issue.expected, issue.stored, issue.cause
            ));
        }
        panic!("{drawing}: {} violation(s):\n{text}", report.issues.len());
    }
    assert!(
        report.tallies.iter().any(|t| t.checked > 0),
        "{drawing}: the checker checked nothing"
    );
}

/// The one pipe whose `from` is the supply node (or the only pipe).
fn feed_pipe(project: &Project) -> &spri_model::network::Pipe {
    if let Some(supply) = project.network.supplies.values().next() {
        if let Some(pipe) = project
            .network
            .pipes
            .values()
            .find(|pipe| pipe.from == supply.node || pipe.to == supply.node)
        {
            return pipe;
        }
    }
    project.network.pipes.values().next().expect("a pipe")
}

fn emitter_result(project: &Project) -> (f64, f64) {
    let results = project.results.as_ref().expect("results");
    let (_, result) = results.emitter.iter().next().expect("one emitter result");
    (result.pressure.bar(), result.flow.l_min())
}

// ---------------------------------------------------------------------------
// Synthetic case 1: a single pipe, closed-form pressure/flow
// ---------------------------------------------------------------------------

#[test]
fn synthetic_single_pipe_matches_hand_calculation() {
    // Supply 5 bar → 10 m DN50 (EN 10255 medium d = 53.1 mm, C = 120) → one K80 sprinkler at
    // the same elevation.  Q = 80·√p and p = 5 − 6.05e5·10·Q^1.85/(120^1.85·53^4.87).
    let (_, project) = single_branch(5.0, 10.0, 50, 0.0, 0.0);
    let (d_mm, c, length) = {
        let pipe = feed_pipe(&project);
        assert_eq!(pipe.nominal_dn, 50);
        assert_eq!(pipe.length.m(), 10.0, "model length in metres");
        let d = check::inner_diameter_mm(&project, pipe).expect("diameter");
        assert!(
            (d - 53.1).abs() < 1e-9,
            "DN50 EN 10255 medium bore is 53.10 mm (60.3 − 2×3.6), got {d}"
        );
        (d, check::c_factor(&project, pipe), pipe.length.m())
    };
    assert!((c - 120.0).abs() < 1e-9, "default C is 120, got {c}");

    // Fixed-point solution of p = 5 − Δp(80√p).
    let mut p = 4.0f64;
    for _ in 0..200 {
        let q = 80.0 * p.sqrt();
        let next = 5.0 - hw_loss_bar(length, q, c, d_mm);
        if (next - p).abs() < 1e-13 {
            p = next;
            break;
        }
        p = next;
    }
    let q_hand = 80.0 * p.sqrt();
    let (p_stored, q_stored) = emitter_result(&project);
    // The engine uses the compatibility flow constant 0.00074942 instead of
    // the exact 6.05e5^-1/1.85 (3.6 ppm in flow, 6.6 ppm in loss),
    // so the hand value is asserted to 0.01 %, well inside the 0.5 % task bound.
    assert!(
        (p_stored - p).abs() < p * 1e-4,
        "head pressure hand {p:.9} bar vs stored {p_stored:.9}"
    );
    assert!(
        (q_stored - q_hand).abs() < q_hand * 1e-4,
        "sprinkler flow hand {q_hand:.6} l/min vs stored {q_stored:.6}"
    );
    // The friction the checker rebuilds matches the stored one to the same bound.
    let result = &project.results.as_ref().unwrap().pipe[&feed_pipe(&project).id];
    let hand_friction = hw_loss_bar(length, q_stored, c, d_mm);
    assert!(
        (result.friction_loss.bar() - hand_friction).abs() < hand_friction * 1e-4,
        "stored friction {:?} vs hand {:?}",
        result.friction_loss.bar(),
        hand_friction
    );
    println!(
        "single pipe: hand p {p:.6} bar Q {q_hand:.4} l/min; stored p {p_stored:.6} bar Q {q_stored:.4} l/min"
    );
    assert_no_violations(&project, "synthetic single pipe", "1");
}

// ---------------------------------------------------------------------------
// Synthetic case 2: a tee splits equally
// ---------------------------------------------------------------------------

#[test]
fn synthetic_tee_splits_the_flow_equally() {
    let mut host = boot();
    pipe(&mut host, "Z", 50, &[[0.0, 0.0, 0.0], [5.0, 0.0, 0.0]]).expect("main");
    pipe(&mut host, "V", 32, &[[5.0, 0.0, 0.0], [5.0, 4.0, 0.0]]).expect("branch 1");
    pipe(&mut host, "V", 32, &[[5.0, 0.0, 0.0], [5.0, -4.0, 0.0]]).expect("branch 2");
    sprinklers(&mut host, 80.0, 0.5, &[[5.0, 4.0, 0.0], [5.0, -4.0, 0.0]]).expect("sprinklers");
    let handles = emitter_handles(&host);
    design_area(&mut host, "1", &handles).expect("area");
    fixed_supply(&mut host, 5.0).expect("supply");
    let project = solve(&mut host, 0);

    // The two paths are geometrically symmetric: every hydraulic length and
    // every diameter on the two branches is equal, so the split must be 50/50.
    let branch_flows: Vec<f64> = project
        .network
        .pipes
        .values()
        .filter(|pipe| pipe.nominal_dn == 32)
        .map(|pipe| {
            project.results.as_ref().unwrap().pipe[&pipe.id]
                .flow
                .l_min()
        })
        .collect();
    assert_eq!(branch_flows.len(), 2);
    let (a, b) = (branch_flows[0], branch_flows[1]);
    assert!(
        (a - b).abs() < 1e-6f64.max(a.abs() * 1e-6),
        "symmetric tee split {a:.6} vs {b:.6} l/min"
    );
    // And the total is exactly the two sprinkler flows.
    let emitters: f64 = project
        .results
        .as_ref()
        .unwrap()
        .emitter
        .values()
        .map(|r| r.flow.l_min())
        .sum();
    let main = project
        .results
        .as_ref()
        .unwrap()
        .pipe
        .values()
        .map(|r| r.flow.l_min())
        .fold(0.0f64, |sum, q| sum.max(q));
    assert!(
        (main - emitters).abs() < 1e-6,
        "supply flow {main:.6} vs emitter sum {emitters:.6} l/min"
    );
    println!("tee: branch flows {a:.4} / {b:.4} l/min; main {main:.4} = emitter sum {emitters:.4}");
    assert_no_violations(&project, "synthetic tee", "1");
}

// ---------------------------------------------------------------------------
// Synthetic case 3: a loop with a closed-form split
// ---------------------------------------------------------------------------

#[test]
fn synthetic_loop_split_follows_the_closed_form() {
    let mut host = boot();
    // Two parallel paths from A to B, different DN: path 1 straight (10 m),
    // path 2 via an offset bend (5 + 11.18 + 5 m).
    pipe(&mut host, "V", 50, &[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]]).expect("path 1");
    pipe(
        &mut host,
        "V",
        32,
        &[
            [0.0, 0.0, 0.0],
            [0.0, 5.0, 0.0],
            [10.0, 5.0, 0.0],
            [10.0, 0.0, 0.0],
        ],
    )
    .expect("path 2");
    // B onward to one sprinkler.
    pipe(&mut host, "Z", 50, &[[10.0, 0.0, 0.0], [15.0, 0.0, 0.0]]).expect("tail");
    sprinklers(&mut host, 80.0, 0.5, &[[15.0, 0.0, 0.0]]).expect("sprinkler");
    let handles = emitter_handles(&host);
    design_area(&mut host, "1", &handles).expect("area");
    fixed_supply(&mut host, 5.0).expect("supply");
    let project = solve(&mut host, 0);

    // Closed form: same Δp across the two parallel paths,
    // Q1/Q2 = (L2/L1)^(1/1.85)·(d1/d2)^(4.87/1.85).
    let valve_extra = BTreeMap::new();
    // The two parallel paths meet at A and B.  Path 1 is the single DN50
    // pipe; path 2 is the three DN32 segments.  Their flows are summed.
    let (mut l1, mut d1, mut q1) = (0.0f64, 0.0f64, 0.0f64);
    let (mut l2, mut d2, mut q2) = (0.0f64, 0.0f64, 0.0f64);
    for pipe in project.network.pipes.values() {
        let lengths = check::hydraulic_length(&project, pipe, &valve_extra).expect("lengths");
        let d = check::inner_diameter_mm(&project, pipe).expect("diameter");
        let q = project.results.as_ref().unwrap().pipe[&pipe.id]
            .flow
            .l_min();
        if pipe.nominal_dn == 50 && pipe.length.m() == 10.0 {
            l1 = lengths.total_m();
            d1 = d;
            q1 = q;
        } else if pipe.nominal_dn == 32 {
            // A series path: the longest segment's flow is the path flow.
            if q.abs() > q2.abs() {
                q2 = q;
                d2 = d;
            }
            l2 += lengths.total_m();
        }
    }
    let expected_ratio = (l2 / l1).powf(1.0 / 1.85) * (d1 / d2).powf(4.87 / 1.85);
    let stored_ratio = q1.abs() / q2.abs();
    assert!(
        (stored_ratio - expected_ratio).abs() < expected_ratio * 0.005,
        "loop split {stored_ratio:.6} vs closed form {expected_ratio:.6} (L {l1:.4}/{l2:.4} m, d {d1:.2}/{d2:.2} mm)"
    );
    println!(
        "loop: Q50/Q32 stored {stored_ratio:.6} vs closed form {expected_ratio:.6} (L {l1:.4}/{l2:.4} m, d {d1:.2}/{d2:.2} mm)"
    );
    assert_no_violations(&project, "synthetic loop", "1");
}

// ---------------------------------------------------------------------------
// Synthetic case 4: a riser with static head
// ---------------------------------------------------------------------------

#[test]
fn synthetic_riser_static_head() {
    // Supply at 0 m, 5 bar; riser DN50 10 m up; one K80 at 10 m.
    // A vertical DN50 riser: [0,0,0] → [0,0,10], sprinkler at the top.
    let mut host = boot();
    pipe(&mut host, "F", 50, &[[0.0, 0.0, 0.0], [0.0, 0.0, 10.0]]).expect("riser");
    sprinklers(&mut host, 80.0, 0.5, &[[0.0, 0.0, 10.0]]).expect("sprinkler");
    let handles = emitter_handles(&host);
    design_area(&mut host, "1", &handles).expect("area");
    fixed_supply(&mut host, 5.0).expect("supply");
    let project = solve(&mut host, 0);
    let pipe = feed_pipe(&project);
    let d = check::inner_diameter_mm(&project, pipe).expect("diameter");
    let c = check::c_factor(&project, pipe);
    let (p_stored, q_stored) = emitter_result(&project);
    // Hand solution with the static term 0.0981 bar/m (ρ = 1000).
    let mut p = 4.0f64;
    for _ in 0..300 {
        let q = 80.0 * p.sqrt();
        let next = 5.0 - 0.0981 * 10.0 - hw_loss_bar(10.0, q, c, d);
        if (next - p).abs() < 1e-14 {
            p = next;
            break;
        }
        p = next;
    }
    let q_hand = 80.0 * p.sqrt();
    assert!(
        (p_stored - p).abs() < p * 1e-4,
        "riser head pressure hand {p:.9} bar vs stored {p_stored:.9}"
    );
    assert!(
        (q_stored - q_hand).abs() < q_hand * 1e-4,
        "riser flow hand {q_hand:.6} l/min vs stored {q_stored:.6}"
    );
    let from = project.network.nodes[&pipe.from].elevation.m();
    let to = project.network.nodes[&pipe.to].elevation.m();
    assert_eq!((from, to), (0.0, 10.0), "elevations in metres");
    let result = &project.results.as_ref().unwrap().pipe[&pipe.id];
    assert!(
        (result.static_loss.bar().abs() - 0.981).abs() < 1e-6,
        "stored static {:?} bar vs hand 0.981",
        result.static_loss.bar()
    );
    println!(
        "riser: hand p {p:.6} bar Q {q_hand:.4} l/min; stored p {p_stored:.6} bar Q {q_stored:.4} l/min; static {:?} bar",
        project.results.as_ref().unwrap().pipe[&pipe.id].static_loss.bar()
    );
    assert_no_violations(&project, "synthetic riser", "1");
}

// ---------------------------------------------------------------------------
// Synthetic case 5: a millimetre drawing stays in metres
// ---------------------------------------------------------------------------

#[test]
fn synthetic_millimetre_drawing_is_scaled_to_metres() {
    let mut host = boot();
    host.doc.header.insertion_units = 4; // millimetres
                                         // 10 000 mm = 10 m, and a 3 000 mm branch line.
    pipe(&mut host, "Z", 50, &[[0.0, 0.0, 0.0], [10_000.0, 0.0, 0.0]]).expect("pipe");
    pipe(
        &mut host,
        "R",
        32,
        &[[10_000.0, 0.0, 0.0], [10_000.0, 3_000.0, 0.0]],
    )
    .expect("branch");
    sprinklers(&mut host, 80.0, 0.5, &[[10_000.0, 3_000.0, 0.0]]).expect("sprinkler");
    let handles = emitter_handles(&host);
    design_area(&mut host, "1", &handles).expect("area");
    fixed_supply(&mut host, 5.0).expect("supply");
    let project = solve(&mut host, 0);

    let lengths: Vec<f64> = project
        .network
        .pipes
        .values()
        .map(|pipe| pipe.length.m())
        .collect();
    assert!(
        lengths.iter().any(|length| (length - 10.0).abs() < 1e-9),
        "10 000 mm became a 10 m pipe, lengths {lengths:?}"
    );
    assert!(
        lengths.iter().any(|length| (length - 3.0).abs() < 1e-9),
        "3 000 mm became a 3 m pipe, lengths {lengths:?}"
    );
    for pipe in project.network.pipes.values() {
        assert!(
            pipe.length.m() < 100.0,
            "pipe {} length {} m is still in millimetres",
            pipe.number,
            pipe.length.m()
        );
    }
    assert_no_violations(&project, "synthetic mm drawing", "1");
}

// ---------------------------------------------------------------------------
// Synthetic case 6: the shared demo networks (tree/grid/loop)
// ---------------------------------------------------------------------------

#[test]
fn demo_tree_grid_loop_have_no_invariant_violation() {
    for (name, built) in [
        ("tree", support::build_tree()),
        ("grid", support::build_grid()),
        ("loop", support::build_loop()),
    ] {
        let mut host = built.expect("demo network");
        let project = solve(&mut host, 0);
        assert_no_violations(&project, &format!("demo {name}"), "1");
        // The printed report tables and the dock panel show the same numbers.
        let ctx = Ctx {
            drawing: format!("demo {name}"),
            area: "1".to_string(),
        };
        let meta = spri_ocs::calc::results_window::report_meta(&host, &project);
        let printed = check_printed(&project, &meta, &ctx);
        assert!(printed.checked > 0, "demo {name}: no printed value checked");
        assert!(
            printed.issues.is_empty(),
            "demo {name}: {} printed value(s) disagree, first: {:?}",
            printed.issues.len(),
            printed.issues.first().map(|issue| &issue.element)
        );
    }
}

// ---------------------------------------------------------------------------
// Clause 7: report tables, summary sections, panel controls
// ---------------------------------------------------------------------------

/// One printed-value audit.
struct Printed {
    checked: usize,
    issues: Vec<Issue>,
}

fn parse_number(text: &str) -> Option<f64> {
    text.split_whitespace()
        .find_map(|token| token.replace(',', ".").parse::<f64>().ok())
}

fn printed_row(rows: &[(String, String)], label_key: &'static str) -> Option<String> {
    let label = spri_ocs::i18n::t(label_key);
    rows.iter()
        .find(|(key, _)| key == label)
        .map(|(_, value)| value.clone())
}

/// Compare the printed pipe table, the summary and the dock-panel text with
/// the stored results (same reference point, units and rounding).
fn check_printed(project: &Project, meta: &ReportMeta, ctx: &Ctx) -> Printed {
    let mut out = Printed {
        checked: 0,
        issues: Vec::new(),
    };
    let units = spri_ocs::units::current();
    let results = project.results.as_ref().expect("results");
    let valve_extra = check::inline_valve_extras(project);
    let tables = export_formats::report_tables(project);

    // Index the model pipes by (number, DN, length) so duplicate numbers stay
    // distinguishable; the table's column order is fixed by
    // `export::pressure_loss_table`.
    let pipes: Vec<&spri_model::network::Pipe> = project.network.pipes.values().collect();
    let mut by_number: BTreeMap<(String, i32), Vec<usize>> = BTreeMap::new();
    for (index, pipe) in pipes.iter().enumerate() {
        by_number
            .entry((pipe.number.clone(), pipe.nominal_dn))
            .or_default()
            .push(index);
    }
    let mut claimed: BTreeSet<usize> = BTreeSet::new();
    for row in &tables.pipes.rows {
        if row.len() < 16 {
            continue;
        }
        let Some(dn) = row[7].trim().parse::<i32>().ok() else {
            continue;
        };
        let Some(length_printed) = parse_number(&row[8]) else {
            continue;
        };
        let Some(candidates) = by_number.get(&(row[0].clone(), dn)) else {
            continue;
        };
        // Match by number and DN, then the closest unclaimed geometric
        // length: the printed length is rounded to two decimals, so an exact
        // key would silently drop every row whose length rounds.
        let best = candidates
            .iter()
            .copied()
            .filter(|index| !claimed.contains(index))
            .min_by(|a, b| {
                (pipes[*a].length.m() - length_printed)
                    .abs()
                    .total_cmp(&(pipes[*b].length.m() - length_printed).abs())
            });
        let Some(index) = best else {
            continue;
        };
        if (pipes[index].length.m() - length_printed).abs() > 0.02 {
            continue;
        }
        claimed.insert(index);
        let pipe = pipes[index];
        let Some(result) = results.pipe.get(&pipe.id) else {
            continue;
        };
        // — flow (column 6, signed, l/min)
        if let Some(printed) = parse_number(&row[6]) {
            let stored = result.flow.l_min();
            out.checked += 1;
            // `flow_cell` prints one decimal (`export.rs`).
            if (printed - stored).abs() > 0.05 + 0.001 * stored.abs() {
                out.issues.push(Issue {
                    clause: "report",
                    element: format!("printed flow of pipe {}", pipe.number),
                    expected: format!("{stored:.4} l/min"),
                    stored: format!("printed {printed}"),
                    cause: "report pipe table vs stored result".to_string(),
                });
            }
        }
        // — velocity (column 15)
        if let Some(printed) = parse_number(&row[15]) {
            out.checked += 1;
            if (printed - result.velocity_m_s).abs() > 0.005 + 0.001 * result.velocity_m_s.abs() {
                out.issues.push(Issue {
                    clause: "report",
                    element: format!("printed velocity of pipe {}", pipe.number),
                    expected: format!("{:.4} m/s", result.velocity_m_s),
                    stored: format!("printed {printed}"),
                    cause: "report pipe table vs stored result".to_string(),
                });
            }
        }
        // — hydraulic length (column 10) = geometric + rebuilt equivalent
        if let Some(printed) = parse_number(&row[10]) {
            let lengths = check::hydraulic_length(project, pipe, &valve_extra);
            if let Ok(lengths) = lengths {
                let expected = lengths.total_m();
                out.checked += 1;
                if (printed - expected).abs() > 0.005 + 0.001 * expected {
                    out.issues.push(Issue {
                        clause: "report",
                        element: format!("printed hydraulic length of pipe {}", pipe.number),
                        expected: format!("{expected:.4} m"),
                        stored: format!("printed {printed}"),
                        cause: format!("stored length {:.4} m", pipe.length.m()),
                    });
                }
            }
        }
        // — Δp (column 13) is |p_from − p_to| of the printed pressures
        if let (Some(p_from), Some(p_to), Some(printed)) = (
            parse_number(&row[3]),
            parse_number(&row[14]),
            parse_number(&row[13]),
        ) {
            out.checked += 1;
            let reference = (p_to - p_from).abs();
            if (printed - reference).abs() > 0.002 + 0.001 * reference {
                out.issues.push(Issue {
                    clause: "report",
                    element: format!("printed Δp of pipe {}", pipe.number),
                    expected: format!("{reference:.4} bar (|p_end − p_beg|)"),
                    stored: format!("printed {printed}"),
                    cause: "report pipe table columns 3/13/14".to_string(),
                });
            }
        }
        // — the printed row's own physics: Δp must equal the Hazen–Williams
        //   loss of the printed hydraulic length at the printed flow plus the
        //   printed static head.  This catches a report whose length column
        //   describes a different fitting set than the solved pressures.
        if let (Some(q), Some(l_hyd), Some(static_m), Some(dp)) = (
            parse_number(&row[6]),
            parse_number(&row[10]),
            parse_number(&row[12]),
            parse_number(&row[13]),
        ) {
            if q.abs() > 0.01 {
                if let Some(d_mm) = check::inner_diameter_mm(project, pipe) {
                    let c = check::c_factor(project, pipe);
                    let friction =
                        check::hw_loss_bar(l_hyd, q, c, d_mm) * if q < 0.0 { -1.0 } else { 1.0 };
                    let drop = (friction + 0.0981 * static_m).abs();
                    out.checked += 1;
                    let tolerance = 0.003f64.max(drop * 0.02);
                    if (dp - drop).abs() > tolerance {
                        out.issues.push(Issue {
                            clause: "report",
                            element: format!("printed row of pipe {} is self-contradictory", pipe.number),
                            expected: format!(
                                "Δp {drop:.4} bar from printed L_hyd {l_hyd:.4} m, Q {q:.2} l/min, DN {d_mm:.2} mm, static {static_m:.4} m"
                            ),
                            stored: format!("printed Δp {dp} bar"),
                            cause: {
                                let split = check::split_nodes(project);
                                if split.contains(&pipe.from) || split.contains(&pipe.to) {
                                    "a pump / inline check valve splits this pipe's model node: the printed p_beg/p_end are the suction-side node pressure, so the pump head appears as pipe Δp".to_string()
                                } else {
                                    format!(
                                        "saved model fittings {:?} (the solved results used {:.4} m)",
                                        pipe.fittings,
                                        check::hydraulic_length(project, pipe, &valve_extra)
                                            .map(|l| l.total_m())
                                            .unwrap_or(0.0)
                                    )
                                }
                            },
                        });
                    }
                }
            }
        }
    }

    // Summary: total demand/supply against the stored summary.
    let summary = export_formats::summary_sections(project, meta);
    let rows: Vec<(String, String)> = summary.into_iter().flat_map(|s| s.rows).collect();
    for (key, stored_label) in [
        ("fmt.total_flow_gesamtvolumenstrom", "total demand"),
        ("fmt.total_supply_gesamtzulauf", "total supply"),
    ] {
        let Some(text) = printed_row(&rows, key) else {
            continue;
        };
        let Some(printed) = parse_number(&text) else {
            continue;
        };
        let stored = if stored_label == "total demand" {
            results.summary.total_demand.l_min()
        } else {
            results.summary.total_supply.l_min()
        };
        out.checked += 1;
        let tolerance = 0.005 * stored.abs().max(1.0);
        if (printed - stored).abs() > tolerance {
            out.issues.push(Issue {
                clause: "report",
                element: format!("printed {stored_label}"),
                expected: format!("{stored:.4} l/min"),
                stored: format!("printed {text}"),
                cause: "summary section vs stored summary".to_string(),
            });
        }
    }

    // Dock panel: the same stored numbers.  The panel prints the result
    // envelope, the maximum velocity and the pump points — it does not print
    // the total demand, so the maximum velocity (printed with one decimal) is
    // the panel figure compared here.
    let controls = spri_ocs::panel::build_controls(Some(project), None, Default::default());
    let mut texts = Vec::new();
    fn walk(controls: &[ocs_plugin_api::dialog::DialogControl], out: &mut Vec<String>) {
        use ocs_plugin_api::dialog::DialogControl;
        for control in controls {
            match control {
                DialogControl::InfoText { text, .. } | DialogControl::StyledText { text, .. } => {
                    out.push(text.clone())
                }
                DialogControl::Row { controls, .. }
                | DialogControl::Column { controls, .. }
                | DialogControl::Fields { controls, .. } => walk(controls, out),
                _ => {}
            }
        }
    }
    walk(&controls, &mut texts);
    let vmax = results
        .pipe
        .values()
        .map(|result| result.velocity_m_s.abs())
        .fold(0.0f64, f64::max);
    let vmax_text = units.format_value(spri_ocs::units::Quantity::Velocity, vmax, 1);
    out.checked += 1;
    if !texts.iter().any(|text| text.contains(&vmax_text)) {
        out.issues.push(Issue {
            clause: "panel",
            element: "dock panel maximum velocity".to_string(),
            expected: format!("a value containing {vmax_text} m/s"),
            stored: format!("{} panel text line(s)", texts.len()),
            cause: "panel::build_controls vs stored pipe velocities".to_string(),
        });
    }
    let _ = ctx;
    out
}
