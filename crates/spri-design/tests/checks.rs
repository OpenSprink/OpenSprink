//! Integration tests for the design-basis tables and the pass/fail engine.
//!
//! Synthetic networks are deliberately tiny: one DN 150 main from a fixed
//! supply to `n` sprinklers on zero-length stubs (the solver merges the stubs
//! as ideal connectors). Table values are asserted against the numbers copied
//! in [`spri_design::basis`].

use approx::assert_relative_eq;
use spri_calc::{solve_project_with_table, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_design::{check, design_basis, ids, DesignBasis, DesignReport, Standard, SupplyBoundary};
use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind};
use spri_model::units::{Flow, KFactor, Length, Pressure};
use spri_model::{DesignArea, DesignAreaId, EmitterId, NodeId, PipeId, Project, Results, SupplyId};

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

struct Fixture {
    standard: &'static str,
    hazard: &'static str,
    sprinklers: usize,
    design_area_m2: f64,
    coverage_m2: f64,
    supply_bar: f64,
    k_factor: f64,
    main_dn: i32,
    main_inner_mm: f64,
}

impl Fixture {
    fn new(standard: &'static str, hazard: &'static str) -> Self {
        Self {
            standard,
            hazard,
            sprinklers: 4,
            design_area_m2: 84.0,
            coverage_m2: 21.0,
            supply_bar: 6.0,
            k_factor: 80.0,
            main_dn: 150,
            main_inner_mm: 159.0,
        }
    }

    fn build(&self) -> Project {
        let mut project = Project::new();
        project.header.standard = self.standard.to_string();
        project.header.hazard_class = self.hazard.to_string();

        let feed = NodeId::new();
        let joint = NodeId::new();
        project.network.insert_node(Node::new(feed, "1"));
        project.network.insert_node(Node::new(joint, "2"));

        let mut main = Pipe::new(PipeId::new(), "Z 1-2", feed, joint, PipeRole::Zuleitung);
        main.nominal_dn = self.main_dn;
        main.inner_diameter = Length::from_mm(self.main_inner_mm);
        main.length = Length::from_m(5.0);
        main.c_factor = Some(120.0);
        project.network.insert_pipe(main);

        let area_id = DesignAreaId::new();
        let mut members = Vec::new();
        for index in 0..self.sprinklers {
            let node = NodeId::new();
            project
                .network
                .insert_node(Node::new(node, format!("{}", index + 3)));
            project.network.insert_pipe(Pipe::new(
                PipeId::new(),
                format!("stub {index}"),
                joint,
                node,
                PipeRole::Strangrohr,
            ));
            let mut emitter = Emitter::new(
                EmitterId::new(),
                format!("S{}", index + 1),
                EmitterKind::Sprinkler,
                node,
            );
            emitter.k_factor = KFactor::from_l_min_bar(self.k_factor, 0.5);
            emitter.coverage_area_m2 = Some(self.coverage_m2);
            emitter.design_area = Some(area_id);
            members.push(emitter.id);
            project.network.insert_emitter(emitter);
        }

        let mut area = DesignArea::new(area_id, "A1", 0.0, self.design_area_m2);
        area.members = members;
        area.max_protection_area_m2 = self.coverage_m2;
        area.sprinkler_count = self.sprinklers as i32;
        project.design_areas.push(area);

        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(self.supply_bar));
        project.network.insert_supply(supply);

        project
    }
}

