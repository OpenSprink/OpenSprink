//! [`solve_project`]: the public entry point of the calculation.
//!
//! The pipeline itself lives in [`crate::engine`]: graph, reduction, GGA solve, results. This
//! module keeps the public surface: [`solve_project`], [`apply_solved_fittings`] and the
//! no-flow threshold used to decide fitting ownership.
//!
//! German: *Einspeisung* (supply), *Verlust* (loss), *Druck* (pressure).

use spri_model::results::Results;
use spri_model::Project;
use std::collections::BTreeMap;

/// A pipe whose |flow| is at most this fraction of the largest pipe flow
/// carries no flow (closed branch): 1e-6, i.e. 0.001 l/min on a 1000 l/min
/// main, far below any open sprinkler and far above solver noise. Used **only
/// to decide that a negligible flow does not own an automatic fitting** (the
/// solved-direction fixed point and the `spri-ocs` flow-time walk); the solved
/// flows themselves are never clamped — mass balance owns them, the report
/// hides small values.
pub const NO_FLOW_RELATIVE: f64 = 1e-6;

use crate::options::CalcOptions;
use crate::CalcError;

/// Solves `project`: builds the hydraulic graph, reduces it to the solver network, runs the
/// Global Gradient Algorithm and reads the results off the solution.
///
/// # Errors
/// [`CalcError`] when the project cannot be represented (missing table rows, an unset supply, a
/// valve or pump that is not inline, …) or [`CalcError::Solver`] when the network is unsolvable
/// or does not converge within the iteration cap.
pub fn solve_project(project: &Project, opts: &CalcOptions) -> Result<Results, CalcError> {
    let outcome = crate::engine::solve_project(project, opts);
    #[cfg(feature = "record")]
    crate::record::record(project, opts, &outcome);
    outcome
}

/// Re-derives the automatic fittings from the **solved** pipe flows and
/// writes them onto `project`.
///
/// [`solve_project`] iterates the tee orientation internally; this helper makes
/// the caller's project agree with the results the solver produced, so stored
/// fitting rows and reports use the same owner as the hydraulic run. It only
/// touches the automatic share ([`spri_model::Pipe::derived_fittings`]); manual
/// counts stay. Returns `true` when the project carries automatic fittings and
/// the convention reads flow directions; NFPA/FM projects are left
/// unchanged.
pub fn apply_solved_fittings(project: &mut spri_model::Project, results: &Results) -> bool {
    let standard = project.header.standard.clone();
    apply_solved_fittings_for_standard(project, results, &standard)
}

