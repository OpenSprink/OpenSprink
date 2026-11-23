//! Published worked examples for further calculation modes.
//!
//! Every expected number below is taken from a **public** worked example or a
//! published design table, not from `spri-hydraulics`:
//!
//! | test | source |
//! |---|---|
//! | `fm_ds3_0_*` | FM Global DS 3-0 (2010-03), §2.1.2.3.4 balancing examples |
//! | `nfpa13_afsa_*` | AFSA Applied Sprinkler Technology 203, Exercise 4 (NFPA 13) |
//! | `en_ss_cp52_*` | Newham/SS CP 52 metric three-head worked example |
//! | `antifreeze_*` | Viking technical article "Calculating Friction Loss" (2006) |
//! | `antifreeze_density_*` | Viking technical article "Adjusting Flows for Liquids Other Than Water" (2008) |
//! | `power_law_*` | NETZSCH application note AN 158 (power-law pipe flow) |
//! | `foam_premix_*` | Fomtec Enviro concentrate friction data (Viking bulletin F_021725) |
//! | `pump_*` | Hydraulic Institute Data Tool, combined pump/system curve worked example |
//!
//! Tolerances are stated per figure. Where the published source itself is a
//! rounded / chart-read value, the tolerance says so; the causes are recorded
//! in the hand-calculation notes.
//!
//! Sources (public):
//! * FM Global DS 3-0 (2010-03), <https://www.fm.com>
//! * AFSA Applied Sprinkler Technology 203, <http://www.fss-slc.com/Training/Hydro%20Calcs/Hyd%20Calcs%20class%203.pdf>
//! * Newham/SS CP 52, <https://newhamtech.com/guides/sprinkler-hydraulic-calculations>
//! * Viking 2006, <https://www.vikinggroupinc.com/sites/default/files/documents/Calculating%20Friction%20Loss.pdf>
//! * Viking 2008, <https://www.vikinggroupinc.com/sites/default/files/documents/Hydraulic%20Calculations.pdf>
//! * NETZSCH AN 158, <https://analyzing-testing.netzsch.com/en-US/application-literature/processing-non-newtonian-products-determining-the-pressure-drop-for-a-power-law-fluid-along-a-straight-circular-pipe>
//! * Fomtec/Viking F_021725, <https://www.vikinggroupinc.com/sites/default/files/2025-05/F_021725_01.pdf>
//! * Hydraulic Institute Data Tool, <https://datatool.pumps.org/pump-fundamentals/combined>

use spri_calc::{
    required_supply_pressure_bar_with_table, search_worst_sprinkler_with_table,
    solve_project_with_table, CalcOptions,
};
use spri_catalog::default_equivalent_table;
use spri_hydraulics::CompatProfile;
use spri_model::network::{
    CurvePoint, Emitter, EmitterKind, Node, Pipe, PipeRole, Pump, Supply, SupplyKind,
};
use spri_model::units::{Flow, KFactor, Length, Pressure, Viscosity};
use spri_model::{
    EmitterId, FoamData, FrictionMethod, NodeId, PipeId, PremixRef, Project, PumpId, SupplyId,
};

/// Exact physical constants: the standards' 6.05e5 Hazen–Williams constant,
/// exact static head and the exact Darcy constant.
fn options() -> CalcOptions {
    CalcOptions {
        profile: CompatProfile::Exact,
        ..CalcOptions::default()
    }
}

fn catalog() -> spri_catalog::EquivalentLengthTable {
    default_equivalent_table()
}

fn solve(project: &Project) -> spri_model::Results {
    solve_project_with_table(project, &catalog(), &options()).expect("published example must solve")
}

fn add_node(project: &mut Project, number: &str, elevation_m: f64) -> NodeId {
    let id = NodeId::new();
    let mut node = Node::new(id, number);
    node.elevation = Length::from_m(elevation_m);
    project.network.insert_node(node);
    id
}

