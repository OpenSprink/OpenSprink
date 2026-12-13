//! Unit tests of the delivery-time simulation against closed-form solutions.

use super::gas::{critical_ratio, effective_area_m2};
use super::*;

fn pipe(a: usize, b: usize, length_m: f64, d_m: f64, friction: PipeFriction) -> DeliveryPipe {
    DeliveryPipe {
        a,
        b,
        length_m,
        hydraulic_length_m: length_m,
        d_m,
        friction,
    }
}

fn base(nodes: usize, pipes: Vec<DeliveryPipe>, heads: Vec<OpenHead>) -> DeliveryInput {
    DeliveryInput {
        nodes: vec![DeliveryNode { z_m: 0.0 }; nodes],
        pipes,
        root: 0,
        valve_node: 0,
        open_heads: heads,
        supply: DeliverySupply::Fixed { p_pa: 5.0e5 },
        gas: GasSpec::air(2.0e5),
        trip: TripSpec {
            criterion: TripCriterion::Ratio(5.5),
            accelerator: None,
        },
        water: WaterSpec::default(),
        p_atm_pa: P_ATM_PA,
        g_m_s2: G_M_S2,
        numerics: Numerics::default(),
    }
}

/// Volume of the virtual stub the simulation adds for a head of `k`.
fn stub_volume(k: f64) -> f64 {
    let area = effective_area_m2(k, 1000.0);
    let d = 0.015_f64.max(1.5 * (4.0 * area / std::f64::consts::PI).sqrt());
    std::f64::consts::PI / 4.0 * d * d * 0.02
}

/// Isothermal, always-choked blowdown is exponential:
/// `p = p0·exp(−t/τ)`, `τ = V / (A·c*·√(γRT))` (the research's
/// `t* = 1.728·V/(A·a0)`).
#[test]
fn choked_isothermal_trip_matches_the_closed_form() {
    let mut input = base(
        2,
        vec![pipe(0, 1, 100.0, 0.1, PipeFriction::None)],
        vec![OpenHead {
            node: 1,
            k_l_min_bar: 80.0,
        }],
    );
    // A near-vacuum ambient keeps the orifice choked through the whole trip phase.
    input.p_atm_pa = 1.0;
    input.trip.criterion = TripCriterion::GaugePressure(0.5e5);
    input.numerics.max_time_s = 120.0;
    let result = simulate(&input).unwrap();

    let gas = input.gas;
    let volume = std::f64::consts::PI / 4.0 * 0.01 * 100.0 + stub_volume(80.0);
    let area = effective_area_m2(80.0, 1000.0);
    let gamma = gas.gamma;
    let choke = (2.0 / (gamma + 1.0)).powf((gamma + 1.0) / (2.0 * (gamma - 1.0)));
    let tau = volume / (area * choke * (gamma * gas.r_j_kg_k * gas.temperature_k).sqrt());
    let expected = tau * ((2.0e5_f64 + 1.0) / (0.5e5 + 1.0)).ln();
    let trip = result.trip_s.unwrap();
    assert!(
        (trip - expected).abs() / expected < 1.0e-4,
        "trip {trip} s, closed form {expected} s"
    );
    assert!(critical_ratio(gamma) > 1.0 / (0.5e5 + 1.0));
}

