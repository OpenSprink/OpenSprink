//! Valve and supply values that live in more than one
//! place.
//!
//! Run: `cargo test -p spri-ocs --test consistency_valve_supply`

#![forbid(unsafe_code)]

#[path = "../examples/support/mod.rs"]
mod support;

use ocs_plugin_api::host::{BuiltinPlugin, HostApi};
use spri_ocs::persist::{self, EntityStamp, SupplyKindToken, SupplyStamp};

// Record row names (class parameters spelled out; `persist::record` is
// crate-private and not every constant is re-exported).
const SUPPLY_STATIC_PRESSURE: &str = "Static pressure ps (bar)";
const VALVE_EQUIVALENT_LENGTH: &str = "Equivalent length (m)";
const VALVE_USE_TABLE: &str = "Equivalent length from table";

fn run(host: &mut support::HeadlessHost, command: &str) -> bool {
    spri_ocs::SpriPlugin::new().dispatch(host, command)
}

fn calc(host: &mut support::HeadlessHost) {
    assert!(run(host, "SPRI_CALC"), "SPRI_CALC handled");
    let errors = host.take_errors();
    assert!(errors.is_empty(), "SPRI_CALC must not error: {errors:?}");
}

fn supply_stamp(host: &mut support::HeadlessHost) -> (ocs_plugin_api::host::Handle, SupplyStamp) {
    persist::find_stamped_entities(host)
        .expect("find stamps")
        .into_iter()
        .find_map(|item| match item.stamp {
            EntityStamp::Supply(stamp) => Some((item.handle, stamp)),
            _ => None,
        })
        .expect("supply stamp")
}

// ---------------------------------------------------------------------------
// A cleared main-test row is restored from the stamp
// ---------------------------------------------------------------------------

/// `decode_supply` fills a missing main-test row from hard defaults
/// (`persist/record.rs`: `required_real(SUPPLY_STATIC_PRESSURE, Some(4.0))`,
/// `Some(2.0)`, `Some(1000.0)`). The Properties path cannot reach that default:
/// `sync_records` back-fills every row the stamp can produce before
/// `apply_supply_record` runs, so a cleared row comes back from the stamp.
/// This test pins that safety net; the hard defaults stay a latent hazard for a
/// record whose stamp also lacks the key (reported under "suspected").
#[test]
fn cleared_supply_row_is_restored_from_the_stamp() {
    let mut host = support::build_tree().expect("tree demo");
    let (handle, mut stamp) = supply_stamp(&mut host);
    stamp.kind = Some(SupplyKindToken::Curve);
    for (key, value) in [
        ("smode", "main"),
        ("ps", "6.000000"),
        ("pr", "2.000000"),
        ("qr", "1000.000000"),
        ("dz", "0.000000"),
    ] {
        stamp.extra.insert(key.to_string(), value.to_string());
    }
    persist::write_stamp(&mut host, handle, &EntityStamp::Supply(stamp)).expect("write supply");
    calc(&mut host);
    let id = persist::load_project(&host)
        .expect("read project")
        .expect("project record")
        .network
        .supplies
        .keys()
        .next()
        .copied()
        .expect("model supply");

    // The user clears the static-pressure row in Properties.
    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("supply record");
    record.remove(SUPPLY_STATIC_PRESSURE);
    persist::write_element_record(&mut host, &record).expect("write record");
    assert!(run(&mut host, "SPRI_CHECK"));

    let after = supply_stamp(&mut host).1;
    assert_eq!(
        after.extra.get("ps").map(String::as_str),
        Some("6.000000"),
        "the cleared row cannot silently become 4 bar"
    );
    let record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("supply record");
    assert_eq!(
        record.real(SUPPLY_STATIC_PRESSURE).expect("row"),
        Some(6.0),
        "the row is restored from the stamp"
    );
}

// ---------------------------------------------------------------------------
// Valve length/table/kind round-trip
// ---------------------------------------------------------------------------

