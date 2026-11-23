//! `PUMPKENN.dat` synthetic record shapes, validation, merge policies, JSON
//! round-trip (proptest) and `PumpEntry::curve_points_l_min_bar`.

use spri_catalog::pumps::{
    pump_file, Dialect, Encoding, LineEnding, MergeAction, MergePolicy, NumberStyle, Provenance,
    PumpCatalog, PumpCurvePoint, PumpEntry, PumpError,
};
use spri_model::{Flow, Length, Pressure, Severity};

/// Build a curve/duty point from the legacy units (l/min, bar) — the same
/// boundary conversion `pump_file::read` performs (l/min → m³/s, bar → Pa).
fn point(flow_l_min: f64, pressure_bar: f64) -> PumpCurvePoint {
    PumpCurvePoint {
        flow: Flow::from_l_min(flow_l_min),
        pressure: Pressure::from_bar(pressure_bar),
    }
}

// ---------------------------------------------------------------------------
// Synthetic fixtures: every record shape, hand-written byte-exact.
// ---------------------------------------------------------------------------

/// Compact-style fixture: two "unpadded" records, one with a 12-point curve split
/// into two `W_`/`D_` blocks, non-ASCII CP1252 name, empty `Name2_0`-free
/// second record kept minimal. Built as text, encoded to CP1252.
fn legacy_fixture_text() -> String {
    [
        "[VERSION]",
        "Version=5.23",
        "",
        "[ALLGEM]",
        "Aktuell   =1",
        "AnzDatSatz=2",
        "",
        "[GROUPS]",
        "G_00=Alle",
        "G_01=Testhersteller Serie X",
        "",
        "[PUMP_00]",
        "Name_0 =Test Pumpe 1 Sprühwasser",
        "Anzahl =3",
        "ID     =1",
        "GroupNr=1",
        "W_00   =0.00,  500.00, 1000.00",
        "D_00   =4.50,    4.00,    3.00",
        "Z_01   =800.00,    0.00",
        "Name2_0=VdS P 12345",
        "",
        "[PUMP_01]",
        "Name_0 =Test Pumpe 2",
        "Anzahl =12",
        "ID     =2",
        "GroupNr=0",
        "W_00   =10.00,  100.00,  200.00,  300.00,  400.00,  500.00,  600.00,  700.00,  800.00,  900.00",
        "W_01   =1000.00, 1100.00",
        "D_00   =6.00,    5.90,    5.70,    5.40,    5.00,    4.50,    3.90,    3.20,    2.40,    1.50",
        "D_01   =0.50,    0.20",
        "Z_01   =950.00,    0.00",
        "Name2_0=",
        "",
    ]
    .join("\r\n")
}

/// Compact-style fixture with the `%8.2f`/`%3i` **padded** style, an
/// unknown key (`N_01`, kept raw), the alternate key order of other
/// `[PUMP_250]`-like records and a doubled blank line before `[PUMP_01]`.
fn padded_fixture_text() -> String {
    [
        "[VERSION]",
        "Version=5.23",
        "",
        "[ALLGEM]",
        "Aktuell   =1",
        "AnzDatSatz=2",
        "",
        "[GROUPS]",
        "G_00=Alle",
        "",
        "[PUMP_00]",
        "Name_0 =Padded Pumpe",
        "Anzahl = 12",
        "ID     =953",
        "GroupNr=  0",
        "W_00   =    0.00,  333.33,  533.33,  600.00,  633.33,  666.67,  833.33,  900.00, 1000.00, 1100.00",
        "W_01   = 1200.00, 1300.00",
        "D_00   =   14.22,   13.69,   12.78,   12.24,   11.92,   11.57,    9.28,    8.12,    7.50,    6.90",
        "D_01   =    6.40,    6.00",
        "Z_01   =  600.00,    0.00",
        "Name2_0=Keine Zulassung",
        "N_01   =zusatz",
        "",
        "",
        "[PUMP_01]",
        "Name_0 =Unpadded Pumpe",
        "Anzahl =3",
        "ID     =954",
        "GroupNr=0",
        "W_00   =0.00,  200.00,  400.00",
        "D_00   =3.00,    2.50,    2.00",
        "Z_01   =300.00,    0.00",
        "Name2_0=",
        "",
    ]
    .join("\r\n")
}

/// v6-style fixture: UTF-8 + BOM, `<key> = <value>` lines, `Charset` key,
/// non-ASCII UTF-8 text, empty approval.
fn spaced_fixture_text() -> String {
    [
        "[VERSION]",
        "Version = 6.00",
        "Charset = UTF-8",
        "",
        "[ALLGEM]",
        "Aktuell = 1",
        "AnzDatSatz = 2",
        "",
        "[GROUPS]",
        "G_00 = Alle",
        "G_01 = Testhersteller Serie Y",
        "",
        "[PUMP_00]",
        "Name_0 = V6 Pumpe Größenfeld",
        "Anzahl = 5",
        "W_00 = 1.00,  500.00, 1000.00, 1100.00, 1320.00",
        "D_00 = 4.20,    4.10,    3.75,    3.60,    3.00",
        "Z_01 = 1100.00,    0.00",
        "Name2_0 = ",
        "GroupNr = 1",
        "ID = 7",
        "",
        "[PUMP_01]",
        "Name_0 = V6 Pumpe 2",
        "Anzahl = 11",
        "ID = 8",
        "GroupNr = 0",
        "W_00 = 0.00,  100.00,  200.00,  300.00,  400.00,  500.00,  600.00,  700.00,  800.00,  900.00",
        "W_01 = 1000.00",
        "D_00 = 5.00,    4.90,    4.70,    4.40,    4.00,    3.60,    3.10,    2.50,    1.90,    1.20",
        "D_01 = 0.50",
        "Z_01 = 950.00,    0.00",
        "Name2_0 = VdS P 999",
        "",
    ]
    .join("\r\n")
}

