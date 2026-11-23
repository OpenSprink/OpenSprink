//! A published pump curve that rises before its peak
//! (`spri-catalog/data/pumps/grundfos.json` records 101/105–112) is accepted.
//!
//! * Over a range of system resistances the solver converges; the duty points
//!   on the falling (stable) branch carry no warning, the ones left of the
//!   peak carry `pump-unstable-branch`.
//! * The solution is unique in practice: different initial pump flows, from
//!   shut-off to far beyond the peak, reach the same duty point (the network's
//!   system curve is monotone).

#![forbid(unsafe_code)]

use spri_calc::solve_project_with_table;
use spri_calc::{build_hyd_network_with_table, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_hydraulics::solver::{solve, SolverOptions};
use spri_model::ids::{EmitterId, NodeId, PipeId, PumpId, SupplyId};
use spri_model::network::{
    CurvePoint, Emitter, EmitterKind, Node, Pipe, PipeRole, Pump, Supply, SupplyKind,
};
use spri_model::units::{Flow, KFactor, Length, Pressure};
use spri_model::Project;

/// Hump curve of the published Grundfos Fire NKF 150-400 shape: shut-off
/// 6.00 bar, peak 6.20 bar at 300 l/min, then falling. All heads in metres.
const PEAK_FLOW_L_MIN: f64 = 300.0;

/// A supply → pump → main → sprinkler project with `main_length_m` of DN 50.
fn project(main_length_m: f64) -> Project {
    let mut project = Project::new();
    let feed = NodeId::new();
    let joint = NodeId::new();
    let target = NodeId::new();
    project.network.insert_node(Node::new(feed, "1"));
    project.network.insert_node(Node::new(joint, "2"));
    project.network.insert_node(Node::new(target, "3"));

    let mut main = Pipe::new(PipeId::new(), "Z 1-2", feed, joint, PipeRole::Zuleitung);
    main.nominal_dn = 50;
    main.inner_diameter = Length::from_mm(53.0);
    main.length = Length::from_m(main_length_m);
    main.c_factor = Some(120.0);
    project.network.insert_pipe(main);
    project.network.insert_pipe(Pipe::new(
        PipeId::new(),
        "stub",
        joint,
        target,
        PipeRole::Strangrohr,
    ));

    // A large K keeps the pressure-dependent demand on the falling branch at
    // low resistance (K 80 cannot exceed the pump's ~10 bar total head).
    let mut sprinkler = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, target);
    sprinkler.k_factor = KFactor::from_l_min_bar(1200.0, 0.5);
    project.network.insert_emitter(sprinkler);

    let mut supply = Supply::new(SupplyId::new(), "E0", feed);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(0.0));
    project.network.insert_supply(supply);

    let mut pump = Pump::new(PumpId::new(), "P1");
    pump.node = Some(feed);
    let points = [
        (0.0, 6.00),
        (150.0, 6.15),
        (PEAK_FLOW_L_MIN, 6.20),
        (600.0, 5.90),
        (1200.0, 4.60),
        (3000.0, 2.00),
    ];
    pump.curve = points
        .iter()
        .map(|(flow, head_bar)| CurvePoint {
            flow: Flow::from_l_min(*flow),
            head_m: Length::from_m(*head_bar / spri_model::HEAD_BAR_PER_M),
        })
        .collect();
    project.network.insert_pump(pump);
    project
}

