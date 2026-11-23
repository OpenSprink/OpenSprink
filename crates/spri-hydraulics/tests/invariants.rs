//! Property tests (proptest) on random connected networks plus check-valve status tests.
//!
//! Invariants:
//! * mass balance at every node < 1e-9 relative (of the system throughput),
//! * energy balance around every loop,
//! * the same solution from different initial guesses.
//!
//! Random networks are Hazen–Williams trees with a few extra links (loops); pumps, Darcy,
//! power-law and check valves have their own deterministic tests (`tests/networks.rs`,
//! `tests/conv.rs`) because hysteresis/status switching is state-dependent and would make
//! initial-guess independence ill-defined for a *different* set of active statuses.

mod common;

use common::*;
use proptest::prelude::*;
use spri_hydraulics::{
    laws, solve, FrictionModel, HwForm, HydLink, HydNetwork, HydNode, HydNodeKind, LinkLaw,
    SolverOptions,
};

/// Deterministic 64-bit LCG (no extra dependency).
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
}

const DIAMETERS: [f64; 6] = [0.0269, 0.0334, 0.0418, 0.0533, 0.0679, 0.0809];

/// A random *connected* network: a random tree of HW pipes (node 0 = supply), random
/// junction demands / emitters, plus `0..4` extra links that create loops.
/// Returns the network, the parent array (for loop reconstruction) and the extra link indices.
fn random_network(seed: u64) -> (HydNetwork, Vec<usize>, Vec<usize>) {
    let mut rng = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let n = 6 + (seed % 25) as usize; // 6..=30 nodes
    let mut nodes = Vec::with_capacity(n);
    nodes.push(supply(0.0, rng.f64(6.0, 10.0)));
    let mut parent = vec![0usize; n];
    for (i, par) in parent.iter_mut().enumerate().skip(1) {
        *par = rng.range(0, i as u64) as usize;
        let z = (rng.f64(0.0, 30.0) * 10.0).round() / 10.0;
        let kind_roll = rng.range(0, 10);
        if i >= 2 && kind_roll < 3 {
            // sprinkler: metric K 50..115, exponent 0.5, min pressure 0.5 bar
            // (emitters self-limit: feasible at any pipe capacity)
            nodes.push(HydNode::sprinkler(z, rng.f64(50.0, 115.0), 0.5, 0.5));
        } else {
            // fixed demand kept small (3..10 l/min) so that the randomly sized pipes can
            // always deliver it — the generator must not create infeasible networks
            // (demands larger than the supply capacity have no positive-pressure solution)
            nodes.push(junction(z, rng.f64(3.0, 10.0)));
        }
    }
    // subtree sizes (parent[i] < i, so a reverse pass suffices)
    let mut subtree = vec![1usize; n];
    for i in (1..n).rev() {
        subtree[parent[i]] += subtree[i];
    }
    let mut links = Vec::new();
    let mut existing: std::collections::HashSet<(usize, usize)> = std::collections::HashSet::new();
    for i in 1..n {
        let (a, b) = (parent[i].min(i), parent[i].max(i));
        existing.insert((a, b));
        // Diameter sized for the subtree demand: the link must carry up to
        // `10 l/min × subtree[i]` at the supply pressure (worst case L = 60 m, C = 100).
        let idx = (((subtree[i] + 2) / 2) as usize).clamp(1, DIAMETERS.len() - 1);
        let length = rng.f64(2.0, 60.0);
        let c = [100.0, 120.0, 140.0][rng.range(0, 3) as usize];
        links.push(HydLink {
            from: parent[i],
            to: i,
            law: LinkLaw::Pipe {
                length_m: length,
                equiv_length_m: 0.0,
                diameter_m: DIAMETERS[idx],
                friction: FrictionModel::HazenWilliams {
                    c,
                    form: HwForm::Vds,
                },
            },
        });
    }
    let mut extra = Vec::new();
    let n_extra = rng.range(0, 4);
    let mut attempts = 0;
    while extra.len() < n_extra as usize && attempts < 20 {
        attempts += 1;
        let u = rng.range(0, n as u64) as usize;
        let v = rng.range(0, n as u64) as usize;
        if u == v {
            continue;
        }
        let key = (u.min(v), u.max(v));
        if existing.contains(&key) {
            continue;
        }
        existing.insert(key);
        extra.push(links.len());
        links.push(random_pipe(&mut rng, u, v));
    }
    (
        HydNetwork {
            nodes,
            links,
            emitters: Vec::new(),
        },
        parent,
        extra,
    )
}

