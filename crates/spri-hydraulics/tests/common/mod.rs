//! Shared builders and helpers for the integration tests of `spri-hydraulics`.
#![allow(dead_code)]

use spri_hydraulics::{
    FrictionModel, HwForm, HydLink, HydNetwork, HydNode, HydNodeKind, LinkLaw, SolverOptions,
};

/// Hazen–Williams pipe link `from → to`.
pub fn hw_pipe(from: usize, to: usize, length_m: f64, diameter_m: f64, c: f64) -> HydLink {
    HydLink {
        from,
        to,
        law: LinkLaw::Pipe {
            length_m,
            equiv_length_m: 0.0,
            diameter_m,
            friction: FrictionModel::HazenWilliams {
                c,
                form: HwForm::Vds,
            },
        },
    }
}

/// Fixed-head supply node at pressure `bar`.
pub fn supply(elevation_m: f64, bar: f64) -> HydNode {
    HydNode {
        elevation_m,
        kind: HydNodeKind::FixedHead {
            pressure_pa: bar * 1e5,
        },
    }
}

/// Junction with a fixed demand in l/min.
pub fn junction(elevation_m: f64, demand_lpm: f64) -> HydNode {
    HydNode {
        elevation_m,
        kind: HydNodeKind::Junction {
            demand_m3s: demand_lpm / 60_000.0,
        },
    }
}

/// Default solver options (tight tolerances).
pub fn opts() -> SolverOptions {
    SolverOptions::default()
}

/// Largest |mass-balance residual| over the non-supply nodes, in l/min.
pub fn max_residual_lpm(sol: &spri_hydraulics::HydSolution, supply_nodes: &[usize]) -> f64 {
    sol.residuals
        .iter()
        .enumerate()
        .filter(|(i, _)| !supply_nodes.contains(i))
        .map(|(_, r)| r.abs() * 60_000.0)
        .fold(0.0f64, |m, x| {
            // NaN-aware: `f64::max` would ignore a NaN residual and report a finite maximum
            if m.is_nan() || x.is_nan() {
                f64::NAN
            } else {
                m.max(x)
            }
        })
}

/// Mass balance (in − out − demand − emitter) of a node from the solution, in m³/s.
pub fn node_balance_m3s(net: &HydNetwork, sol: &spri_hydraulics::HydSolution, node: usize) -> f64 {
    let mut r = 0.0;
    for (i, link) in net.links.iter().enumerate() {
        let q = sol.link_flow_m3s[i];
        if link.to == node {
            r += q;
        }
        if link.from == node {
            r -= q;
        }
    }
    match net.nodes[node].kind {
        HydNodeKind::Junction { demand_m3s } => r -= demand_m3s,
        HydNodeKind::Emitter { k, exponent, .. } => {
            let p = sol.node_pressure_pa[node];
            if p > 0.0 {
                r -= k * p.powf(exponent);
            }
        }
        HydNodeKind::FixedHead { .. } => {}
    }
    r
}