/// [`apply_solved_fittings`] against an explicit calculation standard (the
/// settings/run standard; the header is only its dialog mirror). The solver
/// resolved the convention from the same standard
/// ([`solve_project`]), so the stored rows must use it too.
pub fn apply_solved_fittings_for_standard(
    project: &mut spri_model::Project,
    results: &Results,
    standard: &str,
) -> bool {
    let convention = spri_geom::FittingConvention::for_standard(standard);
    if convention != spri_geom::FittingConvention::FlowDirection
        || !project
            .network
            .pipes
            .values()
            .any(|pipe| !pipe.derived_fittings.is_empty())
    {
        return false;
    }
    if let Some(solved) = &results.solved_fittings {
        // The placement the solver used (engine/mod.rs `with_solved_fittings`).
        for (id, pipe) in &mut project.network.pipes {
            if let Some((fittings, derived)) = solved.get(id) {
                pipe.fittings.clone_from(fittings);
                pipe.derived_fittings.clone_from(derived);
            }
        }
        return true;
    }
    let directions: BTreeMap<spri_model::PipeId, f64> = results
        .pipe
        .iter()
        .map(|(id, result)| (*id, result.flow.l_min()))
        .collect();
    spri_geom::apply_to_network_with_flow_directions(
        &mut project.network,
        spri_geom::FittingOptions {
            convention,
            ..spri_geom::FittingOptions::default()
        },
        &directions,
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{build_hyd_network_with_table, solve_project_with_table};
    use spri_catalog::default_equivalent_table;
    use spri_model::ids::{EmitterId, NodeId, PipeId, SupplyId};
    use spri_model::network::{
        Emitter, EmitterKind, FittingCount, FittingKind, Node, Pipe, PipeRole, Supply, SupplyKind,
    };
    use spri_model::units::{KFactor, Length, Pressure};

    #[test]
    fn model_head_constant_matches_the_solver_profile() {
        // One static-head constant for outputs and solver.
        assert_eq!(
            spri_model::HEAD_BAR_PER_M,
            spri_hydraulics::CompatProfile::Classic2009.static_head_bar_per_m(1000.0)
        );
    }

    /// A 20 m DN50 main from a 6 bar supply to a sprinkler on a zero-length
    /// stub — small enough to solve by hand: `p_stub` comes out around 4.4 bar.
    fn project() -> Project {
        let mut project = Project::new();
        let feed = NodeId::new();
        let joint = NodeId::new();
        let target = NodeId::new();
        project.network.insert_node(Node::new(feed, "1"));
        project.network.insert_node(Node::new(joint, "2"));
        project.network.insert_node(Node::new(target, "3"));

        let mut main = Pipe::new(PipeId::new(), "Z 1-2", feed, joint, PipeRole::Zuleitung);
        main.nominal_dn = 50;
        main.inner_diameter = Length::from_mm(53.0);
        main.length = Length::from_m(20.0);
        main.c_factor = Some(120.0);
        project.network.insert_pipe(main);
        project.network.insert_pipe(Pipe::new(
            PipeId::new(),
            "stub",
            joint,
            target,
            PipeRole::Strangrohr,
        ));

        let mut sprinkler = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, target);
        sprinkler.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        project.network.insert_emitter(sprinkler);

        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(6.0));
        project.network.insert_supply(supply);
        project
    }

    #[test]
    fn pump_on_the_supply_node_adds_its_head_to_the_supply_pressure() {
        use spri_model::{CurvePoint, Pump, PumpId};

        let mut project = project();
        // Move the pump onto the feed node itself (the supply node), with the
        // 20 m main after it. Supply = 3 bar, pump adds 5 bar at the duty flow.
        let feed = project
            .network
            .supplies
            .values()
            .next()
            .expect("supply")
            .node;
        project
            .network
            .supplies
            .values_mut()
            .next()
            .expect("supply")
            .kind = SupplyKind::FixedPressure(Pressure::from_bar(3.0));
        let mut pump = Pump::new(PumpId::new(), "P1");
        pump.node = Some(feed);
        pump.curve = [(0.0, 5.0), (5000.0, 4.999)]
            .iter()
            .map(|(flow, head)| CurvePoint {
                flow: spri_model::Flow::from_l_min(*flow),
                head_m: Length::from_m(*head / spri_model::HEAD_BAR_PER_M),
            })
            .collect();
        project.network.insert_pump(pump);

        let results = solve_project_with_table(
            &project,
            &default_equivalent_table(),
            &CalcOptions::default(),
        )
        .expect("solve");
        // Every downstream pressure is the supply (3 bar) plus the pump head
        // (≈5 bar) minus the friction of the 20 m main. The feed node itself
        // stays at 3 bar (the supply boundary).
        let feed_pressure = results.node[&feed].pressure.bar();
        assert!((feed_pressure - 3.0).abs() < 1e-9, "{feed_pressure}");
        let target = project
            .network
            .emitters
            .values()
            .next()
            .expect("emitter")
            .node;
        let outlet = results.node[&target].pressure.bar();
        assert!(
            outlet > 7.7 && outlet < 8.0,
            "supply 3 bar + pump 5 bar minus losses, got {outlet}"
        );
    }

    #[test]
    fn solves_and_maps_every_element() {
        let project = project();
        let catalog = default_equivalent_table();
        let results =
            solve_project_with_table(&project, &catalog, &CalcOptions::default()).expect("solve");

        assert!(results.summary.converged);
        assert!(results.summary.iterations.unwrap() > 0);
        // Every model node and pipe has a result (both stub ends included).
        assert_eq!(results.node.len(), project.network.nodes.len());
        assert_eq!(results.pipe.len(), project.network.pipes.len());
        assert_eq!(results.emitter.len(), 1);

        // Supply node at exactly 6 bar; downstream nodes lower.
        let feed = project
            .network
            .supplies
            .values()
            .next()
            .expect("supply")
            .node;
        assert!((results.node[&feed].pressure.bar() - 6.0).abs() < 1e-9);
        let target = project
            .network
            .emitters
            .values()
            .next()
            .expect("emitter")
            .node;
        let stub_pressure = results.node[&target].pressure.bar();
        assert!(
            stub_pressure > 1.0 && stub_pressure < 6.0,
            "{stub_pressure}"
        );

        // Sprinkler law Q = K·√p: 80·√p l/min.
        let emitter = results.emitter.values().next().expect("emitter result");
        let expected_l_min = 80.0 * stub_pressure.sqrt();
        assert!(
            (emitter.flow.l_min() - expected_l_min).abs() < 1e-6,
            "{} vs {expected_l_min}",
            emitter.flow.l_min()
        );
        assert!((emitter.pressure.bar() - stub_pressure).abs() < 1e-9);

        // The ideal stub: dp = 0, v = 0, flow = the sprinkler's discharge.
        let stub = project
            .network
            .pipes
            .values()
            .find(|pipe| pipe.length.m() == 0.0)
            .expect("stub");
        let stub_result = &results.pipe[&stub.id];
        assert_eq!(stub_result.friction_loss.pa(), 0.0);
        assert_eq!(stub_result.velocity_m_s, 0.0);
        assert!((stub_result.flow.l_min() - emitter.flow.l_min()).abs() < 1e-6);

        // Main pipe: real friction loss, flow from supply to joint.
        let main = project
            .network
            .pipes
            .values()
            .find(|pipe| pipe.length.m() > 0.0)
            .expect("main");
        let main_result = &results.pipe[&main.id];
        assert!(main_result.friction_loss.pa() > 0.0);
        assert!(main_result.flow.m3_s() > 0.0, "from → to");
        assert!(main_result.velocity_m_s > 0.0);

        // Summary: demand = emitter flow; supply = the same water entering.
        assert!((results.summary.total_demand.l_min() - emitter.flow.l_min()).abs() < 1e-9);
        assert!(
            (results.summary.total_supply.l_min() - emitter.flow.l_min()).abs() < 1e-6,
            "supply {} vs demand {}",
            results.summary.total_supply.l_min(),
            emitter.flow.l_min()
        );
        assert!((results.summary.max_node_pressure.bar() - 6.0).abs() < 1e-9);
        assert!(results.summary.min_node_pressure.bar() < 6.0);
        assert!(results.warnings.is_empty(), "{:?}", results.warnings);
        assert!(results.settings_fingerprint.contains("Classic2009"));
    }

    #[test]
    fn pressure_identity_holds_along_the_chain() {
        let project = project();
        let catalog = default_equivalent_table();
        let results =
            solve_project_with_table(&project, &catalog, &CalcOptions::default()).expect("solve");
        let main = project
            .network
            .pipes
            .values()
            .find(|pipe| pipe.length.m() > 0.0)
            .expect("main");
        let from = &results.node[&main.from].pressure.pa();
        let to = &results.node[&main.to].pressure.pa();
        let pipe = &results.pipe[&main.id];
        // p_from − p_to = friction + k_s·(z_to − z_from).
        let predicted = pipe.friction_loss.pa() + pipe.static_loss.pa();
        assert!(
            ((from - to) - predicted).abs() < 1e-6,
            "chain: {} vs {}",
            from - to,
            predicted
        );
        assert!((pipe.total_loss.pa() - predicted).abs() < 1e-12);
    }

    #[test]
    fn arm_over_connection_matches_an_explicit_pipe() {
        // An emitter connection of length L and DN D must produce
        // exactly the same head pressure/flow as a drawn pipe of length L and
        // DN D between the tee and a separate sprinkler node.
        let catalog = default_equivalent_table();
        let inner_32 = catalog.inner_diameter(32).expect("DN 32").m();

        let mut with_pipe = project_with_feed_and_tee();
        let tee = with_pipe
            .network
            .pipes
            .values()
            .next()
            .expect("feed pipe")
            .to;
        let head = NodeId::new();
        with_pipe.network.insert_node(Node::new(head, "head"));
        let mut arm = Pipe::new(PipeId::new(), "arm", tee, head, PipeRole::Strangrohr);
        arm.nominal_dn = 32;
        arm.inner_diameter = Length::from_m(inner_32);
        arm.length = Length::from_m(2.5);
        arm.c_factor = Some(120.0);
        with_pipe.network.insert_pipe(arm);
        let mut explicit = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, head);
        explicit.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        with_pipe.network.insert_emitter(explicit);

        let mut with_connection = project_with_feed_and_tee();
        let tee_node = with_connection
            .network
            .pipes
            .values()
            .next()
            .expect("feed pipe")
            .to;
        let mut connected = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, tee_node);
        connected.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        connected.connection = Some(spri_model::EmitterConnection {
            equivalent_length_m: 2.5,
            nominal_dn: 32,
            c_factor: Some(120.0),
            height_m: 0.0,
            elbow_count: 0,
            series: None,
        });
        with_connection.network.insert_emitter(connected);

        let a = solve_project_with_table(&with_pipe, &catalog, &CalcOptions::default())
            .expect("explicit");
        let b = solve_project_with_table(&with_connection, &catalog, &CalcOptions::default())
            .expect("connection");
        let (a_flow, a_pressure) = a
            .emitter
            .values()
            .next()
            .map(|result| (result.flow.m3_s(), result.pressure.bar()))
            .expect("explicit emitter result");
        let (b_flow, b_pressure) = b
            .emitter
            .values()
            .next()
            .map(|result| (result.flow.m3_s(), result.pressure.bar()))
            .expect("connected emitter result");
        assert!(
            (a_pressure - b_pressure).abs() < 1e-9,
            "{a_pressure} vs {b_pressure}"
        );
        assert!((a_flow - b_flow).abs() < 1e-12, "{a_flow} vs {b_flow}");
        // The tee node keeps the higher tee pressure: the head is lower.
        let tee_pressure = b.node[&tee_node].pressure.bar();
        assert!(tee_pressure > b_pressure);
    }

    /// Feed node + 10 m DN50 main to one tee, no emitter yet.
    fn project_with_feed_and_tee() -> Project {
        let mut project = Project::new();
        let feed = NodeId::new();
        let tee = NodeId::new();
        project.network.insert_node(Node::new(feed, "1"));
        project.network.insert_node(Node::new(tee, "2"));
        let mut main = Pipe::new(PipeId::new(), "Z 1-2", feed, tee, PipeRole::Zuleitung);
        main.nominal_dn = 50;
        main.inner_diameter = Length::from_mm(53.0);
        main.length = Length::from_m(10.0);
        main.c_factor = Some(120.0);
        project.network.insert_pipe(main);
        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(6.0));
        project.network.insert_supply(supply);
        project
    }

    #[test]
    fn missing_supply_is_an_error() {
        let mut project = project();
        // The GGA needs at least one fixed-head node (HydError::NoSupply).
        project.network.supplies.clear();
        let catalog = default_equivalent_table();
        let error = solve_project_with_table(&project, &catalog, &CalcOptions::default())
            .expect_err("no supply node");
        assert!(matches!(error, CalcError::Solver(_)), "{error}");
    }

    #[test]
    fn undefined_supply_is_refused_before_solving() {
        // The import marks a feed-in not set; the
        // 0 bar placeholder must never be solved as if the user entered it.
        let mut project = project();
        project
            .network
            .supplies
            .values_mut()
            .next()
            .expect("supply")
            .defined = false;
        let error = solve_project_with_table(
            &project,
            &default_equivalent_table(),
            &CalcOptions::default(),
        )
        .expect_err("undefined supply");
        assert_eq!(error.code(), Some("supply-not-set"), "{error}");
    }

    #[test]
    fn zero_supply_converges_with_all_sprinklers_closed() {
        // No driving head is a valid zero-flow state,
        // reported as a result warning — not as NotConverged. The network has
        // a check-valve-like architecture in the real drawings; reproduce the
        // zero-flow island with an appliance that closes.
        let mut project = project();
        project
            .network
            .supplies
            .values_mut()
            .next()
            .expect("supply")
            .kind = SupplyKind::FixedPressure(Pressure::zero());
        let results = solve_project_with_table(
            &project,
            &default_equivalent_table(),
            &CalcOptions::default(),
        )
        .expect("zero-flow solve");
        assert!(results.summary.converged);
        assert_eq!(results.summary.total_demand.l_min(), 0.0);
        assert!(results
            .emitter
            .values()
            .all(|emitter| emitter.flow.l_min() == 0.0));
        assert!(results
            .warnings
            .iter()
            .any(|warning| warning.code == "supply-insufficient"));
    }

    #[test]
    fn through_connector_carries_the_flow_between_two_real_pipes() {
        // supply → R1 → A —(0 m connector)→ B → R2 → emitter. The connector
        // sits between two real pipes; the old leaf rule reported 0 here.
        let mut project = Project::new();
        let feed = NodeId::new();
        let a = NodeId::new();
        let b = NodeId::new();
        let leaf = NodeId::new();
        project.network.insert_node(Node::new(feed, "1"));
        project.network.insert_node(Node::new(a, "2"));
        project.network.insert_node(Node::new(b, "3"));
        project.network.insert_node(Node::new(leaf, "4"));

        let mut r1 = Pipe::new(PipeId::new(), "Z 1-2", feed, a, PipeRole::Zuleitung);
        r1.nominal_dn = 50;
        r1.inner_diameter = Length::from_mm(53.0);
        r1.length = Length::from_m(5.0);
        r1.c_factor = Some(120.0);
        project.network.insert_pipe(r1);
        project.network.insert_pipe(Pipe::new(
            PipeId::new(),
            "connector",
            a,
            b,
            PipeRole::Strangrohr,
        ));
        let mut r2 = Pipe::new(PipeId::new(), "R 2-4", b, leaf, PipeRole::Strangrohr);
        r2.nominal_dn = 32;
        r2.inner_diameter = Length::from_mm(35.9);
        r2.length = Length::from_m(3.0);
        r2.c_factor = Some(120.0);
        project.network.insert_pipe(r2);

        let mut sprinkler = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, leaf);
        sprinkler.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
        project.network.insert_emitter(sprinkler);
        let mut supply = Supply::new(SupplyId::new(), "E0", feed);
        supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(6.0));
        project.network.insert_supply(supply);

        let catalog = default_equivalent_table();
        let results =
            solve_project_with_table(&project, &catalog, &CalcOptions::default()).expect("solve");

        let emitter_flow = results
            .emitter
            .values()
            .next()
            .expect("emitter")
            .flow
            .m3_s();
        let by_number = |number: &str| {
            let pipe = project
                .network
                .pipes
                .values()
                .find(|pipe| pipe.number == number)
                .expect("pipe");
            results.pipe[&pipe.id].flow.m3_s()
        };
        // Continuity along the chain: R1, connector and R2 carry the discharge.
        assert!((by_number("Z 1-2") - emitter_flow).abs() < 1e-12);
        assert!((by_number("connector") - emitter_flow).abs() < 1e-12);
        assert!((by_number("R 2-4") - emitter_flow).abs() < 1e-12);
        // Per-model-node continuity at both connector ends (mass balance).
        let q1 = by_number("Z 1-2");
        let qc = by_number("connector");
        let q2 = by_number("R 2-4");
        assert!((q1 - qc).abs() < 1e-12, "node A balance: {q1} vs {qc}");
        assert!((qc - q2).abs() < 1e-12, "node B balance: {qc} vs {q2}");
        // No loop warning: this is a tree of one connector.
        assert!(!results
            .warnings
            .iter()
            .any(|warning| warning.code == "ideal-connector-loop"));
    }

    #[test]
    fn build_is_idempotent_in_shape() {
        // Building twice yields the same index layout (deterministic ids are
        // UUID-keyed BTreeMaps; ideal-connector merging must not depend on
        // iteration luck).
        let project = project();
        let catalog = default_equivalent_table();
        let (a, map_a) =
            build_hyd_network_with_table(&project, &catalog, &CalcOptions::default()).expect("a");
        let (b, map_b) =
            build_hyd_network_with_table(&project, &catalog, &CalcOptions::default()).expect("b");
        assert_eq!(map_a.node_ids, map_b.node_ids);
        assert_eq!(map_a.node_index, map_b.node_index);
        assert_eq!(map_a.ideal_pipes, map_b.ideal_pipes);
        assert_eq!(a.nodes.len(), b.nodes.len());
        assert_eq!(a.links.len(), b.links.len());
    }

    #[test]
    fn fittings_without_catalog_row_error_at_build() {
        let mut project = project();
        let main = project
            .network
            .pipes
            .values_mut()
            .find(|pipe| pipe.length.m() > 0.0)
            .expect("main");
        main.nominal_dn = 77;
        main.inner_diameter = Length::zero();
        main.fittings = vec![FittingCount::new(FittingKind::Bogen, 1)];
        let catalog = default_equivalent_table();
        let error = solve_project_with_table(&project, &catalog, &CalcOptions::default())
            .expect_err("DN 77 missing");
        assert!(matches!(
            error,
            CalcError::InnerDiameterMissing { .. }
                | CalcError::EquivalentLengthMissing { dn: 77, .. }
        ));
    }
}
