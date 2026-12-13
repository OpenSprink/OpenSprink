//! Kangastie (2017) §7.1 / Appendix A: a 4.8 m³ dry system with 108 heads,
//! 426 m of supply pipe and a supply curve, compared with his rigid-column
//! program and the commercial program he validated against.
//!
//! Fixture: `tests/fixtures/delivery/kangastie_k1.json` (transcribed from the
//! thesis appendix and checked; see its `notes`).

use spri_calc::delivery::{
    simulate, DeliveryInput, DeliveryNode, DeliveryPipe, DeliverySupply, GasSpec, Numerics,
    OpenHead, Outcome, PipeFriction, TripCriterion, TripSpec, WaterSpec,
};

fn index_of(id: i64) -> usize {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/delivery/kangastie_k1.json"
    ))
    .expect("fixture");
    let json: serde_json::Value = serde_json::from_str(&text).expect("json");
    json["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .position(|node| node["id"].as_i64() == Some(id))
        .unwrap()
}

/// `serial`: route the flow path through the dead-end main 6-28-…-16 (see
/// [`kangastie_k1_as_his_program_routes_it`]).
fn load(roughness_m: f64, serial: bool) -> DeliveryInput {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/delivery/kangastie_k1.json"
    ))
    .expect("fixture");
    let json: serde_json::Value = serde_json::from_str(&text).expect("json");
    let c = &json["constants"];
    let num = |v: &serde_json::Value| v.as_f64().expect("number");

    let mut index = std::collections::BTreeMap::new();
    let mut nodes = Vec::new();
    for node in json["nodes"].as_array().expect("nodes") {
        index.insert(node["id"].as_i64().expect("id"), nodes.len());
        nodes.push(DeliveryNode {
            z_m: num(&node["z_m"]),
        });
    }
    let pipes = json["pipes"]
        .as_array()
        .expect("pipes")
        .iter()
        .map(|pipe| DeliveryPipe {
            a: index[&{
                let from = pipe["from"].as_i64().unwrap();
                // Kangastie's routing: the branch line to the open head hangs off
                // the far end (node 16) of the dead-end main instead of node 6.
                if serial && from == 6 && pipe["to"].as_i64() == Some(7) {
                    16
                } else {
                    from
                }
            }],
            b: index[&pipe["to"].as_i64().unwrap()],
            length_m: num(&pipe["l_m"]),
            hydraulic_length_m: num(&pipe["l_eq_m"]),
            d_m: num(&pipe["d_mm"]) / 1000.0,
            friction: PipeFriction::Darcy { roughness_m },
        })
        .collect();
    let rho = num(&c["rho_water_kg_m3"]);
    // The open orifice is given as a diameter (23.6 mm, C_d = 1): K from its area.
    let d_orifice = num(&c["open_orifice_diameter_m"]);
    let area = std::f64::consts::PI / 4.0 * d_orifice * d_orifice;
    let k_l_min_bar = area / (rho / 2.0).sqrt() * 60_000.0 * 1.0e5_f64.sqrt();
    let p_atm = num(&c["p_ambient_pa"]);
    let curve = json["supply_curve"]
        .as_array()
        .unwrap()
        .iter()
        .map(|point| (num(&point["q_m3_s"]), num(&point["p_bar"]) * 1.0e5))
        .collect();
    DeliveryInput {
        nodes,
        pipes,
        root: index[&1],
        // Pipe (3,4) models the DPV and starts full of water: the dry part begins at node 4.
        valve_node: index[&4],
        open_heads: vec![OpenHead {
            node: index[&9],
            k_l_min_bar,
        }],
        supply: DeliverySupply::Curve(curve),
        gas: GasSpec {
            initial_pressure_pa: num(&c["p_source_initial_pa"]),
            temperature_k: num(&c["t_gas_k"]),
            r_j_kg_k: num(&c["r_gas_j_kg_k"]),
            gamma: num(&c["gamma"]),
            n_vent: 1.0,
            n_pocket: 1.0,
        },
        trip: TripSpec {
            criterion: TripCriterion::GaugePressure(num(&c["p_dpv_open_pa"])),
            accelerator: None,
        },
        water: WaterSpec {
            density_kg_m3: rho,
            kinematic_viscosity_m2_s: num(&c["mu_water_kg_m_s"]) / rho,
        },
        p_atm_pa: p_atm,
        g_m_s2: num(&c["g_m_s2"]),
        numerics: Numerics {
            // Kangastie starts the column 0.1 m into the first dry pipe.
            front_start_m: 0.1,
            max_time_s: 120.0,
            ..Numerics::default()
        },
    }
}