/// A pipe with an explicit hydraulic diameter (the published example's bore)
/// and no fitting counts.
///
/// `nominal_dn` is only the presentation size; the element-stored
/// [`Pipe::inner_diameter_override`] is the hydraulic source (the same
/// precedence the solver uses for a file-stored diameter).
fn add_pipe(
    project: &mut Project,
    number: &str,
    from: NodeId,
    to: NodeId,
    inner_diameter_mm: f64,
    length_m: f64,
) -> PipeId {
    let mut pipe = Pipe::new(PipeId::new(), number, from, to, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.inner_diameter_override = Some(Length::from_mm(inner_diameter_mm));
    pipe.length = Length::from_m(length_m);
    let id = pipe.id;
    project.network.insert_pipe(pipe);
    id
}

fn add_sprinkler(
    project: &mut Project,
    number: &str,
    node: NodeId,
    k_l_min_bar: f64,
    exponent: f64,
    min_pressure_bar: Option<f64>,
) -> EmitterId {
    let id = EmitterId::new();
    let mut emitter = Emitter::new(id, number, EmitterKind::Sprinkler, node);
    emitter.k_factor = KFactor::from_l_min_bar(k_l_min_bar, exponent);
    emitter.min_pressure = min_pressure_bar.map(Pressure::from_bar);
    project.network.insert_emitter(emitter);
    id
}

fn add_hydrant(project: &mut Project, node: NodeId, flow_l_min: f64) {
    let mut emitter = Emitter::new(EmitterId::new(), "H", EmitterKind::Hydrant, node);
    emitter.min_flow = Flow::from_l_min(flow_l_min);
    project.network.insert_emitter(emitter);
}

fn add_fixed_supply(project: &mut Project, number: &str, node: NodeId, bar: f64) {
    let mut supply = Supply::new(SupplyId::new(), number, node);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(bar));
    project.network.insert_supply(supply);
}

fn close(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: solver {actual:.12}, published {expected:.12}, difference {:.3e} \
         (tolerance {tolerance:.3e})",
        (actual - expected).abs()
    );
}

// ---------------------------------------------------------------------------
// FM Global DS 3-0 (2010-03) §2.1.2.3.4 — balancing two systems at one point
// ---------------------------------------------------------------------------
//
// Example 1 (gpm/psi): in-rack demand 135 gpm @ 35 psi at its BOR, including a
// 6.1 psi elevation **gain**; ceiling demand 660 gpm @ 45 psi, including a
// 1.3 psi elevation **loss**.  Balancing the lower pressure up to 45 psi gives
// Q_adj = 135·[(45+6.1)/(35+6.1)]^0.5 = 151 gpm, total 811 gpm (metric: 570
// l/min adjusted, 3070 l/min total, 45 psi = 3.10 bar).

#[test]
fn fm_ds3_0_example_1_balances_in_rack_up_to_the_ceiling() {
    let mut project = Project::new();
    let junction = add_node(&mut project, "J", 0.0);
    // In-rack sprinklers are below the connection: the water gains 0.42 bar.
    let in_rack = add_node(&mut project, "R", -(0.42 / 0.0981));
    // Ceiling sprinklers are above the connection: 0.09 bar is lost.
    let ceiling = add_node(&mut project, "C", 0.09 / 0.0981);

    // Zero-loss links: the published balance is about the subsystem demands at
    // the connection, not about pipe friction inside them.
    add_pipe(&mut project, "J-R", junction, in_rack, 500.0, 0.001);
    add_pipe(&mut project, "J-C", junction, ceiling, 500.0, 0.001);

    // K referred to the sprinkler elevation: Q = K·sqrt(p_sprinkler).
    // In-rack: 510 l/min at 2.41 + 0.42 = 2.83 bar.
    let k_in_rack = 510.0 / (2.41_f64 + 0.42).sqrt();
    // Ceiling: 2500 l/min at 3.10 - 0.09 = 3.01 bar.
    let k_ceiling = 2500.0 / (3.10_f64 - 0.09).sqrt();
    let rack = add_sprinkler(&mut project, "R1", in_rack, k_in_rack, 0.5, None);
    let ceil = add_sprinkler(&mut project, "C1", ceiling, k_ceiling, 0.5, None);
    add_fixed_supply(&mut project, "E0", junction, 3.10);

    let results = solve(&project);
    // FM example 1: adjusted in-rack flow 151 gpm = 570 l/min (rounded).
    close(
        results.emitter[&rack].flow.l_min(),
        570.0,
        3.0,
        "FM example 1 adjusted in-rack flow",
    );
    close(
        results.emitter[&ceil].flow.l_min(),
        2500.0,
        1.0,
        "FM example 1 ceiling flow",
    );
    close(
        results.emitter[&rack].flow.l_min() + results.emitter[&ceil].flow.l_min(),
        3070.0,
        4.0,
        "FM example 1 total demand",
    );
    close(
        results.node[&junction].pressure.bar(),
        3.10,
        1.0e-9,
        "FM example 1 common-point pressure",
    );
    // The in-rack sprinkler sits 6.1 psi (0.42 bar) below the connection.
    close(
        results.node[&in_rack].pressure.bar(),
        3.10 + 0.42,
        1.0e-6,
        "FM example 1 in-rack elevation gain",
    );
    close(
        results.node[&ceiling].pressure.bar(),
        3.10 - 0.09,
        1.0e-6,
        "FM example 1 ceiling elevation loss",
    );
}

