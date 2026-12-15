//! Topology-builder tests: the §6.1 list, the §3.3 catalogue behaviour, a
//! random-tree property test and the 10 000-segment performance test.

use proptest::prelude::*;
use spri_geom::{
    build_network, PipeSegment, Symbol, TopoCode, TopologyOptions, TopologyResult, ZMode,
};
use spri_model::{Pipe, PipeRole, Pressure, SupplyKind};
use std::time::{Duration, Instant};
use uuid::Uuid;

fn seg(entity: u64, a: [f64; 3], b: [f64; 3]) -> PipeSegment {
    PipeSegment::new(entity, a, b, PipeRole::Strangrohr, 50)
}

fn issues_with(result: &TopologyResult, code: TopoCode) -> usize {
    result
        .issues
        .iter()
        .filter(|issue| issue.code == code)
        .count()
}

fn node_at(result: &TopologyResult, point: [f64; 3]) -> spri_model::NodeId {
    result
        .network
        .nodes
        .values()
        .find(|node| {
            node.position.is_some_and(|p| {
                (p[0] - point[0]).abs() < 1e-9
                    && (p[1] - point[1]).abs() < 1e-9
                    && (p[2] - point[2]).abs() < 1e-9
            })
        })
        .map(|node| node.id)
        .expect("node at point")
}

fn degree_at(result: &TopologyResult, node: spri_model::NodeId) -> usize {
    result
        .network
        .pipes
        .values()
        .filter(|pipe| pipe.from == node || pipe.to == node)
        .count()
}

fn pipe_of_entity(result: &TopologyResult, entity: u64) -> &Pipe {
    result
        .network
        .pipes
        .values()
        .find(|pipe| result.entity_map.pipe_entity.get(&pipe.id) == Some(&entity))
        .expect("pipe for entity")
}