fn assert_byte_roundtrip(label: &str, bytes: &[u8]) {
    let catalog =
        pump_file::read(bytes).unwrap_or_else(|err| panic!("{label}: read failed: {err}"));
    let written = pump_file::write(&catalog);
    assert_eq!(
        bytes,
        &written[..],
        "{label}: write() does not reproduce the input bytes exactly"
    );
    // Second pass: the written bytes must read identically, too.
    let again = pump_file::read(&written).expect("re-read");
    assert_eq!(
        catalog, again,
        "{label}: read→write→read changed the catalog"
    );
}

// ---------------------------------------------------------------------------
// Synthetic record shapes (byte-exact round-trips).
// ---------------------------------------------------------------------------

/// Synthetic catalog whose `[GROUPS]` table has three labels and a comment /
/// blank line between them (some files carry those).
fn groups_fixture_text() -> String {
    [
        "[VERSION]",
        "Version=5.23",
        "",
        "[ALLGEM]",
        "Aktuell   =0",
        "AnzDatSatz=2",
        "",
        "[GROUPS]",
        "G_00=Alle",
        "; free-text series labels, manufacturer + series",
        "G_01=Testwerk Serie A",
        "",
        "G_02=Beispiel AG Baureihe B",
        "",
        "[PUMP_00]",
        "Name_0 =Pumpe A",
        "Anzahl =2",
        "ID     =11",
        "GroupNr=1",
        "W_00   =0.00, 1200.00",
        "D_00   =5.00,    3.00",
        "Z_01   =1000.00,    0.00",
        "Name2_0=",
        "",
        "[PUMP_01]",
        "Name_0 =Pumpe B",
        "Anzahl =2",
        "ID     =12",
        "GroupNr=2",
        "W_00   =0.00, 1500.00",
        "D_00   =6.00,    2.50",
        "Z_01   =1200.00,    0.00",
        "Name2_0=",
        "",
    ]
    .join("\r\n")
}

/// The `[GROUPS]` table and each pump's
/// `GroupNr` survive a round trip unchanged. Synthetic file only.
#[test]
fn groups_table_and_group_numbers_survive_roundtrip() {
    let bytes = encoding_rs::WINDOWS_1252
        .encode(&groups_fixture_text())
        .0
        .into_owned();
    let catalog = pump_file::read(&bytes).expect("read groups fixture");
    assert_eq!(
        catalog.groups,
        ["Alle", "Testwerk Serie A", "Beispiel AG Baureihe B"]
    );
    assert_eq!(catalog.pumps[0].group_nr, 1);
    assert_eq!(catalog.pumps[1].group_nr, 2);
    assert_eq!(
        catalog.group_label(&catalog.pumps[0]),
        Some("Testwerk Serie A")
    );
    assert_eq!(
        catalog.group_label(&catalog.pumps[1]),
        Some("Beispiel AG Baureihe B")
    );
    assert_eq!(
        catalog.pumps[0].manufacturer.as_deref(),
        Some("Testwerk"),
        "the series label still yields the derived manufacturer"
    );

    let written = pump_file::write(&catalog);
    assert_eq!(bytes, written, "groups/GroupNr are written back unchanged");
    let reread = pump_file::read(&written).expect("re-read groups fixture");
    assert_eq!(reread.groups, catalog.groups);
    assert_eq!(reread.pumps[0].group_nr, 1);
    assert_eq!(reread.pumps[1].group_nr, 2);
}

#[test]
fn legacy_unpadded_fixture_roundtrip() {
    let bytes = encoding_rs::WINDOWS_1252
        .encode(&legacy_fixture_text())
        .0
        .into_owned();
    let catalog = pump_file::read(&bytes).expect("read legacy fixture");

    assert_eq!(catalog.dialect, Dialect::Legacy);
    assert_eq!(catalog.encoding, Encoding::Cp1252);
    assert_eq!(catalog.line_ending, LineEnding::CrLf);
    assert_eq!(catalog.version, "5.23");
    assert_eq!(catalog.charset, None);
    assert_eq!(catalog.active_index, 1);
    assert_eq!(catalog.groups, ["Alle", "Testhersteller Serie X"]);
    assert_eq!(catalog.pumps.len(), 2);

    let first = &catalog.pumps[0];
    assert_eq!(first.id, 1);
    assert_eq!(first.notes, "Test Pumpe 1 Sprühwasser");
    assert_eq!(first.approval, "VdS P 12345");
    assert_eq!(first.group_nr, 1);
    assert_eq!(first.manufacturer.as_deref(), Some("Testhersteller"));
    assert_eq!(first.duty_point, point(800.0, 0.0));
    assert_eq!(
        first.curve,
        [point(0.0, 4.5), point(500.0, 4.0), point(1000.0, 3.0)]
    );
    assert_eq!(first.provenance.number_style, NumberStyle::Unpadded);
    assert_eq!(first.provenance.section_index, Some(0));
    assert_eq!(first.provenance.blank_lines_before, 1);
    assert_eq!(
        first.provenance.key_order,
        Some(vec![
            "Name_0".into(),
            "Anzahl".into(),
            "ID".into(),
            "GroupNr".into(),
            "W_00".into(),
            "D_00".into(),
            "Z_01".into(),
            "Name2_0".into(),
        ])
    );
    assert!(first.raw_fields.is_empty());

    // 12-point record: two blocks of 10 + 2, empty approval, no raw fields.
    let second = &catalog.pumps[1];
    assert_eq!(second.curve.len(), 12);
    assert_eq!(second.curve[9], point(900.0, 1.5));
    assert_eq!(second.curve[10], point(1000.0, 0.5));
    assert_eq!(second.curve[11], point(1100.0, 0.2));
    assert_eq!(second.approval, "");

    assert!(catalog.validate().is_empty(), "{:?}", catalog.validate());
    assert_byte_roundtrip("legacy fixture", &bytes);
}