fn solve(project: &Project) -> Results {
    solve_project_with_table(
        project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("synthetic solve")
}

/// Supply figures of the fixture, supplied to the check the same way
/// `spri-ocs` passes its calculation's `SupplyFigures`.
fn boundary(project: &Project) -> SupplyBoundary {
    let available = project
        .network
        .supplies
        .values()
        .next()
        .map(|supply| match &supply.kind {
            SupplyKind::FixedPressure(pressure) => pressure.bar(),
            SupplyKind::Tank { level_m } => level_m.m() * spri_model::HEAD_BAR_PER_M,
            SupplyKind::Curve(points) => points.first().map_or(0.0, |point| point.pressure.bar()),
        });
    let required = 1.0;
    SupplyBoundary {
        required_bar: Some(required),
        available_bar: available,
        reserve_bar: available.map(|value| value - required),
    }
}

fn report(project: &Project) -> DesignReport {
    let results = solve(project);
    check(project, &results, &boundary(project)).expect("design report")
}

fn failed(report: &DesignReport, id: &str) -> bool {
    report
        .checks_by_id(id)
        .any(|check| check.passed == Some(false))
}

fn check_text(report: &DesignReport) -> String {
    report
        .checks
        .iter()
        .map(|check| format!("{}={:?}", check.id, check.passed))
        .collect::<Vec<_>>()
        .join(", ")
}

// ---------------------------------------------------------------------------
// Table lookups (at least three hazard classes per standard)
// ---------------------------------------------------------------------------

fn basis(standard: &str, hazard: &str) -> DesignBasis {
    let mut project = Project::new();
    project.header.standard = standard.to_string();
    project.header.hazard_class = hazard.to_string();
    design_basis(Standard::parse(standard).expect("standard"), &project).expect("basis")
}

#[test]
fn vds_table_lookups() {
    // Table 6.01 lines 1368/1370/1375; Table 11.01 lines 3292–3294;
    // Table G.05 lines 6994–7007; §7.1.1 lines 1506–1510.
    let lh = basis("VdS CEA 4001", "LH");
    assert_eq!(lh.hazard_class, "LH");
    assert_relative_eq!(
        lh.design_density_mm_min.unwrap(),
        2.25,
        max_relative = 1e-12
    );
    assert_relative_eq!(lh.design_area_m2.unwrap(), 84.0, max_relative = 1e-12);
    assert_relative_eq!(
        lh.max_area_per_sprinkler_m2.unwrap(),
        21.0,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        lh.min_end_head_pressure_bar.unwrap(),
        0.7,
        max_relative = 1e-12
    );
    assert_relative_eq!(lh.duration_min.unwrap(), 30.0, max_relative = 1e-12);
    assert_relative_eq!(
        lh.min_k_factor_l_min_bar.unwrap(),
        57.0,
        max_relative = 1e-12
    );

    let oh2 = basis("VdS CEA 4001", "OH2");
    assert_relative_eq!(
        oh2.design_density_mm_min.unwrap(),
        5.0,
        max_relative = 1e-12
    );
    assert_relative_eq!(oh2.design_area_m2.unwrap(), 144.0, max_relative = 1e-12);
    assert_relative_eq!(
        oh2.max_area_per_sprinkler_m2.unwrap(),
        12.0,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        oh2.min_end_head_pressure_bar.unwrap(),
        0.35,
        max_relative = 1e-12
    );
    assert_relative_eq!(oh2.duration_min.unwrap(), 40.0, max_relative = 1e-12);

    let hhp3 = basis("VdS CEA 4001", "HHP3");
    assert_relative_eq!(
        hhp3.design_density_mm_min.unwrap(),
        12.5,
        max_relative = 1e-12
    );
    assert_relative_eq!(hhp3.design_area_m2.unwrap(), 260.0, max_relative = 1e-12);
    assert_relative_eq!(
        hhp3.max_area_per_sprinkler_m2.unwrap(),
        9.0,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        hhp3.min_end_head_pressure_bar.unwrap(),
        0.5,
        max_relative = 1e-12
    );
    assert_relative_eq!(hhp3.duration_min.unwrap(), 60.0, max_relative = 1e-12);
    assert_relative_eq!(
        hhp3.min_k_factor_l_min_bar.unwrap(),
        115.0,
        max_relative = 1e-12
    );

    // Dry columns: LH is not permitted, OH2 gets the +25 % area (180 m²).
    let mut dry = Project::new();
    dry.header.standard = "VdS CEA 4001".to_string();
    dry.header.hazard_class = "OH2".to_string();
    dry.legacy.insert(
        "ocs.plugin_settings".to_string(),
        serde_json::json!({ "system": "Dry" }),
    );
    let dry_oh2 = design_basis(Standard::VdsCea4001, &dry).expect("dry OH2 basis");
    assert_relative_eq!(dry_oh2.design_area_m2.unwrap(), 180.0, max_relative = 1e-12);
    assert_eq!(dry_oh2.system_type, spri_design::SystemType::Dry);
}

#[test]
fn nfpa_table_lookups() {
    // Table 19.2.3.1.1: Light 0.1/1500, OH2 0.2/1500, EH2 0.4/2500.
    // 1 gpm/ft² = 40.745833… mm/min; 1 ft² = 0.09290304 m².
    let light = basis("NFPA 13", "Light");
    assert_relative_eq!(
        light.design_density_gpm_ft2.unwrap(),
        0.10,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        light.design_density_mm_min.unwrap(),
        4.074_583_333_333_333,
        max_relative = 1e-12
    );
    assert_relative_eq!(light.design_area_ft2.unwrap(), 1500.0, max_relative = 1e-12);
    assert_relative_eq!(
        light.design_area_m2.unwrap(),
        139.35456,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        light.hose_allowance_l_min.unwrap(),
        378.541_178_4,
        max_relative = 1e-12
    );
    assert_relative_eq!(light.duration_min.unwrap(), 30.0, max_relative = 1e-12);
    assert!(light.max_system_pressure_bar.is_none());

    let oh2 = basis("NFPA 13", "Ordinary Group 2");
    assert_relative_eq!(
        oh2.design_density_mm_min.unwrap(),
        8.149_166_666_666_667,
        max_relative = 1e-12
    );
    assert_relative_eq!(oh2.design_area_m2.unwrap(), 139.35456, max_relative = 1e-12);
    assert_relative_eq!(
        oh2.hose_allowance_l_min.unwrap(),
        946.352_946,
        max_relative = 1e-12
    );
    assert_relative_eq!(oh2.duration_min.unwrap(), 90.0, max_relative = 1e-12);
    assert!(oh2.max_velocity_m_s.is_none());
    // Full header spellings normalize to the same row.
    let oh2_alias = basis("NFPA 13", "Ordinary Hazard Group 2");
    assert_relative_eq!(
        oh2_alias.design_density_mm_min.unwrap(),
        oh2.design_density_mm_min.unwrap(),
        max_relative = 1e-12
    );

    let eh2 = basis("NFPA 13", "EH2");
    assert_relative_eq!(
        eh2.design_density_mm_min.unwrap(),
        16.298_333_333_333_334,
        max_relative = 1e-12
    );
    assert_relative_eq!(eh2.design_area_m2.unwrap(), 232.2576, max_relative = 1e-12);
    assert_relative_eq!(
        eh2.hose_allowance_l_min.unwrap(),
        1_892.705_892,
        max_relative = 1e-12
    );
    assert_relative_eq!(eh2.duration_min.unwrap(), 120.0, max_relative = 1e-12);
    assert_relative_eq!(
        eh2.min_end_head_pressure_bar.unwrap(),
        0.482_633_010_521_785_3,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        eh2.max_system_pressure_bar.unwrap(),
        12.065_825_263_044_632,
        max_relative = 1e-12
    );
}

#[test]
fn fm_table_lookups() {
    // DS 3-26 Table 2.3.1.10, 30 ft (9 m) wet column:
    // HC-1 0.1/1500, HC-2 0.2/2500, HC-3 0.3/2500.
    let hc1 = basis("FM DS 3-0", "HC-1");
    assert_relative_eq!(
        hc1.design_density_gpm_ft2.unwrap(),
        0.10,
        max_relative = 1e-12
    );
    assert_relative_eq!(hc1.design_area_m2.unwrap(), 139.35456, max_relative = 1e-12);
    assert_relative_eq!(
        hc1.hose_allowance_l_min.unwrap(),
        946.352_946,
        max_relative = 1e-12
    );
    assert_relative_eq!(hc1.duration_min.unwrap(), 60.0, max_relative = 1e-12);
    assert_relative_eq!(
        hc1.min_end_head_pressure_bar.unwrap(),
        0.482_633_010_521_785_3,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        hc1.min_k_factor_l_min_bar.unwrap(),
        80.0,
        max_relative = 1e-12
    );

    let hc2 = basis("FM DS 3-0", "HC-2");
    assert_relative_eq!(
        hc2.design_density_mm_min.unwrap(),
        8.149_166_666_666_667,
        max_relative = 1e-12
    );
    assert_relative_eq!(hc2.design_area_m2.unwrap(), 232.2576, max_relative = 1e-12);
    assert_relative_eq!(
        hc2.hose_allowance_l_min.unwrap(),
        946.352_946,
        max_relative = 1e-12
    );

    let hc3 = basis("FM DS 3-0", "HC-3");
    assert_relative_eq!(
        hc3.design_density_mm_min.unwrap(),
        12.223_75,
        max_relative = 1e-12
    );
    assert_relative_eq!(hc3.design_area_m2.unwrap(), 232.2576, max_relative = 1e-12);
    assert_relative_eq!(
        hc3.hose_allowance_l_min.unwrap(),
        1_892.705_892,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        hc3.min_k_factor_l_min_bar.unwrap(),
        80.0,
        max_relative = 1e-12
    );

    // 18 m (60 ft) wet HC-3: 0.5 gpm/ft² over 3000 ft² and K ≥ 160
    // (Table 2.5.2.1.1(b): density > 0.30).
    let mut tall = Project::new();
    tall.header.standard = "FM DS 3-0".to_string();
    tall.header.hazard_class = "HC-3".to_string();
    tall.legacy.insert(
        "design.ceiling_height_m".to_string(),
        serde_json::json!(18.0),
    );
    let tall_hc3 = design_basis(Standard::FmDs3_0, &tall).expect("tall HC-3 basis");
    assert_relative_eq!(
        tall_hc3.design_density_mm_min.unwrap(),
        20.372_916_666_666_67,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        tall_hc3.design_area_m2.unwrap(),
        278.70912,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        tall_hc3.min_k_factor_l_min_bar.unwrap(),
        160.0,
        max_relative = 1e-12
    );
}

// ---------------------------------------------------------------------------
// VdS pass/fail
// ---------------------------------------------------------------------------

fn vds_fixture() -> Fixture {
    let mut fixture = Fixture::new("VdS CEA 4001", "LH");
    fixture.sprinklers = 4;
    fixture.design_area_m2 = 84.0;
    fixture.coverage_m2 = 21.0;
    fixture
}

#[test]
fn vds_passes_a_satisfying_design() {
    let project = vds_fixture().build();
    let report = report(&project);
    assert!(report.passed(), "{}", check_text(&report));
    assert_eq!(report.standard, Standard::VdsCea4001);
    assert_relative_eq!(
        report.basis.design_density_mm_min.unwrap(),
        2.25,
        max_relative = 1e-12
    );
    assert_relative_eq!(
        report.supply.total_flow_lpm,
        report.supply.sprinkler_flow_lpm,
        max_relative = 1e-12
    );
    assert_relative_eq!(report.supply.hose_allowance_lpm, 0.0, max_relative = 1e-12);
    assert!(report.supply.available_pressure_bar.is_some());
    assert!(report.supply.reserve_bar.unwrap() > 0.0);
    assert_relative_eq!(
        report.supply.water_volume_m3,
        report.supply.total_flow_lpm * 30.0 / 1000.0,
        max_relative = 1e-12
    );
    assert_eq!(report.check(ids::MAX_PRESSURE).unwrap().passed, Some(true));
    assert_eq!(report.check(ids::VELOCITY).unwrap().passed, Some(true));
}

#[test]
fn vds_fails_density_flow() {
    let mut project = vds_fixture().build();
    project.header.design_density_mm_min = 100.0; // user override
    let report = report(&project);
    assert!(
        failed(&report, ids::DENSITY_FLOW),
        "{}",
        check_text(&report)
    );
    assert!(
        failed(&report, ids::DESIGN_DISCHARGE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn vds_fails_a_q_input_bound_head_with_the_reports_requirement() {
    //  The report's verdict is
    // `max(K·p_min^n, |q_input|, coverage·density)`. The old separate
    // density-flow and minimum-pressure clauses both passed a head bound only
    // by its stored input flow, so `SPRI_CHECK` printed OK while the report
    // printed FAIL. The check now uses the same function.
    let mut project = vds_fixture().build();
    for emitter in project.network.emitters.values_mut() {
        emitter.min_flow = Flow::from_l_min(10_000.0);
    }
    let report = report(&project);
    assert!(
        failed(&report, ids::DENSITY_FLOW),
        "the stored input flow binds the requirement: {}",
        check_text(&report)
    );
    // The separate clauses alone would not have caught it.
    assert!(
        !failed(&report, ids::MIN_PRESSURE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn vds_fails_minimum_pressure() {
    let mut project = vds_fixture().build();
    for emitter in project.network.emitters.values_mut() {
        emitter.min_pressure = Some(Pressure::from_bar(20.0));
    }
    let report = report(&project);
    assert!(
        failed(&report, ids::MIN_PRESSURE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn vds_fails_design_area() {
    let mut fixture = vds_fixture();
    fixture.design_area_m2 = 4.0;
    fixture.coverage_m2 = 1.0;
    let project = fixture.build();
    let report = report(&project);
    assert!(failed(&report, ids::DESIGN_AREA), "{}", check_text(&report));
}

#[test]
fn vds_fails_velocity_warning() {
    let project = vds_fixture().build();
    let mut results = solve(&project);
    let pipe = results.pipe.values_mut().next().expect("pipe result");
    pipe.velocity_m_s = 20.0;
    let report = check(&project, &results, &boundary(&project)).expect("report");
    let velocity = report.check(ids::VELOCITY).expect("velocity check");
    assert_eq!(velocity.passed, Some(false));
    assert!(spri_design::is_warning(velocity));
    // Warning-level: the finding is recorded but does not hard-fail the report.
    assert!(report.passed());
    assert_eq!(report.failures().count(), 0);
    assert_eq!(report.warnings().count(), 1);
}

#[test]
fn vds_fails_maximum_pressure() {
    let mut fixture = vds_fixture();
    fixture.supply_bar = 13.0;
    let project = fixture.build();
    let report = report(&project);
    assert!(
        failed(&report, ids::MAX_PRESSURE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn vds_fails_supply_pressure() {
    let mut fixture = vds_fixture();
    fixture.supply_bar = 0.05;
    let project = fixture.build();
    let report = report(&project);
    assert!(
        failed(&report, ids::SUPPLY_PRESSURE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn vds_fails_minimum_k_factor() {
    let mut fixture = vds_fixture();
    fixture.k_factor = 40.0;
    let project = fixture.build();
    let report = report(&project);
    assert!(
        failed(&report, ids::MIN_K_FACTOR),
        "{}",
        check_text(&report)
    );
}

#[test]
fn vds_fails_maximum_coverage() {
    let mut fixture = vds_fixture();
    fixture.coverage_m2 = 30.0; // > 21 m² for LH
    let project = fixture.build();
    let report = report(&project);
    assert!(
        failed(&report, ids::MAX_COVERAGE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn vds_fails_minimum_pipe_diameter() {
    let project = vds_fixture().build();
    let results = solve(&project);
    let mut undersized = project.clone();
    undersized
        .network
        .pipes
        .values_mut()
        .find(|pipe| pipe.length.m() > 0.0)
        .expect("main pipe")
        .nominal_dn = 15;
    let report = check(&undersized, &results, &boundary(&undersized)).expect("report");
    assert!(
        failed(&report, ids::MIN_PIPE_DIAMETER),
        "{}",
        check_text(&report)
    );
}

// ---------------------------------------------------------------------------
// NFPA pass/fail
// ---------------------------------------------------------------------------

fn nfpa_fixture() -> Fixture {
    let mut fixture = Fixture::new("NFPA 13", "Ordinary Group 2");
    fixture.sprinklers = 12;
    fixture.design_area_m2 = 1500.0 * spri_design::basis::M2_PER_FT2;
    fixture.coverage_m2 = fixture.design_area_m2 / fixture.sprinklers as f64;
    fixture
}

#[test]
fn nfpa_passes_a_satisfying_design() {
    let project = nfpa_fixture().build();
    let report = report(&project);
    assert!(report.passed(), "{}", check_text(&report));
    assert_eq!(report.standard, Standard::Nfpa13_2025);
    // NFPA has no velocity limit and no general maximum pressure.
    assert_eq!(report.check(ids::VELOCITY).unwrap().passed, None);
    assert_eq!(report.check(ids::MAX_PRESSURE).unwrap().passed, None);
    assert_relative_eq!(
        report.supply.hose_allowance_lpm,
        946.352_946,
        max_relative = 1e-12
    );
}

#[test]
fn nfpa_fails_density_flow() {
    let mut project = nfpa_fixture().build();
    project.header.design_density_mm_min = 100.0;
    let report = report(&project);
    assert!(
        failed(&report, ids::DENSITY_FLOW),
        "{}",
        check_text(&report)
    );
    assert!(
        failed(&report, ids::DESIGN_DISCHARGE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn nfpa_fails_minimum_pressure() {
    let mut project = nfpa_fixture().build();
    for emitter in project.network.emitters.values_mut() {
        emitter.min_pressure = Some(Pressure::from_bar(20.0));
    }
    let report = report(&project);
    assert!(
        failed(&report, ids::MIN_PRESSURE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn nfpa_fails_design_area() {
    let mut fixture = nfpa_fixture();
    fixture.design_area_m2 = 10.0;
    fixture.coverage_m2 = 1.0;
    let project = fixture.build();
    let report = report(&project);
    assert!(failed(&report, ids::DESIGN_AREA), "{}", check_text(&report));
}

#[test]
fn nfpa_fails_supply_pressure() {
    let mut fixture = nfpa_fixture();
    fixture.supply_bar = 0.05;
    let project = fixture.build();
    let report = report(&project);
    assert!(
        failed(&report, ids::SUPPLY_PRESSURE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn nfpa_extra_hazard_fails_maximum_pressure() {
    // 28.2.4.12: 175 psi (12 bar) for extra hazard / Ch. 20–26 designs.
    let mut fixture = Fixture::new("NFPA 13", "Extra Hazard Group 2");
    fixture.sprinklers = 12;
    fixture.design_area_m2 = 2500.0 * spri_design::basis::M2_PER_FT2;
    fixture.coverage_m2 = fixture.design_area_m2 / fixture.sprinklers as f64;
    fixture.supply_bar = 13.0;
    let project = fixture.build();
    let report = report(&project);
    assert!(
        failed(&report, ids::MAX_PRESSURE),
        "{}",
        check_text(&report)
    );
}

// ---------------------------------------------------------------------------
// FM pass/fail
// ---------------------------------------------------------------------------

fn fm_fixture() -> Fixture {
    let mut fixture = Fixture::new("FM DS 3-0", "HC-2");
    fixture.sprinklers = 12;
    fixture.design_area_m2 = 2500.0 * spri_design::basis::M2_PER_FT2;
    fixture.coverage_m2 = fixture.design_area_m2 / fixture.sprinklers as f64;
    fixture
}

#[test]
fn fm_passes_a_satisfying_design() {
    let project = fm_fixture().build();
    let report = report(&project);
    assert!(report.passed(), "{}", check_text(&report));
    assert_eq!(report.standard, Standard::FmDs3_0);
    assert_eq!(report.check(ids::VELOCITY).unwrap().passed, None);
    assert_eq!(report.check(ids::MAX_PRESSURE).unwrap().passed, None);
    assert_relative_eq!(
        report.supply.hose_allowance_lpm,
        946.352_946,
        max_relative = 1e-12
    );
}

#[test]
fn fm_fails_density_flow() {
    let mut project = fm_fixture().build();
    project.header.design_density_mm_min = 100.0;
    let report = report(&project);
    assert!(
        failed(&report, ids::DENSITY_FLOW),
        "{}",
        check_text(&report)
    );
    assert!(
        failed(&report, ids::DESIGN_DISCHARGE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn fm_fails_minimum_pressure() {
    let mut project = fm_fixture().build();
    for emitter in project.network.emitters.values_mut() {
        emitter.min_pressure = Some(Pressure::from_bar(20.0));
    }
    let report = report(&project);
    assert!(
        failed(&report, ids::MIN_PRESSURE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn fm_fails_design_area() {
    let mut fixture = fm_fixture();
    fixture.design_area_m2 = 10.0;
    fixture.coverage_m2 = 1.0;
    let project = fixture.build();
    let report = report(&project);
    assert!(failed(&report, ids::DESIGN_AREA), "{}", check_text(&report));
}

#[test]
fn fm_fails_supply_pressure() {
    let mut fixture = fm_fixture();
    fixture.supply_bar = 0.05;
    let project = fixture.build();
    let report = report(&project);
    assert!(
        failed(&report, ids::SUPPLY_PRESSURE),
        "{}",
        check_text(&report)
    );
}

#[test]
fn fm_fails_minimum_k_factor() {
    let mut fixture = fm_fixture();
    fixture.k_factor = 40.0; // HC-2 density 0.2 → K80 required
    let project = fixture.build();
    let report = report(&project);
    assert!(
        failed(&report, ids::MIN_K_FACTOR),
        "{}",
        check_text(&report)
    );
}
