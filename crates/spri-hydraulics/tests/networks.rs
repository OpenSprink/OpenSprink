//! Network integration tests: single pipe, series, parallel (analytic split), a loop,
//! a 3×3 grid, a tree with 8 emitters at different elevations, a pump + supply curve,
//! plus an `insta` snapshot of iteration counts and an ignored 2000-node benchmark.
//!
//!

mod common;

use std::collections::BTreeMap;
use std::time::Instant;

use approx::{assert_abs_diff_eq, assert_relative_eq};
use common::*;
use spri_hydraulics::{
    laws, solve, HwForm, HydLink, HydNetwork, HydNode, HydNodeKind, LinkLaw, PumpCurve,
    SolverOptions,
};

/// Single pipe: hand-computed end pressure + velocity cross-check.
#[test]
fn single_pipe() {
    let net = HydNetwork {
        emitters: Vec::new(),
        nodes: vec![supply(0.0, 5.0), junction(0.0, 100.0)],
        links: vec![hw_pipe(0, 1, 20.0, 0.0533, 120.0)],
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);

    let dp_bar = laws::hw_loss_bar(20.0, 100.0, 120.0, 53.3, HwForm::Vds);
    assert_abs_diff_eq!(sol.node_pressure_pa[1], 5e5 - dp_bar * 1e5, epsilon = 1e-3);
    assert_relative_eq!(sol.link_flow_m3s[0] * 60_000.0, 100.0, max_relative = 1e-9);
    // velocity: native form vs exact SI cross-check
    let v_native = sol.link_velocity[0];
    let v_si = laws::velocity_si(sol.link_flow_m3s[0], 0.0533);
    assert_relative_eq!(v_native, v_si, max_relative = 1e-6);
    assert!(v_native > 0.7 && v_native < 0.8, "v = {v_native}");
    // mass balance at the demand node
    assert!(node_balance_m3s(&net, &sol, 1).abs() < 1e-12);
}

/// Two pipes in series: the same flow through both, pressure drops add.
#[test]
fn series_pipes() {
    let net = HydNetwork {
        emitters: Vec::new(),
        nodes: vec![
            supply(0.0, 5.0),
            junction(0.0, 0.0), // pure junction
            junction(0.0, 100.0),
        ],
        links: vec![
            hw_pipe(0, 1, 10.0, 0.0418, 120.0),
            hw_pipe(1, 2, 15.0, 0.0533, 120.0),
        ],
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);

    let q = 100.0;
    let dp1 = laws::hw_loss_bar(10.0, q, 120.0, 41.8, HwForm::Vds);
    let dp2 = laws::hw_loss_bar(15.0, q, 120.0, 53.3, HwForm::Vds);
    assert_abs_diff_eq!(
        sol.node_pressure_pa[2],
        5e5 - (dp1 + dp2) * 1e5,
        epsilon = 1e-3
    );
    assert_relative_eq!(sol.link_flow_m3s[0] * 60_000.0, q, max_relative = 1e-9);
    assert_relative_eq!(sol.link_flow_m3s[1] * 60_000.0, q, max_relative = 1e-9);
    // no elevation → friction loss equals the pressure drop
    assert_relative_eq!(sol.link_friction_loss[0] / 1e5, dp1, max_relative = 1e-9);
}

/// Two parallel pipes: the analytic split of equal losses,
/// `q₁/q₂ = (d₁/d₂)^(4.87/1.85)` for identical L and C.
#[test]
fn parallel_analytic_split() {
    let d1 = 0.0533;
    let d2 = 0.0418;
    let net = HydNetwork {
        emitters: Vec::new(),
        nodes: vec![supply(0.0, 4.0), junction(0.0, 400.0)],
        links: vec![
            hw_pipe(0, 1, 25.0, d1, 120.0),
            hw_pipe(0, 1, 25.0, d2, 120.0),
        ],
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);

    let q1 = sol.link_flow_m3s[0] * 60_000.0;
    let q2 = sol.link_flow_m3s[1] * 60_000.0;
    let ratio_expected = (d1 / d2).powf(4.87 / 1.85);
    assert_relative_eq!(q1 / q2, ratio_expected, max_relative = 1e-6);
    assert_relative_eq!(q1 + q2, 400.0, max_relative = 1e-9);
    // equal losses in both branches
    let dp1 = laws::hw_loss_bar(25.0, q1, 120.0, d1 * 1000.0, HwForm::Vds);
    let dp2 = laws::hw_loss_bar(25.0, q2, 120.0, d2 * 1000.0, HwForm::Vds);
    assert_relative_eq!(dp1, dp2, max_relative = 1e-9);
}