#[test]
fn padded_style_fixture_roundtrip() {
    let bytes = encoding_rs::WINDOWS_1252
        .encode(&padded_fixture_text())
        .0
        .into_owned();
    let catalog = pump_file::read(&bytes).expect("read padded fixture");

    let first = &catalog.pumps[0];
    assert_eq!(first.id, 953);
    assert_eq!(first.provenance.number_style, NumberStyle::Padded);
    assert_eq!(
        first.raw_fields,
        vec![("N_01".to_string(), "zusatz".to_string())]
    );
    assert_eq!(first.curve.len(), 12);
    assert_eq!(first.curve[0], point(0.0, 14.22));
    assert_eq!(first.duty_point, point(600.0, 0.0));
    // Alternate key order (Name_0, Anzahl, ID, GroupNr, W, D, Z, Name2, raw).
    let expected_order: Vec<String> = [
        "Name_0", "Anzahl", "ID", "GroupNr", "W_00", "W_01", "D_00", "D_01", "Z_01", "Name2_0",
        "N_01",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    assert_eq!(first.provenance.key_order, Some(expected_order));
    // Mixed styles in one file: record 1 is unpadded, the doubled blank line
    // before it must survive.
    let second = &catalog.pumps[1];
    assert_eq!(second.provenance.number_style, NumberStyle::Unpadded);
    assert_eq!(second.provenance.blank_lines_before, 2);
    assert_eq!(second.provenance.section_index, Some(1));

    assert!(catalog.validate().is_empty(), "{:?}", catalog.validate());
    assert_byte_roundtrip("padded fixture", &bytes);
}

#[test]
fn spaced_v6_fixture_roundtrip() {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(spaced_fixture_text().as_bytes());
    let catalog = pump_file::read(&bytes).expect("read spaced fixture");

    assert_eq!(catalog.dialect, Dialect::Spaced);
    assert_eq!(catalog.encoding, Encoding::Utf8Bom);
    assert_eq!(catalog.version, "6.00");
    assert_eq!(catalog.charset.as_deref(), Some("UTF-8"));
    assert_eq!(catalog.active_index, 1);
    assert_eq!(catalog.groups, ["Alle", "Testhersteller Serie Y"]);

    let first = &catalog.pumps[0];
    assert_eq!(first.id, 7);
    assert_eq!(first.notes, "V6 Pumpe Größenfeld");
    assert_eq!(first.approval, ""); // `Name2_0 = ` with empty value
    assert_eq!(first.provenance.number_style, NumberStyle::Unpadded);
    assert_eq!(first.curve.len(), 5);
    assert!(first.raw_fields.is_empty());

    let second = &catalog.pumps[1];
    assert_eq!(second.curve.len(), 11);
    assert_eq!(second.curve[10], point(1000.0, 0.5));
    // Stored file order differs from the canonical order — preserved.
    assert_eq!(
        second.provenance.key_order.as_deref().map(<[_]>::len),
        Some(10)
    );

    assert!(catalog.validate().is_empty(), "{:?}", catalog.validate());
    assert_byte_roundtrip("spaced fixture", &bytes);
}

// ---------------------------------------------------------------------------
// Reference files (env-gated): byte-exact round-trip + semantics.
// ---------------------------------------------------------------------------

#[test]
fn json_numbers_are_si_and_schema_is_v2() {
    // The schema bump to v2: unit types are serde-transparent, so the JSON
    // numbers are SI (m³/s, Pa), not the legacy l/min/bar.
    let mut catalog = PumpCatalog::new();
    let mut entry = PumpEntry::new(
        1,
        "SI",
        vec![point(0.0, 5.0), point(500.0, 3.0), point(1000.0, 4.0)],
    );
    entry.duty_point = point(1000.0, 4.0);
    entry.npsh_m = Some(Length::from_m(3.5));
    catalog.add(entry).expect("add");

    let json = catalog.to_json().expect("to_json");
    let value: serde_json::Value = serde_json::from_str(&json).expect("parse back");
    assert_eq!(value["schema_version"], 2);
    let first = &value["catalog"]["pumps"][0];
    // 1000 l/min = 1/60 m³/s, 4 bar = 400 000 Pa exactly.
    assert!((first["curve"][2]["flow"].as_f64().expect("flow") - 1.0 / 60.0).abs() < 1e-15);
    assert_eq!(first["curve"][2]["pressure"], 400000.0);
    assert_eq!(first["duty_point"]["pressure"], 400000.0);
    assert_eq!(first["npsh_m"], 3.5);

    // …and back to a structurally equal catalog.
    assert_eq!(PumpCatalog::from_json(&json).expect("from_json"), catalog);
}

// ---------------------------------------------------------------------------
// Editing API: add / replace / remove / get.
// ---------------------------------------------------------------------------

fn tiny_catalog() -> PumpCatalog {
    let mut catalog = PumpCatalog::new();
    catalog.groups = vec!["Alle".into(), "Hersteller A".into()];
    let mut entry = PumpEntry::new(
        10,
        "Pumpe A",
        vec![point(0.0, 5.0), point(500.0, 4.0), point(1000.0, 2.5)],
    );
    entry.group_nr = 1;
    catalog.add(entry).expect("add");
    catalog
}

#[test]
fn add_replace_remove_by_id() {
    let mut catalog = tiny_catalog();

    // Duplicate id is rejected.
    let duplicate = PumpEntry::new(
        10,
        "Klon",
        vec![point(0.0, 1.0), point(1.0, 1.0), point(2.0, 1.0)],
    );
    assert_eq!(
        catalog.add(duplicate.clone()),
        Err(PumpError::DuplicateId { id: 10 })
    );

    // Invalid entry (2 points) is rejected before it lands in the catalog.
    let too_short = PumpEntry::new(11, "Kurz", vec![point(0.0, 1.0), point(100.0, 1.0)]);
    assert!(matches!(
        catalog.add(too_short),
        Err(PumpError::InvalidEntry { id: 11, .. })
    ));
    assert_eq!(catalog.pumps.len(), 1);

    // Replace keeps position and id, updates content.
    let mut replacement = PumpEntry::new(
        10,
        "Pumpe A v2",
        vec![point(0.0, 6.0), point(500.0, 5.0), point(1000.0, 3.0)],
    );
    replacement.group_nr = 1;
    catalog.replace(replacement).expect("replace");
    assert_eq!(catalog.pumps.len(), 1);
    assert_eq!(catalog.pumps[0].notes, "Pumpe A v2");
    assert_eq!(catalog.pumps[0].curve[0], point(0.0, 6.0));

    // Replace/remove of an unknown id fail.
    let other = PumpEntry::new(
        99,
        "Wo?",
        vec![point(0.0, 1.0), point(1.0, 1.0), point(2.0, 1.0)],
    );
    assert_eq!(catalog.replace(other), Err(PumpError::UnknownId { id: 99 }));
    assert_eq!(catalog.remove(99), Err(PumpError::UnknownId { id: 99 }));

    // Remove returns the entry.
    let removed = catalog.remove(10).expect("remove");
    assert_eq!(removed.notes, "Pumpe A v2");
    assert!(catalog.pumps.is_empty());
    assert!(catalog.get(10).is_none());
    // Without pumps the empty catalog still writes/reads consistently.
    let bytes = pump_file::write(&catalog);
    let reread = pump_file::read(&bytes).expect("read back empty catalog");
    assert!(reread.pumps.is_empty());
    assert_eq!(reread.groups, ["Alle", "Hersteller A"]);
}

/// The verbatim provenance (`Provenance::numeric_text`,
/// `PumpCatalog::groups_raw`) is only a *reuse-if-unchanged* cache: once the
/// typed data differs from what the stored text parses to, the writer must
/// fall back to the canonical rendering — never emit stale numbers/labels.
#[test]
fn verbatim_text_is_reused_only_while_data_is_unchanged() {
    let bytes = encoding_rs::WINDOWS_1252
        .encode(&padded_fixture_text())
        .0
        .into_owned();
    let mut catalog = pump_file::read(&bytes).expect("read padded fixture");
    // Unchanged → byte-exact (covered by padded_style_fixture_roundtrip).
    assert_eq!(pump_file::write(&catalog), bytes);

    // Edit a curve value: the record's W_00 must be re-rendered canonically
    // (no stale `333.33`), the rest of the file unchanged.
    catalog.pumps[0].curve[1].flow = Flow::from_l_min(999.99);
    let out = pump_file::write(&catalog);
    let text = encoding_rs::WINDOWS_1252.decode(&out).0.into_owned();
    assert!(text.contains("999.99"), "edited flow not written: {text}");
    assert!(!text.contains("333.33"), "stale flow text written: {text}");

    // Add a group label (merge case): [GROUPS] must be re-rendered from the
    // labels, dropping the verbatim body.
    let mut catalog = pump_file::read(&bytes).expect("read padded fixture");
    catalog.groups.push("Neu Hersteller".into());
    let out = pump_file::write(&catalog);
    let text = encoding_rs::WINDOWS_1252.decode(&out).0.into_owned();
    assert!(
        text.contains("G_01=Neu Hersteller"),
        "missing label: {text}"
    );
}

#[test]
fn new_catalog_roundtrip_json_and_legacy() {
    let mut catalog = PumpCatalog::new();
    let mut entry = PumpEntry::new(
        1,
        "Neue Pumpe",
        vec![point(0.0, 5.0), point(400.0, 4.5), point(800.0, 3.0)],
    );
    entry.approval = "VdS P 1".into();
    entry.duty_point = point(600.0, 0.0);
    catalog.add(entry).expect("add");

    // Legacy round-trip of a freshly built (v6-style) catalog: reading back
    // adds provenance (key order, section index), so compare the data.
    let bytes = pump_file::write(&catalog);
    let reread = pump_file::read(&bytes).expect("read legacy back");
    assert_eq!(reread.dialect, catalog.dialect);
    assert_eq!(reread.encoding, catalog.encoding);
    assert_eq!(reread.version, catalog.version);
    assert_eq!(reread.charset, catalog.charset);
    assert_eq!(reread.groups, catalog.groups);
    assert_eq!(reread.pumps.len(), 1);
    let back = &reread.pumps[0];
    assert_eq!(back.id, 1);
    assert_eq!(back.notes, "Neue Pumpe");
    assert_eq!(back.approval, "VdS P 1");
    assert_eq!(back.duty_point, point(600.0, 0.0));
    assert_eq!(back.curve, catalog.pumps[0].curve);
    assert_eq!(back.provenance.number_style, NumberStyle::Padded);
    assert_eq!(back.provenance.blank_lines_before, 1);
    let expected_order: Vec<String> = [
        "Name_0", "Anzahl", "ID", "GroupNr", "W_00", "D_00", "Z_01", "Name2_0",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    assert_eq!(back.provenance.key_order, Some(expected_order));

    // The legacy file written by us must itself round-trip byte-exactly.
    assert_byte_roundtrip("new catalog legacy file", &bytes);

    // JSON round-trip.
    let json = catalog.to_json().expect("to_json");
    let from_json = PumpCatalog::from_json(&json).expect("from_json");
    assert_eq!(catalog, from_json);
}

// ---------------------------------------------------------------------------
// Validation.
// ---------------------------------------------------------------------------

#[test]
fn validate_reports_every_required_check() {
    let mut catalog = PumpCatalog::new();
    catalog.groups = vec!["Alle".into()];

    // Two pumps sharing id 7 and name, one with all the curve problems.
    let mut bad = PumpEntry::new(7, "geteilter Name", vec![]);
    bad.curve = vec![
        point(0.0, 4.0),
        point(500.0, -1.0),
        point(500.0, 3.0),
        point(400.0, 2.0),
    ];
    bad.group_nr = 3; // out of range
    bad.approval = "bruch\rzeile".into(); // line break in a text field
    let good = PumpEntry::new(
        7,
        "geteilter Name",
        vec![point(0.0, 4.0), point(500.0, 3.0), point(900.0, 1.0)],
    );
    catalog.pumps.push(bad);
    catalog.pumps.push(good);
    catalog.active_index = 9; // out of range

    let issues = catalog.validate();
    let has = |severity: Severity, needle: &str| {
        issues
            .iter()
            .any(|i| i.severity == severity && i.message.contains(needle))
    };

    // Monotonicity.
    assert!(
        has(Severity::Error, "not strictly increasing"),
        "{issues:?}"
    );
    // Positive values (negative pressure).
    assert!(has(Severity::Error, "negative pressure"), "{issues:?}");
    // Unique ids.
    assert!(has(Severity::Error, "ids must be unique"), "{issues:?}");
    // Group label exists.
    assert!(has(Severity::Error, "has no label"), "{issues:?}");
    // Line breaks in text fields.
    assert!(has(Severity::Error, "line break"), "{issues:?}");
    // Duplicate names (records are matched by name) → warning.
    assert!(has(Severity::Warning, "shared by pumps"), "{issues:?}");
    // Aktuell out of range → warning.
    assert!(has(Severity::Warning, "but the catalog has"), "{issues:?}");
}

#[test]
fn validate_point_count_and_zero_flow_tail() {
    let mut catalog = PumpCatalog::new();
    catalog.groups = vec!["Alle".into()];

    let short = PumpEntry::new(1, "zu kurz", vec![point(0.0, 4.0), point(500.0, 3.0)]);
    let mut tail = PumpEntry::new(2, "Null hinten", vec![point(100.0, 4.0), point(0.0, 5.0)]);
    tail.group_nr = 0;
    let mut zero_pressure = PumpEntry::new(
        3,
        "Null druck",
        vec![point(0.0, 0.0), point(100.0, 3.0), point(200.0, 2.0)],
    );
    zero_pressure.group_nr = 0;
    catalog.pumps.push(short);
    catalog.pumps.push(tail);
    catalog.pumps.push(zero_pressure);

    let issues = catalog.validate();
    let has = |severity: Severity, needle: &str| {
        issues
            .iter()
            .any(|i| i.severity == severity && i.message.contains(needle))
    };
    assert!(has(Severity::Error, "at least 3 required"), "{issues:?}");
    assert!(
        has(Severity::Error, "zero flow after non-zero data"),
        "{issues:?}"
    );
    assert!(has(Severity::Warning, "zero pressure"), "{issues:?}");
    // Leading zero flow is fine (many reference records start at 0.0).
    assert!(!issues
        .iter()
        .any(|i| i.id == 3 && i.severity == Severity::Error));
}

#[test]
fn add_rejects_errors_only_not_warnings() {
    let mut catalog = PumpCatalog::new();
    catalog.groups = vec!["Alle".into()];
    // Zero pressure is only a warning → add() must accept it.
    let entry = PumpEntry::new(
        1,
        "Nullpunkt",
        vec![point(0.0, 0.0), point(100.0, 3.0), point(200.0, 2.0)],
    );
    assert!(catalog.add(entry).is_ok());
    // Negative flow is an error → rejected.
    let bad = PumpEntry::new(
        2,
        "Negativ",
        vec![point(-1.0, 3.0), point(100.0, 3.0), point(200.0, 2.0)],
    );
    assert!(matches!(
        catalog.add(bad),
        Err(PumpError::InvalidEntry { id: 2, .. })
    ));
}

// ---------------------------------------------------------------------------
// Merge policies.
// ---------------------------------------------------------------------------

fn group_catalog(labels: &[&str], id: u32, name: &str, group_nr: u32) -> PumpCatalog {
    let mut catalog = PumpCatalog::new();
    catalog.groups = labels.iter().map(|s| (*s).to_string()).collect();
    let mut entry = PumpEntry::new(
        id,
        name,
        vec![point(0.0, 5.0), point(500.0, 4.0), point(1000.0, 2.0)],
    );
    entry.group_nr = group_nr;
    catalog.add(entry).expect("add");
    catalog
}

#[test]
fn merge_appends_and_remaps_groups() {
    let mut target = group_catalog(&["Alle", "Hersteller A"], 1, "Pumpe A", 1);
    // The import carries its own group table with a renamed/different label.
    let source = group_catalog(&["Alle", "Import-Serie"], 2, "Pumpe B", 1);

    let conflicts = target.merge(&source, MergePolicy::Skip);
    assert!(conflicts.is_empty());
    assert_eq!(target.pumps.len(), 2);
    // "Import-Serie" was unknown → appended; pump B points at it.
    assert_eq!(target.groups, ["Alle", "Hersteller A", "Import-Serie"]);
    let b = target.get(2).expect("pump B");
    assert_eq!(b.group_nr, 2);
    assert_eq!(target.group_label(b), Some("Import-Serie"));
}

#[test]
fn merge_policy_skip_replace_rename() {
    // Skip: the existing pump survives, the conflict is reported.
    let mut target = group_catalog(&["Alle"], 1, "Original", 0);
    let source = group_catalog(&["Alle"], 1, "Import", 0);
    let conflicts = target.merge(&source, MergePolicy::Skip);
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].id, 1);
    assert_eq!(conflicts[0].name, "Import");
    assert_eq!(conflicts[0].action, MergeAction::Skip);
    assert_eq!(target.get(1).expect("kept").notes, "Original");

    // Replace: overwritten in place.
    let mut target = group_catalog(&["Alle"], 1, "Original", 0);
    let conflicts = target.merge(&source, MergePolicy::Replace);
    assert_eq!(conflicts[0].action, MergeAction::Replace);
    assert_eq!(target.pumps.len(), 1);
    assert_eq!(target.get(1).expect("replaced").notes, "Import");

    // Rename: both kept, fresh id above everything seen on either side.
    let mut target = group_catalog(&["Alle"], 1, "Original", 0);
    let mut source = group_catalog(&["Alle"], 1, "Import", 0);
    // A non-conflicting pump with a higher id must not be shadowed.
    let mut extra = PumpEntry::new(
        50,
        "Import 50",
        vec![point(0.0, 5.0), point(100.0, 4.0), point(200.0, 3.0)],
    );
    extra.group_nr = 0;
    source.add(extra).expect("add extra");
    let conflicts = target.merge(&source, MergePolicy::Rename);
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].action, MergeAction::Rename { new_id: 51 });
    assert_eq!(target.pumps.len(), 3);
    assert_eq!(target.get(1).expect("original").notes, "Original");
    assert_eq!(target.get(50).expect("import 50").notes, "Import 50");
    assert_eq!(target.get(51).expect("renamed").notes, "Import");

    // Nothing is invalid after merging.
    assert!(target
        .validate()
        .iter()
        .all(|i| i.severity != Severity::Error));
}