fn random_pipe(rng: &mut Lcg, from: usize, to: usize) -> HydLink {
    let length = rng.f64(2.0, 60.0);
    let d = DIAMETERS[rng.range(0, DIAMETERS.len() as u64) as usize];
    let c = [100.0, 120.0, 140.0][rng.range(0, 3) as usize];
    HydLink {
        from,
        to,
        law: LinkLaw::Pipe {
            length_m: length,
            equiv_length_m: 0.0,
            diameter_m: d,
            friction: FrictionModel::HazenWilliams {
                c,
                form: HwForm::Vds,
            },
        },
    }
}

fn pipe_params(link: &HydLink) -> (f64, f64, f64) {
    match &link.law {
        LinkLaw::Pipe {
            length_m,
            equiv_length_m,
            diameter_m,
            friction: FrictionModel::HazenWilliams { c, .. },
        } => (length_m + equiv_length_m, diameter_m * 1000.0, *c),
        _ => panic!("expected HW pipe"),
    }
}

/// Drop from node `from` to node `to` over `link_idx` in bar, computed from the flow via the
/// loss law (this is the non-trivial form of the loop energy balance: the constitutive law
/// must reproduce the node-pressure differences).
fn drop_bar(
    net: &HydNetwork,
    sol: &spri_hydraulics::HydSolution,
    link_idx: usize,
    from: usize,
    to: usize,
) -> f64 {
    let link = &net.links[link_idx];
    let (l, d, c) = pipe_params(link);
    let q = sol.link_flow_m3s[link_idx] * 60_000.0; // l/min
    let loss = laws::hw_loss_bar(l, q.abs(), c, d, HwForm::Vds);
    let matches = link.from == from && link.to == to;
    let sign = if matches { 1.0 } else { -1.0 };
    sign * loss.copysign(q)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    /// Random connected network converges with mass balance < 1e-9 relative and the same
    /// solution from three different initial guesses.
    #[test]
    fn random_network_invariants(seed in 0u64..1_000_000) {
        let (net, _parent, _extra) = random_network(seed);
        let opts = SolverOptions::default();
        let sol = solve(&net, &opts).expect("solve");
        prop_assert!(sol.converged, "did not converge; residuals = {:?}", sol.residuals);

        // --- system throughput (normalisation for the relative balance) ---
        let mut throughput = 0.0; // m³/s
        for (i, node) in net.nodes.iter().enumerate() {
            match node.kind {
                HydNodeKind::Junction { demand_m3s } => throughput += demand_m3s,
                HydNodeKind::Emitter { k, exponent, .. } => {
                    let p = sol.node_pressure_pa[i];
                    if p > 0.0 {
                        throughput += k * p.powf(exponent);
                    }
                }
                HydNodeKind::FixedHead { .. } => {}
            }
        }
        prop_assert!(throughput > 1e-6, "degenerate throughput {throughput}");

        // --- 1. mass balance at every non-supply node, relative < 1e-9 ---
        for (i, node) in net.nodes.iter().enumerate() {
            if matches!(node.kind, HydNodeKind::FixedHead { .. }) {
                continue;
            }
            let bal = sol.residuals[i].abs();
            prop_assert!(
                bal / throughput < 1e-9,
                "node {i}: balance {bal} rel {} (throughput {throughput})",
                bal / throughput
            );
        }

        // --- 2. energy balance around every loop (each extra link + tree path) ---
        for &e in &_extra {
            let u = net.links[e].from;
            let v = net.links[e].to;
            let path = tree_path(&_parent, v, u); // node sequence v → … → u
            let mut cycle_drop = drop_bar(&net, &sol, e, u, v);
            for w in path.windows(2) {
                let (a, b) = (w[0], w[1]);
                // find the tree link between a and b
                let li = (0..net.links.len())
                    .filter(|&li| li != e)
                    .find(|&li| {
                        (net.links[li].from == a && net.links[li].to == b)
                            || (net.links[li].from == b && net.links[li].to == a)
                    })
                    .expect("tree link on path");
                cycle_drop += drop_bar(&net, &sol, li, a, b);
            }
            let max_loss = net
                .links
                .iter()
                .enumerate()
                .map(|(li, _)| drop_bar(&net, &sol, li, net.links[li].from, net.links[li].to).abs())
                .fold(1e-6f64, |m, x| {
                    if m.is_nan() || x.is_nan() {
                        f64::NAN
                    } else {
                        m.max(x)
                    }
                });
            // The loop drop is evaluated with the *physical* law (`drop_bar`); the solver uses a
            // regularised law below the flow where a link's loss is `H_REG_BAR`, which by
            // construction differs by at most `H_REG_BAR` per link. Allow that bound per link of
            // the cycle on top of the relative roundoff tolerance.
            let cycle_links = (path.len() - 1 + 1) as f64;
            let bound = 1e-9 * max_loss.max(1.0) + cycle_links * spri_hydraulics::solver::H_REG_BAR;
            prop_assert!(
                cycle_drop.abs() < bound,
                "loop through link {e}: Δp = {cycle_drop} bar (bound {bound}, scale {max_loss})"
            );
        }

        // --- 3. same solution from different initial *flow* seeds ---
        // (seed 1 = the default solve above: spanning-forest demand split)
        let mut rng = Lcg(seed ^ 0xDEADBEEF);
        let seeds: [(&str, Option<Vec<f64>>); 2] = [
            // all-uniform small flow: every link starts at +1 l/min
            ("uniform", Some(vec![1.0 / 60_000.0; net.links.len()])),
            // random signed flows: ±50 l/min per link
            (
                "random",
                Some(
                    (0..net.links.len())
                        .map(|_| rng.f64(-50.0, 50.0) / 60_000.0)
                        .collect(),
                ),
            ),
        ];
        for (label, seed_flows) in seeds {
            let mut o = opts.clone();
            o.initial_flows_m3s = seed_flows;
            let sol2 = solve(&net, &o).expect("solve with other flow seed");
            prop_assert!(
                sol2.converged,
                "flow seed {label} did not converge (iterations {}, max |r| = {:e} l/min)",
                sol2.iterations,
                sol2.residuals.iter().fold(0.0f64, |m, r| {
                    if m.is_nan() || r.is_nan() {
                        f64::NAN
                    } else {
                        m.max(r.abs())
                    }
                }) * 60_000.0
            );
            for i in 0..net.nodes.len() {
                let dp = (sol2.node_pressure_pa[i] - sol.node_pressure_pa[i]).abs();
                prop_assert!(
                    dp < 1.0, // Pa
                    "flow seed {label}: node {i} pressure differs by {dp} Pa"
                );
            }
            for i in 0..net.links.len() {
                let q1 = sol.link_flow_m3s[i];
                let q2 = sol2.link_flow_m3s[i];
                // Cross-seed identity: 1e-6 relative + the solver's absolute flow tolerance
                // (`SolverOptions::flow_tol_lpm`, in m³/s). Nearly dead links (flows of order
                // 1e-13 m³/s) only agree to that absolute level, which is physically zero.
                let abs_floor = SolverOptions::default().flow_tol_lpm / 60_000.0;
                // A converged solution satisfies each link law only to the head
                // tolerance, so the flow is determined to `Δh / g` with the law
                // gradient `g = dh/dq ≥ h/|q|` (exponents ≥ 1). Low-loss links (tiny
                // flows, h ≈ 1e-6 bar) therefore agree to ~1e-12 m³/s, not 1e-6 relative.
                let head_tol_pa = SolverOptions::default().head_tol_bar * 1.0e5;
                // Pumps and closed check valves report no friction loss: no law floor.
                let loss_pa = sol.link_friction_loss[i].abs();
                let law_floor = if loss_pa > 1e-9 {
                    2.0 * head_tol_pa * q1.abs().max(q2.abs()) / loss_pa
                } else {
                    0.0
                };
                prop_assert!(
                    (q2 - q1).abs() <= 1e-6 * (q1.abs() + q2.abs()) + abs_floor + law_floor,
                    "flow seed {label}: link {i} flow differs by {} m³/s ({q1} vs {q2})",
                    (q2 - q1).abs()
                );
            }
        }
    }
}