/// A four-pipe loop: converged solution + energy balance around the ring (Δp = 0).
#[test]
fn loop_energy_balance() {
    // 0 (supply) → 1 → 2 → 3 → 0, demands at 1 and 2.
    let net = HydNetwork {
        emitters: Vec::new(),
        nodes: vec![
            supply(0.0, 5.0),
            junction(0.0, 60.0),
            junction(0.0, 40.0),
            junction(0.0, 0.0),
        ],
        links: vec![
            hw_pipe(0, 1, 20.0, 0.0418, 120.0),
            hw_pipe(1, 2, 20.0, 0.0418, 120.0),
            hw_pipe(2, 3, 20.0, 0.0418, 120.0),
            hw_pipe(3, 0, 20.0, 0.0418, 120.0),
        ],
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);
    for n in 1..4 {
        assert!(
            node_balance_m3s(&net, &sol, n).abs() < 1e-12,
            "node {n} imbalance {}",
            node_balance_m3s(&net, &sol, n)
        );
    }

    // Energy balance: Σ drop around the cycle 0→1→2→3→0 must vanish.
    let drop = |link: usize, from: usize| -> f64 {
        let q = sol.link_flow_m3s[link] * 60_000.0; // l/min
        let loss = laws::hw_loss_bar(20.0, q.abs(), 120.0, 41.8, HwForm::Vds); // ≥ 0
        let along_stored = net.links[link].from == from;
        if along_stored {
            loss.copysign(q)
        } else {
            -loss.copysign(q)
        }
    };
    let cycle = drop(0, 0) + drop(1, 1) + drop(2, 2) + drop(3, 3);
    assert!(cycle.abs() < 1e-9, "loop Δp = {cycle} bar");
}

/// A 3×3 grid (meshed network): convergence + mass balance at every node.
#[test]
fn grid_3x3() {
    let mut nodes = Vec::new();
    for r in 0..3 {
        for c in 0..3 {
            if r == 0 && c == 0 {
                nodes.push(supply(0.0, 6.0));
            } else {
                nodes.push(junction(0.0, 25.0));
            }
        }
    }
    let idx = |r: usize, c: usize| r * 3 + c;
    let mut links = Vec::new();
    for r in 0..3 {
        for c in 0..3 {
            if c < 2 {
                links.push(hw_pipe(idx(r, c), idx(r, c + 1), 15.0, 0.0418, 120.0));
            }
            if r < 2 {
                links.push(hw_pipe(idx(r, c), idx(r + 1, c), 15.0, 0.0418, 120.0));
            }
        }
    }
    let net = HydNetwork {
        nodes,
        links,
        emitters: Vec::new(),
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);

    let total_demand = 8.0 * 25.0 / 60_000.0; // m³/s
    for n in 1..9 {
        let bal = node_balance_m3s(&net, &sol, n).abs();
        assert!(
            bal / total_demand < 1e-9,
            "node {n}: balance {bal} (rel {})",
            bal / total_demand
        );
    }
}