#[test]
fn fm_ds3_0_example_2_balances_two_large_systems_with_exponent_054() {
    // Example 2 (metric): in-rack 1800 l/min @ 5.17 bar including 2.09 bar
    // elevation; ceiling 2082 l/min @ 5.52 bar including 2.36 bar elevation.
    // Q_adj = 1800·[(5.52-2.09)/(5.17-2.09)]^0.54 = 1904 l/min; total 3986.
    let mut project = Project::new();
    let junction = add_node(&mut project, "J", 0.0);
    let in_rack = add_node(&mut project, "R", 2.09 / 0.0981);
    let ceiling = add_node(&mut project, "C", 2.36 / 0.0981);
    add_pipe(&mut project, "J-R", junction, in_rack, 500.0, 0.001);
    add_pipe(&mut project, "J-C", junction, ceiling, 500.0, 0.001);

    let k_in_rack = 1800.0 / (5.17_f64 - 2.09).powf(0.54);
    let k_ceiling = 2082.0 / (5.52_f64 - 2.36).powf(0.54);
    let rack = add_sprinkler(&mut project, "R1", in_rack, k_in_rack, 0.54, None);
    let ceil = add_sprinkler(&mut project, "C1", ceiling, k_ceiling, 0.54, None);
    add_fixed_supply(&mut project, "E0", junction, 5.52);

    let results = solve(&project);
    close(
        results.emitter[&rack].flow.l_min(),
        1904.0,
        5.0,
        "FM example 2 adjusted in-rack flow",
    );
    close(
        results.emitter[&ceil].flow.l_min(),
        2082.0,
        1.0,
        "FM example 2 ceiling flow",
    );
    close(
        results.emitter[&rack].flow.l_min() + results.emitter[&ceil].flow.l_min(),
        3986.0,
        6.0,
        "FM example 2 total demand",
    );
    close(
        results.node[&junction].pressure.bar(),
        5.52,
        1.0e-9,
        "FM example 2 common-point pressure",
    );
    close(
        results.node[&in_rack].pressure.bar(),
        5.52 - 2.09,
        1.0e-6,
        "FM example 2 in-rack elevation pressure",
    );
    close(
        results.node[&ceiling].pressure.bar(),
        5.52 - 2.36,
        1.0e-6,
        "FM example 2 ceiling elevation pressure",
    );
}

// ---------------------------------------------------------------------------
// NFPA 13 branch balance — AFSA Applied Sprinkler Technology 203, Exercise 4
// ---------------------------------------------------------------------------
//
// "Two branch lines meet at the junction point ... BL1 has a demand of
// 64 gpm at 17.55 psi, BL2 a demand of 36.5 gpm at 15.30 psi."  The lower
// branch is balanced up: K_BL2 = 36.5/√15.30 = 9.33 gpm/psi^0.5,
// Q_BL2 = 9.33·√17.55 = 39.1 gpm, total 103.1 gpm @ 17.55 psi.