/// The valve rows that have a stamp branch (`aequi`, `aequi_auto`, `label`)
/// stay in step with the Properties panel.
#[test]
fn properties_valve_length_and_table_choice_reach_the_stamp() {
    let mut host = support::build_tree().expect("tree demo");
    assert!(run(
        &mut host,
        "SPRI_VALVE_APPLY gate|0|1||2.500000,0.000000,4.000000"
    ));
    assert!(host.take_errors().is_empty(), "place the valve");
    calc(&mut host);

    let item = persist::find_stamped_entities(&mut host)
        .expect("find stamps")
        .into_iter()
        .find(|item| matches!(item.stamp, EntityStamp::Valve(_)))
        .expect("a valve stamp");
    let id = item.stamp.id().expect("valve id");

    let mut record = persist::read_element_record(&host, id)
        .expect("read record")
        .expect("valve record");
    record.set_real(VALVE_EQUIVALENT_LENGTH, 1.5);
    record.set_text(VALVE_USE_TABLE, "no");
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);

    let stamp = persist::find_stamped_entities(&mut host)
        .expect("find stamps")
        .into_iter()
        .find_map(|item| match item.stamp {
            EntityStamp::Valve(stamp) if stamp.id.as_uuid() == id => Some(stamp),
            _ => None,
        })
        .expect("valve stamp");
    assert_eq!(
        stamp.extra.get("aequi").map(String::as_str),
        Some("1.500000")
    );
    assert_eq!(stamp.extra.get("aequi_auto").map(String::as_str), Some("0"));

    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let valve = project
        .network
        .valves
        .get(&spri_model::ValveId::from_uuid(id))
        .expect("model valve");
    assert!(!valve.use_table);
    assert!((valve.equivalent_length_m.expect("length").m() - 1.5).abs() < 1e-9);
}

// ---------------------------------------------------------------------------
// The valve's manual length is displayed while "from table" prices
// ---------------------------------------------------------------------------

/// `valve_record_from_stamp` shows the stored `aequi` in the Properties row and
/// the valve dialog always offers the editable number, but `valve_loss`
/// (`spri-calc/src/pricing.rs`) prices the **table** column whenever
/// `aequi_auto` is set and never reads the manual value. A user who types 3 m
/// next to a ticked "from table" field believes 3 m is used; the calculation
/// uses the catalog value (DN 100 gate = 0.81 m in table 01).
///
/// This test proves the manual value is inert in that state (removing it does
/// not change a single result) and that it counts as soon as the toggle is
/// cleared.
#[test]
fn valve_manual_length_is_inert_while_from_table_is_set() {
    let mut host = support::build_tree().expect("tree demo");
    assert!(run(
        &mut host,
        "SPRI_VALVE_APPLY gate|3.0|1||2.500000,0.000000,4.000000"
    ));
    assert!(host.take_errors().is_empty(), "place the valve");
    calc(&mut host);

    let id = persist::find_stamped_entities(&mut host)
        .expect("find stamps")
        .into_iter()
        .find_map(|item| match item.stamp {
            EntityStamp::Valve(stamp) => Some(stamp.id),
            _ => None,
        })
        .expect("valve stamp");
    let record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("valve record");
    assert_eq!(
        record.real(VALVE_EQUIVALENT_LENGTH).expect("row"),
        Some(3.0),
        "the Properties row shows the 3 m the user typed"
    );
    assert_eq!(
        record
            .text(VALVE_USE_TABLE)
            .expect("row")
            .map(str::to_string),
        Some("yes".to_string()),
        "… while 'from table' is set"
    );
    let priced_three = persist::load_project(&host)
        .expect("read project")
        .expect("project record")
        .results
        .expect("results");

    // Clearing the manual length (the row is 0) changes nothing: it is not
    // priced.
    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("valve record");
    record.set_real(VALVE_EQUIVALENT_LENGTH, 0.0);
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);
    let priced_zero = persist::load_project(&host)
        .expect("read project")
        .expect("project record")
        .results
        .expect("results");
    assert_eq!(
        priced_zero, priced_three,
        "with 'from table' set the manual length has no effect on any result"
    );

    // With the toggle cleared the same 3 m is priced.
    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("valve record");
    record.set_real(VALVE_EQUIVALENT_LENGTH, 3.0);
    record.set_text(VALVE_USE_TABLE, "no");
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);
    let priced_manual = persist::load_project(&host)
        .expect("read project")
        .expect("project record")
        .results
        .expect("results");
    assert_ne!(
        priced_manual, priced_zero,
        "control: with 'from table' off the 3 m changes the calculation"
    );
}