/// A tree (Strang) with 8 emitters at different elevations: convergence, constitutive
/// emitter law Q = K·√p at every sprinkler, minimum pressures reached.
#[test]
fn tree_with_8_emitters() {
    let mut nodes = vec![supply(0.0, 6.0)]; // 0: supply
                                            // trunk nodes 1..=8
    for _ in 1..=8 {
        nodes.push(junction(0.0, 0.0));
    }
    // emitter nodes 9..=16 at elevations 0, 2.7, …, 18.9 m
    for i in 0..8 {
        nodes.push(HydNode::sprinkler(i as f64 * 2.7, 80.0, 0.5, 0.5));
    }
    let mut links = Vec::new();
    // trunk 0 → 1 → … → 8
    for i in 0..8 {
        links.push(hw_pipe(i, i + 1, 5.0, 0.0703, 120.0));
    }
    // branches to the emitters
    for i in 1..=8 {
        links.push(hw_pipe(i, 8 + i, 3.0 + i as f64, 0.0272, 120.0));
    }
    let net = HydNetwork {
        nodes,
        links,
        emitters: Vec::new(),
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);

    for (i, node) in net.nodes.iter().enumerate() {
        if let HydNodeKind::Emitter {
            k,
            exponent,
            min_pressure_pa,
        } = node.kind
        {
            let p = sol.node_pressure_pa[i];
            // constitutive law Q = K·pⁿ holds by construction — verify in balance form
            let bal = node_balance_m3s(&net, &sol, i).abs();
            assert!(bal < 1e-12, "emitter {i} balance {bal}");
            assert!(p > min_pressure_pa, "emitter {i}: p = {p} Pa below minimum");
            // discharge is consistent with the law (via the branch pipe flow)
            let ordinal = i - 9; // emitter node indices are 9..=16
            let branch = 8 + ordinal; // 8 trunk links precede the 8 branch links
            let q_branch = sol.link_flow_m3s[branch] * 60_000.0; // l/min
            let p_bar = p / 1e5;
            let q_expected = k_metric_to_lpm(k, exponent, p_bar);
            assert_relative_eq!(q_branch, q_expected, max_relative = 1e-6);
        }
    }
}

/// Convert an SI emitter coefficient to (l/min)/barⁿ for the native check above.
fn k_metric_to_lpm(k_si: f64, exponent: f64, p_bar: f64) -> f64 {
    // q_lpm = q_si·60000 = k_si·p_pa^n·60000, p_pa = p_bar·1e5
    k_si * (p_bar * 1e5).powf(exponent) * 60_000.0
}

/// Pump + supply curve: reservoir → supply-curve link → feed node → pump → pipe → demand.
/// Verifies both curves' constitutive relations (ψ = −H(q)) and continuity.
#[test]
fn pump_and_supply_curve() {
    let supply_curve =
        PumpCurve::new(vec![(0.0, 4.0), (1000.0, 3.2), (2500.0, 2.0)]).expect("supply curve");
    let pump_curve =
        PumpCurve::new(vec![(0.0, 8.0), (500.0, 7.0), (1500.0, 4.5)]).expect("pump curve");
    let net = HydNetwork {
        emitters: Vec::new(),
        nodes: vec![
            supply(0.0, 0.0),     // 0: reservoir
            junction(0.0, 0.0),   // 1: feed node
            junction(0.0, 0.0),   // 2: pump discharge
            junction(0.0, 700.0), // 3: demand
        ],
        links: vec![
            HydLink {
                from: 0,
                to: 1,
                law: LinkLaw::Pump {
                    curve: supply_curve.clone(),
                },
            },
            HydLink {
                from: 1,
                to: 2,
                law: LinkLaw::Pump {
                    curve: pump_curve.clone(),
                },
            },
            hw_pipe(2, 3, 30.0, 0.0703, 120.0),
        ],
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);

    let q0 = sol.link_flow_m3s[0] * 60_000.0; // l/min
    let q1 = sol.link_flow_m3s[1] * 60_000.0;
    assert_relative_eq!(q0, 700.0, max_relative = 1e-6);
    assert_relative_eq!(q1, 700.0, max_relative = 1e-6);

    // supply curve: p1 = H_supply(q0)  (ψ = p0 − p1 = −H, p0 = 0)
    let p1_bar = sol.node_pressure_pa[1] / 1e5;
    assert_abs_diff_eq!(p1_bar, supply_curve.head_bar(q0), epsilon = 1e-6);

    // pump: p1 − p2 = −H_pump(q1)
    let p2_bar = sol.node_pressure_pa[2] / 1e5;
    assert_abs_diff_eq!(p1_bar - p2_bar, -pump_curve.head_bar(q1), epsilon = 1e-6);

    // the pump really delivers head (p2 > p1)
    assert!(p2_bar > p1_bar + 3.0, "p1 = {p1_bar}, p2 = {p2_bar}");
}

