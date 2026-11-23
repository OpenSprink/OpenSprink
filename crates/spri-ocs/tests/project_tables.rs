//! The project carries its own table data.
//!
//! These tests pin the self-contained rule: the solver reads the project
//! snapshot, a library edit/delete cannot change a saved project, and the
//! explicit update is a separate action.

#![forbid(unsafe_code)]

use spri_calc::CalcOptions;
use spri_catalog::aequival::{AequivalFile, EquivalentLengthTable, TableRow};
use spri_catalog::project_tables::{
    check_equivalent, from_equivalent_table, native_default_tables, TableStatus,
};
use spri_model::{
    Emitter, EmitterId, EmitterKind, Length, Node, NodeId, Pipe, PipeId, PipeRole, Pressure,
    Project, Supply, SupplyId, SupplyKind, TableSource,
};

fn custom_table(tee_m: f64) -> EquivalentLengthTable {
    EquivalentLengthTable::from_parts(
        1,
        "test table".to_string(),
        None,
        0,
        vec![TableRow {
            dn: 50,
            inner_diameter_mm: 53.0,
            tee_m,
            elbow_welded_m: 0.69,
            elbow_m: 1.46,
            gate_m: 0.38,
            check_m: 2.42,
            wet_alarm_m: 8.5,
            dry_alarm_m: 0.0,
            deluge_m: 3.1,
        }],
    )
}

fn project_with_table(table: &EquivalentLengthTable) -> (Project, PipeId) {
    let mut project = Project::new();
    project.tables.set_equivalent_table(from_equivalent_table(
        table,
        TableSource::Manual {
            note: "test".to_string(),
        },
        "test",
        "test",
    ));
    let feed = NodeId::new();
    let leaf = NodeId::new();
    project.network.insert_node(Node::new(feed, "E0"));
    project.network.insert_node(Node::new(leaf, "N1"));
    let mut supply = Supply::new(SupplyId::new(), "E0", feed);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(5.0));
    project.network.insert_supply(supply);
    let mut pipe = Pipe::new(PipeId::new(), "R1", feed, leaf, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.length = Length::from_m(10.0);
    pipe.fittings = vec![spri_model::FittingCount::new(
        spri_model::FittingKind::TStueck,
        1,
    )];
    pipe.automatic_fittings = false;
    let id = pipe.id;
    project.network.insert_pipe(pipe);
    let mut emitter = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, leaf);
    emitter.k_factor = spri_model::KFactor::from_l_min_bar(80.0, 0.5);
    emitter.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(emitter);
    (project, id)
}

#[test]
fn project_table_round_trips_and_is_serialized() {
    let (project, _) = project_with_table(&custom_table(2.91));
    let json = project.to_json().expect("serialize");
    assert!(json.contains("equivalent_length"));
    let mut back = Project::from_json(&json).expect("parse");
    back.sync_derived_inner_diameters();
    let mut expected = project.clone();
    expected.sync_derived_inner_diameters();
    assert_eq!(expected, back);
}

#[test]
fn library_edit_cannot_change_a_saved_project() {
    let table = custom_table(2.91);
    let (project, _) = project_with_table(&table);
    let before = spri_calc::solve_project(&project, &CalcOptions::default()).expect("solve A");

    // A library with the same ID but a different tee value.
    let edited = custom_table(9.99);
    let file = AequivalFile {
        version: "edited".to_string(),
        active_index: 0,
        groups: Vec::new(),
        tables: vec![edited],
    };
    let mut reloaded = project.clone();
    spri_catalog::project_tables::migrate_native_tables(&mut reloaded, Some(&file));
    // Existing project copy wins: migration does not overwrite it.
    assert!(
        (reloaded.tables.equivalent_length.as_ref().unwrap().rows[0].tee_m - 2.91).abs() < 1e-12
    );
    let after = spri_calc::solve_project(&reloaded, &CalcOptions::default()).expect("solve B");
    assert_eq!(
        before.pipe[&project.network.pipes.keys().next().copied().unwrap()].flow,
        after.pipe[&reloaded.network.pipes.keys().next().copied().unwrap()].flow
    );
}

#[test]
fn library_delete_cannot_change_a_saved_project() {
    let (project, _) = project_with_table(&custom_table(2.91));
    let before = spri_calc::solve_project(&project, &CalcOptions::default()).expect("solve A");
    let mut reloaded = project.clone();
    spri_catalog::project_tables::migrate_native_tables(&mut reloaded, None);
    let after = spri_calc::solve_project(&reloaded, &CalcOptions::default()).expect("solve B");
    assert_eq!(
        before.summary.total_demand.l_min(),
        after.summary.total_demand.l_min()
    );
}