// ---------------------------------------------------------------------------
// JSON round-trip (proptest) and schema version.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod json_proptest {
    use super::*;
    use proptest::prelude::*;

    fn arb_curve() -> impl Strategy<Value = Vec<(f64, f64)>> {
        proptest::collection::vec((0.0f64..5000.0, 0.0f64..40.0), 3..10)
    }

    /// Is a claimed `Cp1252` catalog's written content stably CP1252?
    ///
    /// `pump_file::read` detects the encoding from the bytes, so a `Cp1252`
    /// claim only survives if (a) the CP1252 encoding of every written string
    /// is lossless and (b) the resulting bytes are *not* valid UTF-8 (pure
    /// ASCII would read back as `Utf8`).
    fn cp1252_roundtrip_ok(catalog: &PumpCatalog) -> bool {
        let mut text = catalog.version.clone();
        if let Some(charset) = &catalog.charset {
            text.push_str(charset);
        }
        for group in &catalog.groups {
            text.push_str(group);
        }
        for pump in &catalog.pumps {
            text.push_str(&pump.notes);
            text.push_str(&pump.approval);
            for (_, value) in &pump.raw_fields {
                text.push_str(value);
            }
        }
        let (encoded, _, _) = encoding_rs::WINDOWS_1252.encode(&text);
        let bytes = encoded.into_owned(); // Vec<u8>: encode() returns bytes
        let lossless = encoding_rs::WINDOWS_1252.decode(&bytes).0.into_owned() == text;
        lossless && std::str::from_utf8(&bytes).is_err()
    }

    fn arb_entry(id: u32) -> impl Strategy<Value = PumpEntry> {
        (
            // First group: the entry's data fields.
            (
                "[[:alnum:] ]{0,40}",
                "[[:alnum:] ]{0,40}",
                proptest::option::of("[A-Za-z ]{1,20}"), // manufacturer
                arb_curve(),
                proptest::option::of(0.0f64..10.0),
                proptest::option::of(0.0f64..500.0),
                "[[:alnum:] ]{0,60}",
                0u32..8,
                (0.0f64..5000.0, 0.0f64..40.0),
                proptest::collection::vec(("[a-z_]{1,8}", "[ -]{0,12}"), 0..3),
            ),
            // Second group: the provenance layout bits.
            (
                proptest::sample::select(vec![NumberStyle::Unpadded, NumberStyle::Padded]),
                proptest::option::of(proptest::collection::vec("[A-Za-z_0-9]{1,8}", 0..12)),
                0usize..4,
                proptest::option::of("[ -]{0,30}"),
            ),
        )
            .prop_map(
                move |(
                    (
                        notes,
                        approval,
                        manufacturer,
                        curve,
                        npsh_m,
                        power_kw,
                        model_str,
                        group_nr,
                        duty_point,
                        raw_fields,
                    ),
                    (number_style, key_order, blank_lines_before, source),
                )| {
                    // The legacy format stores two decimals; quantise so a
                    // legacy round-trip can be exact (JSON stays exact for
                    // any f64, but the legacy test quantises here).
                    let q2 = |v: f64| (v * 100.0).round() / 100.0;
                    // Legacy units → SI via the same `point()` boundary
                    // conversion `pump_file::read` uses.
                    let curve: Vec<PumpCurvePoint> = curve
                        .into_iter()
                        .map(|(q, p)| point(q2(q), q2(p)))
                        .collect();
                    let duty_point = point(q2(duty_point.0), q2(duty_point.1));
                    let mut entry = PumpEntry::new(id, notes, curve);
                    entry.approval = approval;
                    entry.manufacturer = manufacturer;
                    entry.npsh_m = npsh_m.map(Length::from_m);
                    entry.power_kw = power_kw;
                    entry.model = Some(model_str);
                    entry.speed_rpm = Some(1450.0);
                    entry.group_nr = group_nr;
                    entry.duty_point = duty_point;
                    entry.raw_fields = raw_fields;
                    entry.provenance = Provenance {
                        source,
                        section_index: Some(id as usize),
                        number_style,
                        blank_lines_before,
                        key_order,
                        numeric_text: None,
                    };
                    entry
                },
            )
    }

    fn arb_catalog() -> impl Strategy<Value = PumpCatalog> {
        (
            proptest::sample::select(vec![Dialect::Legacy, Dialect::Spaced]),
            proptest::sample::select(vec![Encoding::Cp1252, Encoding::Utf8, Encoding::Utf8Bom]),
            proptest::sample::select(vec![LineEnding::CrLf, LineEnding::Lf]),
            "[0-9.]{1,8}",
            proptest::option::of("[A-Za-z0-9-]{1,10}"),
            0usize..2000,
            0usize..4,
            0usize..4,
            proptest::collection::vec("[- äöüÄÖÜ]{0,30}", 0..6),
            proptest::collection::vec(0u32..4, 0..4),
        )
            .prop_flat_map(
                |(
                    dialect,
                    encoding,
                    line_ending,
                    version,
                    charset,
                    active_index,
                    blank_before_allgem,
                    blank_before_groups,
                    groups,
                    ids,
                )| {
                    // Unique ids derived from the strategy (JSON round-trip
                    // must not depend on validity, but ids stay distinct so
                    // the catalog also survives a legacy round-trip).
                    let unique: Vec<u32> = {
                        let mut seen = Vec::new();
                        for id in ids {
                            if !seen.contains(&id) {
                                seen.push(id);
                            }
                        }
                        seen
                    };
                    // The outer closure must stay `Fn`: keep owned copies of
                    // the moved strings for each inner invocation.
                    let version_owned = version.clone();
                    let charset_owned = charset.clone();
                    let groups_owned = groups.clone();
                    proptest::collection::vec(arb_entry(0), 0..3).prop_map(move |mut entries| {
                        for (index, entry) in entries.iter_mut().enumerate() {
                            entry.id = unique.get(index).copied().unwrap_or(index as u32 + 1000);
                        }
                        PumpCatalog {
                            dialect,
                            encoding,
                            line_ending,
                            version: version_owned.clone(),
                            charset: charset_owned.clone(),
                            active_index,
                            blank_before_allgem,
                            blank_before_groups,
                            groups: groups_owned.clone(),
                            pumps: entries,
                            groups_raw: None,
                            allgem_numeric_text: None,
                            header_lines: Vec::new(),
                            blank_lines_at_eof: 0,
                        }
                    })
                },
            )
    }

    proptest! {
        // The legacy round trip filters out catalogs the legacy format cannot hold (about three
        // in four generated ones); the default 1024 global rejects made it fail at random.
        #![proptest_config(ProptestConfig {
            max_global_rejects: 16_384,
            ..ProptestConfig::default()
        })]

        #[test]
        fn json_roundtrip_is_lossless(catalog in arb_catalog()) {
            let json = catalog.to_json().expect("to_json");
            let back = PumpCatalog::from_json(&json).expect("from_json");
            prop_assert_eq!(&catalog, &back);
        }

        #[test]
        fn legacy_roundtrip_of_valid_catalogs(catalog in arb_catalog()) {
            // Only check catalogs that are valid enough to be written as a
            // legacy file and read back identically: no error-level issues
            // and every group index resolvable.
            let issues = catalog.validate();
            prop_assume!(issues.iter().all(|i| i.severity != Severity::Error));
            // Text values must not start with a space: the dialect detector
            // reads a leading space on a text key as the v6 ` = ` separator.
            prop_assume!(!catalog.version.starts_with(' '));
            prop_assume!(catalog.charset.as_deref().map_or(true, |c| !c.starts_with(' ')));
            prop_assume!(catalog.groups.iter().all(|g| !g.starts_with(' ')));
            prop_assume!(catalog.pumps.iter().all(|p| {
                !p.notes.starts_with(' ') && !p.approval.starts_with(' ')
                    && !p.notes.contains('\n') && !p.notes.contains('\r')
                    && !p.approval.contains('\n') && !p.approval.contains('\r')
                    && !p.manufacturer.as_deref().unwrap_or("").contains('\n')
                    && !p.model.as_deref().unwrap_or("").contains('\n')
                    && p.provenance.key_order.is_none() // read() reconstructs the order from the file
                    && p.provenance.source.as_deref().map_or(true, |s| !s.contains('\n'))
            }));
            prop_assume!(catalog.groups.iter().all(|g| !g.contains('\n') && !g.contains('\r')));
            // CP1252 is content-detected: a pure-ASCII file reads back as
            // `Utf8`, so a claimed `Cp1252` catalog needs at least one
            // non-ASCII character in the bytes that get written.
            prop_assume!(
                catalog.encoding != Encoding::Cp1252 || cp1252_roundtrip_ok(&catalog)
            );
            prop_assume!(catalog.pumps.iter().all(|p| p.raw_fields.iter().all(|(k, v)| {
                !k.contains('=') && !k.contains('\n') && !k.contains('\r')
                    && !v.contains('\n') && !v.contains('\r')
                    && !k.starts_with('[')
            })));
            prop_assume!(catalog.version.find('\n').is_none() && catalog.version.find('\r').is_none());
            prop_assume!(catalog.charset.as_deref().map_or(true, |c| !c.contains('\n')));
            // Number style and layout are preserved; a legacy round-trip is
            // byte-stable in the sense read→write→read is idempotent. The
            // comparison is a *projection*: `manufacturer`/`model`/
            // `speed_rpm`/`npsh_m`/`power_kw` are not legacy columns (they
            // are documented JSON-only enrichment — `manufacturer` is even
            // re-derived from the group label on read), and `key_order` is
            // reconstructed from the file on read.
            let bytes = pump_file::write(&catalog);
            let reread = pump_file::read(&bytes).expect("re-read");
            prop_assert_eq!(catalog.dialect, reread.dialect);
            prop_assert_eq!(catalog.encoding, reread.encoding);
            prop_assert_eq!(catalog.line_ending, reread.line_ending);
            prop_assert_eq!(catalog.version, reread.version);
            prop_assert_eq!(catalog.charset, reread.charset);
            prop_assert_eq!(catalog.active_index, reread.active_index);
            prop_assert_eq!(catalog.blank_before_allgem, reread.blank_before_allgem);
            prop_assert_eq!(catalog.blank_before_groups, reread.blank_before_groups);
            prop_assert_eq!(&catalog.groups, &reread.groups);
            prop_assert_eq!(catalog.pumps.len(), reread.pumps.len());
            for (original, back) in catalog.pumps.iter().zip(reread.pumps.iter()) {
                prop_assert_eq!(original.id, back.id);
                prop_assert_eq!(&original.curve, &back.curve);
                prop_assert_eq!(&original.notes, &back.notes);
                prop_assert_eq!(&original.approval, &back.approval);
                prop_assert_eq!(original.group_nr, back.group_nr);
                prop_assert_eq!(original.duty_point, back.duty_point);
                prop_assert_eq!(&original.raw_fields, &back.raw_fields);
                prop_assert_eq!(
                    original.provenance.number_style,
                    back.provenance.number_style
                );
                prop_assert_eq!(
                    original.provenance.blank_lines_before,
                    back.provenance.blank_lines_before
                );
                prop_assert_eq!(
                    original.provenance.key_order.is_none()
                        || original.provenance.key_order == back.provenance.key_order,
                    true
                );
            }
        }
    }

    #[test]
    fn from_json_rejects_other_schema_versions() {
        let json = r#"{"schema_version": 999, "catalog": {}}"#;
        assert_eq!(
            PumpCatalog::from_json(json),
            Err(PumpError::SchemaVersion {
                found: 999,
                supported: spri_catalog::pumps::SCHEMA_VERSION,
            })
        );
        assert!(matches!(
            PumpCatalog::from_json("{}"),
            Err(PumpError::Missing { .. })
        ));
        assert!(matches!(
            PumpCatalog::from_json("not json"),
            Err(PumpError::Json(_))
        ));
    }
}