/// (a) Zero-supply dry network: 0 bar supply with emitters *above* the supply elevation.
/// Every sprinkler is inactive (gauge pressure ≤ 0), no flow anywhere, and the pressures are
/// the static (resting-column) distribution `p = k_s·(z_supply − z)` — a valid solution that
/// must converge instead of hitting the iteration cap. (The relative flow-change criterion is
/// replaced by the absolute one below `Q_SUM_FLOOR_LPM`; see `solver.rs`.)
#[test]
fn zero_supply_dry_network_converges_to_static() {
    let k_s = 0.0981; // bar/m, ρ = 1000, CompatProfile::Classic2009/Exact agree
    let net = HydNetwork {
        emitters: Vec::new(),
        nodes: vec![
            supply(10.0, 0.0),                        // 0: 0 bar at z = 10 m
            junction(10.0, 0.0),                      // 1: plain junction, no demand
            HydNode::sprinkler(15.0, 80.0, 0.5, 0.5), // 2: above the supply
            HydNode::sprinkler(20.0, 80.0, 0.5, 0.5), // 3: above the supply
        ],
        links: vec![
            hw_pipe(0, 1, 5.0, 0.0418, 120.0),
            hw_pipe(1, 2, 4.0, 0.0272, 120.0),
            hw_pipe(1, 3, 6.0, 0.0272, 120.0),
        ],
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);
    // network is dry: every link carries (numerically) zero flow
    for (i, &q) in sol.link_flow_m3s.iter().enumerate() {
        assert!(
            q.abs() * 60_000.0 < 1e-6,
            "link {i} carries {} l/min",
            q * 60_000.0
        );
    }
    // pressures are the static distribution p = k_s·(z_supply − z), gauge
    let expect_pa = |z: f64| k_s * (10.0 - z) * 1e5;
    for (i, &z) in [10.0, 10.0, 15.0, 20.0].iter().enumerate() {
        let dp = (sol.node_pressure_pa[i] - expect_pa(z)).abs();
        assert!(
            dp < 0.01,
            "node {i}: p = {} Pa, static = {} Pa",
            sol.node_pressure_pa[i],
            expect_pa(z)
        );
    }
    // the elevated emitters see non-positive gauge pressure (inactive)
    assert!(
        sol.node_pressure_pa[2] < 0.0,
        "emitter 2 p = {}",
        sol.node_pressure_pa[2]
    );
    assert!(
        sol.node_pressure_pa[3] < 0.0,
        "emitter 3 p = {}",
        sol.node_pressure_pa[3]
    );
}

/// (b) Supply pressure just below the static head of the highest emitter: that emitter stays
/// inactive (its branch dry), the lower emitter flows.
#[test]
fn emitter_above_supply_head_stays_inactive() {
    // static head of the z = 10 m emitter at ρ = 1000: 0.0981·10 = 0.981 bar; supply 0.980
    let net = HydNetwork {
        emitters: Vec::new(),
        nodes: vec![
            supply(0.0, 0.980), // 0: just below the highest emitter's static head
            junction(0.0, 0.0), // 1
            HydNode::sprinkler(10.0, 80.0, 0.5, 0.5), // 2: highest — must stay off
            HydNode::sprinkler(5.0, 80.0, 0.5, 0.5), // 3: lower — must flow
        ],
        links: vec![
            hw_pipe(0, 1, 5.0, 0.0418, 120.0),
            hw_pipe(1, 2, 6.0, 0.0272, 120.0),
            hw_pipe(1, 3, 4.0, 0.0272, 120.0),
        ],
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);
    // highest emitter's branch carries no flow, its gauge pressure is negative
    let q_high = sol.link_flow_m3s[1] * 60_000.0;
    assert!(q_high.abs() < 1e-6, "high branch carries {q_high} l/min");
    assert!(
        sol.node_pressure_pa[2] < 0.0,
        "high emitter p = {} Pa",
        sol.node_pressure_pa[2]
    );
    // lower emitter flows (Q = K·√p with p ≈ 0.46 bar → ≈ 54 l/min)
    let q_low = sol.link_flow_m3s[2] * 60_000.0;
    assert!(q_low > 10.0, "low branch carries {q_low} l/min");
    assert!(
        sol.node_pressure_pa[3] > 0.4e5,
        "low emitter p = {}",
        sol.node_pressure_pa[3]
    );
}

