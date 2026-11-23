//! Fittings derived automatically from the drawn geometry.
//!
//! The pure rules are checked on synthetic [`spri_geom`] networks; the plugin
//! path (gather hook, manual additions, auto-off flag, Properties rows) is
//! checked through the real commands on the shared headless host.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use std::collections::BTreeMap;

use ocs_plugin_api::host::{EntityType, HostApi};
use spri_calc::CalcOptions;
use spri_geom::{
    build_network, derive_fittings, derive_fittings_with_options, FittingClass, FittingConvention,
    FittingOptions, FittingSummary, PipeSegment, Symbol, TopologyOptions, TopologyResult,
};
use spri_hydraulics::types::LinkLaw;
use spri_model::{FittingCount, FittingKind, PipeId, PipeRole, Pressure, SupplyKind};
use spri_ocs::persist::{self, EntityStamp, PipeStamp};
use support::HeadlessHost;

fn segment(entity: u64, a: [f64; 3], b: [f64; 3], dn: i32) -> PipeSegment {
    PipeSegment::new(entity, a, b, PipeRole::Strangrohr, dn)
}

fn supply_at(point: [f64; 3]) -> Symbol {
    Symbol::supply(
        900,
        point,
        SupplyKind::FixedPressure(Pressure::from_bar(4.0)),
    )
}

fn topology(segments: &[PipeSegment]) -> TopologyResult {
    build_network(
        segments,
        &[supply_at([0.0, 0.0, 0.0])],
        &TopologyOptions::default(),
    )
    .expect("topology")
}

fn pipe_id_of(result: &TopologyResult, entity: u64) -> PipeId {
    *result
        .entity_map
        .pipe_entity
        .iter()
        .find_map(|(id, handle)| (*handle == entity).then_some(id))
        .expect("pipe for entity")
}

/// The standard-based counting (tee on the branch, elbow on the downstream
/// pipe, 45° bends). The default `FlowDirection` convention is checked below.
fn standard(network: &spri_model::Network) -> spri_geom::DerivedFittings {
    derive_fittings_with_options(
        network,
        FittingOptions {
            convention: FittingConvention::Standard,
            ..FittingOptions::default()
        },
    )
}

fn counts(derived: &spri_geom::DerivedFittings, pipe: PipeId) -> Vec<FittingCount> {
    derived.per_pipe.get(&pipe).cloned().unwrap_or_default()
}

fn count_of(derived: &spri_geom::DerivedFittings, pipe: PipeId, kind: FittingKind) -> u32 {
    counts(derived, pipe)
        .into_iter()
        .find(|count| count.kind == kind)
        .map(|count| count.count)
        .unwrap_or(0)
}

#[test]
fn l_shaped_run_gets_one_90_elbow_on_the_downstream_pipe() {
    let result = topology(&[
        segment(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], 50),
        segment(2, [10.0, 0.0, 0.0], [10.0, 10.0, 0.0], 50),
    ]);
    let derived = standard(&result.network);
    assert_eq!(derived.summary.elbows_90, 1);
    assert_eq!(derived.summary.elbows_45, 0);
    let fitting = derived.fittings.first().expect("one elbow");
    assert_eq!(fitting.class, FittingClass::Elbow90);
    let upstream = pipe_id_of(&result, 1);
    let downstream = pipe_id_of(&result, 2);
    assert_eq!(fitting.pipes, vec![downstream]);
    assert_eq!(count_of(&derived, downstream, FittingKind::Bogen), 1);
    assert_eq!(count_of(&derived, upstream, FittingKind::Bogen), 0);
}