/// The drawn tree: trip, dry volume and first-tee arrival agree with
/// Kangastie §7.1. The transit is shorter than his (12.8 s vs 21.4 s) because
/// here the dead-end main beyond node 6 (2.25 m³ with its branch lines) traps
/// its air once the front passes node 6 and takes little water; see
/// [`kangastie_k1_as_his_program_routes_it`] for the routing that reproduces
/// his number.
#[test]
fn kangastie_k1_trip_and_transit() {
    for (roughness_m, transit_s) in [(0.045e-3, 12.77), (0.15e-3, 13.37)] {
        let input = load(roughness_m, false);
        let result = simulate(&input).expect("simulate");
        assert_eq!(result.outcome, Outcome::Reached);
        // Dry volume: 4793 l in the thesis (our sum of Appendix A: 4798.6 l).
        assert!((result.dry_volume_m3 * 1000.0 - 4793.0).abs() / 4793.0 < 0.01);
        // Trip: his isothermal program 1.014 s (gauge 2.0 → 1.945 bar, 23.6 mm orifice).
        let trip = result.trip_s.unwrap();
        assert!((trip - 1.014).abs() / 1.014 < 0.05, "trip {trip} s");
        // First tee (node 10, end of the 41.76 m DN205 pipe): "around 8.5 seconds
        // after the DPV trip event" (§7.1).
        let first_tee = result.node_arrival_s[index_of(10)].unwrap() - trip;
        assert!((first_tee - 8.5).abs() < 0.5, "first tee {first_tee} s");
        // Regression value of this solver (no published reference for this routing).
        let transit = result.transit_s.unwrap();
        assert!((transit - transit_s).abs() < 0.1, "transit {transit} s");
    }
}

/// Kangastie's program fills the dead-end main 6-28-27-5-…-16 before the
/// open head: it is flagged "flow line" in his BIM file, his Fig. 7.3 shows no
/// volume step when the front passes node 6 and the gas volume falls to zero
/// at arrival, and his Fig. 7.5 fills the flow-line pipes one after another.
/// Routing the head's branch line from node 16 (the far end of that main)
/// instead of node 6 reproduces his transit times: 21.4 s (ε 0.045 mm) and
/// 22.5 s (ε 0.15 mm); the commercial program gave 22.23 s.
#[test]
fn kangastie_k1_as_his_program_routes_it() {
    for (roughness_m, kangastie_transit) in [(0.045e-3, 21.4), (0.15e-3, 22.5)] {
        let input = load(roughness_m, true);
        let result = simulate(&input).expect("simulate");
        assert_eq!(result.outcome, Outcome::Reached);
        let transit = result.transit_s.unwrap();
        assert!(
            (transit - kangastie_transit).abs() / kangastie_transit < 0.02,
            "transit {transit} s vs {kangastie_transit} s"
        );
        // Fig. 7.4: the gas ahead of the front peaks near 6 bar(a) just before arrival.
        let peak = result
            .samples
            .iter()
            .filter_map(|sample| sample.vent_gas_pa)
            .fold(0.0_f64, f64::max)
            + input.p_atm_pa;
        assert!((peak - 6.0e5).abs() / 6.0e5 < 0.08, "peak gas {peak} Pa");
    }
}
