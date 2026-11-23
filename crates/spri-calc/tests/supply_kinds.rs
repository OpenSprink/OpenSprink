//! End-to-end supply-kind checks: fixed pressure, tank and curve
//! each map to the documented solver boundary, with a hand-computed inlet
//! pressure for the first two and the curve equation for the third.

use spri_calc::{solve_project_with_table, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_model::ids::{EmitterId, NodeId, PipeId, SupplyId};
use spri_model::network::{
    Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind, SupplyPoint,
};
use spri_model::units::{Flow, Length, Pressure};
use spri_model::Project;

fn project_with(kind: SupplyKind) -> Project {
    let mut project = Project::new();
    let source = NodeId::new();
    let head = NodeId::new();
    project.network.insert_node(Node::new(source, "E0"));
    project.network.insert_node(Node::new(head, "S1"));

    let mut supply = Supply::new(SupplyId::new(), "E0", source);
    supply.kind = kind;
    project.network.insert_supply(supply);

    let mut pipe = Pipe::new(PipeId::new(), "R1", source, head, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.inner_diameter = Length::from_mm(53.0);
    pipe.length = Length::from_m(10.0);
    pipe.c_factor = Some(120.0);
    project.network.insert_pipe(pipe);

    let mut sprinkler = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, head);
    sprinkler.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(sprinkler);
    project
}

fn inlet_pressure(project: &Project) -> f64 {
    let results = solve_project_with_table(
        project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve");
    let source = project
        .network
        .supplies
        .values()
        .next()
        .expect("supply")
        .node;
    results
        .node
        .get(&source)
        .expect("source node result")
        .pressure
        .bar()
}

#[test]
fn fixed_pressure_is_the_inlet_pressure() {
    let project = project_with(SupplyKind::FixedPressure(Pressure::from_bar(6.0)));
    assert!((inlet_pressure(&project) - 6.0).abs() < 1e-9);
}

#[test]
fn tank_level_is_static_head_at_the_inlet() {
    // 0.0981 bar/m × 10 m = 0.981 bar (Classic2009 static-head profile).
    let project = project_with(SupplyKind::Tank {
        level_m: Length::from_m(10.0),
    });
    assert!((inlet_pressure(&project) - 0.981).abs() < 1e-9);
}

#[test]
fn curve_supply_operates_on_its_curve() {
    // p(Q) = 8 bar at 0 l/min, 5 bar at 5000 l/min.
    let project = project_with(SupplyKind::Curve(vec![
        SupplyPoint {
            flow: Flow::zero(),
            pressure: Pressure::from_bar(8.0),
        },
        SupplyPoint {
            flow: Flow::from_l_min(5000.0),
            pressure: Pressure::from_bar(5.0),
        },
    ]));
    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve");
    let source = project
        .network
        .supplies
        .values()
        .next()
        .expect("supply")
        .node;
    let pressure = results
        .node
        .get(&source)
        .expect("source node")
        .pressure
        .bar();
    let flow_l_min = results.summary.total_supply.l_min();
    let expected = 8.0 - 3.0 * flow_l_min / 5000.0;
    assert!(
        (pressure - expected).abs() < 1e-6,
        "inlet {pressure} bar at {flow_l_min} l/min, curve gives {expected}"
    );
}