// ---------------------------------------------------------------------------
// curve_points_l_min_bar: unit conversion + truncation (pure data).
// ---------------------------------------------------------------------------

#[test]
fn curve_points_convert_to_solver_units() {
    // SI → solver units: flow m³/s → l/min, pressure Pa → bar
    // (spri-hydraulics::pump documents the solver units).
    let entry = PumpEntry::new(1, "Linear", vec![point(0.0, 4.0), point(1000.0, 2.0)]);
    let points = entry.curve_points_l_min_bar();
    assert_eq!(points.len(), 2);
    assert!((points[0].0 - 0.0).abs() < 1e-9);
    assert!((points[0].1 - 4.0).abs() < 1e-9);
    assert!((points[1].0 - 1000.0).abs() < 1e-6);
    assert!((points[1].1 - 2.0).abs() < 1e-9);
}

#[test]
fn curve_points_apply_spri_calc_truncation() {
    // The first zero flow that follows non-zero data
    // ends the curve — the trailing point is dropped before the solver sees
    // the duplicate flow 0.0.
    let entry = PumpEntry::new(
        2,
        "Ausschnitt",
        vec![point(100.0, 4.0), point(200.0, 3.0), point(0.0, 1.0)],
    );
    let points = entry.curve_points_l_min_bar();
    assert_eq!(points.len(), 2);
    assert!((points[0].0 - 100.0).abs() < 1e-6);
    assert!((points[0].1 - 4.0).abs() < 1e-9);
    assert!((points[1].0 - 200.0).abs() < 1e-6);
    assert!((points[1].1 - 3.0).abs() < 1e-9);

    // A curve with duplicate flows inside the usable range is still flagged
    // by the catalog's own validation (no hydraulics dependency needed).
    let catalog = PumpCatalog {
        pumps: vec![PumpEntry::new(
            3,
            "Doppel",
            vec![point(100.0, 4.0), point(100.0, 3.0), point(200.0, 2.0)],
        )],
        ..PumpCatalog::new()
    };
    assert!(catalog
        .validate()
        .iter()
        .any(|issue| issue.id == 3 && issue.message.contains("strictly increasing")));
}