#[test]
fn hump_curve_converges_across_system_resistances_and_warns_left_of_the_peak() {
    // (main length m, expected left of the peak)
    let cases = [
        (20.0, false),
        (100.0, false),
        (400.0, false),
        (800.0, true),
        (3200.0, true),
    ];
    for (length_m, left_of_peak) in cases {
        let project = project(length_m);
        let results = solve_project_with_table(
            &project,
            &default_equivalent_table(),
            &CalcOptions::default(),
        )
        .unwrap_or_else(|error| panic!("L={length_m} m did not solve: {error}"));
        assert!(
            results.summary.converged,
            "L={length_m} m solver did not converge"
        );

        // Single path: the pump duty flow is the total demand.
        let flow_l_min = results.summary.total_demand.l_min();
        assert!(flow_l_min > 0.0, "L={length_m} m: no discharge");
        assert_eq!(
            flow_l_min < PEAK_FLOW_L_MIN,
            left_of_peak,
            "L={length_m} m: duty flow {flow_l_min:.0} l/min on the wrong side of the peak"
        );

        let warned = results
            .warnings
            .iter()
            .any(|warning| warning.code == "pump-unstable-branch");
        assert_eq!(
            warned, left_of_peak,
            "L={length_m} m: unexpected pump-unstable-branch warning set {:?}",
            results.warnings
        );
        if warned {
            let message = results
                .warnings
                .iter()
                .find(|warning| warning.code == "pump-unstable-branch")
                .map(|warning| warning.message.as_str())
                .unwrap_or_default();
            assert!(message.contains("left of the curve peak"), "{message}");
        }
    }
}

#[test]
fn hump_curve_duty_point_is_unique_for_any_initial_pump_flow() {
    for length_m in [400.0, 800.0, 3200.0] {
        let project = project(length_m);
        let (network, map) = build_hyd_network_with_table(
            &project,
            &default_equivalent_table(),
            &CalcOptions::default(),
        )
        .expect("build solver network");
        let pump_link = *map.pump_links.values().next().expect("pump link");
        let mut roots = Vec::new();
        // Seeds from shut-off to far beyond the peak, on both sides.
        for seed_l_min in [0.0, 1.0, 100.0, 300.0, 500.0, 1500.0, 4000.0, 8000.0] {
            let mut initial = vec![0.0; network.links.len()];
            initial[pump_link] = seed_l_min / 60_000.0;
            let solution = solve(
                &network,
                &SolverOptions {
                    max_iterations: 500,
                    initial_flows_m3s: Some(initial),
                    ..SolverOptions::default()
                },
            )
            .unwrap_or_else(|error| panic!("L={length_m} m seed {seed_l_min}: {error}"));
            assert!(solution.converged, "L={length_m} m seed {seed_l_min}");
            roots.push(solution.link_flow_m3s[pump_link] * 60_000.0);
        }
        let first = roots[0];
        for root in &roots[1..] {
            assert!(
                (root - first).abs() < 1.0e-3,
                "L={length_m} m: seeds reach different duty points {roots:?}"
            );
        }
    }
}

#[test]
fn pump_duty_warning_uses_the_sprinklers_own_requirement() {
    // The sprinkler is above its 0.5 bar minimum pressure, so the bare-minimum rule sees no
    // shortfall. Its density requirement (area · density) asks for 20 % more water than it gets:
    // the pump is below the system demand, and the warning must say so.
    let mut project = project(20.0);
    let id = *project.network.emitters.keys().next().expect("sprinkler");
    project
        .network
        .emitters
        .get_mut(&id)
        .expect("S1")
        .min_pressure = Some(Pressure::from_bar(0.5));
    let solve = |project: &Project| {
        solve_project_with_table(
            project,
            &default_equivalent_table(),
            &CalcOptions::default(),
        )
        .expect("solve")
    };
    let base = solve(&project);
    let delivered = base.emitter[&id].flow.l_min();
    assert!(base.emitter[&id].pressure.bar() > 0.5);
    assert!(!base.warnings.iter().any(|w| w.code == "pump-duty"));

    let sprinkler = project.network.emitters.get_mut(&id).expect("S1");
    sprinkler.coverage_area_m2 = Some(100.0);
    sprinkler.density_mm_min = Some(1.2 * delivered / 100.0);
    let short = solve(&project);
    assert!(
        short.emitter[&id].pressure.bar() > 0.5,
        "still above the bare minimum"
    );
    assert!(
        short.warnings.iter().any(|w| w.code == "pump-duty"),
        "{:?}",
        short.warnings
    );
}