/// Kangastie (2017) Table 6.1, isothermal column: 750 l and 4000 l, 12.7 mm
/// orifice, air at −30 °C, gauge pressures. Our ODE reproduces his isothermal
/// times within 4 % (his isentropic column is not physical: an adiabatic
/// blowdown reaches a pressure ratio sooner than an isothermal one).
#[test]
fn trip_times_match_kangastie_table_6_1_isothermal() {
    let rows = [
        (0.75, 0.7, 0.255, 11.04),
        (0.75, 3.0, 1.82, 11.56),
        (0.75, 4.6, 2.91, 11.82),
        (4.0, 0.7, 0.56, 15.17),
        (4.0, 3.0, 2.86, 6.2),
        (4.0, 4.6, 4.46, 4.41),
    ];
    // K-factor of a 12.7 mm orifice with C_d = 1.
    let area = std::f64::consts::PI / 4.0 * 0.0127_f64.powi(2);
    let k = area / (1000.0_f64 / 2.0).sqrt() * 60_000.0 * 1.0e5_f64.sqrt();
    for (volume_m3, p0_bar, p1_bar, expected) in rows {
        let d = 0.2;
        let length = volume_m3 / (std::f64::consts::PI / 4.0 * d * d);
        let mut input = base(
            2,
            vec![pipe(0, 1, length, d, PipeFriction::None)],
            vec![OpenHead {
                node: 1,
                k_l_min_bar: k,
            }],
        );
        input.gas.initial_pressure_pa = p0_bar * 1.0e5;
        input.gas.temperature_k = 243.15;
        input.gas.r_j_kg_k = 287.0;
        input.trip.criterion = TripCriterion::GaugePressure(p1_bar * 1.0e5);
        input.numerics.max_time_s = 30.0;
        let trip = simulate(&input).unwrap().trip_s.unwrap();
        assert!(
            (trip - expected).abs() / expected < 0.045,
            "{volume_m3} m³ {p0_bar}/{p1_bar} bar: {trip} s vs {expected} s"
        );
    }
}

/// Reliable Bulletin 323 (Model B1 accelerator, June 2025) Table B: time to
/// accelerator operation = time for a 3.5 psi drop + 1 s. The table's
/// 1000 gal / K 11.2 / 50 psi row (5.4 s) is left out: its own 750 and 1500 gal
/// rows (5.1 s, 9.2 s) put it near 6.5 s, a likely misprint.
#[test]
fn accelerator_times_match_reliable_b1_table_b() {
    const PSI: f64 = 6_894.757;
    const GAL: f64 = 0.003_785_41;
    let rows = [
        (50.0, 5.6, 1500.0, 18.0),
        (50.0, 5.6, 1000.0, 12.4),
        (50.0, 5.6, 750.0, 9.5),
        (40.0, 5.6, 1500.0, 21.2),
        (40.0, 5.6, 750.0, 11.1),
        (25.0, 5.6, 1500.0, 29.3),
        (25.0, 5.6, 750.0, 15.1),
        (50.0, 8.0, 1500.0, 12.9),
        (40.0, 8.0, 1000.0, 10.4),
        (25.0, 8.0, 1500.0, 20.7),
        (50.0, 11.2, 1500.0, 9.2),
        (50.0, 11.2, 750.0, 5.1),
        (25.0, 11.2, 750.0, 7.8),
    ];
    for (p_psi, k_us, gallons, expected) in rows {
        let d = 0.2;
        let length = gallons * GAL / (std::f64::consts::PI / 4.0 * d * d);
        let mut input = base(
            2,
            vec![pipe(0, 1, length, d, PipeFriction::None)],
            vec![OpenHead {
                node: 1,
                // US gpm/psi^0.5 → l/min/bar^0.5.
                k_l_min_bar: k_us * 14.413,
            }],
        );
        input.gas.initial_pressure_pa = p_psi * PSI;
        input.trip.criterion = TripCriterion::GaugePressure(1.0e3);
        input.trip.accelerator = Some(Accelerator::PressureDrop {
            drop_pa: 3.5 * PSI,
            delay_s: 1.0,
        });
        input.numerics.max_time_s = expected + 2.0;
        let result = simulate(&input).unwrap();
        assert!(result.tripped_by_accelerator);
        let trip = result.trip_s.unwrap();
        assert!(
            (trip - expected).abs() / expected < 0.035,
            "{p_psi} psi K{k_us} {gallons} gal: {trip} s vs {expected} s"
        );
    }
}

