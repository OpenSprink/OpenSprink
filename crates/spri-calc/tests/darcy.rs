//! Project-wide Darcy–Weisbach selection.
//!
//! The engine has always had Darcy–Weisbach; these tests pin that the
//! calculation actually uses it when the project selects it, with the fluid
//! data and the pipe roughness (project default or per-pipe override).

use spri_calc::{solve_project_with_table, CalcError, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_hydraulics::laws;
use spri_hydraulics::types::Fluid;
use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind};
use spri_model::units::{KFactor, Length, Pressure, Viscosity};
use spri_model::{EmitterId, FrictionMethod, NodeId, PipeId, Project, SupplyId};

/// supply → 30 m DN50 → one K80 sprinkler, all at one elevation.
fn single_pipe() -> (Project, NodeId, NodeId, PipeId) {
    let mut project = Project::new();
    project.header.fluid_viscosity = Viscosity::from_mm2_s(1.0);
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
    (project, feed, leaf, pipe_id)
}

fn solve(project: &Project) -> (f64, f64) {
    let results = solve_project_with_table(
        project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve");
    let pipe = results.pipe.values().next().expect("one pipe");
    (pipe.flow.l_min().abs(), pipe.friction_loss.bar())
}

#[test]
fn darcy_loss_matches_the_colebrook_law_for_the_solved_flow() {
    let (mut project, _, _, pipe_id) = single_pipe();
    project.header.friction_method = FrictionMethod::DarcyWeisbach;
    project.header.default_roughness = Some(Length::from_mm(0.05));
    let (flow_lpm, loss_bar) = solve(&project);
    let diameter_m = project.network.pipes[&pipe_id].inner_diameter.m();
    let fluid = Fluid {
        density_kg_m3: 1000.0,
        kinematic_viscosity_m2_s: 1.0e-6,
    };
    let expected = laws::darcy_loss_bar(
        flow_lpm,
        30.0,
        diameter_m * 1000.0,
        0.05e-3,
        fluid,
        CalcOptions::default().profile,
    );
    assert!(
        (loss_bar - expected).abs() < 1e-6,
        "Darcy loss {loss_bar} bar, law gives {expected} bar"
    );
}

#[test]
fn darcy_differs_from_hazen_williams_and_roughness_matters() {
    let (mut project, _, _, pipe_id) = single_pipe();
    let (_, hw_loss) = solve(&project);
    project.header.friction_method = FrictionMethod::DarcyWeisbach;
    project.header.default_roughness = Some(Length::from_mm(0.05));
    let (_, smooth_loss) = solve(&project);
    assert!(
        (smooth_loss - hw_loss).abs() > 1e-4,
        "Darcy must not silently be HW"
    );
    // A per-pipe override (rougher pipe) raises the loss.
    project
        .network
        .pipes
        .get_mut(&pipe_id)
        .expect("pipe")
        .roughness = Some(Length::from_mm(0.5));
    let (_, rough_loss) = solve(&project);
    assert!(rough_loss > smooth_loss, "{rough_loss} vs {smooth_loss}");
}

#[test]
fn darcy_without_fluid_data_is_refused() {
    let (mut project, _, _, _) = single_pipe();
    project.header.friction_method = FrictionMethod::DarcyWeisbach;
    project.header.fluid_viscosity = Viscosity::from_mm2_s(0.0);
    let error = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect_err("needs viscosity");
    assert!(matches!(error, CalcError::InvalidNetwork(_)), "{error:?}");
}