#[test]
fn nfpa13_afsa_branch_line_balancing_exercise() {
    let mut project = Project::new();
    let junction = add_node(&mut project, "J", 0.0);
    let bl1 = add_node(&mut project, "A", 0.0);
    let bl2 = add_node(&mut project, "B", 0.0);
    add_pipe(&mut project, "J-A", junction, bl1, 500.0, 0.001);
    add_pipe(&mut project, "J-B", junction, bl2, 500.0, 0.001);

    // Published branch K-factors: K = Q / sqrt(P), gpm and psi.
    let k_bl1 = 64.0 / 17.55_f64.sqrt();
    let k_bl2 = 36.5 / 15.30_f64.sqrt();
    close(k_bl2, 9.33, 0.005, "AFSA published K_BL2");
    let a = {
        let id = EmitterId::new();
        let mut emitter = Emitter::new(id, "BL1", EmitterKind::Sprinkler, bl1);
        emitter.k_factor = KFactor::from_gpm_psi(k_bl1, 0.5);
        project.network.insert_emitter(emitter);
        id
    };
    let b = {
        let id = EmitterId::new();
        let mut emitter = Emitter::new(id, "BL2", EmitterKind::Sprinkler, bl2);
        emitter.k_factor = KFactor::from_gpm_psi(k_bl2, 0.5);
        project.network.insert_emitter(emitter);
        id
    };
    add_fixed_supply(
        &mut project,
        "E0",
        junction,
        Pressure::from_psi(17.55).bar(),
    );

    let results = solve(&project);
    close(results.emitter[&a].flow.gpm(), 64.0, 0.05, "AFSA BL1 flow");
    close(
        results.emitter[&b].flow.gpm(),
        39.1,
        0.05,
        "AFSA BL2 balanced flow",
    );
    close(
        results.emitter[&a].flow.gpm() + results.emitter[&b].flow.gpm(),
        103.1,
        0.05,
        "AFSA total balanced flow",
    );
    close(
        results.node[&junction].pressure.psi(),
        17.55,
        1.0e-6,
        "AFSA junction pressure",
    );
}

// ---------------------------------------------------------------------------
// Metric three-head branch — Newham / SS CP 52 worked example
// ---------------------------------------------------------------------------
//
// Inputs: three K 80 sprinklers, 12 m² each, 5 mm/min density (60 l/min at the
// remote head), C = 120, two 3.2 m DN 27.3 mm segments and one 3.0 m DN 36.0 mm
// segment.  Published: 60.0 / 62.8 / 72.5 l/min at 0.562 / 0.617 / 0.822 bar;
// branch inlet 195.4 l/min @ 0.940 bar; losses 0.054 / 0.205 / 0.118 bar
// (0.0170 / 0.0640 / 0.0393 bar/m).

fn metric_three_head_branch(
    supply_bar: f64,
) -> (Project, [NodeId; 3], [PipeId; 3], [EmitterId; 3]) {
    let mut project = Project::new();
    let inlet = add_node(&mut project, "T0", 0.0);
    let h3 = add_node(&mut project, "H3", 0.0);
    let h2 = add_node(&mut project, "H2", 0.0);
    let h1 = add_node(&mut project, "H1", 0.0);
    // Pipe 1 is the remote head's segment, pipe 3 the one to the range pipe.
    let pipe_1 = add_pipe(&mut project, "H1-H2", h1, h2, 27.3, 3.2);
    let pipe_2 = add_pipe(&mut project, "H2-H3", h2, h3, 27.3, 3.2);
    let pipe_3 = add_pipe(&mut project, "H3-T0", h3, inlet, 36.0, 3.0);
    // Published density requirement: 5 mm/min over 12 m² = 60 l/min, so
    // p = (60/80)² = 0.5625 bar (the table prints 0.562).
    let emitters = [
        add_sprinkler(&mut project, "S1", h1, 80.0, 0.5, Some(0.5625)),
        add_sprinkler(&mut project, "S2", h2, 80.0, 0.5, Some(0.5625)),
        add_sprinkler(&mut project, "S3", h3, 80.0, 0.5, Some(0.5625)),
    ];
    add_fixed_supply(&mut project, "E0", inlet, supply_bar);
    (project, [h1, h2, h3], [pipe_1, pipe_2, pipe_3], emitters)
}

