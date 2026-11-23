//! End-to-end tests for the sprinkler/pipe dialog features (commits 11a4d27, 0f7dd97,
//! 860d024): drop/rise pipes, arm-over elbows and pipe standard, material C and flexible
//! hoses. Every drawing is synthetic and driven through the plugin's own commands.

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, EntityType};
use spri_ocs::persist::{self, EmitterStamp, EntityStamp};
use support::HeadlessHost;

fn dispatch(host: &mut HeadlessHost, line: &str) {
    assert!(
        spri_ocs::SpriPlugin::new().dispatch(host, line),
        "{line} not handled"
    );
    assert!(host.errors.is_empty(), "{line}: {:?}", host.errors);
}

fn format_point(point: [f64; 3]) -> String {
    format!("{:.6},{:.6},{:.6}", point[0], point[1], point[2])
}

/// One stamped pipe run with an optional material C (the `f=` field carries `ε~c=<C>`).
fn pipe(
    host: &mut HeadlessHost,
    role: &str,
    dn_mm: i32,
    c_factor: Option<f64>,
    points: &[[f64; 3]],
) {
    let slot = c_factor.map(|c| format!("~c={c}")).unwrap_or_default();
    let mut command = format!("SPRI_PIPE_APPLY {role}|{dn_mm}|DIN|f=-;-;0.000000;;0;{slot};;;;;");
    for point in points {
        command.push('|');
        command.push_str(&format_point(*point));
    }
    dispatch(host, &command);
}

/// One sprinkler with the dialog's arm-over values and extra keyed payload fields.
fn sprinkler(host: &mut HeadlessHost, point: [f64; 3], arm_m: f64, arm_dn_mm: i32, extra: &str) {
    let command = format!(
        "SPRI_SPRINKLER_APPLY 80|0.5|0.5|1|pendant|{arm_m}|{arm_dn_mm}|0|0{extra}|{}",
        format_point(point)
    );
    dispatch(host, &command);
}

/// A small connected tree: riser → cross main → one branch with one sprinkler.
///
/// The supply is 0 bar / undefined, so `SPRI_CALC` runs the required-supply mode and prints
/// the pressure the source must deliver.
fn tree(c_factor: Option<f64>, arm_m: f64, arm_dn_mm: i32, extra: &str) -> HeadlessHost {
    let mut host = HeadlessHost::new();
    spri_ocs::setup::bootstrap(&mut host).expect("setup");
    pipe(
        &mut host,
        "F",
        100,
        c_factor,
        &[[0.0, 0.0, 0.0], [0.0, 0.0, 3.0]],
    );
    pipe(
        &mut host,
        "H",
        80,
        c_factor,
        &[[0.0, 0.0, 3.0], [6.0, 0.0, 3.0]],
    );
    pipe(
        &mut host,
        "R",
        50,
        c_factor,
        &[[6.0, 0.0, 3.0], [6.0, 6.0, 3.0]],
    );
    sprinkler(&mut host, [6.0, 6.0, 3.0], arm_m, arm_dn_mm, extra);
    dispatch(&mut host, "SPRI_SUPPLY_APPLY 0|0.000000,0.000000,0.000000");

    let mut project = persist::load_project(&host)
        .expect("read project")
        .unwrap_or_default();
    project.header.standard = "VdS CEA 4001".to_string();
    project.header.hazard_class = "OH2".to_string();
    persist::save_project(&mut host, &project).expect("save project");
    host
}

fn calculate(host: &mut HeadlessHost) {
    dispatch(host, "SPRI_CALC");
}

/// The required source pressure `SPRI_CALC` reports in required-supply mode, in bar.
fn required_bar(host: &HeadlessHost) -> f64 {
    let line = host
        .info
        .iter()
        .find(|line| {
            line.contains("required at the source")
                || line.contains("erforderlich an der Einspeisung")
        })
        .unwrap_or_else(|| panic!("no required-supply line in {:?}", host.info));
    let tail = line
        .split_once("source:")
        .or_else(|| line.split_once("Einspeisung:"))
        .map(|(_, tail)| tail)
        .unwrap_or(line);
    tail.split_whitespace()
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or_else(|| panic!("no pressure in {line:?}"))
}

#[test]
fn drop_and_rise_are_drawn_as_f_pipes_and_the_sprinkler_is_not_free_standing() {
    for (drop_m, expected_z) in [(-0.5, 2.5), (0.5, 3.5)] {
        let mut host = tree(None, 0.0, 25, &format!("|dz={drop_m}|ddn=25"));
        calculate(&mut host);
        assert!(host.errors.is_empty(), "errors: {:?}", host.errors);

        let project = persist::load_project(&host)
            .expect("read project")
            .expect("project record");
        let falls: Vec<_> = project
            .network
            .pipes
            .values()
            .filter(|pipe| pipe.role == spri_model::PipeRole::FallSteigrohr)
            .collect();
        let drop_pipe = falls
            .iter()
            .copied()
            .find(|pipe| {
                let from = project.network.nodes.get(&pipe.from).expect("start node");
                let to = project.network.nodes.get(&pipe.to).expect("end node");
                (to.elevation.m() - from.elevation.m()).abs() - 0.5 < 1e-9
            })
            .unwrap_or_else(|| panic!("drop {drop_m}: no 0.5 m F pipe in {falls:?}"));
        assert_eq!(drop_pipe.nominal_dn, 25);
        let from = project
            .network
            .nodes
            .get(&drop_pipe.from)
            .expect("F pipe start node");
        let to = project
            .network
            .nodes
            .get(&drop_pipe.to)
            .expect("F pipe end node");
        let dz = (to.elevation.m() - from.elevation.m()).abs();
        assert!((dz - 0.5).abs() < 1e-9, "drop {drop_m}: F pipe length {dz}");

        // The single sprinkler sits on the F pipe's far node: it solved, so it is connected.
        let emitter = project
            .network
            .emitters
            .values()
            .next()
            .expect("one emitter");
        let node = project
            .network
            .nodes
            .get(&emitter.node)
            .expect("emitter node");
        assert!(
            (node.elevation.m() - expected_z).abs() < 1e-9,
            "drop {drop_m}: head z {} != {expected_z}",
            node.elevation.m()
        );
        let results = project.results.as_ref().expect("results");
        let result = results.emitter.get(&emitter.id).expect("emitter result");
        assert!(result.connected, "drop {drop_m}: free-standing sprinkler");
        assert!(result.flow.l_min() > 0.0, "drop {drop_m}: no flow");
    }
}