#[test]
fn coincident_ends_merge_to_one_node() {
    let segments = [
        seg(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
        seg(2, [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]),
    ];
    let result = build_network(&segments, &[], &TopologyOptions::default()).unwrap();

    assert_eq!(result.network.nodes.len(), 3);
    assert_eq!(result.network.pipes.len(), 2);
    let shared = node_at(&result, [1.0, 0.0, 0.0]);
    assert_eq!(degree_at(&result, shared), 2);
    assert_eq!(
        result.entity_map.node_entities.get(&shared),
        Some(&vec![1, 2])
    );
    // Both free outer ends are open dead ends (warnings, no symbol).
    assert_eq!(issues_with(&result, TopoCode::DeadEndPipe), 2);
    assert_eq!(issues_with(&result, TopoCode::CrossingWithoutFitting), 0);
    assert!(result.line_splits.is_empty());
}

#[test]
fn near_coincident_ends_merge_within_tolerance() {
    let segments = [
        seg(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
        seg(2, [1.000_5, 0.0, 0.0], [2.0, 0.0, 0.0]),
    ];
    let result = build_network(&segments, &[], &TopologyOptions::default()).unwrap();
    assert_eq!(result.network.nodes.len(), 3);
    assert_eq!(issues_with(&result, TopoCode::DeadEndPipe), 2);
}

#[test]
fn t_junction_splits_the_through_line_and_records_the_split() {
    let segments = [
        seg(10, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
        seg(20, [5.0, 0.0, 0.0], [5.0, 5.0, 0.0]),
    ];
    let result = build_network(&segments, &[], &TopologyOptions::default()).unwrap();

    assert_eq!(result.network.nodes.len(), 4);
    assert_eq!(result.network.pipes.len(), 3, "through line split in two");
    assert_eq!(issues_with(&result, TopoCode::CrossingWithoutFitting), 0);

    let junction = node_at(&result, [5.0, 0.0, 0.0]);
    assert_eq!(degree_at(&result, junction), 3);

    assert_eq!(result.line_splits.len(), 1);
    let split = &result.line_splits[0];
    assert_eq!(split.entity, 10);
    assert_eq!(split.split_points.len(), 1);
    assert!((split.split_points[0][0] - 5.0).abs() < 1e-9);
    assert_eq!(split.split_nodes, vec![junction]);
    assert_eq!(split.pieces.len(), 2);
    // The two pieces are the two hydraulic pipes of the source LINE 10.
    assert_eq!(
        result.entity_map.pipes_of_entity.get(&10),
        Some(&split.pieces)
    );
}

#[test]
fn crossing_without_fitting_is_an_error_and_does_not_connect() {
    let segments = [
        seg(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
        seg(2, [5.0, -5.0, 0.0], [5.0, 5.0, 0.0]),
    ];
    let result = build_network(&segments, &[], &TopologyOptions::default()).unwrap();

    assert_eq!(result.network.nodes.len(), 4);
    assert_eq!(result.network.pipes.len(), 2);
    assert!(result.line_splits.is_empty());
    let crossing: Vec<_> = result
        .issues
        .iter()
        .filter(|issue| issue.code == TopoCode::CrossingWithoutFitting)
        .collect();
    assert_eq!(crossing.len(), 1);
    assert_eq!(crossing[0].entities, vec![1, 2]);
    let point = crossing[0].point.expect("crossing point");
    assert!((point[0] - 5.0).abs() < 1e-9);
    assert!(point[1].abs() < 1e-9);
}

#[test]
fn crossing_at_different_elevations_is_not_a_fitting() {
    let segments = [
        seg(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
        seg(2, [5.0, -5.0, 2.0], [5.0, 5.0, 2.0]),
    ];
    let result = build_network(&segments, &[], &TopologyOptions::default()).unwrap();
    assert_eq!(issues_with(&result, TopoCode::CrossingWithoutFitting), 0);
}

#[test]
fn duplicate_pipes_are_reported() {
    let segments = [
        seg(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
        seg(2, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
    ];
    let result = build_network(&segments, &[], &TopologyOptions::default()).unwrap();

    assert_eq!(result.network.pipes.len(), 2);
    assert_eq!(issues_with(&result, TopoCode::DuplicatePipe), 1);
    // Both ends have degree 2, so a duplicate is not mistaken for a dangling end.
    assert_eq!(issues_with(&result, TopoCode::DeadEndPipe), 0);
}

#[test]
fn disconnected_component_is_reported() {
    let segments = [
        seg(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
        seg(2, [10.0, 0.0, 0.0], [11.0, 0.0, 0.0]),
    ];
    let supply = Symbol::supply(
        10,
        [0.0, 0.0, 0.0],
        SupplyKind::FixedPressure(Pressure::from_bar(4.0)),
    );
    let sprinkler_a = Symbol::sprinkler(11, [1.0, 0.0, 0.0]);
    let sprinkler_b = Symbol::sprinkler(12, [11.0, 0.0, 0.0]);
    let result = build_network(
        &segments,
        &[supply, sprinkler_a, sprinkler_b],
        &TopologyOptions::default(),
    )
    .unwrap();

    assert_eq!(result.network.supplies.len(), 1);
    assert_eq!(result.network.emitters.len(), 2);
    assert_eq!(issues_with(&result, TopoCode::NoSupply), 0);
    assert_eq!(issues_with(&result, TopoCode::ComponentNotConnected), 1);
    // The whole unsupplied part is named (pipe 2 and sprinkler 12), with the
    // closest point to the supplied piping: where the two should meet.
    let part = result
        .issues
        .iter()
        .find(|issue| issue.code == TopoCode::ComponentNotConnected)
        .unwrap();
    let mut entities = part.entities.clone();
    entities.sort_unstable();
    assert_eq!(entities, [2, 12]);
    assert_eq!(part.gap, Some(([10.0, 0.0, 0.0], [1.0, 0.0, 0.0])));
    // The open end at (10,0,0) is a dead end; the two sprinklers end their pipes normally.
    assert_eq!(issues_with(&result, TopoCode::DeadEndPipe), 1);
}

#[test]
fn supplies_on_different_nodes_are_not_a_duplicate_finding() {
    let segments = [
        seg(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
        seg(2, [10.0, 0.0, 0.0], [11.0, 0.0, 0.0]),
    ];
    let supplies = [
        Symbol::supply(
            10,
            [0.0, 0.0, 0.0],
            SupplyKind::FixedPressure(Pressure::from_bar(4.0)),
        )
        .with_number("E1"),
        Symbol::supply(
            11,
            [10.0, 0.0, 0.0],
            SupplyKind::FixedPressure(Pressure::from_bar(4.0)),
        )
        .with_number("E2"),
    ];
    let result = build_network(&segments, &supplies, &TopologyOptions::default()).unwrap();
    assert_eq!(result.network.supplies.len(), 2);
    assert_eq!(
        issues_with(&result, TopoCode::TwoSupplies),
        0,
        "separate sources on separate nodes are supported: {:?}",
        result.issues
    );
}

#[test]
fn two_supplies_on_one_node_name_the_node_and_both_supplies() {
    let segments = [seg(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0])];
    let supplies = [
        Symbol::supply(
            10,
            [0.0, 0.0, 0.0],
            SupplyKind::FixedPressure(Pressure::from_bar(4.0)),
        )
        .with_number("E1"),
        Symbol::supply(
            11,
            [0.0, 0.0, 0.0],
            SupplyKind::Tank {
                level_m: spri_model::units::Length::from_m(1.0),
            },
        )
        .with_number("E2"),
    ];
    let result = build_network(&segments, &supplies, &TopologyOptions::default()).unwrap();
    assert_eq!(result.network.supplies.len(), 2);
    let issues: Vec<_> = result
        .issues
        .iter()
        .filter(|issue| issue.code == TopoCode::TwoSupplies)
        .collect();
    assert_eq!(issues.len(), 1, "{:?}", result.issues);
    let message = &issues[0].message;
    assert!(message.contains("E1"), "{message}");
    assert!(message.contains("E2"), "{message}");
    assert!(message.contains("node 'N"), "{message}");
    assert_eq!(issues[0].entities.len(), 2, "{message}");
}

#[test]
fn flat_z_with_explicit_elevation_uses_the_override() {
    let segments = [seg(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]).with_elevation(3.0)];
    let options = TopologyOptions::default().with_z_mode(ZMode::ExplicitElevation);
    let result = build_network(&segments, &[], &options).unwrap();

    for node in result.network.nodes.values() {
        assert!((node.elevation.m() - 3.0).abs() < 1e-9);
    }
    let pipe = pipe_of_entity(&result, 1);
    assert!((pipe.length.m() - 1.0).abs() < 1e-9);
    assert_eq!(issues_with(&result, TopoCode::ElevationAssumedZero), 0);
}

#[test]
fn flat_z_without_explicit_elevation_defaults_to_zero_and_warns() {
    let segments = [seg(1, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0])];
    let options = TopologyOptions::default().with_z_mode(ZMode::ExplicitElevation);
    let result = build_network(&segments, &[], &options).unwrap();
    for node in result.network.nodes.values() {
        assert!(node.elevation.m().abs() < 1e-12);
    }
    assert_eq!(issues_with(&result, TopoCode::ElevationAssumedZero), 1);
}

#[test]
fn from_geometry_uses_the_drawn_z() {
    let segments = [seg(1, [0.0, 0.0, 0.0], [0.0, 0.0, 3.0])];
    let result = build_network(&segments, &[], &TopologyOptions::default()).unwrap();
    let pipe = pipe_of_entity(&result, 1);
    assert!((pipe.length.m() - 3.0).abs() < 1e-9);
    assert_eq!(issues_with(&result, TopoCode::ElevationAssumedZero), 0);
}

#[test]
fn explicit_elevation_wins_over_geometry() {
    let segments = [seg(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]).with_elevation(5.0)];
    let result = build_network(&segments, &[], &TopologyOptions::default()).unwrap();
    for node in result.network.nodes.values() {
        assert!((node.elevation.m() - 5.0).abs() < 1e-9);
    }
    assert!((pipe_of_entity(&result, 1).length.m() - 10.0).abs() < 1e-9);
}

#[test]
fn sprinkler_on_a_pipe_attaches_and_splits() {
    let segments = [seg(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0])];
    let sprinkler = Symbol::sprinkler(2, [5.0, 0.0, 0.0]);
    let result = build_network(&segments, &[sprinkler], &TopologyOptions::default()).unwrap();

    assert_eq!(result.network.pipes.len(), 2);
    assert_eq!(result.network.nodes.len(), 3);
    let emitter = result.network.emitters.values().next().unwrap();
    assert_eq!(degree_at(&result, emitter.node), 2);
    assert_eq!(issues_with(&result, TopoCode::SprinklerNotOnPipe), 0);
    assert_eq!(result.line_splits.len(), 1);
}

#[test]
fn sprinkler_not_on_a_pipe_is_reported_but_kept() {
    let segments = [seg(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0])];
    let sprinkler = Symbol::sprinkler(2, [5.0, 5.0, 0.0]);
    let result = build_network(&segments, &[sprinkler], &TopologyOptions::default()).unwrap();

    assert_eq!(result.network.emitters.len(), 1);
    assert_eq!(result.network.nodes.len(), 3);
    let emitter = result.network.emitters.values().next().unwrap();
    assert_eq!(degree_at(&result, emitter.node), 0);
    assert_eq!(issues_with(&result, TopoCode::SprinklerNotOnPipe), 1);
}

#[test]
fn ids_from_xdata_are_kept() {
    let pipe_id = Uuid::new_v4();
    let segment = seg(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]).with_id(pipe_id);
    let supply_id = Uuid::new_v4();
    let supply = Symbol::supply(
        2,
        [0.0, 0.0, 0.0],
        SupplyKind::FixedPressure(Pressure::from_bar(4.0)),
    )
    .with_id(supply_id);
    let result = build_network(&[segment], &[supply], &TopologyOptions::default()).unwrap();
    assert!(result
        .network
        .pipes
        .contains_key(&spri_model::PipeId::from_uuid(pipe_id)));
    assert!(result
        .network
        .supplies
        .contains_key(&spri_model::SupplyId::from_uuid(supply_id)));
}

#[test]
fn well_formed_network_passes_model_validation() {
    let segment = seg(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]).with_inner_diameter_mm(52.0);
    let supply = Symbol::supply(
        2,
        [0.0, 0.0, 0.0],
        SupplyKind::FixedPressure(Pressure::from_bar(4.0)),
    );
    let sprinkler = Symbol::sprinkler(3, [10.0, 0.0, 0.0]);
    let result = build_network(
        &[segment],
        &[supply, sprinkler],
        &TopologyOptions::default(),
    )
    .unwrap();
    let issues = result.network.validate();
    assert!(issues.is_empty(), "model validation issues: {issues:?}");
}

#[test]
fn options_and_input_validation() {
    let bad = TopologyOptions {
        tolerance_m: 0.0,
        ..TopologyOptions::default()
    };
    assert!(build_network(&[], &[], &bad).is_err());

    let nan = seg(1, [0.0, 0.0, 0.0], [f64::NAN, 0.0, 0.0]);
    assert!(build_network(&[nan], &[], &TopologyOptions::default()).is_err());
}

// ---------------------------------------------------------------------------
// Property test: a random tree drawn as segments keeps its topology
// ---------------------------------------------------------------------------

fn build_tree(branch_xs: &[usize]) -> (Vec<PipeSegment>, Vec<Symbol>, usize) {
    let mut segments = Vec::new();
    let mut entity = 1u64;
    // Main line: nodes at x = 0..=10, y = 0.
    for x in 0..10 {
        segments.push(seg(
            entity,
            [x as f64, 0.0, 0.0],
            [(x + 1) as f64, 0.0, 0.0],
        ));
        entity += 1;
    }
    let mut symbols = vec![
        Symbol::supply(
            entity,
            [0.0, 0.0, 0.0],
            SupplyKind::FixedPressure(Pressure::from_bar(4.0)),
        ),
        Symbol::sprinkler(entity + 1, [10.0, 0.0, 0.0]),
    ];
    entity += 2;

    for (index, x) in branch_xs.iter().enumerate() {
        let tip_y = 10.0 + 2.0 * index as f64;
        segments.push(seg(entity, [*x as f64, 0.0, 0.0], [*x as f64, tip_y, 0.0]));
        entity += 1;
        symbols.push(Symbol::sprinkler(entity, [*x as f64, tip_y, 0.0]));
        entity += 1;
    }
    let branch_count = branch_xs.len();
    (segments, symbols, branch_count)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn random_tree_keeps_topology(branch_xs in prop::collection::vec(1usize..10, 0..8)) {
        let mut xs = branch_xs;
        xs.sort_unstable();
        xs.dedup();
        let (segments, symbols, branch_count) = build_tree(&xs);
        let result = build_network(&segments, &symbols, &TopologyOptions::default())
            .expect("tree builds");

        // One connected tree: no disconnected component, no crossing, no duplicate.
        prop_assert_eq!(issues_with(&result, TopoCode::ComponentNotConnected), 0);
        prop_assert_eq!(issues_with(&result, TopoCode::CrossingWithoutFitting), 0);
        prop_assert_eq!(issues_with(&result, TopoCode::DuplicatePipe), 0);
        prop_assert_eq!(issues_with(&result, TopoCode::PipeEndNotConnected), 0);
        prop_assert_eq!(result.network.emitters.len(), branch_count + 1);
        prop_assert_eq!(result.network.supplies.len(), 1);
        prop_assert_eq!(result.network.pipes.len() + 1, result.network.nodes.len());

        // Deterministic: reversing the input order yields the same network.
        let mut reversed_segments = segments.clone();
        reversed_segments.reverse();
        let mut reversed_symbols = symbols.clone();
        reversed_symbols.reverse();
        let reversed = build_network(&reversed_segments, &reversed_symbols, &TopologyOptions::default())
            .expect("tree builds reversed");
        prop_assert_eq!(result.network, reversed.network);
        prop_assert_eq!(result.entity_map, reversed.entity_map);
        prop_assert_eq!(result.issues, reversed.issues);
    }
}

// ---------------------------------------------------------------------------
// Performance: 10 000 segments < 1 s in release (§3.4)
// ---------------------------------------------------------------------------

#[test]
fn ten_thousand_segments_build_quickly() {
    let mut segments = Vec::with_capacity(10_000);
    let mut entity = 1u64;
    // 50 × 100 horizontal + 50 × 100 vertical unit segments = 10 000.
    for row in 0..50 {
        for column in 0..100 {
            let x = column as f64;
            let y = row as f64;
            segments.push(seg(entity, [x, y, 0.0], [x + 1.0, y, 0.0]));
            entity += 1;
        }
    }
    for column in 0..100 {
        for row in 0..50 {
            let x = column as f64;
            let y = row as f64;
            segments.push(seg(entity, [x, y, 0.0], [x, y + 1.0, 0.0]));
            entity += 1;
        }
    }
    assert_eq!(segments.len(), 10_000);

    // Put a sprinkler on every boundary node so the grid is a fully connected,
    // valid network (no dangling ends) while still exercising every segment.
    let mut symbols = vec![Symbol::supply(
        entity,
        [0.0, 0.0, 0.0],
        SupplyKind::FixedPressure(Pressure::from_bar(4.0)),
    )];
    entity += 1;
    for column in 0..=100 {
        for row in [0.0, 50.0] {
            // No segment ends at the top-right corner (100, 50).
            if column == 100 && row == 50.0 {
                continue;
            }
            symbols.push(Symbol::sprinkler(entity, [column as f64, row, 0.0]));
            entity += 1;
        }
    }
    for row in 1..50 {
        for column in [0.0, 100.0] {
            symbols.push(Symbol::sprinkler(entity, [column, row as f64, 0.0]));
            entity += 1;
        }
    }
    let started = Instant::now();
    let result = build_network(&segments, &symbols, &TopologyOptions::default()).unwrap();
    let elapsed = started.elapsed();

    assert_eq!(result.network.pipes.len(), 10_000);
    assert!(
        !result.has_errors(),
        "unexpected errors: {:?}",
        result
            .issues
            .iter()
            .filter(|issue| issue.severity == spri_model::Severity::Error)
            .collect::<Vec<_>>()
    );
    if !cfg!(debug_assertions) {
        assert!(
            elapsed < Duration::from_secs(1),
            "10 000 segments took {elapsed:?} (release budget: 1 s)"
        );
    }
}

#[test]
fn ends_one_above_the_other_within_the_height_tolerance_are_reported() {
    // Two pipes ending at the same plan point, 15 mm apart in height: not connected.
    let segments = [
        seg(1, [0.0, 0.0, 3.0], [2.0, 0.0, 3.0]),
        seg(2, [2.0, 0.0, 3.015], [4.0, 0.0, 3.015]),
    ];
    let checked = TopologyOptions::default().with_height_tolerance_m(0.02);
    let result = build_network(&segments, &[], &checked).unwrap();
    assert_eq!(issues_with(&result, TopoCode::HeightNearMiss), 1);
    assert_eq!(result.network.nodes.len(), 4, "the ends stay separate");
    // Off by default.
    let result = build_network(&segments, &[], &TopologyOptions::default()).unwrap();
    assert_eq!(issues_with(&result, TopoCode::HeightNearMiss), 0);
    // A real riser (or a pipe between the two points) is no near miss.
    let riser = [
        seg(1, [0.0, 0.0, 3.0], [2.0, 0.0, 3.0]),
        seg(2, [2.0, 0.0, 3.0], [2.0, 0.0, 3.015]),
        seg(3, [2.0, 0.0, 3.5], [4.0, 0.0, 3.5]),
    ];
    let result = build_network(&riser, &[], &checked).unwrap();
    assert_eq!(issues_with(&result, TopoCode::HeightNearMiss), 0);
}