#[test]
fn en_ss_cp52_three_head_branch_given_branch_inlet_pressure() {
    let (project, nodes, pipes, emitters) = metric_three_head_branch(0.940);
    let results = solve(&project);

    // Published head pressures and flows, remote → near.
    let expected = [
        (nodes[0], emitters[0], 0.562, 60.0),
        (nodes[1], emitters[1], 0.617, 62.8),
        (nodes[2], emitters[2], 0.822, 72.5),
    ];
    for (index, (node, emitter, pressure, flow)) in expected.iter().enumerate() {
        close(
            results.node[node].pressure.bar(),
            *pressure,
            0.002,
            &format!("three-head S{} pressure", index + 1),
        );
        close(
            results.emitter[emitter].flow.l_min(),
            *flow,
            0.1,
            &format!("three-head S{} flow", index + 1),
        );
    }
    // Published losses: 0.054, 0.205, 0.118 bar; per metre 0.0170, 0.0640,
    // 0.0393.
    let losses = [
        (pipes[0], 0.054, 0.0170),
        (pipes[1], 0.205, 0.0640),
        (pipes[2], 0.118, 0.0393),
    ];
    for (pipe, loss, per_metre) in losses {
        close(
            results.pipe[&pipe].friction_loss.bar().abs(),
            loss,
            0.002,
            "three-head segment loss",
        );
        let length_m = project.network.pipes.get(&pipe).expect("pipe").length.m();
        close(
            results.pipe[&pipe].friction_loss.bar().abs() / length_m,
            per_metre,
            0.0005,
            "three-head loss per metre",
        );
    }
    // Branch inlet demand 195.4 l/min at 0.940 bar.
    close(
        results.pipe[&pipes[2]].flow.l_min().abs(),
        195.4,
        0.1,
        "three-head branch inlet flow",
    );
    close(
        results.node[&nodes[2]].pressure.bar() + results.pipe[&pipes[2]].friction_loss.bar().abs(),
        0.940,
        0.001,
        "three-head branch inlet pressure",
    );
}

#[test]
fn en_ss_cp52_required_pressure_and_worst_sprinkler_match_the_published_demand() {
    // The published branch needs 0.940 bar at its inlet for 0.5625 bar at the
    // remote head; the inverse mode must return that feed pressure.
    let (project, nodes, _, _) = metric_three_head_branch(5.0);
    let required =
        required_supply_pressure_bar_with_table(&project, &catalog(), &options(), None, 0.5625)
            .expect("required feed pressure");
    close(required, 0.940, 0.001, "three-head required feed pressure");

    // The two-pass worst-sprinkler search picks the remote head and returns
    // the same feed pressure.
    let search = search_worst_sprinkler_with_table(&project, &catalog(), &options(), None, 1.5)
        .expect("worst-sprinkler search");
    assert_eq!(
        search.worst.emitter,
        *project
            .network
            .emitters
            .iter()
            .find(|(_, emitter)| emitter.node == nodes[0])
            .expect("remote emitter")
            .0,
        "the remote head must be the governing sprinkler"
    );
    close(
        search.pass1_supply_bar,
        1.5,
        1.0e-12,
        "worst-sprinkler pass 1",
    );
    close(
        search.worst.required_flow_l_min,
        60.0,
        0.1,
        "worst-sprinkler required flow",
    );
    let supply = search
        .solution
        .supply_pressure
        .expect("pass 2 reports the feed pressure")
        .bar();
    close(supply, 0.940, 0.001, "worst-sprinkler feed pressure");
    close(
        search.solution.results.node[&nodes[0]].pressure.bar(),
        0.5625,
        1.0e-4,
        "worst-sprinkler prescribed head pressure",
    );
}

// ---------------------------------------------------------------------------
// Darcy–Weisbach antifreeze — Viking "Calculating Friction Loss" (2006)
// ---------------------------------------------------------------------------
//
// "400 gallons ... 50% propylene glycol ... through 30 feet of 2.5 inch
// schedule 40 steel pipe at 60 °F ... approximately 16 psi", and
// "approximately 35 psi" at −20 °F.  The article gives μ = 8.13 cP (60 °F)
// and 180 cP (−20 °F), ε = 0.00033 ft, and states the 400 gallons are per
// minute (the Hazen–Williams comparison on the same page is 15.5 psi at
// 400 gpm).  The 50 % PG specific gravities 1.041 (60 °F) and 1.085 (−20 °F)
// are from the companion Viking article "Adjusting Flows for Liquids Other
// Than Water" (2008), the same manufacturer's public data.