/// (c) Two check valves in parallel that both close against the higher-pressure second
/// supply, isolating the dead subnetwork behind them (zero flow everywhere, both sides at
/// their own supply pressure).
#[test]
fn check_valves_close_and_isolate_dead_subnetwork() {
    let net = HydNetwork {
        emitters: Vec::new(),
        nodes: vec![
            supply(0.0, 6.0),   // 0: supply A
            junction(0.0, 0.0), // 1: A-side node (becomes dead)
            junction(0.0, 0.0), // 2: B-side node
            supply(0.0, 8.0),   // 3: supply B (higher)
        ],
        links: vec![
            hw_pipe(0, 1, 5.0, 0.0418, 120.0),
            HydLink {
                from: 1,
                to: 2,
                law: LinkLaw::CheckValve,
            },
            HydLink {
                from: 1,
                to: 2,
                law: LinkLaw::CheckValve,
            },
            hw_pipe(3, 2, 5.0, 0.0418, 120.0),
        ],
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);
    // both valves closed: no flow through them, none through either supply pipe
    for (i, flow) in sol.link_flow_m3s.iter().enumerate().take(4) {
        let q = flow * 60_000.0;
        assert!(q.abs() < 1e-6, "link {i} carries {q} l/min");
    }
    // each side sits at its own supply pressure (the isolation is complete)
    assert!(
        (sol.node_pressure_pa[1] - 6.0e5).abs() < 1.0,
        "p1 = {}",
        sol.node_pressure_pa[1]
    );
    assert!(
        (sol.node_pressure_pa[2] - 8.0e5).abs() < 1.0,
        "p2 = {}",
        sol.node_pressure_pa[2]
    );
}

