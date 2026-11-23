//! Project-wide power-law (foam premix) selection.
//!
//! The solver already has the Metzner–Reed power-law model; these tests pin
//! that the project's [`FrictionMethod::PowerLaw`] reaches every pipe link with
//! the premix's fitted `n`, `K` and density, and that a missing premix is
//! refused instead of silently falling back to Hazen–Williams.

use spri_calc::{solve_project_with_table, CalcError, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_hydraulics::laws;
use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind};
use spri_model::units::{KFactor, Length, Pressure};
use spri_model::{
    EmitterId, FoamData, FrictionMethod, NodeId, PipeId, PremixRef, Project, SupplyId,
};

/// supply → 30 m DN50 → one K80 sprinkler, all at one elevation.
fn single_pipe() -> (Project, PipeId) {
    let mut project = Project::new();
    let feed = NodeId::new();
    let leaf = NodeId::new();
    project.network.insert_node(Node::new(feed, "1"));
    project.network.insert_node(Node::new(leaf, "2"));
    let mut pipe = Pipe::new(PipeId::new(), "R 1-2", feed, leaf, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.inner_diameter = default_equivalent_table().inner_diameter(50).expect("DN50");
    pipe.length = Length::from_m(30.0);
    let pipe_id = pipe.id;
    project.network.insert_pipe(pipe);
    let mut emitter = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, leaf);
    emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    project.network.insert_emitter(emitter);
    let mut supply = Supply::new(SupplyId::new(), "E0", feed);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(5.0));
    project.network.insert_supply(supply);
    (project, pipe_id)
}

/// A premix record with known `n`/`K`/ρ.
fn premix() -> PremixRef {
    PremixRef {
        id: 13,
        name: "SKUM NFF-331 3%x3%".to_string(),
        density_kg_m3: 1000.0,
        flow_index_n: 0.33,
        consistency_pa_s_n: 0.328,
        r_squared: 0.988,
        shear_rate_range_1_s: (1.0, 600.0),
        correction: spri_model::NonNewtonianCorrection::None,
    }
}

#[test]
fn power_law_loss_matches_the_hydraulics_law_for_the_solved_flow() {
    let (mut project, pipe_id) = single_pipe();
    project.header.friction_method = FrictionMethod::PowerLaw;
    project.header.foam = Some(FoamData {
        premix: Some(premix()),
        ..FoamData::default()
    });
    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve");
    let pipe = results.pipe.values().next().expect("one pipe");
    let flow_lpm = pipe.flow.l_min().abs();
    let diameter_mm = project.network.pipes[&pipe_id].inner_diameter.m() * 1000.0;
    let expected = laws::power_law_loss_bar(
        flow_lpm,
        30.0,
        diameter_mm,
        0.33,
        0.328,
        1000.0,
        CalcOptions::default().profile,
    );
    assert!(
        (pipe.friction_loss.bar() - expected).abs() < 1e-6,
        "power-law loss {} bar, law gives {expected} bar",
        pipe.friction_loss.bar()
    );
}

#[test]
fn power_law_differs_from_hazen_williams() {
    let (mut project, _) = single_pipe();
    let hw = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve");
    let hw_loss = hw.pipe.values().next().expect("pipe").friction_loss.bar();

    project.header.friction_method = FrictionMethod::PowerLaw;
    project.header.foam = Some(FoamData {
        premix: Some(premix()),
        ..FoamData::default()
    });
    let pl = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve");
    let pl_loss = pl.pipe.values().next().expect("pipe").friction_loss.bar();
    assert!(
        (pl_loss - hw_loss).abs() > 1e-4,
        "power law must not silently be HW ({pl_loss} vs {hw_loss})"
    );
}

#[test]
fn power_law_without_a_premix_is_refused() {
    let (mut project, _) = single_pipe();
    project.header.friction_method = FrictionMethod::PowerLaw;
    let error = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect_err("needs a premix");
    assert!(matches!(error, CalcError::InvalidNetwork(_)), "{error:?}");
}