fn antifreeze_project(mu_pa_s: f64, rho_kg_m3: f64) -> (Project, NodeId, PipeId) {
    let mut project = Project::new();
    project.header.friction_method = FrictionMethod::DarcyWeisbach;
    project.header.fluid_density = spri_model::units::Density::from_kg_m3(rho_kg_m3);
    // ν = μ/ρ, in mm²/s.
    project.header.fluid_viscosity = Viscosity::from_mm2_s(mu_pa_s / rho_kg_m3 * 1.0e6);
    project.header.default_roughness = Some(Length::from_ft(0.00033));
    let feed = add_node(&mut project, "F", 0.0);
    let gauge = add_node(&mut project, "G", 0.0);
    // 2.5 in Schedule 40: ID 2.469 in.
    let pipe = add_pipe(
        &mut project,
        "F-G",
        feed,
        gauge,
        2.469 * 25.4,
        30.0 * 0.3048,
    );
    add_hydrant(&mut project, gauge, Flow::from_gpm(400.0).l_min());
    add_fixed_supply(&mut project, "E0", feed, 5.0);
    (project, gauge, pipe)
}

#[test]
fn antifreeze_propylene_glycol_darcy_weisbach_at_60f() {
    let (project, gauge, pipe) = antifreeze_project(8.13e-3, 1041.0);
    let results = solve(&project);
    close(
        results.pipe[&pipe].flow.l_min(),
        Flow::from_gpm(400.0).l_min(),
        0.1,
        "antifreeze 60 °F flow",
    );
    // Published "approximately 16 psi"; the article's own ε = 0.00033 ft and
    // ν = μ/ρ give 18.2 psi with full Colebrook.  The 2.5 psi tolerance
    // covers the article's chart reading.
    close(
        results.pipe[&pipe].friction_loss.psi(),
        16.0,
        2.5,
        "antifreeze 60 °F friction loss",
    );
    close(
        results.node[&gauge].pressure.bar(),
        5.0 - results.pipe[&pipe].friction_loss.bar(),
        1.0e-9,
        "antifreeze 60 °F outlet pressure",
    );
}

#[test]
fn antifreeze_propylene_glycol_darcy_weisbach_at_minus_20f() {
    let (project, gauge, pipe) = antifreeze_project(180.0e-3, 1085.0);
    let results = solve(&project);
    close(
        results.pipe[&pipe].flow.l_min(),
        Flow::from_gpm(400.0).l_min(),
        0.1,
        "antifreeze −20 °F flow",
    );
    // Published "approximately 35 psi"; full Colebrook with the article's data
    // gives 33.3 psi.
    close(
        results.pipe[&pipe].friction_loss.psi(),
        35.0,
        2.5,
        "antifreeze −20 °F friction loss",
    );
    close(
        results.node[&gauge].pressure.bar(),
        5.0 - results.pipe[&pipe].friction_loss.bar(),
        1.0e-9,
        "antifreeze −20 °F outlet pressure",
    );
}

#[test]
fn antifreeze_density_adjusted_starting_pressure_preaction_example() {
    // Viking (2008): 50 % propylene glycol at −20 °F, SG = 1.085, OH-2,
    // 130 ft² at 0.2 gpm/ft² = 26 gpm, K 8.0.  Water-basis p = (26/8)² =
    // 10.56 psi; the adjusted starting pressure for the water calculation is
    // 11.39 psi, at which the K 8.0 head discharges 27 gpm.
    let mut project = Project::new();
    project.header.fluid_density = spri_model::units::Density::from_kg_m3(1085.0);
    project.header.fluid_viscosity = Viscosity::from_mm2_s(1.0);
    let feed = add_node(&mut project, "F", 0.0);
    let head = add_node(&mut project, "S1", 0.0);
    add_pipe(&mut project, "F-S1", feed, head, 53.0, 0.001);
    let id = EmitterId::new();
    let mut emitter = Emitter::new(id, "S1", EmitterKind::Sprinkler, head);
    emitter.k_factor = KFactor::from_gpm_psi(8.0, 0.5);
    project.network.insert_emitter(emitter);
    add_fixed_supply(&mut project, "E0", feed, Pressure::from_psi(11.39).bar());

    let results = solve(&project);
    close(
        results.node[&head].pressure.psi(),
        11.39,
        1.0e-4,
        "antifreeze density example starting pressure",
    );
    close(
        results.emitter[&id].flow.gpm(),
        27.0,
        0.05,
        "antifreeze density example adjusted flow",
    );
    // The water-basis K is what the standard's adjusted-pressure method
    // expects: the engine must not silently apply SG to the K law (finding
    // records that the user raises the pressure instead).
    close(
        results.emitter[&id].flow.gpm(),
        8.0 * 11.39_f64.sqrt(),
        1.0e-3,
        "antifreeze density example uses the water-basis K",
    );
}