#[test]
fn missing_project_table_fails_closed() {
    let mut project = Project::new();
    let feed = NodeId::new();
    let leaf = NodeId::new();
    project.network.insert_node(Node::new(feed, "E0"));
    project.network.insert_node(Node::new(leaf, "N1"));
    let mut supply = Supply::new(SupplyId::new(), "E0", feed);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(5.0));
    project.network.insert_supply(supply);
    let mut pipe = Pipe::new(PipeId::new(), "R1", feed, leaf, PipeRole::Strangrohr);
    pipe.nominal_dn = 50;
    pipe.length = Length::from_m(10.0);
    pipe.automatic_fittings = false;
    project.network.insert_pipe(pipe);
    let error = spri_calc::solve_project(&project, &CalcOptions::default())
        .expect_err("no table must fail closed");
    assert!(
        error.to_string().contains("no catalog row")
            || error.to_string().contains("nicht vorhanden")
    );
}

#[test]
fn one_selected_series_still_gets_the_native_default_table() {
    //  A project with one series pipe and one pipe without a
    // series used to capture only the variant, so the no-series pipe had no
    // inner diameter and `SPRI_CALC` failed the whole drawing.
    let mut project = Project::new();
    let feed = NodeId::new();
    let mid = NodeId::new();
    let leaf = NodeId::new();
    project.network.insert_node(Node::new(feed, "E0"));
    project.network.insert_node(Node::new(mid, "N1"));
    project.network.insert_node(Node::new(leaf, "N2"));
    let mut supply = Supply::new(SupplyId::new(), "E0", feed);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(5.0));
    project.network.insert_supply(supply);

    let mut with_series = Pipe::new(PipeId::new(), "R1", feed, mid, PipeRole::Strangrohr);
    with_series.nominal_dn = 50;
    with_series.length = Length::from_m(5.0);
    with_series.material = Some("en10255".to_string());
    with_series.automatic_fittings = false;
    project.network.insert_pipe(with_series);

    let mut without_series = Pipe::new(PipeId::new(), "R2", mid, leaf, PipeRole::Strangrohr);
    without_series.nominal_dn = 50;
    without_series.length = Length::from_m(5.0);
    without_series.automatic_fittings = false;
    project.network.insert_pipe(without_series);

    let mut emitter = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, leaf);
    emitter.k_factor = spri_model::KFactor::from_l_min_bar(80.0, 0.5);
    emitter.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(emitter);

    spri_ocs::persist::ensure_project_tables(&mut project);

    assert!(
        project.tables.equivalent_length.is_some(),
        "the built-in default must be captured next to the selected series"
    );
    assert!(
        project
            .tables
            .pipe_variants
            .iter()
            .any(|variant| variant.series == "en10255"),
        "the selected series keeps its own snapshot"
    );
    assert!(
        project.tables.inner_diameter(50).is_some(),
        "a pipe without a series resolves through the native default"
    );
    let results = spri_calc::solve_project(&project, &CalcOptions::default())
        .expect("both pipes resolve an inner diameter and the solve succeeds");
    assert!(results.summary.total_demand.l_min() > 0.0);
}

#[test]
fn migration_fills_a_native_default_once() {
    let mut project = Project::new();
    project.header.hazard_class = String::new();
    let json = project.to_json().expect("serialize");
    let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
    value["schema_version"] = serde_json::json!(1);
    value.as_object_mut().unwrap().remove("tables");
    let migrated = spri_ocs::persist::migrate_project(1, &serde_json::to_string(&value).unwrap())
        .expect("migrate v1");
    assert!(migrated.tables.equivalent_length.is_some());
    assert!(migrated.tables.migrated.is_some());
    assert_eq!(migrated.schema_version, spri_model::SCHEMA_VERSION);
}

#[test]
fn update_from_library_is_explicit_and_keeps_the_source_id() {
    let mut project = Project::new();
    project.tables = native_default_tables();
    let TableSource::BuiltIn { .. } = project
        .tables
        .equivalent_length
        .as_ref()
        .unwrap()
        .provenance
        .source
    else {
        panic!("native default must be BuiltIn");
    };
    // Give it an AEQUIVAL source for the update path.
    project
        .tables
        .equivalent_length
        .as_mut()
        .unwrap()
        .provenance
        .source = TableSource::Aequival {
        file: "AEQUIVAL.dat".to_string(),
        table_id: 1,
    };
    let mut library_table = custom_table(2.91);
    library_table.id = 1;
    let library = AequivalFile {
        version: "test".to_string(),
        active_index: 0,
        groups: Vec::new(),
        tables: vec![library_table],
    };
    let before = check_equivalent(&project, &library);
    assert!(
        matches!(before, TableStatus::Different(_)),
        "preview must show changes"
    );
    let changed =
        spri_catalog::project_tables::update_equivalent_from_library(&mut project, &library)
            .expect("update");
    assert!(changed > 0);
    let after = check_equivalent(&project, &library);
    assert_eq!(after, TableStatus::Same);
    assert!(matches!(
        project
            .tables
            .equivalent_length
            .as_ref()
            .unwrap()
            .provenance
            .source,
        TableSource::Aequival { table_id: 1, .. }
    ));
}
