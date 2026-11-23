//! Tests for the exchange-file exporter: synthetic projects are exported and
//! read back.

use std::path::PathBuf;

use spri_model::Project;

use crate::dat::{PipeKind, SprinkDat};
use crate::export::dat::{export_project, project_to_sprink_dat, ExportOptions, ExportSupplyMode};
use crate::import::dat::{sprink_dat_to_project, SprinkDatSet};

#[test]
fn export_project_writes_the_folder() {
    // A minimal synthetic project (water, one pipe, one sprinkler) — never a
    // real project file.
    use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind};
    use spri_model::tables::{
        EquivalentRow, EquivalentTableSnapshot, TableProvenance, TableSource,
    };
    use spri_model::units::{KFactor, Length, Pressure};
    use spri_model::{EmitterId, NodeId, PipeId, SupplyId};

    let mut project = Project::new();
    project.header.c_value_default = 120.0;
    let row = EquivalentRow {
        dn: 25,
        inner_diameter_mm: 27.2,
        tee_m: 1.0,
        elbow_welded_m: 0.5,
        elbow_screwed_m: 0.7,
        elbow_45_m: None,
        gate_m: 0.2,
        check_m: 1.5,
        wet_alarm_m: 2.0,
        dry_alarm_m: 2.5,
        deluge_m: 3.0,
    };
    let mut table = EquivalentTableSnapshot::new(
        TableProvenance::new(
            TableSource::Aequival {
                file: "AEQUIVAL.dat".to_string(),
                table_id: 1,
            },
            "VdS test table",
            "5.23",
            "test",
        ),
        vec![row],
    );
    table.refresh_hash();
    project.tables.set_equivalent_table(table);

    let a = NodeId::new();
    let b = NodeId::new();
    let mut node_a = Node::new(a, "1");
    node_a.elevation = Length::zero();
    let mut node_b = Node::new(b, "2");
    node_b.elevation = Length::from_m(3.0);
    project.network.insert_node(node_a);
    project.network.insert_node(node_b);
    let mut pipe = Pipe::new(PipeId::new(), "R 1-1", a, b, PipeRole::Strangrohr);
    pipe.nominal_dn = 25;
    pipe.length = Length::from_m(3.0);
    project.network.insert_pipe(pipe);
    let mut emitter = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, b);
    emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    emitter.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(emitter);
    let mut supply = Supply::new(SupplyId::new(), "E0", a);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(1.0));
    project.network.insert_supply(supply);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/exchange-export-test");
    let _ = std::fs::remove_dir_all(&dir);
    let report = export_project(
        &project,
        &dir,
        ExportOptions {
            supply_mode: ExportSupplyMode::RequiredPressure,
        },
    )
    .expect("export");
    assert!(dir.join("Sprink.dat").is_file());
    assert!(dir.join("README.txt").is_file());
    assert!(report.files.iter().any(|path| path.ends_with("Sprink.dat")));
    let text = std::fs::read_to_string(dir.join("README.txt")).expect("README");
    assert!(text.contains("/gga"), "README explains the solver switch");
    assert!(text.contains("WASSER.DAT"), "README names the result file");
    let bytes = std::fs::read(dir.join("Sprink.dat")).expect("Sprink.dat");
    let parsed = SprinkDat::parse(&bytes).expect("parse written Sprink.dat");
    assert_eq!(parsed.line27.method(), 0);
    assert_eq!(parsed.sprinklers().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// One supply → one DN 25 pipe → one sprinkler, with an AEQUIVAL table that
/// has an exchange-file id. Synthetic data only.
fn minimal_project() -> (Project, spri_model::NodeId, spri_model::PipeId) {
    use spri_model::network::{Emitter, EmitterKind, Node, Pipe, PipeRole, Supply, SupplyKind};
    use spri_model::tables::{
        EquivalentRow, EquivalentTableSnapshot, TableProvenance, TableSource,
    };
    use spri_model::units::{KFactor, Length, Pressure};
    use spri_model::{EmitterId, NodeId, PipeId, SupplyId};

    let mut project = Project::new();
    project.header.c_value_default = 120.0;
    let row = EquivalentRow {
        dn: 25,
        inner_diameter_mm: 27.2,
        tee_m: 1.0,
        elbow_welded_m: 0.5,
        elbow_screwed_m: 0.7,
        elbow_45_m: Some(0.4),
        gate_m: 0.2,
        check_m: 1.5,
        wet_alarm_m: 2.0,
        dry_alarm_m: 2.5,
        deluge_m: 3.0,
    };
    let mut table = EquivalentTableSnapshot::new(
        TableProvenance::new(
            TableSource::Aequival {
                file: "AEQUIVAL.dat".to_string(),
                table_id: 1,
            },
            "VdS test table",
            "5.23",
            "test",
        ),
        vec![row],
    );
    table.refresh_hash();
    project.tables.set_equivalent_table(table);

    let a = NodeId::new();
    let b = NodeId::new();
    project.network.insert_node(Node::new(a, "1"));
    let mut node_b = Node::new(b, "2");
    node_b.elevation = Length::from_m(3.0);
    project.network.insert_node(node_b);
    let mut pipe = Pipe::new(PipeId::new(), "R 1-1", a, b, PipeRole::Strangrohr);
    pipe.nominal_dn = 25;
    pipe.inner_diameter = Length::from_mm(27.2);
    pipe.length = Length::from_m(3.0);
    let pipe_id = pipe.id;
    project.network.insert_pipe(pipe);
    let mut emitter = Emitter::new(EmitterId::new(), "S1", EmitterKind::Sprinkler, b);
    emitter.k_factor = KFactor::from_l_min_bar(80.0, 0.5);
    emitter.min_pressure = Some(Pressure::from_bar(0.5));
    project.network.insert_emitter(emitter);
    let mut supply = Supply::new(SupplyId::new(), "E0", a);
    supply.kind = SupplyKind::FixedPressure(Pressure::from_bar(1.0));
    project.network.insert_supply(supply);
    (project, b, pipe_id)
}

#[test]
fn zero_length_emitter_connection_is_written_as_a_format_b_stub() {
    // The newer format stores the undrawn arm-over as a zero-length format-B
    // stub; export→re-import must keep it as `Emitter::connection`, not as a
    // zero-length (merged-away) pipe.
    use spri_model::network::EmitterConnection;

    let (mut project, _, _) = minimal_project();
    let emitter_id = *project.network.emitters.keys().next().expect("emitter");
    project
        .network
        .emitters
        .get_mut(&emitter_id)
        .expect("emitter")
        .connection = Some(EmitterConnection {
        equivalent_length_m: 0.0,
        nominal_dn: 25,
        c_factor: Some(120.0),
        height_m: 0.0,
        elbow_count: 0,
        series: None,
    });

    let written = project_to_sprink_dat(&project, ExportOptions::default()).expect("export");
    let stubs: Vec<&crate::dat::PipeRecord> = written
        .pipes()
        .filter(|pipe| pipe.kind == PipeKind::SupplyStub)
        .collect();
    assert_eq!(stubs.len(), 1, "one format-B connection stub");
    assert_eq!(stubs[0].dn, 25);
    assert_eq!(stubs[0].len3d_m, 0.0);
    assert_eq!(stubs[0].total_len_m, 0.0);
    assert_eq!(stubs[0].end_node, {
        // The S record names the stub target.
        written.sprinklers().next().expect("sprinkler").node
    });

    let reimported = sprink_dat_to_project(&SprinkDatSet::new(written)).expect("re-import");
    let emitter = reimported
        .project
        .network
        .emitters
        .values()
        .next()
        .expect("emitter");
    let connection = emitter
        .connection
        .as_ref()
        .expect("zero-length connection survives the round trip");
    assert_eq!(connection.equivalent_length_m, 0.0);
    assert_eq!(connection.nominal_dn, 25);
    assert_eq!(connection.c_factor, Some(120.0));
    assert_eq!(
        reimported.project.network.nodes[&emitter.node].number, "2",
        "the emitter sits on the stub's tee node"
    );
    assert_eq!(
        reimported.project.network.pipes.len(),
        1,
        "the stub is not kept as a zero-length pipe"
    );
    assert_eq!(
        reimported.project.network.nodes.len(),
        2,
        "the stub target node is not left isolated"
    );
    assert!(
        reimported
            .project
            .validate()
            .iter()
            .all(|issue| issue.severity != spri_model::Severity::Error),
        "the re-imported network has no disconnected part"
    );
}

#[test]
fn positive_emitter_connection_keeps_its_length_and_height_on_re_import() {
    use spri_model::network::EmitterConnection;

    let (mut project, _, _) = minimal_project();
    let emitter_id = *project.network.emitters.keys().next().expect("emitter");
    project
        .network
        .emitters
        .get_mut(&emitter_id)
        .expect("emitter")
        .connection = Some(EmitterConnection {
        equivalent_length_m: 1.2,
        nominal_dn: 25,
        c_factor: None,
        height_m: 1.4,
        elbow_count: 0,
        series: None,
    });
    let written = project_to_sprink_dat(&project, ExportOptions::default()).expect("export");
    let stub = written
        .pipes()
        .find(|pipe| pipe.kind == PipeKind::SupplyStub)
        .expect("connection stub");
    // The stub's end elevation is the head's: tee z (3.0) + height (1.4).
    assert!((stub.z_end_m - 4.4).abs() < 1e-12, "{}", stub.z_end_m);
    let reimported = sprink_dat_to_project(&SprinkDatSet::new(written)).expect("re-import");
    let connection = reimported
        .project
        .network
        .emitters
        .values()
        .next()
        .expect("emitter")
        .connection
        .as_ref()
        .expect("connection");
    assert!((connection.equivalent_length_m - 1.2).abs() < 1e-12);
    assert!(
        (connection.height_m - 1.4).abs() < 1e-12,
        "the connection height survives the round trip: {}",
        connection.height_m
    );
    assert_eq!(reimported.project.network.pipes.len(), 1);
}

#[test]
fn fitting_kinds_without_a_dat_column_are_folded_into_the_extra_length() {
    // `Bogen45`/`Reducer`/`Sonstiges` must not abort the export; their
    // equivalent length goes into `total_len_m`.
    use spri_model::units::Length;
    use spri_model::{FittingCount, FittingKind};

    let (mut project, _, pipe_id) = minimal_project();
    {
        let pipe = project.network.pipes.get_mut(&pipe_id).expect("pipe");
        pipe.fittings = vec![
            FittingCount::new(FittingKind::Bogen45, 2),
            FittingCount::new(FittingKind::Reducer, 1),
            FittingCount::new(FittingKind::Sonstiges, 3),
        ];
        pipe.reducer_equivalent_length = Length::from_m(0.5);
    }
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/exchange-export-fold");
    let _ = std::fs::remove_dir_all(&dir);
    let report = export_project(&project, &dir, ExportOptions::default()).expect("export");
    assert!(
        report.notes.iter().any(|note| note.contains("folded")),
        "export report names the folded kinds: {:?}",
        report.notes
    );
    let bytes = std::fs::read(dir.join("Sprink.dat")).expect("Sprink.dat");
    let parsed = SprinkDat::parse(&bytes).expect("parse");
    let record = parsed
        .pipes()
        .find(|pipe| !matches!(pipe.kind, PipeKind::Stub))
        .expect("pipe record");
    // 2×0.4 m (45° column) + 1×0.5 m reducer + 0 (Sonstiges).
    assert!(
        (record.total_len_m - 1.3).abs() < 1e-9,
        "{}",
        record.total_len_m
    );
    assert_eq!(record.fitting_packed1, 0);
    assert_eq!(record.fitting_packed2, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stored_fittings_length_is_folded_into_the_exported_extra_length() {
    // An element-stored fitting length (`Pipe::fittings_length_override`,
    // `CSubRohr` remainder) is the length the calculation uses, so the DAT's
    // single equivalent-length column must carry it; otherwise a round trip
    // re-prices the fittings from AEQUIVAL and changes the hydraulic length.
    use spri_model::units::Length;

    let (mut project, _, pipe_id) = minimal_project();
    {
        let pipe = project.network.pipes.get_mut(&pipe_id).expect("pipe");
        pipe.extra_equivalent_length = Length::from_m(0.25);
        pipe.fittings_length_override = Some(Length::from_m(3.5));
    }
    let written = project_to_sprink_dat(&project, ExportOptions::default()).expect("export");
    let record = written
        .pipes()
        .find(|pipe| !matches!(pipe.kind, PipeKind::Stub))
        .expect("pipe record");
    assert!(
        (record.total_len_m - 3.75).abs() < 1e-9,
        "Sonderlänge 0.25 m + stored 3.5 m: {}",
        record.total_len_m
    );
}

#[test]
fn a_stored_fitting_length_replaces_the_packed_counts() {
    // The DAT importer restores `extra = total_len_m` **and** `fittings =
    // packed counts`, so writing both prices the fittings twice. The override
    // wins: zero counts, stored length in col 84.
    use spri_model::units::Length;
    use spri_model::{FittingCount, FittingKind};

    let (mut project, _, pipe_id) = minimal_project();
    {
        let pipe = project.network.pipes.get_mut(&pipe_id).expect("pipe");
        pipe.fittings = vec![
            FittingCount::new(FittingKind::Bogen, 2),
            FittingCount::new(FittingKind::TStueck, 1),
        ];
        pipe.extra_equivalent_length = Length::from_m(0.25);
        pipe.fittings_length_override = Some(Length::from_m(3.5));
    }
    let written = project_to_sprink_dat(&project, ExportOptions::default()).expect("export");
    let record = written
        .pipes()
        .find(|pipe| !matches!(pipe.kind, PipeKind::Stub))
        .expect("pipe record");
    assert_eq!(
        record.fitting_packed1, 0,
        "override pipes must not pack their counts"
    );
    assert_eq!(record.fitting_packed2, 0);
    assert!(
        (record.total_len_m - 3.75).abs() < 1e-9,
        "{}",
        record.total_len_m
    );

    let reimported = sprink_dat_to_project(&SprinkDatSet::new(written)).expect("re-import");
    let pipe = reimported
        .project
        .network
        .pipes
        .values()
        .find(|pipe| pipe.number == "R 1-1")
        .expect("pipe");
    assert!((pipe.extra_equivalent_length.m() - 3.75).abs() < 1e-9);
    assert!(
        pipe.fittings.is_empty(),
        "the counts must not come back alongside the stored length"
    );
}

#[test]
fn a_zero_length_read_stub_preserves_its_dn() {
    // The DAT importer creates a zero-length stub whose DN is the S record's
    // `dNWertZuleitung`; folding it back must keep that DN instead of falling
    // back to 20.
    use spri_model::units::Length;

    let (mut project, _, pipe_id) = minimal_project();
    project
        .network
        .pipes
        .get_mut(&pipe_id)
        .expect("pipe")
        .length = Length::zero();
    let written = project_to_sprink_dat(&project, ExportOptions::default()).expect("export");
    assert!(
        !written
            .pipes()
            .any(|pipe| !matches!(pipe.kind, PipeKind::Stub)),
        "the lossless zero-length stub is folded"
    );
    assert_eq!(
        written.sprinklers().next().expect("sprinkler").dn_zuleitung,
        25
    );
}

#[test]
fn a_zero_length_stub_with_fittings_is_not_folded_away() {
    // Folding is only allowed when the stub carries no loss.
    use spri_model::units::Length;
    use spri_model::{FittingCount, FittingKind};

    let (mut project, _, pipe_id) = minimal_project();
    {
        let pipe = project.network.pipes.get_mut(&pipe_id).expect("pipe");
        pipe.length = Length::zero();
        pipe.fittings = vec![FittingCount::new(FittingKind::Bogen, 2)];
    }
    let written = project_to_sprink_dat(&project, ExportOptions::default()).expect("export");
    let record = written
        .pipes()
        .find(|pipe| !matches!(pipe.kind, PipeKind::Stub))
        .expect("the fitting-carrying stub stays a real pipe");
    assert_eq!(record.fitting_packed1, 2, "its Bogen count is kept");
    assert_eq!(written.sprinklers().next().expect("sprinkler").node, 2);
}

#[test]
fn a_format_b_connection_writes_roughness_under_darcy() {
    // Col 36–42 is ε [mm] for every pipe record under Darcy/power-law, never
    // the Hazen–Williams C.
    use spri_model::network::EmitterConnection;
    use spri_model::FrictionMethod;

    let (mut project, _, _) = minimal_project();
    project.header.friction_method = FrictionMethod::DarcyWeisbach;
    let emitter_id = *project.network.emitters.keys().next().expect("emitter");
    project
        .network
        .emitters
        .get_mut(&emitter_id)
        .expect("emitter")
        .connection = Some(EmitterConnection {
        equivalent_length_m: 0.0,
        nominal_dn: 25,
        c_factor: Some(120.0),
        height_m: 0.0,
        elbow_count: 0,
        series: None,
    });
    let written = project_to_sprink_dat(&project, ExportOptions::default()).expect("export");
    let stub = written
        .pipes()
        .find(|pipe| pipe.kind == PipeKind::SupplyStub)
        .expect("connection stub");
    let roughness = project.header.effective_default_roughness().mm();
    assert!(
        (stub.c_value - roughness).abs() < 1e-12,
        "expected roughness {roughness}, wrote {}",
        stub.c_value
    );
    assert_ne!(stub.c_value, 120.0);
}

#[test]
fn folded_45_and_manual_valve_lengths_carry_the_c_correction() {
    // The solver prices a folded 45° count and a manual valve length with
    // `k_C`; the DAT must carry the same corrected value.
    use spri_model::network::Node;
    use spri_model::units::Length;
    use spri_model::{
        FittingCount, FittingKind, NodeId, Pipe, PipeRole, Valve, ValveId, ValveKind,
    };

    let (mut project, emitter_node, first_pipe) = minimal_project();
    project.header.c_value_default = 130.0;
    let k_c = spri_hydraulics::laws::equivalent_length_c_factor(130.0);

    // Split the single pipe at a new degree-2 node so a manual gate valve can
    // sit inline.
    let middle = NodeId::new();
    project.network.insert_node(Node::new(middle, "3"));
    project.network.pipes.get_mut(&first_pipe).expect("pipe").to = middle;
    let second = Pipe::new(
        spri_model::PipeId::new(),
        "R 1-2",
        middle,
        emitter_node,
        PipeRole::Strangrohr,
    );
    let second = {
        let mut second = second;
        second.nominal_dn = 25;
        second.inner_diameter = Length::from_mm(27.2);
        second.length = Length::from_m(2.0);
        second
    };
    project.network.insert_pipe(second);
    project
        .network
        .pipes
        .get_mut(&first_pipe)
        .expect("pipe")
        .fittings = vec![FittingCount::new(FittingKind::Bogen45, 2)];
    project
        .network
        .pipes
        .get_mut(&first_pipe)
        .expect("pipe")
        .length = Length::from_m(2.0);

    let mut valve = Valve::new(ValveId::new(), "V1", ValveKind::Gate);
    valve.from = Some(middle);
    valve.to = Some(middle);
    valve.use_table = false;
    valve.equivalent_length_m = Some(Length::from_m(2.0));
    project.network.insert_valve(valve);

    let written = project_to_sprink_dat(&project, ExportOptions::default()).expect("export");
    let total: f64 = written
        .pipes()
        .filter(|pipe| !matches!(pipe.kind, PipeKind::Stub))
        .map(|pipe| pipe.total_len_m)
        .sum();
    // 2 × 0.4 m 45° + 2.0 m manual gate, both × k_C.
    let expected = (0.8 + 2.0) * k_c;
    assert!(
        (total - expected).abs() < 1e-9,
        "expected {expected}, wrote {total}"
    );
}

#[test]
fn own_link_valve_is_not_charged_to_an_incident_pipe() {
    // The exporter uses the solver's `inline_valve_loss_pipe`; an own-link
    // valve has no DAT representation and must not be priced on an unrelated
    // incident pipe.
    use spri_model::{NodeId, Valve, ValveId, ValveKind};

    let (mut project, _, _) = minimal_project();
    let pipe = project.network.pipes.values().next().expect("pipe").clone();
    let third = NodeId::new();
    project
        .network
        .insert_node(spri_model::Node::new(third, "3"));
    let mut valve = Valve::new(ValveId::new(), "V1", ValveKind::Gate);
    valve.from = Some(pipe.from);
    valve.to = Some(third);
    project.network.insert_valve(valve);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/exchange-export-valve");
    let _ = std::fs::remove_dir_all(&dir);
    let report = export_project(&project, &dir, ExportOptions::default()).expect("export");
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.contains("own-link valve")),
        "own-link valve is reported: {:?}",
        report.notes
    );
    let bytes = std::fs::read(dir.join("Sprink.dat")).expect("Sprink.dat");
    let parsed = SprinkDat::parse(&bytes).expect("parse");
    let record = parsed
        .pipes()
        .find(|pipe| !matches!(pipe.kind, PipeKind::Stub))
        .expect("pipe record");
    assert_eq!(record.fitting_packed1, 0);
    assert_eq!(record.fitting_packed2, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn refuses_a_table_without_an_exchange_format_id() {
    let mut project = Project::new();
    project
        .tables
        .set_equivalent_table(spri_model::tables::EquivalentTableSnapshot::new(
            spri_model::tables::TableProvenance::new(
                spri_model::TableSource::Manual {
                    note: "typed by hand".to_string(),
                },
                "Manual",
                "1",
                "test",
            ),
            Vec::new(),
        ));
    let error = project_to_sprink_dat(&project, ExportOptions::default()).unwrap_err();
    assert!(matches!(
        error,
        crate::export::dat::ExportError::MissingTableId { .. }
    ));
}