// ---------------------------------------------------------------------------
// Power-law foam premix — NETZSCH AN 158
// ---------------------------------------------------------------------------
//
// Shampoo, R = 0.0125 m, L = 10 m, Q = 0.0005 m³/s, n = 0.1506,
// k = 48.7 Pa·sⁿ → Δp = 212 kPa (2.12 bar).  The engine's laminar
// Metzner–Reed branch must reproduce the exact capillary solution.

fn premix_project(n: f64, k: f64, rho: f64) -> (Project, NodeId, PipeId) {
    let mut project = Project::new();
    project.header.friction_method = FrictionMethod::PowerLaw;
    project.header.fluid_density = spri_model::units::Density::from_kg_m3(rho);
    project.header.foam = Some(FoamData {
        premix: Some(PremixRef {
            id: 9001,
            name: "published power-law example".to_string(),
            density_kg_m3: rho,
            flow_index_n: n,
            consistency_pa_s_n: k,
            r_squared: 1.0,
            shear_rate_range_1_s: (1.0, 10_000.0),
            correction: spri_model::NonNewtonianCorrection::None,
        }),
        ..FoamData::default()
    });
    let feed = add_node(&mut project, "F", 0.0);
    let gauge = add_node(&mut project, "G", 0.0);
    let pipe = add_pipe(&mut project, "F-G", feed, gauge, 25.0, 10.0);
    add_hydrant(&mut project, gauge, 30.0);
    add_fixed_supply(&mut project, "E0", feed, 5.0);
    (project, gauge, pipe)
}

#[test]
fn power_law_netzsch_shampoo_example_matches_the_published_pressure_drop() {
    let (project, gauge, pipe) = premix_project(0.1506, 48.7, 1000.0);
    let results = solve(&project);
    close(
        results.pipe[&pipe].flow.l_min(),
        30.0,
        1.0e-6,
        "power-law example flow",
    );
    // Published 212 kPa = 2.12 bar; the exact power-law solution of the same
    // data is 2.126 bar.
    close(
        results.pipe[&pipe].friction_loss.bar(),
        2.12,
        0.02,
        "power-law example pressure drop",
    );
    close(
        results.node[&gauge].pressure.bar(),
        5.0 - results.pipe[&pipe].friction_loss.bar(),
        1.0e-9,
        "power-law example outlet pressure",
    );
}

#[test]
fn foam_premix_fomtec_concentrate_table_is_reproduced_within_the_design_curve() {
    // Fomtec Enviro (Viking bulletin F_021725, 20 °C): DN 65 (2.5 in Sch 40,
    // ID 62.7 mm) at 189 l/min → 0.042 bar/m; DN 100 (4 in, ID 102.3 mm) at
    // 946 l/min → 0.027 bar/m.  The fit is a least-squares power law of the
    // public Fomtec viscosity curve: n = 0.3072, K = 15.53 Pa·sⁿ, ρ = 1040.
    let (project, _gauge, pipe) =
        premix_project(0.307_195_253_478_213_75, 15.531_209_486_705_01, 1040.0);
    let mut project = project;
    project
        .network
        .pipes
        .get_mut(&pipe)
        .expect("pipe")
        .inner_diameter_override = Some(Length::from_mm(62.7));
    project.network.pipes.get_mut(&pipe).expect("pipe").length = Length::from_m(1.0);
    // Replace the fixed 30 l/min hydrant with the table's 189 l/min.
    for emitter in project.network.emitters.values_mut() {
        emitter.min_flow = Flow::from_l_min(189.0);
    }
    let results = solve(&project);
    // The table is a 3σ design curve, not the least-squares mean; the engine
    // is 21 % above it at this point (finding F-02).  Tolerance ±25 %.
    close(
        results.pipe[&pipe].friction_loss.bar(),
        0.042,
        0.0105,
        "Fomtec DN65 189 l/min loss per metre",
    );

    let mut project = project.clone();
    let pipe = *project.network.pipes.keys().next().expect("one pipe");
    project
        .network
        .pipes
        .get_mut(&pipe)
        .expect("pipe")
        .inner_diameter_override = Some(Length::from_mm(102.3));
    for emitter in project.network.emitters.values_mut() {
        emitter.min_flow = Flow::from_l_min(946.0);
    }
    let results = solve(&project);
    close(
        results.pipe[&pipe].friction_loss.bar(),
        0.027,
        0.00675,
        "Fomtec DN100 946 l/min loss per metre",
    );
}