/// Regression for the real CLI failure (structure of the a reference run "Regale Kleinteilelager"
/// run, **no sample data**): a 0 bar feed deep below the datum (z = −23.8 m), a tall riser up
/// to +25 m, 40 sprinklers above the feed (static gauge pressure ⇒ all inactive, network
/// dry), and big-bore loop-closing pipes in parallel with the riser — the near-dead links
/// whose `dh/dq ≈ 1e-10 < G_MIN` churn below print resolution.
///
/// Before the criteria fix this class failed with "did not converge in 200 iterations":
/// the relative flow-change criterion was pinned by the bounded links' linear tail
/// (`1 − σ` per iteration, σ ≈ 0.0065 measured) and the intrinsic mass noise
/// `ε_H/g_typical ≈ 1.4e-9…8.1e-9 l/min` sat above the 1e-9 absolute tolerance.
/// Now: significant-links-only flow change (0.1 l/min = WASSER.DAT print resolution) and a
/// 1e-8 l/min absolute mass floor make it converge to the exact static solution.
#[test]
fn deep_feed_static_network_with_near_dead_links() {
    let k_s = 0.0981; // bar/m, ρ = 1000
    let z_feed = -23.8_f64;
    let z_top = 25.0_f64;
    let riser_n = 40usize;

    let mut nodes = vec![supply(z_feed, 0.0)]; // 0: 0 bar feed below the datum
    let mut riser_z = Vec::new();
    for i in 1..=riser_n {
        let z = z_feed + (z_top - z_feed) * (i as f64) / (riser_n as f64);
        riser_z.push(z);
        nodes.push(junction(z, 0.0)); // 1..=40 pass-through junctions, no demand
    }
    // 40 sprinklers hanging off riser nodes, every one of them above the feed
    let mut branches = Vec::new();
    for i in 0..40usize {
        let riser_node = 1 + (i * 7) % riser_n;
        nodes.push(HydNode::sprinkler(
            riser_z[riser_node - 1] + 1.0,
            80.0,
            0.5,
            0.5,
        ));
        branches.push(riser_node);
    }

    let mut links = Vec::new();
    // riser segments (tall pipe, moderate bore)
    for i in 1..=riser_n {
        links.push(hw_pipe(
            i - 1,
            i,
            (z_top - z_feed) / riser_n as f64,
            0.0809,
            120.0,
        ));
    }
    // sprinkler branches
    for (k, &riser_node) in branches.iter().enumerate() {
        links.push(hw_pipe(riser_node, riser_n + 1 + k, 1.0, 0.0272, 120.0));
    }
    // big-bore loop-closing pipes in parallel with the riser → near-dead G_MIN links
    for i in 1..riser_n - 1 {
        links.push(hw_pipe(i, i + 2, 1.0, 0.0809, 120.0));
    }

    let net = HydNetwork {
        nodes,
        links,
        emitters: Vec::new(),
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(
        sol.converged,
        "did not converge in {} iterations (max residual {:e} l/min)",
        sol.iterations,
        sol.residuals.iter().fold(0.0f64, |m, r| {
            if m.is_nan() || r.is_nan() {
                f64::NAN
            } else {
                m.max(r.abs())
            }
        }) * 60_000.0
    );

    // dry: nothing flows (far below the 0.1 l/min print resolution)
    for (i, &q) in sol.link_flow_m3s.iter().enumerate() {
        assert!(
            q.abs() * 60_000.0 < 1e-4,
            "link {i} carries {} l/min",
            q * 60_000.0
        );
    }
    // static distribution p = k_s·(z_feed − z) everywhere
    for (i, node) in net.nodes.iter().enumerate() {
        let expect_pa = k_s * (z_feed - node.elevation_m) * 1e5;
        let dp = (sol.node_pressure_pa[i] - expect_pa).abs();
        assert!(
            dp < 0.01,
            "node {i}: p = {} Pa, static = {expect_pa} Pa",
            sol.node_pressure_pa[i]
        );
    }
}

/// A K = 0 emitter is hydraulically "no emitter": the network converges, no flow reaches
/// it, and no NaN is produced by the `h_e(q) = (q/K)^{1/n}` inverse.
#[test]
fn zero_k_emitter_is_inactive() {
    let net = HydNetwork {
        emitters: Vec::new(),
        nodes: vec![
            supply(0.0, 5.0),
            HydNode {
                elevation_m: 0.0,
                kind: HydNodeKind::Emitter {
                    k: 0.0,
                    exponent: 0.5,
                    min_pressure_pa: 0.5e5,
                },
            },
        ],
        links: vec![hw_pipe(0, 1, 10.0, 0.0418, 120.0)],
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);
    // no discharge and no flow through the branch (the emitter is permanently inactive)
    let q = sol.link_flow_m3s[0] * 60_000.0;
    assert!(q.abs() < 1e-6, "branch carries {q} l/min");
    // the node sits at the supply pressure (static, equal elevations), no NaN anywhere
    assert!(
        (sol.node_pressure_pa[1] - 5.0e5).abs() < 1e-3,
        "p = {}",
        sol.node_pressure_pa[1]
    );
    assert!(sol.node_pressure_pa.iter().all(|p| p.is_finite()));
    assert!(sol.link_flow_m3s.iter().all(|q| q.is_finite()));
}

/// Convergence + iteration counts recorded in an `insta` snapshot.
#[test]
fn solver_iterations_snapshot() {
    let mut counts: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut record = |name: &str, net: &HydNetwork| {
        let sol = solve(net, &opts()).expect("solve");
        assert!(sol.converged, "{name} did not converge");
        assert!(sol.iterations <= 30, "iterations = {}", sol.iterations);
        counts.insert(name.to_string(), vec![sol.iterations]);
    };

    record(
        "series",
        &HydNetwork {
            emitters: Vec::new(),
            nodes: vec![supply(0.0, 5.0), junction(0.0, 0.0), junction(0.0, 100.0)],
            links: vec![
                hw_pipe(0, 1, 10.0, 0.0418, 120.0),
                hw_pipe(1, 2, 15.0, 0.0533, 120.0),
            ],
        },
    );
    record(
        "parallel",
        &HydNetwork {
            emitters: Vec::new(),
            nodes: vec![supply(0.0, 4.0), junction(0.0, 400.0)],
            links: vec![
                hw_pipe(0, 1, 25.0, 0.0533, 120.0),
                hw_pipe(0, 1, 25.0, 0.0418, 120.0),
            ],
        },
    );
    record(
        "loop",
        &HydNetwork {
            emitters: Vec::new(),
            nodes: vec![
                supply(0.0, 5.0),
                junction(0.0, 60.0),
                junction(0.0, 40.0),
                junction(0.0, 0.0),
            ],
            links: vec![
                hw_pipe(0, 1, 20.0, 0.0418, 120.0),
                hw_pipe(1, 2, 20.0, 0.0418, 120.0),
                hw_pipe(2, 3, 20.0, 0.0418, 120.0),
                hw_pipe(3, 0, 20.0, 0.0418, 120.0),
            ],
        },
    );
    // 3×3 grid (same as grid_3x3)
    {
        let mut nodes = Vec::new();
        for r in 0..3 {
            for c in 0..3 {
                if r == 0 && c == 0 {
                    nodes.push(supply(0.0, 6.0));
                } else {
                    nodes.push(junction(0.0, 25.0));
                }
            }
        }
        let idx = |r: usize, c: usize| r * 3 + c;
        let mut links = Vec::new();
        for r in 0..3 {
            for c in 0..3 {
                if c < 2 {
                    links.push(hw_pipe(idx(r, c), idx(r, c + 1), 15.0, 0.0418, 120.0));
                }
                if r < 2 {
                    links.push(hw_pipe(idx(r, c), idx(r + 1, c), 15.0, 0.0418, 120.0));
                }
            }
        }
        record(
            "grid_3x3",
            &HydNetwork {
                nodes,
                links,
                emitters: Vec::new(),
            },
        );
    }
    // tree with emitters (same as tree_with_8_emitters)
    {
        let mut nodes = vec![supply(0.0, 6.0)];
        for _ in 1..=8 {
            nodes.push(junction(0.0, 0.0));
        }
        for i in 0..8 {
            nodes.push(HydNode::sprinkler(i as f64 * 2.7, 80.0, 0.5, 0.5));
        }
        let mut links = Vec::new();
        for i in 0..8 {
            links.push(hw_pipe(i, i + 1, 5.0, 0.0703, 120.0));
        }
        for i in 1..=8 {
            links.push(hw_pipe(i, 8 + i, 3.0 + i as f64, 0.0272, 120.0));
        }
        record(
            "tree_8_emitters",
            &HydNetwork {
                nodes,
                links,
                emitters: Vec::new(),
            },
        );
    }

    insta::assert_json_snapshot!("solver_iterations", counts);
}

/// Criterion-free micro benchmark: solve a 2000-node grid and print the time.
/// Run with: `cargo test -p spri-hydraulics --release -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_2000_node_grid() {
    let rows = 40;
    let cols = 50;
    let idx = |r: usize, c: usize| r * cols + c;
    let mut nodes = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            if r == 0 && c == 0 {
                nodes.push(supply(0.0, 6.0));
            } else {
                nodes.push(junction(0.0, 1.0)); // 1 l/min per node
            }
        }
    }
    let mut links = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            if c + 1 < cols {
                links.push(hw_pipe(idx(r, c), idx(r, c + 1), 8.0, 0.08, 120.0));
            }
            if r + 1 < rows {
                links.push(hw_pipe(idx(r, c), idx(r + 1, c), 8.0, 0.08, 120.0));
            }
        }
    }
    let net = HydNetwork {
        nodes,
        links,
        emitters: Vec::new(),
    };
    println!(
        "benchmark network: {} nodes, {} links",
        net.nodes.len(),
        net.links.len()
    );
    // Big meshed grids need more than the default 200 iterations, and the absolute residual
    // of a 2000-node system bottoms out at the floating-point noise floor of the `pow`-based
    // flow laws (~1e-8 l/min ≈ 3e-12 *relative* here — far below any engineering tolerance
    // and below what the `norm2` line search can distinguish from noise), so the benchmark
    // uses 1e-7 l/min instead of the default 1e-9 l/min.
    let opts = SolverOptions {
        max_iterations: 2000,
        flow_tol_lpm: 1e-7,
        ..SolverOptions::default()
    };
    let start = Instant::now();
    let sol = solve(&net, &opts).expect("solve");
    let elapsed = start.elapsed();
    // max residual over the demand nodes (residuals[0] is the supply's injected flow)
    let max_res_lpm = sol.residuals[1..].iter().fold(0.0f64, |m, r| {
        if m.is_nan() || r.is_nan() {
            f64::NAN
        } else {
            m.max(r.abs())
        }
    }) * 60_000.0;
    println!(
        "2000-node grid: {elapsed:?}, {} iterations, converged = {}, max residual = {max_res_lpm:.3e} l/min",
        sol.iterations, sol.converged
    );
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert!(elapsed.as_secs() < 60, "too slow: {elapsed:?}");
}