/// Frictionless horizontal pipe filled from a constant pressure against gas
/// at ambient pressure: `ρ·l·dv/dt = p − ρv²/2` gives
/// `v² = 2p/ρ·(1 − l0/l)` and
/// `t = [√(l(l−l0)) + l0·ln((√l + √(l−l0))/√l0)] / √(2p/ρ)`.
#[test]
fn single_pipe_filling_matches_the_analytic_solution() {
    let length = 10.0;
    let mut input = base(
        2,
        vec![pipe(0, 1, length, 0.1, PipeFriction::None)],
        // A very large orifice keeps the gas at ambient pressure.
        vec![OpenHead {
            node: 1,
            k_l_min_bar: 1.0e5,
        }],
    );
    input.trip.accelerator = Some(Accelerator::Time { trip_s: 0.0 });
    // Practically no air pressure: the gas only has to leave, not expand first.
    input.gas.initial_pressure_pa = 100.0;
    input.trip.criterion = TripCriterion::GaugePressure(50.0);
    input.supply = DeliverySupply::Fixed { p_pa: 2.0e5 };
    let result = simulate(&input).unwrap();
    let arrival = result.node_arrival_s[1].unwrap();

    let l0 = input.numerics.front_start_m;
    let p = 2.0e5;
    let integral = (length * (length - l0)).sqrt()
        + l0 * ((length.sqrt() + (length - l0).sqrt()) / l0.sqrt()).ln();
    let expected = integral / (2.0 * p / 1000.0_f64).sqrt();
    assert!(
        (arrival - expected).abs() / expected < 2.0e-3,
        "arrival {arrival} s, analytic {expected} s"
    );
    assert_eq!(result.outcome, Outcome::Reached);
    assert!(result.delivery_s.unwrap() >= arrival);
}

/// A tee with a dead-end branch: water also enters the branch and compresses
/// the trapped air (it never fills it), arrives later at the head than
/// without the branch, and the result does not depend on the tolerance.
#[test]
fn dead_end_branch_traps_air_and_delays_delivery() {
    let hw = PipeFriction::HazenWilliams {
        c: 120.0,
        form: spri_hydraulics::HwForm::Vds,
    };
    let make = |with_branch: bool, rel_tol: f64| {
        let mut pipes = vec![
            pipe(0, 1, 2.0, 0.08, hw),
            pipe(1, 2, 20.0, 0.08, hw),
            pipe(2, 3, 15.0, 0.05, hw),
        ];
        if with_branch {
            pipes.push(pipe(2, 4, 12.0, 0.04, hw));
        }
        let mut input = base(
            5,
            pipes,
            vec![OpenHead {
                node: 3,
                k_l_min_bar: 80.0,
            }],
        );
        input.numerics.rel_tol = rel_tol;
        input.trip.accelerator = Some(Accelerator::Time { trip_s: 5.0 });
        simulate(&input).unwrap()
    };
    let with = make(true, 1.0e-6);
    let without = make(false, 1.0e-6);
    assert_eq!(with.outcome, Outcome::Reached);
    assert!(
        with.node_arrival_s[4].is_none(),
        "the dead end must stay air-filled"
    );
    assert!(with.delivery_s.unwrap() > without.delivery_s.unwrap());

    let fine = make(true, 1.0e-8);
    let (a, b) = (with.delivery_s.unwrap(), fine.delivery_s.unwrap());
    assert!(
        (a - b).abs() / b < 1.0e-3,
        "tolerance changes the result: {a} vs {b}"
    );
}

/// Higher supply pressure → faster transit; isothermal gas, same geometry.
#[test]
fn higher_supply_pressure_delivers_sooner() {
    let hw = PipeFriction::HazenWilliams {
        c: 120.0,
        form: spri_hydraulics::HwForm::Vds,
    };
    let run = |p_pa: f64| {
        let mut input = base(
            3,
            vec![pipe(0, 1, 30.0, 0.1, hw), pipe(1, 2, 20.0, 0.05, hw)],
            vec![OpenHead {
                node: 2,
                k_l_min_bar: 80.0,
            }],
        );
        input.supply = DeliverySupply::Fixed { p_pa };
        input.trip.accelerator = Some(Accelerator::Time { trip_s: 0.0 });
        simulate(&input).unwrap().transit_s.unwrap()
    };
    assert!(run(8.0e5) < run(4.0e5));
}