// ---------------------------------------------------------------------------
// Pump / system curve intersection — Hydraulic Institute Data Tool
// ---------------------------------------------------------------------------
//
// System: static 265 ft (80.77 m), Δh = 80.77 m + 4.59e-3·Q² (Q in m³/h),
// i.e. 4.026 in ID (102.26 mm), 1255 ft (382.52 m), f = 0.02 and ΣK = 3.79.
// Pump points: (0 gpm, 380 ft), (150, 330.5), (200, 296), (300, 200).
// Published operating point 200 gpm @ 296 ft; with the tank 10 ft higher,
// 190.6 gpm.

fn pump_project(static_head_ft: f64) -> (Project, PipeId) {
    let mut project = Project::new();
    project.header.friction_method = FrictionMethod::DarcyWeisbach;
    project.header.fluid_viscosity = Viscosity::from_mm2_s(1.0);
    // 0.045 mm is the NFPA 13 Table A.27.2.4.8.2 commercial-steel roughness;
    // the HI example fixes f = 0.02 instead of naming a roughness.
    project.header.default_roughness = Some(Length::from_mm(0.045));
    let bottom = add_node(&mut project, "S", 0.0);
    let top = add_node(&mut project, "T", Length::from_ft(static_head_ft).m());
    // 1255 ft of 4 in Schedule 40 plus the published ΣK = 3.79 converted at
    // f = 0.02: L_eq = 3.79·D/f = 19.38 m.
    let pipe = add_pipe(
        &mut project,
        "S-T",
        bottom,
        top,
        4.026 * 25.4,
        1255.0 * 0.3048 + 3.79 * (4.026 * 0.0254) / 0.02,
    );
    add_fixed_supply(&mut project, "E0", bottom, 0.0);
    add_fixed_supply(&mut project, "E1", top, 0.0);

    let mut pump = Pump::new(PumpId::new(), "P1");
    pump.node = Some(bottom);
    pump.curve = vec![
        CurvePoint {
            flow: Flow::from_gpm(0.0),
            head_m: Length::from_ft(380.0),
        },
        CurvePoint {
            flow: Flow::from_gpm(150.0),
            head_m: Length::from_ft(330.5),
        },
        CurvePoint {
            flow: Flow::from_gpm(200.0),
            head_m: Length::from_ft(296.0),
        },
        CurvePoint {
            flow: Flow::from_gpm(300.0),
            head_m: Length::from_ft(200.0),
        },
    ];
    project.network.insert_pump(pump);
    (project, pipe)
}

#[test]
fn pump_hydraulic_institute_example_operating_point() {
    let (project, pipe) = pump_project(265.0);
    let results = solve(&project);
    close(
        results.pipe[&pipe].flow.gpm(),
        200.0,
        4.0,
        "HI pump example operating flow",
    );
    // Published pump head 296 ft (90.22 m = 8.851 bar); the pipe's static +
    // friction loss is the head the pump delivers.
    close(
        results.pipe[&pipe].total_loss.mwc() / 0.3048,
        296.0,
        3.0,
        "HI pump example pump head",
    );
    close(
        results.pipe[&pipe].static_loss.mwc() / 0.3048,
        265.0,
        0.2,
        "HI pump example static head",
    );
}

#[test]
fn pump_hydraulic_institute_example_with_a_higher_tank_level() {
    let (project, pipe) = pump_project(275.0);
    let results = solve(&project);
    close(
        results.pipe[&pipe].flow.gpm(),
        190.6,
        4.0,
        "HI pump example raised-tank flow",
    );
    // The published quadratic gives 303.2 ft at 190.6 gpm; the model's
    // monotone cubic through the same four points is within 1 ft.
    close(
        results.pipe[&pipe].total_loss.mwc() / 0.3048,
        303.2,
        3.5,
        "HI pump example raised-tank head",
    );
}