/// Two tank + pump supplies in parallel with a published hump curve (head rising to a peak
/// before it falls), feeding one small design area. Extending the curve's rising first stretch
/// below zero flow let one pump drive thousands of l/min backwards through the other, and the
/// solver never converged on that state (a real drawing, Dec 2026; curve from the same KSB
/// Etanorm data sheet, no project data). A fire pump's discharge check valve stops reverse
/// flow: the solution has no pump running backwards.
#[test]
fn parallel_hump_curve_pumps_never_run_backwards() {
    let curve = PumpCurve::new(vec![
        (1.0, 8.44),
        (717.75, 8.67),
        (1798.45, 8.79),
        (3300.45, 8.64),
        (5449.98, 7.87),
        (6909.17, 7.0),
        (8798.2, 5.52),
    ])
    .expect("hump curve");
    let pump = |from, to| HydLink {
        from,
        to,
        law: LinkLaw::Pump {
            curve: curve.clone(),
        },
    };
    for demand in [300.0, 2000.0, 6000.0] {
        let net = HydNetwork {
            emitters: Vec::new(),
            nodes: vec![
                supply(0.0, 0.0),       // 0: tank A
                supply(0.0, 0.0),       // 1: tank B
                junction(0.0, 0.0),     // 2: pump A discharge
                junction(0.0, 0.0),     // 3: pump B discharge
                junction(0.0, 0.0),     // 4: header
                junction(12.0, demand), // 5: design area, 12 m up
            ],
            links: vec![
                pump(0, 2),
                pump(1, 3),
                hw_pipe(2, 4, 8.0, 0.1325, 120.0),
                hw_pipe(3, 4, 25.0, 0.1325, 120.0),
                hw_pipe(4, 5, 120.0, 0.1071, 120.0),
            ],
        };
        let sol = solve(&net, &opts()).expect("solve");
        assert!(
            sol.converged,
            "demand {demand}: not converged in {} iterations",
            sol.iterations
        );
        let qa = sol.link_flow_m3s[0] * 60_000.0;
        let qb = sol.link_flow_m3s[1] * 60_000.0;
        assert!(
            qa > -0.01 && qb > -0.01,
            "demand {demand}: pump flows {qa}, {qb} l/min"
        );
        assert_relative_eq!(qa + qb, demand, max_relative = 1e-6);
    }
}