#[test]
fn forty_five_offset_gets_two_45_bends() {
    let diagonal = 10.0_f64.sqrt();
    let result = topology(&[
        segment(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], 50),
        segment(2, [10.0, 0.0, 0.0], [10.0 + diagonal, diagonal, 0.0], 50),
        segment(
            3,
            [10.0 + diagonal, diagonal, 0.0],
            [20.0 + diagonal, diagonal, 0.0],
            50,
        ),
    ]);
    let derived = standard(&result.network);
    assert_eq!(derived.summary.elbows_45, 2);
    assert_eq!(derived.summary.elbows_90, 0);
    assert!(derived
        .fittings
        .iter()
        .all(|fitting| fitting.class == FittingClass::Elbow45));
    let total: u32 = derived
        .per_pipe
        .values()
        .flatten()
        .filter(|count| count.kind == FittingKind::Bogen45)
        .map(|count| count.count)
        .sum();
    assert_eq!(total, 2);
}

#[test]
fn tee_is_placed_on_the_branch_pipe() {
    let result = topology(&[
        segment(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], 65),
        segment(2, [5.0, 0.0, 0.0], [5.0, 5.0, 0.0], 32),
    ]);
    let derived = derive_fittings(&result.network);
    assert_eq!(derived.summary.tees, 1);
    let fitting = derived
        .fittings
        .iter()
        .find(|fitting| fitting.class == FittingClass::Tee)
        .expect("tee");
    let branch = pipe_id_of(&result, 2);
    assert_eq!(fitting.pipes, vec![branch]);
    assert_eq!(count_of(&derived, branch, FittingKind::TStueck), 1);
}

#[test]
fn cross_gets_one_tee_count_on_each_branch_pipe() {
    let result = topology(&[
        segment(1, [0.0, 0.0, 0.0], [5.0, 0.0, 0.0], 100),
        segment(2, [5.0, 0.0, 0.0], [10.0, 0.0, 0.0], 100),
        segment(3, [5.0, 0.0, 0.0], [5.0, 5.0, 0.0], 50),
        segment(4, [5.0, 0.0, 0.0], [5.0, -5.0, 0.0], 50),
    ]);
    let derived = standard(&result.network);
    assert_eq!(derived.summary.crosses, 1);
    let fitting = derived
        .fittings
        .iter()
        .find(|fitting| fitting.class == FittingClass::Cross)
        .expect("cross");
    let mut branches = vec![pipe_id_of(&result, 3), pipe_id_of(&result, 4)];
    branches.sort();
    let mut assigned = fitting.pipes.clone();
    assigned.sort();
    assert_eq!(assigned, branches);
    for branch in branches {
        assert_eq!(count_of(&derived, branch, FittingKind::TStueck), 1);
    }
}

#[test]
fn vertical_riser_to_horizontal_main_gets_an_elbow() {
    let result = topology(&[
        segment(1, [0.0, 0.0, 0.0], [0.0, 0.0, 4.0], 100),
        segment(2, [0.0, 0.0, 4.0], [10.0, 0.0, 4.0], 100),
    ]);
    let derived = standard(&result.network);
    assert_eq!(derived.summary.elbows_90, 1);
    let fitting = derived.fittings.first().expect("riser elbow");
    assert_eq!(fitting.class, FittingClass::Elbow90);
    assert!((fitting.angle_deg - 90.0).abs() < 1e-9);
    let main = pipe_id_of(&result, 2);
    assert_eq!(fitting.pipes, vec![main]);
}

#[test]
fn flow_direction_convention_picks_the_joint_size_and_only_right_angles() {
    // DN50 turn: screwed Winkel (`max DN ≤ 50`).
    let dn50 = topology(&[
        segment(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], 50),
        segment(2, [10.0, 0.0, 0.0], [10.0, 10.0, 0.0], 50),
    ]);
    let derived = derive_fittings(&dn50.network);
    assert_eq!(derived.summary.elbows_90, 1);
    assert_eq!(
        derived
            .per_pipe
            .values()
            .flatten()
            .filter(|count| count.kind == FittingKind::Winkel)
            .map(|count| count.count)
            .sum::<u32>(),
        1
    );

    // DN65 turn: welded Bogen.
    let dn65 = topology(&[
        segment(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], 65),
        segment(2, [10.0, 0.0, 0.0], [10.0, 10.0, 0.0], 65),
    ]);
    let derived = derive_fittings(&dn65.network);
    assert_eq!(
        derived
            .per_pipe
            .values()
            .flatten()
            .filter(|count| count.kind == FittingKind::Bogen)
            .map(|count| count.count)
            .sum::<u32>(),
        1
    );

    // 45° offset: no fitting is priced (an elbow needs 90° ± 10°).
    let forty_five = topology(&[
        segment(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], 50),
        segment(2, [10.0, 0.0, 0.0], [20.0, 10.0, 0.0], 50),
    ]);
    let derived = derive_fittings(&forty_five.network);
    assert_eq!(derived.summary.elbows_45, 0);
    assert_eq!(derived.summary.elbows_90, 0);
    assert!(derived.per_pipe.is_empty());
}