// ---------------------------------------------------------------------------
// A "main test" record without its values invents 4/2/1000 bar
// ---------------------------------------------------------------------------

/// `decode_supply` fills a missing main-test row with `Some(4.0)`, `Some(2.0)`
/// and `Some(1000.0)` (`persist/record.rs`). No path in the plugin's own UI
/// reaches that branch: the supply dialog always writes all four values,
/// `sync_records` back-fills every row the stamp can produce (pinned by
/// `cleared_supply_row_is_restored_from_the_stamp`), and neither importer
/// writes `smode`/`ps`/`pr`/`qr`. A **foreign** record (hand-edited, or written
/// by another tool/version) that names kind `main` without the rows is turned
/// into a 4 bar / 2 bar / 1000 l/min water-main test even though the stamp and
/// the model hold a 5 bar fixed pressure — a silent wrong supply.
#[test]
fn a_main_test_record_without_values_must_not_invent_4_bar() {
    let mut host = support::build_tree().expect("tree demo");
    calc(&mut host);
    let (_, stamp) = supply_stamp(&mut host);
    assert_eq!(stamp.kind, Some(SupplyKindToken::Fixed));
    let id = stamp.id;

    // A record that says "main" but carries no test values (a foreign record).
    let mut record = persist::read_element_record(&host, id.as_uuid())
        .expect("read record")
        .expect("supply record");
    record.set_text("Kind", "main");
    for row in [
        SUPPLY_STATIC_PRESSURE,
        "Residual pressure pr (bar)",
        "Test flow Qr (l/min)",
        "Test elevation dz (m)",
    ] {
        record.remove(row);
    }
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);

    let stamp = supply_stamp(&mut host).1;
    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let kind = &project.network.supplies[&id].kind;
    assert!(
        !matches!(kind, spri_model::SupplyKind::Curve(_)),
        "the 5 bar fixed supply survived instead of becoming a main-test curve: {kind:?}"
    );
    assert_eq!(
        stamp.extra.get("ps").map(String::as_str),
        None,
        "no invented static pressure on the stamp"
    );
}

// ---------------------------------------------------------------------------
// Pump insert curve and pump-supply curve
// ---------------------------------------------------------------------------