/// The same two parallel tank + pump supplies with a check valve on each discharge, as a
/// designer draws them: must solve like the pumps alone (the valves are lossless here).
#[test]
fn parallel_pumps_with_discharge_check_valves_solve() {
    let curve = PumpCurve::new(vec![
        (1.0, 8.44),
        (717.75, 8.67),
        (1798.45, 8.79),
        (3300.45, 8.64),
        (5449.98, 7.87),
        (6909.17, 7.0),
        (8798.2, 5.52),
    ])
    .expect("hump curve");
    let pump = |from, to| HydLink {
        from,
        to,
        law: LinkLaw::Pump {
            curve: curve.clone(),
        },
    };
    let check = |from, to| HydLink {
        from,
        to,
        law: LinkLaw::CheckValve,
    };
    for demand in [300.0, 2000.0, 6000.0] {
        let net = HydNetwork {
            emitters: Vec::new(),
            nodes: vec![
                supply(0.0, 0.0),
                supply(0.0, 0.0),
                junction(0.0, 0.0), // 2: pump A discharge
                junction(0.0, 0.0), // 3: pump B discharge
                junction(0.0, 0.0), // 4: after check A
                junction(0.0, 0.0), // 5: after check B
                junction(0.0, 0.0), // 6: header
                junction(12.0, demand),
            ],
            links: vec![
                pump(0, 2),
                pump(1, 3),
                check(2, 4),
                check(3, 5),
                hw_pipe(4, 6, 8.0, 0.1325, 120.0),
                hw_pipe(5, 6, 25.0, 0.1325, 120.0),
                hw_pipe(6, 7, 120.0, 0.1071, 120.0),
            ],
        };
        let sol = solve(&net, &opts());
        match sol {
            Ok(sol) => {
                let qa = sol.link_flow_m3s[0] * 60_000.0;
                let qb = sol.link_flow_m3s[1] * 60_000.0;
                assert!(
                    sol.converged,
                    "demand {demand}: not converged in {} iterations; flows {qa}, {qb}",
                    sol.iterations
                );
                assert_relative_eq!(qa + qb, demand, max_relative = 1e-6);
            }
            Err(error) => panic!("demand {demand}: {error}"),
        }
    }
}