#[test]
fn loops_and_misplaced_heads_are_rejected() {
    let none = PipeFriction::None;
    let looped = base(
        3,
        vec![
            pipe(0, 1, 1.0, 0.1, none),
            pipe(1, 2, 1.0, 0.1, none),
            pipe(2, 1, 1.0, 0.1, none),
        ],
        vec![OpenHead {
            node: 2,
            k_l_min_bar: 80.0,
        }],
    );
    assert!(matches!(simulate(&looped), Err(DeliveryError::Loop { .. })));

    let mut upstream = base(
        3,
        vec![pipe(0, 1, 1.0, 0.1, none), pipe(1, 2, 1.0, 0.1, none)],
        vec![OpenHead {
            node: 1,
            k_l_min_bar: 80.0,
        }],
    );
    upstream.valve_node = 1;
    assert!(matches!(
        simulate(&upstream),
        Err(DeliveryError::HeadNotDownstream { node: 1 })
    ));

    let mut low_air = base(
        2,
        vec![pipe(0, 1, 1.0, 0.1, none)],
        vec![OpenHead {
            node: 1,
            k_l_min_bar: 80.0,
        }],
    );
    low_air.gas.initial_pressure_pa = 0.5e5; // trip = 5 bar / 5.5 = 0.91 bar
    assert!(matches!(
        simulate(&low_air),
        Err(DeliveryError::AirBelowTrip { .. })
    ));
}

mod project {
    use super::super::*;
    use crate::CalcOptions;
    use spri_catalog::default_equivalent_table;
    use spri_model::ids::{EmitterId, NodeId, PipeId, SupplyId, ValveId};
    use spri_model::network::{EmitterKind, Node, PipeRole, Supply, SupplyKind, Valve, ValveKind};
    use spri_model::units::{KFactor, Length, Pressure};
    use spri_model::{Emitter, Pipe, Project};