/// A pump is stored twice in two different objects: the pump insert carries
/// its own curve (`cq`/`cp` + `speed`, scaled by the affinity laws) and a
/// "Pumpe" water supply carries a curve of its own. The calculation uses
/// **both, in series** (`spri-calc/src/engine/graph.rs` supply curve link plus
/// the pump link; `calc/export.rs` `train_pressure_bar` sums them), each dialog
/// shows only its own object. This test proves both are priced and that the
/// supply record and the pump stamp keep different curves — the risk is a
/// drawing that represents one physical pump twice, which nothing flags.
#[test]
fn pump_insert_and_pump_supply_curve_are_both_priced() {
    let mut host = support::build_tree().expect("tree demo");
    // Turn the feed into a pump supply with its own curve (the supply dialog's
    // "Pumpe" kind writes exactly these keys).
    let (handle, mut stamp) = supply_stamp(&mut host);
    stamp.kind = Some(SupplyKindToken::Curve);
    for (key, value) in [
        ("smode", "pump"),
        ("cq", "0.000000,1000.000000,2000.000000"),
        ("cp", "6.000000,4.000000,2.000000"),
        ("suction", "0.000000"),
    ] {
        stamp.extra.insert(key.to_string(), value.to_string());
    }
    let supply_id = stamp.id;
    persist::write_stamp(&mut host, handle, &EntityStamp::Supply(stamp)).expect("write supply");

    // Place a pump insert on the DN 100 main, with a different curve.
    assert!(run(
        &mut host,
        "SPRI_PUMP_APPLY ||1.0|0:8,1000:6,2000:3|17.500000,0.000000,4.000000"
    ));
    assert!(host.take_errors().is_empty(), "place the pump");
    calc(&mut host);

    let project = persist::load_project(&host)
        .expect("read project")
        .expect("project record");
    let supply = &project.network.supplies[&supply_id];
    let spri_model::SupplyKind::Curve(supply_points) = &supply.kind else {
        panic!("the supply keeps its own curve, got {:?}", supply.kind);
    };
    assert_eq!(supply_points.len(), 3, "the supply curve is in the model");
    assert_eq!(
        project.network.pumps.len(),
        1,
        "the pump insert is in the model"
    );
    let pump = project.network.pumps.values().next().expect("pump");
    assert_eq!(pump.curve.len(), 3, "the pump's own curve is in the model");
    assert!(
        (pump.curve[0].head_m.m() - 8.0 / 0.0981).abs() < 0.5,
        "the pump curve is the insert's, not the supply's"
    );
    let with_pump = project.results.clone().expect("results");
    // The pump dialog reads the insert's stamp (a pump has no Properties
    // record): its curve must be the insert's, not the supply's.
    let pump_handle = persist::find_stamped_entities(&mut host)
        .expect("find stamps")
        .into_iter()
        .find_map(|item| match item.stamp {
            EntityStamp::Pump(stamp) => Some((item.handle, stamp)),
            _ => None,
        })
        .expect("pump entity");
    assert_eq!(
        pump_handle.1.extra.get("cq").map(String::as_str),
        Some("0.000000,1000.000000,2000.000000"),
        "the pump stamp keeps its own flow list"
    );

    // Each carrier keeps its own curve: the supply record shows the supply's.
    let record = persist::read_element_record(&host, supply_id.as_uuid())
        .expect("read record")
        .expect("supply record");
    assert!(
        record
            .text("Pump curve (Q l/min:p bar)")
            .expect("row")
            .is_some_and(|text| text.contains("1000.000000:4.000000")),
        "the supply row shows the supply curve"
    );

    // The pump insert is priced on top of the supply curve: erasing it makes
    // the same network weaker.
    assert!(host.remove_entity(pump_handle.0));
    calc(&mut host);
    let without_pump = persist::load_project(&host)
        .expect("read project")
        .expect("project record")
        .results
        .expect("results");
    assert_ne!(
        with_pump, without_pump,
        "control: the pump insert is priced on top of the supply curve"
    );
    assert!(
        with_pump.summary.total_supply.l_min() > without_pump.summary.total_supply.l_min(),
        "the pump raises the discharge"
    );

    // And the supply curve is priced too: lowering it changes the run.
    let mut record = persist::read_element_record(&host, supply_id.as_uuid())
        .expect("read record")
        .expect("supply record");
    record.set_text(
        "Pump curve (Q l/min:p bar)",
        "0.000000:3.000000,1000.000000:2.000000,2000.000000:1.000000",
    );
    persist::write_element_record(&mut host, &record).expect("write record");
    calc(&mut host);
    let lowered_supply = persist::load_project(&host)
        .expect("read project")
        .expect("project record")
        .results
        .expect("results");
    assert_ne!(
        lowered_supply, without_pump,
        "the supply curve is priced (a lower curve changes the run)"
    );
}