#[test]
fn arm_over_elbows_raise_and_thin_wall_series_lower_the_required_pressure() {
    let mut plain = tree(None, 1.0, 32, "");
    calculate(&mut plain);
    let without_elbows = required_bar(&plain);

    let mut elbows = tree(None, 1.0, 32, "|ae=2");
    calculate(&mut elbows);
    let with_elbows = required_bar(&elbows);
    assert!(
        with_elbows > without_elbows + 1e-6,
        "2 arm-over elbows must add loss: {without_elbows} -> {with_elbows} bar"
    );

    let mut threaded = tree(None, 10.0, 32, "|as=en10255");
    calculate(&mut threaded);
    let threaded_bar = required_bar(&threaded);
    let mut thin = tree(None, 10.0, 32, "|as=en10217");
    calculate(&mut thin);
    let thin_bar = required_bar(&thin);
    assert!(
        thin_bar < threaded_bar - 1e-6,
        "the larger EN 10217 bore must lose less: {threaded_bar} -> {thin_bar} bar"
    );
}

#[test]
fn a_higher_material_c_lowers_the_required_pressure() {
    let mut low_c = tree(Some(120.0), 0.0, 25, "");
    calculate(&mut low_c);
    let low = required_bar(&low_c);
    let mut high_c = tree(Some(150.0), 0.0, 25, "");
    calculate(&mut high_c);
    let high = required_bar(&high_c);
    assert!(
        high < low - 1e-6,
        "C 150 must lose less than C 120: {low} -> {high} bar"
    );
}

#[test]
fn flex_hose_uses_the_catalogue_equivalent_length_and_raises_the_pressure() {
    let (model, length, expected_m) = spri_catalog::flex_hoses::flex_hoses()
        .iter()
        .find_map(|model| {
            model.lengths.iter().find_map(|length| {
                length
                    .equivalent_length_m
                    .get("vds")
                    .map(|&equivalent| (model, length, equivalent))
            })
        })
        .expect("a VdS flexible hose");

    let mut plain = tree(None, 0.0, 25, "");
    calculate(&mut plain);
    let without_hose = required_bar(&plain);

    let extra = format!("|fx={}|fl={}", model.id, length.length_mm);
    let mut with_hose = tree(None, 0.0, 25, &extra);
    calculate(&mut with_hose);
    let with_hose_bar = required_bar(&with_hose);
    assert!(
        with_hose_bar > without_hose + 1e-6,
        "a flex hose must add loss: {without_hose} -> {with_hose_bar} bar"
    );

    let project = persist::load_project(&with_hose)
        .expect("read project")
        .expect("project record");
    let emitter = project
        .network
        .emitters
        .values()
        .next()
        .expect("one emitter");
    let connection = emitter.connection.as_ref().expect("flex connection");
    assert_eq!(connection.nominal_dn, 25);
    assert!(
        (connection.equivalent_length_m - expected_m).abs() < 1e-9,
        "flex length {} != catalogue {expected_m}",
        connection.equivalent_length_m
    );
}

#[test]
fn placing_a_flex_hose_on_the_head_pipes_its_length_into_the_stamp() {
    let (model, length, expected_m) = spri_catalog::flex_hoses::flex_hoses()
        .iter()
        .find_map(|model| {
            model.lengths.iter().find_map(|length| {
                length
                    .equivalent_length_m
                    .get("vds")
                    .map(|&equivalent| (model, length, equivalent))
            })
        })
        .expect("a VdS flexible hose");
    let extra = format!("|fx={}|fl={}", model.id, length.length_mm);
    let mut host = tree(None, 0.0, 25, &extra);

    let handle = host
        .doc
        .entities()
        .find_map(|entity| match entity {
            EntityType::Insert(_) => match persist::read_stamp(&host, entity.common().handle) {
                Ok(Some(EntityStamp::Emitter(_))) => Some(entity.common().handle),
                _ => None,
            },
            _ => None,
        })
        .expect("sprinkler insert");
    let EmitterStamp {
        extra: stamp_extra, ..
    } = match persist::read_stamp(&host, handle).expect("read stamp") {
        Some(EntityStamp::Emitter(stamp)) => stamp,
        other => panic!("expected emitter stamp, got {other:?}"),
    };
    assert_eq!(
        stamp_extra.get("flex").map(String::as_str),
        Some(model.id.as_str())
    );
    assert_eq!(
        stamp_extra
            .get("flexlen")
            .and_then(|value| value.parse::<u32>().ok()),
        Some(length.length_mm)
    );

    calculate(&mut host);
    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let emitter = project
        .network
        .emitters
        .values()
        .next()
        .expect("one emitter");
    let connection = emitter.connection.as_ref().expect("connection");
    assert!((connection.equivalent_length_m - expected_m).abs() < 1e-9);
}
