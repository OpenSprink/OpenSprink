//! Solve-level test of the dry-system water delivery time: a dry system drawn
//! through the plugin's own commands, `SPRI_CALC`, then `SPRI_DELIVERY` with
//! picked or automatic open heads, and the stored
//! [`spri_model::DeliveryRecord`] read back through the system summary.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::BuiltinPlugin;
use spri_model::{EmitterId, Project};
use spri_ocs::features::dry_valves::{AcceleratorMethod, DryValve};
use spri_ocs::persist;
use spri_ocs::setup::dialog::{PluginSettings, Standard, SystemType};
use spri_ocs::setup::SETTINGS_KEY;
use support::HeadlessHost;

fn dispatch(host: &mut HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn point(at: [f64; 3]) -> String {
    format!("{:.6},{:.6},{:.6}", at[0], at[1], at[2])
}

/// Supply at the origin (6 bar fixed), 1 m of DN80 to an inline dry valve,
/// 8 m of DN80 main, two DN25 branch lines (x = 5 m and x = 9 m) with K80
/// heads at 3 m and 6 m. Elevation 0 throughout.
fn drawn_dry_system() -> HeadlessHost {
    let mut host = HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("bootstrap");
    let series = spri_catalog::pipe_variants(Standard::Nfpa.label())[0].id;
    let mut pipe = |role: char, dn: i32, a: [f64; 3], b: [f64; 3]| {
        let command = format!(
            "SPRI_PIPE_APPLY {role}|{dn}|{series}|{}|{}",
            point(a),
            point(b)
        );
        assert!(dispatch(&mut host, &command), "{command}");
    };
    pipe('H', 80, [0.0, 0.0, 0.0], [9.0, 0.0, 0.0]);
    pipe('R', 25, [5.0, 0.0, 0.0], [5.0, 6.0, 0.0]);
    pipe('R', 25, [9.0, 0.0, 0.0], [9.0, 6.0, 0.0]);
    let heads = [
        [5.0, 3.0, 0.0],
        [5.0, 6.0, 0.0],
        [9.0, 3.0, 0.0],
        [9.0, 6.0, 0.0],
    ];
    let mut command = "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant".to_string();
    for at in heads {
        command.push('|');
        command.push_str(&point(at));
    }
    assert!(dispatch(&mut host, &command));
    assert!(dispatch(
        &mut host,
        &format!("SPRI_VALVE_APPLY dry|{}", point([1.0, 0.0, 0.0]))
    ));
    assert!(dispatch(
        &mut host,
        &format!("SPRI_SUPPLY_APPLY fixed;6|{}", point([0.0, 0.0, 0.0]))
    ));
    host
}

/// `SPRI_CALC` with `settings`, then `SPRI_DELIVERY_APPLY auto`.
fn calculate(host: &mut HeadlessHost, settings: &PluginSettings) -> Project {
    calculate_only(host, settings);
    deliver(host, "auto")
}

/// `SPRI_DELIVERY_APPLY <payload>` on the stored results.
fn deliver(host: &mut HeadlessHost, payload: &str) -> Project {
    host.errors.clear();
    assert!(dispatch(host, &format!("SPRI_DELIVERY_APPLY {payload}")));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    load(host)
}

fn load(host: &HeadlessHost) -> Project {
    persist::load_project(host)
        .expect("load")
        .expect("project record")
}

/// The sprinkler at plan position `at`.
fn head_at(project: &Project, at: [f64; 2]) -> EmitterId {
    project
        .network
        .emitters
        .values()
        .find(|emitter| {
            project
                .network
                .nodes
                .get(&emitter.node)
                .and_then(|node| node.position)
                .is_some_and(|p| (p[0] - at[0]).abs() < 1e-6 && (p[1] - at[1]).abs() < 1e-6)
        })
        .map(|emitter| emitter.id)
        .expect("sprinkler at the position")
}

fn calculate_only(host: &mut HeadlessHost, settings: &PluginSettings) -> Project {
    let mut project = persist::load_project(host)
        .expect("load")
        .unwrap_or_default();
    project.header.hazard_class = "OH1".to_string();
    project.legacy.insert(
        SETTINGS_KEY.to_string(),
        serde_json::to_value(settings).expect("settings JSON"),
    );
    persist::save_project(host, &project).expect("save");
    host.errors.clear();
    assert!(dispatch(host, "SPRI_CALC"));
    assert!(host.errors.is_empty(), "errors: {:?}", host.errors);
    persist::load_project(host)
        .expect("load")
        .expect("project record")
}

fn dry_settings() -> PluginSettings {
    PluginSettings {
        standard: Standard::Nfpa,
        system: SystemType::Dry,
        ..PluginSettings::default()
    }
}

#[test]
fn a_drawn_dry_system_stores_and_reports_its_delivery_time() {
    let mut host = drawn_dry_system();
    let project = calculate(&mut host, &dry_settings());
    let record = project
        .results
        .as_ref()
        .and_then(|results| results.delivery.clone())
        .expect("delivery record");
    assert_eq!(record.error, None);
    assert!(!record.heads_selected);

    // Valve minimum air for the generic valve: trip (6 bar / 5.5) + 20 psi.
    assert!((record.static_at_valve_bar - 6.0).abs() < 1e-9);
    assert!((record.trip_ratio - 5.5).abs() < 1e-12);
    assert!((record.trip_gauge_bar - 6.0 / 5.5).abs() < 1e-9);
    assert!(record.air_from_valve);
    assert!((record.air_gauge_bar - (6.0 / 5.5 + 20.0 * 0.068_947_57)).abs() < 1e-9);
    // NFPA OH: two open heads on the most remote branch line (x = 9 m).
    assert_eq!(record.heads.len(), 2);
    let far_line: Vec<_> = project
        .network
        .emitters
        .values()
        .filter(|emitter| {
            project
                .network
                .nodes
                .get(&emitter.node)
                .and_then(|node| node.position)
                .is_some_and(|position| (position[0] - 9.0).abs() < 1e-6)
        })
        .map(|emitter| emitter.id)
        .collect();
    for head in &record.heads {
        assert!(far_line.contains(&head.emitter), "{:?}", record.heads);
        assert!((head.k_l_min_bar - 80.0).abs() < 1e-9);
    }
    let trip = record.trip_s.expect("tripped");
    let delivery = record.delivery_s.expect("water arrived");
    assert!(
        trip > 0.0 && delivery > trip,
        "trip {trip}, delivery {delivery}"
    );
    assert!(
        (record.transit_s.unwrap() - (delivery - trip)).abs() < 1e-9,
        "{record:?}"
    );

    let summary = spri_ocs::features::dry::summary(&project);
    let shown = summary.delivery.expect("delivery summary");
    assert_eq!(shown.delivery_s, delivery);
    assert_eq!(shown.trip_s, trip);
    assert_eq!(shown.open_sprinklers, 2);
    assert_eq!(shown.limit_s, 50.0);
    assert!(!shown.exceeded);
    assert!(
        summary
            .notes
            .iter()
            .any(|note| note.contains("listed program")),
        "{:?}",
        summary.notes
    );
    // Every result carries the unverified notice, first among its warnings.
    assert!(
        summary.delivery_warnings[0].starts_with("UNVERIFIED"),
        "{:?}",
        summary.delivery_warnings
    );
    assert!(summary.warnings.contains(&summary.delivery_warnings[0]));

    // The stored run is what the outputs show: editing the live settings
    // without recalculating changes nothing.
    let mut edited = project.clone();
    edited.legacy.insert(
        SETTINGS_KEY.to_string(),
        serde_json::to_value(PluginSettings {
            dry_air_auto: false,
            dry_air_gauge_bar: 4.0,
            ..dry_settings()
        })
        .unwrap(),
    );
    let after_edit = spri_ocs::features::dry::summary(&edited).delivery.unwrap();
    assert_eq!(after_edit.delivery_s, delivery);
}

#[test]
fn air_pressure_valve_and_accelerator_settings_reach_the_simulation() {
    let mut host = drawn_dry_system();
    let base = calculate(&mut host, &dry_settings());
    let base = base.results.unwrap().delivery.unwrap();

    // More air takes longer to vent down to the trip pressure.
    let more_air = calculate(
        &mut host,
        &PluginSettings {
            dry_air_auto: false,
            dry_air_gauge_bar: 3.0,
            ..dry_settings()
        },
    );
    let more_air = more_air.results.unwrap().delivery.unwrap();
    assert!(!more_air.air_from_valve);
    assert!(more_air.trip_s.unwrap() > base.trip_s.unwrap());

    // The Viking valve: 5.75 : 1 and its table minimum (100 psi row: 30 psi).
    let viking = calculate(
        &mut host,
        &PluginSettings {
            dry_valve: DryValve::VikingG,
            ..dry_settings()
        },
    );
    let viking = viking.results.unwrap().delivery.unwrap();
    assert!((viking.trip_ratio - 5.75).abs() < 1e-12);
    assert!((viking.air_gauge_bar - 30.0 * 0.068_947_57).abs() < 1e-9);
    assert_eq!(viking.valve, "viking-g");

    // A fixed accelerator time trips the valve at that time.
    let accelerated = calculate(
        &mut host,
        &PluginSettings {
            dry_air_auto: false,
            dry_air_gauge_bar: 3.0,
            dry_accelerator: true,
            dry_accelerator_method: AcceleratorMethod::FixedTime,
            dry_accelerator_time_s: 0.5,
            ..dry_settings()
        },
    );
    let accelerated = accelerated.results.unwrap().delivery.unwrap();
    assert!(accelerated.tripped_by_accelerator);
    assert!((accelerated.trip_s.unwrap() - 0.5).abs() < 1e-6);

    // Air below the trip pressure cannot hold the valve: the run reports why.
    let low = calculate(
        &mut host,
        &PluginSettings {
            dry_air_auto: false,
            dry_air_gauge_bar: 0.5,
            ..dry_settings()
        },
    );
    let record = low.results.as_ref().unwrap().delivery.clone().unwrap();
    assert!(record.error.is_some());
    let summary = spri_ocs::features::dry::summary(&low);
    assert!(summary.delivery.is_none());
    assert!(
        summary
            .warnings
            .iter()
            .any(|warning| warning.contains("trip pressure")),
        "{:?}",
        summary.warnings
    );
}

#[test]
fn wet_systems_store_no_delivery_record() {
    let mut host = drawn_dry_system();
    let project = calculate(
        &mut host,
        &PluginSettings {
            standard: Standard::Nfpa,
            system: SystemType::Wet,
            ..PluginSettings::default()
        },
    );
    assert!(project.results.unwrap().delivery.is_none());
    assert!(
        host.info.iter().any(|line| line.contains("only for dry")),
        "{:?}",
        host.info
    );
}

#[test]
fn the_calculation_alone_stores_no_delivery_time_and_says_how_to_get_one() {
    let mut host = drawn_dry_system();
    // Before any calculation the command only explains.
    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_DELIVERY_APPLY auto"));
    assert!(host
        .info
        .iter()
        .any(|line| line.contains("calculate the drawing first")));

    let project = calculate_only(&mut host, &dry_settings());
    assert!(project.results.as_ref().unwrap().delivery.is_none());
    let summary = spri_ocs::features::dry::summary(&project);
    assert!(summary.delivery.is_none());
    assert!(
        summary
            .delivery_warnings
            .iter()
            .any(|warning| warning.contains("SPRI_DELIVERY")),
        "{:?}",
        summary.delivery_warnings
    );

    // A delivery run, then a new calculation: the old delivery time goes with
    // the old results.
    let delivered = deliver(&mut host, "auto");
    assert!(delivered.results.unwrap().delivery.is_some());
    let recalculated = calculate_only(&mut host, &dry_settings());
    assert!(recalculated.results.unwrap().delivery.is_none());
}

#[test]
fn picked_sprinklers_are_the_open_heads_and_the_last_first_water_is_the_time() {
    let mut host = drawn_dry_system();
    let project = calculate_only(&mut host, &dry_settings());
    let near = head_at(&project, [5.0, 3.0]);
    let far = head_at(&project, [9.0, 6.0]);

    // The window's "Choose open sprinklers" starts a pick loop that names the table count.
    host.info.clear();
    assert!(dispatch(&mut host, "SPRI_DELIVERY_HEADS"));
    let prompt = host.interactive.as_ref().expect("pick loop").prompt();
    assert!(prompt.contains("0 picked"), "{prompt}");
    assert!(prompt.contains(": 2"), "{prompt}");

    // Picking toggles; Enter (no argument) uses the picked heads.
    let toggle = |host: &mut HeadlessHost, ids: &str| {
        assert!(dispatch(host, &format!("SPRI_DELIVERY_PICK {ids}")));
    };
    toggle(&mut host, &format!("{near},{far}"));
    toggle(&mut host, &far.to_string());
    let picked = load(&host);
    assert_eq!(
        picked.legacy[spri_ocs::features::delivery::PICKED_KEY],
        serde_json::json!([near])
    );
    let near_run = deliver(&mut host, "");
    let near_record = near_run.results.as_ref().unwrap().delivery.clone().unwrap();
    assert!(near_record.heads_selected);
    assert_eq!(near_record.heads.len(), 1);
    assert_eq!(near_record.heads[0].emitter, near);

    // One head where NFPA OH asks for two: reported, not refused.
    let summary = spri_ocs::features::dry::summary(&near_run);
    assert!(
        summary
            .delivery_warnings
            .iter()
            .any(|warning| warning.contains("asks for 2")),
        "{:?}",
        summary.delivery_warnings
    );
    assert!(summary
        .notes
        .iter()
        .any(|note| note.contains("selected as the most remote")));

    // The farthest head alone gets water later than the near one.
    let far_run = deliver(&mut host, &far.to_string());
    let far_record = far_run.results.unwrap().delivery.unwrap();
    assert!(
        far_record.delivery_s.unwrap() > near_record.delivery_s.unwrap(),
        "far {:?}, near {:?}",
        far_record.delivery_s,
        near_record.delivery_s
    );

    // Both: the delivery time is first water at the last of them (the far one).
    let both = deliver(&mut host, &format!("{near},{far}"));
    let both = both.results.unwrap().delivery.unwrap();
    let last = both
        .heads
        .iter()
        .filter_map(|head| head.first_water_s)
        .fold(f64::NEG_INFINITY, f64::max);
    assert_eq!(both.delivery_s, Some(last));
    assert_eq!(both.heads[0].emitter, far, "most remote first");
    assert!(host
        .info
        .iter()
        .any(|line| line.starts_with("Water delivery time")));
}

#[test]
fn the_delivery_button_calculates_first_and_shows_the_result_in_a_window() {
    use ocs_plugin_api::dialog::{DialogActionResponse, DialogEvent, DialogResponse};
    use ocs_plugin_api::host::CommandStep;
    let mut host = drawn_dry_system();
    // Settings of a dry system, results then made out of date: the button must not use them.
    let project = calculate_only(&mut host, &dry_settings());
    assert!(project.results.as_ref().unwrap().delivery.is_none());
    let mut stale = load(&host);
    stale
        .legacy
        .insert("calc.results_stale".to_string(), serde_json::json!(true));
    spri_ocs::persist::save_project(&mut host, &stale).expect("save");

    host.info.clear();
    host.errors.clear();
    host.interactive = None;
    assert!(dispatch(&mut host, "SPRI_DELIVERY"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let project = load(&host);
    assert_ne!(
        project.legacy.get("calc.results_stale"),
        Some(&serde_json::json!(true)),
        "the button calculates the drawing first"
    );
    let record = project.results.as_ref().unwrap().delivery.clone();
    assert!(
        record.is_some(),
        "the delivery time ran after the calculation"
    );

    let mut window = host.interactive.take().expect("result window");
    let dialog = window.modal_dialog().expect("window dialog");
    let text = format!("{dialog:?}");
    assert!(text.contains("Water delivery time"), "{text}");
    assert!(text.contains("UNVERIFIED"), "{text}");
    assert!(text.contains("First water per open sprinkler"), "{text}");

    // "Choose open sprinklers…" closes the window and starts the pick loop.
    let event = DialogEvent {
        control_id: "heads".to_string(),
        action: "click".to_string(),
        value: None,
        current_values: Default::default(),
    };
    assert!(matches!(
        window.on_dialog_action(event),
        DialogActionResponse::Submit
    ));
    match window.on_dialog_response(DialogResponse::Submitted(Default::default())) {
        CommandStep::Dispatch(line) => assert_eq!(
            spri_ocs::command_line::decode(&line).trim(),
            "SPRI_DELIVERY_HEADS"
        ),
        _ => panic!("expected the pick loop"),
    }
}