#[test]
fn straight_node_gets_no_fitting() {
    let result = topology(&[
        segment(1, [0.0, 0.0, 0.0], [5.0, 0.0, 0.0], 50),
        segment(2, [5.0, 0.0, 0.0], [10.0, 0.0, 0.0], 50),
    ]);
    let derived = derive_fittings(&result.network);
    assert!(derived.fittings.is_empty());
    assert_eq!(derived.summary, FittingSummary::default());
    assert!(derived.per_pipe.is_empty());
}

#[test]
fn straight_dn_change_gets_a_reducer_at_the_smaller_diameter() {
    let result = topology(&[
        segment(1, [0.0, 0.0, 0.0], [5.0, 0.0, 0.0], 50),
        segment(2, [5.0, 0.0, 0.0], [10.0, 0.0, 0.0], 40),
    ]);
    let derived = standard(&result.network);
    assert_eq!(derived.summary.reducers_not_priced, 1);
    let fitting = derived.fittings.first().expect("reducer");
    assert_eq!(fitting.class, FittingClass::Reducer);
    let small = result
        .network
        .pipes
        .values()
        .find(|pipe| pipe.nominal_dn == 40)
        .expect("DN40 pipe");
    assert_eq!(fitting.pipes, vec![small.id], "priced at the smaller DN");
    assert_eq!(count_of(&derived, small.id, FittingKind::Reducer), 1);
}

// ---------------------------------------------------------------------------
// Plugin path
// ---------------------------------------------------------------------------

fn run(host: &mut HeadlessHost, command: &str) {
    let handled =
        spri_ocs::draw::dispatch(host, command) || spri_ocs::calc::dispatch(host, command);
    assert!(handled, "unhandled command {command:?}");
    assert!(
        host.errors.is_empty(),
        "{command} errors: {:?}",
        host.errors
    );
}

/// A pipe stamp whose drawn LINE starts at `point`.
fn pipe_at(host: &mut HeadlessHost, point: [f64; 3]) -> (ocs_plugin_api::host::Handle, PipeStamp) {
    let stamped = persist::find_stamped_entities(host).expect("stamped");
    for item in stamped {
        let EntityStamp::Pipe(stamp) = item.stamp else {
            continue;
        };
        let Some(EntityType::Line(line)) = host.document().get_entity(item.handle) else {
            continue;
        };
        if (line.start.x - point[0]).abs() < 1e-9
            && (line.start.y - point[1]).abs() < 1e-9
            && (line.start.z - point[2]).abs() < 1e-9
        {
            return (item.handle, stamp);
        }
    }
    panic!("no pipe starts at {point:?}");
}

fn project_pipe(host: &mut HeadlessHost, id: PipeId) -> spri_model::Pipe {
    persist::load_project(host)
        .expect("load project")
        .expect("project record")
        .network
        .pipes
        .get(&id)
        .cloned()
        .expect("pipe in project")
}

/// L-shaped run with a supply: one automatic elbow on the downstream pipe.
fn build_l_shape() -> HeadlessHost {
    let mut host = HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("setup");
    run(&mut host, "SPRI_PIPE_APPLY R|50|DIN|0,0,0|10,0,0");
    run(&mut host, "SPRI_PIPE_APPLY R|50|DIN|10,0,0|10,10,0");
    run(&mut host, "SPRI_SUPPLY_APPLY 4|0,0,0");
    run(
        &mut host,
        "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant|10,10,0",
    );
    host
}

