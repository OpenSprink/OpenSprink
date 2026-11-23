//! Pump object acceptance tests (task ).
//!
//! * `SPRI_PUMP_APPLY` places a pump element, stamps it `element=pump` and the
//!   gather step turns it into a model `Pump` (no fake supply left behind).
//! * A tank + pump gives the same hydraulics as the equivalent shifted supply
//!   curve, independent of the pipe orientation (direction rule).
//! * A pump below the system demand at Qmax produces a `pump-duty` warning.
//! * A fast suction line produces `pump-suction-velocity` (2.5 m/s).

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_calc::{solve_project_with_table, CalcOptions};
use spri_catalog::default_equivalent_table;
use spri_model::{
    CurvePoint, Emitter, EmitterId, EmitterKind, Flow, KFactor, Length, Node, NodeId, Pipe, PipeId,
    PipeRole, Pressure, Project, Pump, PumpId, Supply, SupplyId, SupplyKind,
};
use spri_ocs::persist::{self, EntityStamp};
use support::HeadlessHost;

/// Dispatch through the real plugin entry point (feature commands included).
fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

/// Payload of `SPRI_PUMP_APPLY` for a manual curve.
fn pump_payload(speed: f64, curve: &[(f64, f64)], point: [f64; 3]) -> String {
    let curve = curve
        .iter()
        .map(|(flow, head)| format!("{flow}:{head}"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "SPRI_PUMP_APPLY ||{speed}|{curve}|{:.6},{:.6},{:.6}",
        point[0], point[1], point[2]
    )
}

#[test]
fn tank_plus_pump_creates_no_second_supply() {
    let mut host = support::build_tree().expect("tree demo");
    // Turn the tree's fixed supply into a 2 m tank.
    for item in persist::find_stamped_entities(&mut host).expect("stamps") {
        let EntityStamp::Supply(mut stamp) = item.stamp else {
            continue;
        };
        stamp.kind = Some(spri_ocs::persist::SupplyKindToken::Tank);
        stamp.extra.insert("level".to_string(), "2.0".to_string());
        persist::write_stamp(&mut host, item.handle, &EntityStamp::Supply(stamp))
            .expect("tank stamp");
    }

    let command = pump_payload(
        1.0,
        &[(0.0, 6.0), (1000.0, 5.0), (2000.0, 3.0)],
        [7.5, 0.0, 4.0],
    );
    assert!(dispatch(&mut host, &command), "SPRI_PUMP_APPLY handled");
    assert!(
        host.errors.is_empty(),
        "placement errors: {:?}",
        host.errors
    );

    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_CHECK"), "SPRI_CHECK handled");
    assert!(
        !host.info.iter().any(|line| line.contains("TOP-012")),
        "pump must not be treated as a second supply: {:?}",
        host.info
    );

    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_CALC"), "SPRI_CALC handled");
    assert!(host.errors.is_empty(), "calc errors: {:?}", host.errors);

    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    assert_eq!(
        project.network.supplies.len(),
        1,
        "only the real tank supply"
    );
    assert_eq!(project.network.pumps.len(), 1, "one placed pump");
    assert!(
        project
            .network
            .pumps
            .values()
            .next()
            .expect("pump")
            .node
            .is_some(),
        "pump placed on a node"
    );
    assert!(
        !host.info.iter().any(|line| line.contains("TOP-012")),
        "calculation must not report a second supply: {:?}",
        host.info
    );
}

#[test]
fn place_a_pump_on_a_tank_system() {
    let mut host = support::build_tree().expect("tree demo");
    let command = pump_payload(
        1.0,
        &[(0.0, 6.0), (1000.0, 5.0), (2000.0, 3.0)],
        [7.5, 0.0, 4.0],
    );
    assert!(dispatch(&mut host, &command), "SPRI_PUMP_APPLY handled");
    assert!(dispatch(&mut host, "SPRI_CALC"), "SPRI_CALC handled");
    assert!(host.errors.is_empty(), "calc errors: {:?}", host.errors);
}

#[test]
fn command_places_pump_and_calculation_uses_it() {
    let mut host = support::build_tree().expect("tree demo");
    // (7.5, 0, 4) lies on the DN100 main between the riser and the branch at
    // x = 10, so the pump node has exactly two pipes.
    let command = pump_payload(
        1.0,
        &[(0.0, 6.0), (1000.0, 5.0), (2000.0, 3.0)],
        [7.5, 0.0, 4.0],
    );
    assert!(dispatch(&mut host, &command), "SPRI_PUMP_APPLY handled");
    assert!(
        host.errors.is_empty(),
        "placement errors: {:?}",
        host.errors
    );

    // The pump block must exist (setup creates it with the Pump symbol role).
    assert!(
        host.doc.block_records.contains("SPRI_SYM_NFPA_PUMP"),
        "pump block missing; setup did not create the Pump role"
    );

    // The entity stamp is a first-class pump stamp, not a supply.
    let pump_stamp = persist::find_stamped_entities(&mut host)
        .expect("stamps")
        .into_iter()
        .find_map(|item| match item.stamp {
            EntityStamp::Pump(stamp) => Some(stamp),
            _ => None,
        })
        .expect("pump stamp");
    assert_eq!(
        pump_stamp.extra.get("speed").map(String::as_str),
        Some("1.000000")
    );

    assert!(dispatch(&mut host, "SPRI_CALC"), "SPRI_CALC handled");
    assert!(host.errors.is_empty(), "calc errors: {:?}", host.errors);

    let project = persist::load_project(&host)
        .expect("load project")
        .expect("project record");
    assert_eq!(project.network.pumps.len(), 1, "one placed pump");
    let pump = project.network.pumps.values().next().expect("pump");
    assert!(pump.node.is_some(), "pump placed on a node");
    assert_eq!(pump.curve.len(), 3);
    assert_eq!(project.network.supplies.len(), 1, "only the real supply");
    assert!(
        !project
            .results
            .as_ref()
            .expect("results")
            .warnings
            .iter()
            .any(|warning| warning.code == "pumps-not-placed"),
        "placed pump must not warn pumps-not-placed"
    );
    assert!(project.results.as_ref().expect("results").summary.converged);
}

/// Project with a tank at `tank` and optionally a pump at `p`.
fn tank_network(with_pump: bool, reversed_pipe: bool, pump_curve: &[(f64, f64)]) -> Project {
    let mut project = Project::new();
    let tank = NodeId::new();
    let pump_node = NodeId::new();
    let sprinkler_node = NodeId::new();
    for (id, number) in [(tank, "1"), (pump_node, "2"), (sprinkler_node, "3")] {
        project.network.insert_node(Node::new(id, number));
    }

    let mut suction = Pipe::new(PipeId::new(), "Z 1-2", tank, pump_node, PipeRole::Zuleitung);
    suction.nominal_dn = 80;
    suction.inner_diameter = Length::from_mm(80.0);
    suction.length = Length::from_m(10.0);
    suction.c_factor = Some(120.0);
    if reversed_pipe {
        suction.from = pump_node;
        suction.to = tank;
    }
    project.network.insert_pipe(suction);

    let mut main = Pipe::new(
        PipeId::new(),
        "R 2-3",
        pump_node,
        sprinkler_node,
        PipeRole::Strangrohr,
    );
    main.nominal_dn = 50;
    main.inner_diameter = Length::from_mm(53.0);
    main.length = Length::from_m(20.0);
    main.c_factor = Some(120.0);
    project.network.insert_pipe(main);

    let mut emitter = Emitter::new(
        EmitterId::new(),
        "S1",
        EmitterKind::Sprinkler,
        sprinkler_node,
    );
    emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    emitter.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(emitter);

    let mut supply = Supply::new(SupplyId::new(), "E0", tank);
    if with_pump {
        supply.kind = SupplyKind::Tank {
            level_m: Length::from_m(5.0),
        };
        let mut pump = Pump::new(PumpId::new(), "P1");
        pump.node = Some(pump_node);
        pump.curve = pump_curve
            .iter()
            .map(|(flow, head)| CurvePoint {
                flow: Flow::from_l_min(*flow),
                head_m: Length::from_m(*head),
            })
            .collect();
        project.network.insert_pump(pump);
    } else {
        // Equivalent supply curve: tank head (5 m = 0.4905 bar at
        // 0.0981 bar/m) plus the pump curve in bar.
        supply.kind = SupplyKind::Curve(
            pump_curve
                .iter()
                .map(|(flow, head)| spri_model::SupplyPoint {
                    flow: Flow::from_l_min(*flow),
                    pressure: Pressure::from_bar(
                        5.0 * spri_model::HEAD_BAR_PER_M + head * spri_model::HEAD_BAR_PER_M,
                    ),
                })
                .collect(),
        );
    }
    project.network.insert_supply(supply);
    project
}

fn emitter_figures(project: &Project) -> (f64, f64, f64) {
    let results = solve_project_with_table(
        project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve");
    let emitter = results.emitter.values().next().expect("emitter result");
    let sprinkler_node = project
        .network
        .emitters
        .values()
        .next()
        .expect("emitter")
        .node;
    (
        emitter.flow.l_min(),
        emitter.pressure.bar(),
        results.node[&sprinkler_node].pressure.bar(),
    )
}

#[test]
fn tank_plus_pump_equals_shifted_curve_supply() {
    let curve = [(0.0, 5.0), (1000.0, 3.0), (2000.0, 1.0)];

    let with_pump = tank_network(true, false, &curve);
    let with_pump_reversed = tank_network(true, true, &curve);
    let with_curve = tank_network(false, false, &curve);

    let pump = emitter_figures(&with_pump);
    let reversed = emitter_figures(&with_pump_reversed);
    let curve_supply = emitter_figures(&with_curve);

    // Reversed pipe orientation must not change the direction rule's result.
    assert!(
        (pump.0 - reversed.0).abs() < 1e-5,
        "{pump:?} vs {reversed:?}"
    );
    assert!(
        (pump.1 - reversed.1).abs() < 1e-6,
        "{pump:?} vs {reversed:?}"
    );

    // The tank + pump and the shifted supply curve are hydraulically equal.
    assert!(
        (pump.0 - curve_supply.0).abs() < 1e-4,
        "flow {pump:?} vs {curve_supply:?}"
    );
    assert!(
        (pump.1 - curve_supply.1).abs() < 1e-5,
        "pressure {pump:?} vs {curve_supply:?}"
    );
    assert!(
        (pump.2 - curve_supply.2).abs() < 1e-5,
        "node pressure {pump:?} vs {curve_supply:?}"
    );
    assert!(pump.0 > 1.0, "pump fed the sprinkler: {pump:?}");
}

#[test]
fn weak_pump_warns_below_system_demand() {
    // 0.2 bar at Qmax cannot satisfy the 0.5 bar sprinkler minimum.
    let project = tank_network(true, false, &[(0.0, 0.2), (2000.0, 0.1)]);
    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve");
    assert!(
        results
            .warnings
            .iter()
            .any(|warning| warning.code == "pump-duty"),
        "expected pump-duty warning, got {:?}",
        results.warnings
    );
    assert!(!results
        .warnings
        .iter()
        .any(|warning| warning.code == "pumps-not-placed"));
}

#[test]
fn fast_suction_line_warns() {
    // A DN25 suction line with a large sprinkler flows well above 2.5 m/s.
    let mut project = tank_network(true, false, &[(0.0, 6.0), (2000.0, 2.0)]);
    let suction = project
        .network
        .pipes
        .values_mut()
        .find(|pipe| pipe.role == PipeRole::Zuleitung)
        .expect("suction pipe");
    suction.nominal_dn = 25;
    suction.inner_diameter = Length::from_mm(27.0);
    let emitter = project
        .network
        .emitters
        .values_mut()
        .next()
        .expect("emitter");
    emitter.k_factor = KFactor::from_l_min_bar(400.0, 0.5);
    let results = solve_project_with_table(
        &project,
        &default_equivalent_table(),
        &CalcOptions::default(),
    )
    .expect("solve");
    assert!(
        results
            .warnings
            .iter()
            .any(|warning| warning.code == "pump-suction-velocity"),
        "expected pump-suction-velocity, got {:?}",
        results.warnings
    );
}

#[test]
fn pump_dialog_shows_the_chosen_pump_curve_then_adds_it() {
    use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
    use ocs_plugin_api::host::{CommandStep, InteractiveCommand};
    use spri_ocs::features::pump::{PublicPumpChoice as PumpChoice, PumpCommand, PumpParams};
    use std::collections::HashMap;

    fn table(dialog: &DialogDef) -> (Vec<Vec<String>>, bool) {
        dialog
            .rows
            .iter()
            .flat_map(|row| row.controls.iter())
            .find_map(|control| match control {
                DialogControl::Table {
                    id,
                    rows,
                    allow_add,
                    ..
                } if id == "points" => Some((rows.clone(), *allow_add)),
                _ => None,
            })
            .expect("curve table")
    }
    fn pick(index: usize) -> HashMap<String, DialogValue> {
        HashMap::from([(
            "pump".to_string(),
            DialogValue::Choice {
                index,
                text: String::new(),
            },
        )])
    }

    let pumps = vec![PumpChoice {
        id: "42".to_string(),
        name: "Demo pump".to_string(),
        group: "Demo".to_string(),
        points_lpm_bar: vec![(0.0, 6.0), (1000.0, 5.0), (2000.0, 3.0)],
    }];
    let mut command = PumpCommand::new(PumpParams::default(), pumps);

    // Opens on the manual curve: editable table.
    let first = command.modal_dialog().expect("pump dialog");
    assert!(table(&first).1, "manual curve table is editable");

    // OK on a newly picked catalog pump re-opens the dialog with its curve.
    assert!(matches!(
        command.on_dialog_response(DialogResponse::Submitted(pick(1))),
        CommandStep::NeedPoint
    ));
    let shown = command
        .modal_dialog()
        .expect("dialog re-opens with the curve");
    let (rows, editable) = table(&shown);
    assert_eq!(rows.len(), 3);
    assert!(!editable, "catalog curve is read-only");

    // No pick while the dialog is open.
    assert!(matches!(
        command.on_point([1.0, 0.0, 0.0]),
        CommandStep::NeedPoint
    ));

    // OK again on the same pump adds it: dialog closed, the pick dispatches.
    assert!(matches!(
        command.on_dialog_response(DialogResponse::Submitted(pick(1))),
        CommandStep::NeedPoint
    ));
    assert!(command.modal_dialog().is_none(), "dialog closes on add");
    match command.on_point([1.0, 0.0, 0.0]) {
        CommandStep::Dispatch(script) => {
            assert!(
                spri_ocs::command_line::decode(&script)
                    .starts_with("SPRI_PUMP_APPLY 42|Demo pump|"),
                "{script}"
            );
        }
        other => panic!("expected Dispatch, got {other:?}"),
    }

    // A fresh command (second SPRI_PUMP) opens its dialog again.
    let again = PumpCommand::new(PumpParams::default(), Vec::new());
    assert!(again.modal_dialog().is_some());
}

#[test]
fn catalog_preview_is_speed_scaled_like_the_model() {
    use ocs_plugin_api::dialog::{DialogControl, DialogResponse, DialogValue};
    use ocs_plugin_api::host::{CommandStep, InteractiveCommand};
    use spri_ocs::features::pump::{PublicPumpChoice as PumpChoice, PumpCommand, PumpParams};
    use std::collections::HashMap;

    let pumps = vec![PumpChoice {
        id: "7".to_string(),
        name: "Speed pump".to_string(),
        group: "Demo".to_string(),
        points_lpm_bar: vec![(0.0, 6.0), (1000.0, 5.0)],
    }];
    let mut command = PumpCommand::new(
        PumpParams {
            speed: 2.0,
            ..PumpParams::default()
        },
        pumps,
    );
    let _ = command.modal_dialog().expect("selection");
    let mut values = HashMap::new();
    values.insert(
        "pump".to_string(),
        DialogValue::Choice {
            index: 1,
            text: String::new(),
        },
    );
    assert!(matches!(
        command.on_dialog_response(DialogResponse::Submitted(values)),
        CommandStep::NeedPoint
    ));
    let preview = command.modal_dialog().expect("preview");
    let rows = preview
        .rows
        .iter()
        .flat_map(|row| row.controls.iter())
        .find_map(|control| match control {
            DialogControl::Table { id, rows, .. } if id == "points" => Some(rows.clone()),
            _ => None,
        })
        .expect("table");
    // Q × 2, H × 4 (affinity laws) for the catalog preview.
    assert_eq!(rows[1][0], "2000.0");
    assert_eq!(rows[1][1], "20.00");
}