    /// Supply → 20 m DN100 → inline dry valve → 10 m main → tee M1 → 3 m
    /// main → tee M2; each tee feeds a branch line with two K80 heads 3 m
    /// apart. Returns the project and the head emitters (M1 line, M2 line).
    fn dry_project() -> (Project, [EmitterId; 4]) {
        let mut project = Project::new();
        project
            .tables
            .set_equivalent_table(spri_catalog::project_tables::from_equivalent_table(
                &default_equivalent_table(),
                spri_model::TableSource::BuiltIn { table_id: 1 },
                "test",
                "test",
            ));
        let ids: Vec<NodeId> = (0..9).map(|_| NodeId::new()).collect();
        for (i, id) in ids.iter().enumerate() {
            let mut node = Node::new(*id, format!("{i}"));
            node.elevation = Length::from_m(if i == 0 { 0.0 } else { 4.0 });
            project.network.insert_node(node);
        }
        let (feed, valve_in, valve_node, m1, m2) = (ids[0], ids[1], ids[2], ids[3], ids[4]);
        let (a1, a2, b1, b2) = (ids[5], ids[6], ids[7], ids[8]);
        let mut add = |from, to, len: f64, dn: i32, id_mm: f64, role| {
            let mut pipe = Pipe::new(PipeId::new(), "p", from, to, role);
            pipe.nominal_dn = dn;
            pipe.inner_diameter = Length::from_mm(id_mm);
            pipe.length = Length::from_m(len);
            project.network.insert_pipe(pipe);
        };
        add(feed, valve_in, 20.0, 100, 107.1, PipeRole::Zuleitung);
        add(
            valve_in,
            valve_node,
            1.0,
            100,
            107.1,
            PipeRole::FallSteigrohr,
        );
        add(valve_node, m1, 10.0, 80, 82.5, PipeRole::Verteilerleitung);
        add(m1, m2, 3.0, 80, 82.5, PipeRole::Verteilerleitung);
        add(m1, a1, 3.0, 25, 27.3, PipeRole::Strangrohr);
        add(a1, a2, 3.0, 25, 27.3, PipeRole::Strangrohr);
        add(m2, b1, 3.0, 25, 27.3, PipeRole::Strangrohr);
        add(b1, b2, 3.0, 25, 27.3, PipeRole::Strangrohr);
        let mut heads = [EmitterId::new(); 4];
        for (slot, node) in [a1, a2, b1, b2].into_iter().enumerate() {
            let id = EmitterId::new();
            let mut emitter = Emitter::new(id, "S", EmitterKind::Sprinkler, node);
            emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
            project.network.insert_emitter(emitter);
            heads[slot] = id;
        }
        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(6.0));
        project.network.insert_supply(supply);
        let mut valve = Valve::new(ValveId::new(), "D1", ValveKind::DryAlarm);
        valve.from = Some(valve_node);
        valve.to = Some(valve_node);
        project.network.insert_valve(valve);
        (project, heads)
    }

    fn settings(open_heads: usize) -> DeliverySettings {
        with_heads(OpenHeads::Remote(open_heads))
    }

    fn with_heads(open_heads: OpenHeads) -> DeliverySettings {
        DeliverySettings {
            open_heads,
            gas: GasSpec::air(2.0e5),
            trip: TripSpec {
                criterion: TripCriterion::Ratio(5.5),
                accelerator: None,
            },
            numerics: Numerics::default(),
        }
    }

    #[test]
    fn open_heads_follow_the_remote_branch_line_rule() {
        let (project, [a1, a2, b1, b2]) = dry_project();
        let opts = CalcOptions::default();
        let two = delivery_input(&project, &opts, &settings(2)).unwrap();
        assert_eq!(two.open_emitters, vec![b2, b1]);
        let four = delivery_input(&project, &opts, &settings(4)).unwrap();
        assert_eq!(four.open_emitters, vec![b2, b1, a2, a1]);
        let one = delivery_input(&project, &opts, &settings(1)).unwrap();
        assert_eq!(one.open_emitters, vec![b2]);
    }

    #[test]
    fn selected_heads_are_used_as_given_most_remote_first() {
        let (project, [a1, _, b1, b2]) = dry_project();
        let opts = CalcOptions::default();
        let picked = delivery_input(
            &project,
            &opts,
            &with_heads(OpenHeads::Selected(vec![a1, b2])),
        )
        .unwrap();
        assert_eq!(picked.open_emitters, vec![b2, a1]);
        let unknown = delivery_input(
            &project,
            &opts,
            &with_heads(OpenHeads::Selected(vec![b1, EmitterId::new()])),
        );
        assert_eq!(unknown, Err(ExtractError::SelectedNotDownstream(1)));
    }

    /// Solve-level: a selected head nearer the valve gets water sooner than
    /// the most remote one.
    #[test]
    fn a_selected_nearer_head_gets_water_sooner() {
        let (project, [_, _, b1, b2]) = dry_project();
        let opts = CalcOptions::default();
        let run = |heads| {
            let prepared = delivery_input(&project, &opts, &with_heads(heads)).unwrap();
            simulate(&prepared.input).unwrap()
        };
        let remote = run(OpenHeads::Selected(vec![b2]));
        let nearer = run(OpenHeads::Selected(vec![b1]));
        assert!(
            nearer.delivery_s.unwrap() < remote.delivery_s.unwrap(),
            "nearer {:?}, remote {:?}",
            nearer.delivery_s,
            remote.delivery_s
        );
    }

    /// Solve-level: the drawing model runs through the full simulation.
    #[test]
    fn a_drawn_dry_system_delivers_water() {
        let (project, [_, a2, _, _]) = dry_project();
        let prepared = delivery_input(&project, &CalcOptions::default(), &settings(2)).unwrap();
        let result = simulate(&prepared.input).unwrap();
        assert_eq!(result.outcome, Outcome::Reached);
        // Volume: 10 m + 3 m DN80 and four 3 m DN25 pipes (table bores 82.5 / 27.2 mm).
        let expected_volume =
            std::f64::consts::PI / 4.0 * (13.0 * 0.0825_f64.powi(2) + 12.0 * 0.0272_f64.powi(2));
        assert!((result.dry_volume_m3 - expected_volume).abs() < 1e-9);
        // Static at the valve: 6 bar − 4 m head; trip = that / 5.5.
        let static_pa = 6.0e5 - 1000.0 * G_M_S2 * 4.0;
        assert!((result.trip_pressure_pa - static_pa / 5.5).abs() < 1.0);
        let (trip, delivery) = (result.trip_s.unwrap(), result.delivery_s.unwrap());
        assert!(
            trip > 0.0 && delivery > trip,
            "trip {trip} s, delivery {delivery} s"
        );
        // The M1 line is closed: air trapped at its far end keeps the last head dry.
        let a2_node = project.network.emitters[&a2].node;
        let a2_index = prepared
            .node_ids
            .iter()
            .position(|id| *id == a2_node)
            .unwrap();
        assert!(result.node_arrival_s[a2_index].is_none());
    }
}