#[test]
fn manual_counts_add_to_the_automatic_counts() {
    let mut host = build_l_shape();
    run(&mut host, "SPRI_CALC");

    // The convention (project setting or standard) decides which of the two L pipes
    // carries the elbow; add the manual count to that pipe.
    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    let owner = project
        .network
        .pipes
        .values()
        .find(|pipe| !pipe.derived_fittings.is_empty())
        .cloned()
        .expect("automatic elbow");
    let auto = owner.derived_fittings[0];
    let start = project.network.nodes[&owner.from]
        .position
        .unwrap_or([0.0; 3]);
    let (handle, mut stamp) = pipe_at(&mut host, start);
    assert_eq!(stamp.id, owner.id);
    stamp.extra.insert("fstart".to_string(), "B".to_string());
    stamp.extra.insert("fstart_n".to_string(), "1".to_string());
    persist::write_stamp(&mut host, handle, &EntityStamp::Pipe(stamp.clone()))
        .expect("write stamp");

    run(&mut host, "SPRI_CALC");
    assert!(host.errors.is_empty(), "calc errors: {:?}", host.errors);
    let pipe = project_pipe(&mut host, stamp.id);
    assert_eq!(pipe.derived_fittings, vec![auto]);
    assert_eq!(
        pipe.manual_fittings(),
        vec![FittingCount::new(FittingKind::Bogen, 1)]
    );
    let mut expected = vec![FittingCount::new(FittingKind::Bogen, 1)];
    match expected.iter_mut().find(|count| count.kind == auto.kind) {
        Some(count) => count.count += auto.count,
        None => expected.push(auto),
    }
    assert_eq!(pipe.fittings, expected);

    let record = persist::read_element_record(&host, stamp.id.as_uuid())
        .expect("record")
        .expect("pipe record");
    assert_eq!(
        record.text(persist::PIPE_FITTINGS).expect("manual row"),
        Some("B1")
    );
    let auto_text = match auto.kind {
        FittingKind::Winkel => "W1",
        FittingKind::Bogen => "B1",
        FittingKind::TStueck => "T1",
        other => panic!("unexpected automatic fitting {other:?}"),
    };
    assert_eq!(
        record.text(persist::PIPE_FITTINGS_AUTO).expect("auto row"),
        Some(auto_text)
    );
}

#[test]
fn automatic_flag_off_uses_manual_counts_only() {
    let mut host = build_l_shape();
    run(&mut host, "SPRI_CHECK");

    let (handle, mut stamp) = pipe_at(&mut host, [10.0, 0.0, 0.0]);
    stamp.extra.insert("fstart".to_string(), "B".to_string());
    stamp.extra.insert("fstart_n".to_string(), "1".to_string());
    stamp.extra.insert("fauto".to_string(), "0".to_string());
    persist::write_stamp(&mut host, handle, &EntityStamp::Pipe(stamp.clone()))
        .expect("write stamp");

    run(&mut host, "SPRI_CALC");
    let pipe = project_pipe(&mut host, stamp.id);
    assert!(pipe.derived_fittings.is_empty());
    assert_eq!(
        pipe.fittings,
        vec![FittingCount::new(FittingKind::Bogen, 1)]
    );

    let record = persist::read_element_record(&host, stamp.id.as_uuid())
        .expect("record")
        .expect("pipe record");
    assert_eq!(
        record.text(persist::PIPE_FITTINGS).expect("manual row"),
        Some("B1")
    );
    assert!(record
        .text(persist::PIPE_FITTINGS_AUTO)
        .expect("auto row")
        .is_none());
}

