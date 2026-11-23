//! A `Sonstiges`/`Other` fitting count on a series pipe
//! adds no equivalent length instead of aborting the calculation.

use spri_calc::{solve_project_with_table, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_model::ids::{EmitterId, NodeId, PipeId, SupplyId};
use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind};
use spri_model::units::{Length, Pressure};
use spri_model::{CustomFitting, FittingCount, FittingKind, Project};

fn project_with(fittings: Vec<FittingCount>) -> Project {
    let mut project = Project::new();
    let source = NodeId::new();
    let head = NodeId::new();
    project.network.insert_node(Node::new(source, "E0"));
    project.network.insert_node(Node::new(head, "S1"));
    let mut supply = Supply::new(SupplyId::new(), "E0", source);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(5.0));
    project.network.insert_supply(supply);

    let mut pipe = Pipe::new(PipeId::new(), "R1", source, head, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.length = Length::from_m(10.0);
    pipe.c_factor = Some(120.0);
    pipe.material = Some("en10255".to_string());
    pipe.automatic_fittings = false;
    pipe.fittings = fittings;
    project.network.insert_pipe(pipe);

    let mut sprinkler = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, head);
    sprinkler.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(sprinkler);
    project
}

#[test]
fn series_pipe_with_other_fittings_does_not_abort() {
    let project = project_with(vec![FittingCount::new(FittingKind::Sonstiges, 2)]);
    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("a kind without a table column adds no length");
    assert!(results.summary.total_demand.l_min() > 0.0);
}

fn zero_length_pipe_with(configure: impl FnOnce(&mut spri_model::Pipe)) -> (Project, PipeId) {
    let mut project = project_with(Vec::new());
    let id = *project.network.pipes.keys().next().expect("pipe");
    let pipe = project.network.pipes.get_mut(&id).expect("pipe");
    pipe.length = Length::zero();
    configure(pipe);
    (project, id)
}

#[test]
fn a_zero_length_pipe_with_only_a_stored_fitting_length_is_a_real_link() {
    // The override is a loss source `is_ideal_connector`
    // did not know, so the pipe was merged away and its 2.5 m disappeared.
    let (project, id) = zero_length_pipe_with(|pipe| {
        pipe.fittings_length_override = Some(Length::from_m(2.5));
    });
    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve");
    let result = results
        .pipe
        .get(&id)
        .expect("the pipe must stay a solver link, not an ideal connector");
    assert!(
        result.friction_loss.bar() > 0.0,
        "the stored 2.5 m fitting length must produce friction"
    );
}

#[test]
fn a_zero_length_pipe_with_only_a_custom_fitting_is_a_real_link() {
    // Custom fittings are priced by
    // `pipe_hydraulic_length_with_valve` too.
    let (project, id) = zero_length_pipe_with(|pipe| {
        pipe.custom_fittings = vec![CustomFitting::new("Sonder", 1, Length::from_m(1.5))];
    });
    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve");
    let result = results
        .pipe
        .get(&id)
        .expect("the pipe must stay a solver link, not an ideal connector");
    assert!(
        result.friction_loss.bar() > 0.0,
        "the custom fitting length must produce friction"
    );
}

#[test]
fn series_pipe_with_named_other_fitting_does_not_abort() {
    let project = project_with(vec![FittingCount::new(FittingKind::Other('S'), 1)]);
    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("a named special fitting adds no length");
    assert!(results.summary.total_demand.l_min() > 0.0);
}