/// Node sequence of the tree path from `from` up to the root and down to `to`
/// (through the lowest common ancestor), using the parent array of the random tree.
fn tree_path(parent: &[usize], from: usize, to: usize) -> Vec<usize> {
    let mut up = Vec::new();
    let mut x = from;
    up.push(x);
    while x != 0 {
        x = parent[x];
        up.push(x);
    }
    let mut down = Vec::new();
    let mut y = to;
    down.push(y);
    while y != 0 {
        y = parent[y];
        down.push(y);
    }
    // find LCA: last common element of up (root-ward) and down (root-ward)
    let lca = up.iter().find(|u| down.contains(u)).copied().unwrap_or(0);
    // up: from … lca ; down reversed-excluding-lca: … to
    let up_part: Vec<usize> = up.iter().copied().take_while(|&n| n != lca).collect();
    let down_part: Vec<usize> = {
        let idx = down.iter().position(|&n| n == lca).unwrap_or(0);
        down[..=idx].iter().copied().rev().collect() // lca … to
    };
    let mut path = up_part;
    path.extend(down_part);
    path
}

/// Check valve open: it conducts (tiny regularised loss) in the forward direction.
#[test]
fn check_valve_open_conducts() {
    let net = HydNetwork {
        emitters: Vec::new(),
        nodes: vec![supply(0.0, 6.0), junction(0.0, 100.0)],
        links: vec![HydLink {
            from: 0,
            to: 1,
            law: LinkLaw::CheckValve,
        }],
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    assert_relative_flow(&(sol.link_flow_m3s[0] * 60_000.0), 100.0);
    // regularised loss ≈ 1 mbar at 1000 l/min → 0.01 mbar at 100 l/min
    let dp_mbar = sol.link_friction_loss[0] / 100.0; // Pa → mbar
    assert!(dp_mbar > 0.0 && dp_mbar < 1.0, "dp = {dp_mbar} mbar");
    assert!(sol.node_pressure_pa[1] > 5.9e5);
}

/// Check valve blocks reverse flow: a higher-pressure second supply pushes back against the
/// valve; the valve closes with hysteresis and the demand is served by the other supply.
#[test]
fn check_valve_blocks_reverse_flow() {
    let net = HydNetwork {
        emitters: Vec::new(),
        nodes: vec![
            supply(0.0, 6.0),     // 0: weaker supply behind the valve
            supply(0.0, 8.0),     // 1: stronger supply
            junction(0.0, 100.0), // 2: demand
        ],
        links: vec![
            HydLink {
                from: 0,
                to: 2,
                law: LinkLaw::CheckValve,
            },
            hw_pipe(1, 2, 10.0, 0.0418, 120.0),
        ],
    };
    let sol = solve(&net, &opts()).expect("solve");
    assert!(sol.converged, "residuals = {:?}", sol.residuals);
    // No reverse flow through the valve (it closed): |q| < 1e-6 l/min
    let q_cv_lpm = sol.link_flow_m3s[0] * 60_000.0;
    assert!(q_cv_lpm.abs() < 1e-6, "q_cv = {q_cv_lpm} l/min");
    // The demand comes from supply 1 (8 bar), so the node sits below 8 bar and above 6 bar
    // (otherwise the valve would have opened).
    let p2 = sol.node_pressure_pa[2] / 1e5;
    assert!(p2 < 8.0 && p2 > 6.0, "p2 = {p2} bar");
    let q1 = sol.link_flow_m3s[1] * 60_000.0;
    assert!((q1 - 100.0).abs() < 1e-6, "q1 = {q1} l/min");
}

fn assert_relative_flow(q_lpm: &f64, expected: f64) {
    assert!(
        (q_lpm - expected).abs() / expected < 1e-6,
        "q = {q_lpm}, expected {expected}"
    );
}