#[test]
fn check_lists_the_found_fittings() {
    let mut host = support::build_tree().expect("tree demo");
    run(&mut host, "SPRI_CHECK");
    let text = host.info.join("\n");
    assert!(
        text.contains("automatic fittings"),
        "SPRI_CHECK summary missing: {text}"
    );
    assert!(text.contains("2×90° elbow"), "tree elbows: {text}");
    assert!(text.contains("3 tee"), "tree tees: {text}");
}

/// The hydraulic lengths include exactly the derived table lengths.
#[test]
fn tree_and_grid_totals_change_by_the_derived_fitting_lengths() {
    for (name, host) in [
        ("tree", support::build_tree().expect("tree demo")),
        ("grid", support::build_grid().expect("grid demo")),
    ] {
        let mut host = host;
        run(&mut host, "SPRI_CALC");
        let project = persist::load_project(&host)
            .expect("load project")
            .expect("project record");
        let summary = spri_geom::applied_summary(&project.network);
        let expected = match name {
            "tree" => (2, 3),
            "grid" => (4, 6),
            other => panic!("unknown demo {other}"),
        };
        assert_eq!(
            (summary.elbows_90, summary.tees),
            expected,
            "{name}: fitting summary"
        );

        let catalog = spri_catalog::default_equivalent_table();
        let options = CalcOptions {
            apply_c_correction: true,
            ..CalcOptions::default()
        };
        let (network, ids) = spri_calc::build_hyd_network_with_table(&project, &catalog, &options)
            .expect("build hydraulics");
        let mut checked_pipes = 0usize;
        for pipe in project.network.pipes.values() {
            let derived_length = pipe
                .derived_fittings
                .iter()
                .map(|fitting| {
                    catalog
                        .equivalent_length(
                            pipe.nominal_dn,
                            if fitting.kind == FittingKind::Bogen45 {
                                FittingKind::Bogen
                            } else {
                                fitting.kind
                            },
                        )
                        .expect("table column")
                        .m()
                        * f64::from(fitting.count)
                })
                .sum::<f64>();
            if derived_length <= 0.0 {
                continue;
            }
            let c = pipe.c_factor.unwrap_or(project.header.c_value_default);
            let k_c = (c / 120.0).powf(1.85);
            let link_index = ids.pipe_link.get(&pipe.id).expect("pipe link");
            let LinkLaw::Pipe { equiv_length_m, .. } = &network.links[*link_index].law else {
                panic!("{name}: pipe link expected");
            };
            let manual_length = pipe
                .manual_fittings()
                .iter()
                .map(|fitting| {
                    catalog
                        .equivalent_length(
                            pipe.nominal_dn,
                            if fitting.kind == FittingKind::Bogen45 {
                                FittingKind::Bogen
                            } else {
                                fitting.kind
                            },
                        )
                        .expect("table column")
                        .m()
                        * f64::from(fitting.count)
                })
                .sum::<f64>();
            let expected_equiv =
                pipe.extra_equivalent_length.m() + (manual_length + derived_length) * k_c;
            assert!(
                (equiv_length_m - expected_equiv).abs() < 1e-9,
                "{name} pipe {}: equivalent {equiv_length_m} m, expected {expected_equiv} m",
                pipe.number
            );
            checked_pipes += 1;
        }
        assert!(checked_pipes > 0, "{name}: no derived fittings on any pipe");
    }
}

#[test]
fn counts_merge_in_kind_order() {
    // The model display helpers must stay deterministic.
    let a = [FittingCount::new(FittingKind::TStueck, 1)];
    let b = [FittingCount::new(FittingKind::Bogen, 2)];
    let mut totals: BTreeMap<FittingKind, u32> = BTreeMap::new();
    for fitting in a.iter().chain(b.iter()) {
        *totals.entry(fitting.kind).or_default() += fitting.count;
    }
    let merged: Vec<_> = totals
        .into_iter()
        .map(|(kind, count)| FittingCount::new(kind, count))
        .collect();
    assert_eq!(merged[0].kind, FittingKind::Bogen);
    assert_eq!(merged[1].kind, FittingKind::TStueck);
}
