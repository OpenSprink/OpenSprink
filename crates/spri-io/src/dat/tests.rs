//! Tests for `spri-io::dat`.
//!
//! * synthetic unit tests — one per record type, built from made-up values
//!   (never from external project files);
//! * one env-gated test over real exchange sets, skipped with a message when
//!   the test directory is unset.
//!
//! The synthetic fixtures follow the *shape* the format describes; their
//! values are invented. The real-file test is what proves byte-exact
//! reproduction of `%10.3lf`-style formatting, CP850 text and CRLF endings.

use super::sprink;
use super::*;

// ---------------------------------------------------------------------------
// Synthetic record lines (invented values, format-exact shape)
// ---------------------------------------------------------------------------

/// Format A, 93 characters (tail-less older variant).
const A_LINE: &str =
    "   5    7 P1                         110.50   1.250      1     0 25 *   2.500R  42 3    3.750";
/// Format A with the newer tail (103 characters).
const A523_LINE: &str = "   5    7 P1                         110.50   1.250      1     0 25 *   2.500R  42 3    3.750          ";
/// Format B (Zuleitung stub), 93 characters, forced `*` marker.
const B_LINE: &str =
    "  14  164 P1                         120.00   0.000      0     0 20 *   0.000R   1 1    0.000";
/// Format C with the water field filled, 98 characters.
const CW_LINE: &str = "   9   10 P1       612.4             120.00  -2.500      0     0150     4.125Z   7 2    5.000    0";
/// Format C without water, 98 characters.
const C_LINE: &str = "  11   12 P1                         120.00   0.200      0     0 25     1.500F   3 1    1.500    0";
/// Format C with the newer tail (100 characters).
const C523_LINE: &str = "  11   12 P1                         120.00   0.200      0     0 25     1.500F   3 1    1.500    0  ";
/// Format D zero stub, 84 characters.
const D_LINE: &str =
    "  99   98 P1                           0.00   0.500      0     0  0     0.000    0 0";
/// Format E sprinkler record with a curve name (87 characters).
const S_LINE: &str =
    "  42 5007 S  9     -96.2   80.00  1.750   0  25                             5007 Pumpe1";
/// Format E sprinkler record with an empty curve name (81 characters).
const SL_LINE: &str =
    "  43 5008 S 10    -115.2   63.00  2.000   1  20                             5008 ";

fn chars(line: &str) -> Vec<char> {
    line.chars().collect()
}

/// Encodes the lines as a real file would: CP850 (the code page of the known
/// `FormSt.dat`/`Rohre.dat`) with CRLF after every line — the files are all
/// Windows text-mode output.
fn file_bytes(lines: &[&str]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for line in lines {
        bytes.extend_from_slice(&encode_text(line, Encoding::Cp850).unwrap());
        bytes.extend_from_slice(b"\r\n");
    }
    bytes
}

// ---------------------------------------------------------------------------
// Pipe / sprinkler record unit tests
// ---------------------------------------------------------------------------

#[test]
fn parses_and_rewrites_format_a() {
    let parsed = sprink::parse_pipe(&chars(A_LINE), 33, Some(SprinkVariant::V2009)).unwrap();
    assert_eq!(parsed.kind, PipeKind::Branch);
    assert_eq!(parsed.start_node, 5);
    assert_eq!(parsed.end_node, 7);
    assert_eq!(parsed.water_l_min, None);
    assert_eq!(parsed.c_value, 110.5);
    assert_eq!(parsed.z_end_m, 1.25);
    assert_eq!(parsed.fitting_packed1, 1);
    assert_eq!(parsed.fitting_packed2, 0);
    assert_eq!(parsed.dn, 25);
    assert!(parsed.sprinkler_marker);
    assert_eq!(parsed.len3d_m, 2.5);
    assert_eq!(parsed.nummer, 42);
    assert_eq!(parsed.unter_nummer, 3);
    assert_eq!(parsed.total_len_m, 3.75);
    assert_eq!(parsed.fitting_type_id, 0);
    assert_eq!(parsed.kennung(), "R 42-3");
    assert_eq!(parsed.kind.v5_role_id(), 2);
    assert_eq!(sprink::format_pipe(&parsed, SprinkVariant::V2009), A_LINE);
}

#[test]
fn parses_and_rewrites_format_a_v523_tail() {
    let parsed = sprink::parse_pipe(&chars(A523_LINE), 33, Some(SprinkVariant::V523)).unwrap();
    assert_eq!(parsed.kind, PipeKind::Branch);
    assert_eq!(sprink::format_pipe(&parsed, SprinkVariant::V523), A523_LINE);
}

#[test]
fn parses_and_rewrites_format_b_supply_stub() {
    // In a newer file every format-A record carries the 103-char tail, so a
    // 93-char `R` record is a format-B stub (the older writer wrote no
    // format B at all).
    let parsed = sprink::parse_pipe(&chars(B_LINE), 33, Some(SprinkVariant::V523)).unwrap();
    assert_eq!(parsed.kind, PipeKind::SupplyStub);
    assert_eq!(parsed.dn, 20);
    assert!(parsed.sprinkler_marker);
    // Format B has no tail (12 conversions) in either generation.
    assert_eq!(sprink::format_pipe(&parsed, SprinkVariant::V523), B_LINE);
    assert_eq!(sprink::format_pipe(&parsed, SprinkVariant::V2009), B_LINE);
}

#[test]
fn parses_and_rewrites_format_c_with_water() {
    let parsed = sprink::parse_pipe(&chars(CW_LINE), 40, Some(SprinkVariant::V2009)).unwrap();
    assert_eq!(parsed.kind, PipeKind::Regular(RegularRole::Zuleitung));
    assert_eq!(parsed.water_l_min, Some(612.4));
    assert_eq!(parsed.c_value, 120.0);
    assert_eq!(parsed.z_end_m, -2.5);
    assert_eq!(parsed.dn, 150);
    assert_eq!(parsed.len3d_m, 4.125);
    assert_eq!(parsed.nummer, 7);
    assert_eq!(parsed.unter_nummer, 2);
    assert_eq!(parsed.total_len_m, 5.0);
    assert_eq!(parsed.fitting_type_id, 0);
    assert_eq!(parsed.kind.v5_role_id(), 6);
    assert_eq!(sprink::format_pipe(&parsed, SprinkVariant::V2009), CW_LINE);
}

#[test]
fn parses_and_rewrites_format_c_v523_tail() {
    let parsed = sprink::parse_pipe(&chars(C523_LINE), 40, Some(SprinkVariant::V523)).unwrap();
    assert_eq!(parsed.kind, PipeKind::Regular(RegularRole::FallSteigrohr));
    assert_eq!(parsed.water_l_min, None);
    assert_eq!(sprink::format_pipe(&parsed, SprinkVariant::V523), C523_LINE);
}

#[test]
fn parses_and_rewrites_format_d_stub() {
    let parsed = sprink::parse_pipe(&chars(D_LINE), 60, Some(SprinkVariant::V2009)).unwrap();
    assert_eq!(parsed.kind, PipeKind::Stub);
    assert_eq!(parsed.start_node, 99);
    assert_eq!(parsed.end_node, 98);
    assert_eq!(parsed.dn, 0);
    assert_eq!(parsed.c_value, 0.0);
    assert_eq!(parsed.z_end_m, 0.5);
    assert_eq!(parsed.nummer, 0);
    assert_eq!(parsed.unter_nummer, 0);
    assert_eq!(parsed.kind.v5_role_id(), 0);
    assert_eq!(sprink::format_pipe(&parsed, SprinkVariant::V2009), D_LINE);
}

#[test]
fn unpacks_fitting_counts_like_the_exchange_format() {
    // packed1 = cnt(6/7/10)·10000 + cnt3·100 + cnt2, packed2 = cnt1·10000 + cnt5·100 + cnt4
    let mut parsed = sprink::parse_pipe(&chars(C_LINE), 40, Some(SprinkVariant::V2009)).unwrap();
    parsed.fitting_packed1 = 2 * 10_000 + 3 * 100 + 4;
    parsed.fitting_packed2 = 10_000 + 5 * 100 + 6; // type 1 = 1, type 5 = 5, type 4 = 6
    assert_eq!(parsed.fitting_counts(), (1, 4, 3, 6, 5, 2));
    assert_eq!(parsed.fitting_total(), 21);
}

#[test]
fn parses_and_rewrites_sprinkler_records() {
    let parsed = sprink::parse_sprinkler(&chars(S_LINE), 100).unwrap();
    assert_eq!(parsed.node, 42);
    assert_eq!(parsed.internal_id, 5007);
    assert_eq!(parsed.nummer, 9);
    assert_eq!(parsed.flow_l_min, -96.2);
    assert_eq!(parsed.k_factor, 80.0);
    assert_eq!(parsed.mindestdruck_bar, 1.75);
    assert!(!parsed.lechler);
    assert_eq!(parsed.dn_zuleitung, 25);
    assert_eq!(parsed.curve_name, "Pumpe1");
    assert_eq!(sprink::format_sprinkler(&parsed), S_LINE);

    let lechler = sprink::parse_sprinkler(&chars(SL_LINE), 101).unwrap();
    assert!(lechler.lechler);
    assert_eq!(lechler.curve_name, "");
    assert_eq!(sprink::format_sprinkler(&lechler), SL_LINE);
}

#[test]
fn rejects_unknown_type_letters() {
    let line = A_LINE.replace('R', "Q");
    let error = sprink::parse_pipe(&chars(&line), 1, Some(SprinkVariant::V2009)).unwrap_err();
    assert!(error.to_string().contains("unknown type letter"), "{error}");
}

#[test]
fn rejects_records_without_a_class_marker() {
    let error = sprink::parse_record(&chars("not a record"), 1, None).unwrap_err();
    assert!(error.to_string().contains("column 10"), "{error}");
}

// ---------------------------------------------------------------------------
// Whole-file synthetic round-trips
// ---------------------------------------------------------------------------

const HEADER_2009: [&str; 32] = [
    "Version=2.01",
    "P-2009-01",        // projektnummer
    "Bauvorhaben Test", // bauvorhaben1
    "",                 // bauvorhaben2
    "",                 // bauvorhaben3
    "Objekt Nord",      // objekt
    "Gerätehalle",      // gebaeude (CP850 round-trip)
    "01.02.2009",       // datum
    "Muster",           // sachbearbeiter
    "RW",               // spruehWasserBezeichnung
    "15",               // spruehWasserGroesse
    "Lagerklasse 3",    // brandgefahr
    "Regal",            // lagergut
    "1200",             // rohrrauigkeit
    "DIN",              // rohreNachDIN
    "0",                // wassermengeFuerHydrant
    "    4    6    1    1   31     0.000",
    "     0.000     0.000     0.000     0.000     0.000",
    "    10.500    24.000    24.000    15.600     0.000",
    "   305.630     0.000     0.000     0.000     0.000",
    "     9.000     9.000     9.000     9.000     0.000",
    "   42    3    3    3    0",
    "    0    0    0    0    0",
    "    1    9    9    9    0",
    "    7    2    5    1    0",
    "     0.500     1.250     2.000     3.750     4.000",
    "    1    2    0    1    1    0     0.000     0.000",
    "  161    1    0     6.500    0",
    "", // gitter line (empty: no pumpeakt.dat when the CAD wrote the file)
    "",
    "",
    "",
];

fn synthetic_sprink_2009() -> Vec<u8> {
    let mut lines: Vec<&str> = HEADER_2009.to_vec();
    lines.extend([A_LINE, CW_LINE, C_LINE, D_LINE, S_LINE, SL_LINE]);
    file_bytes(&lines)
}

#[test]
fn corrupt_version_text_is_an_error_not_an_ancient_file() {
    // The old `i32::MIN` sentinel made garbage look like a pre-2.00 file.
    // Invalid text must report a malformed version instead.
    let mut parsed = SprinkDat::parse(&synthetic_sprink_2009()).unwrap();
    parsed.version = "not-a-version".to_string();
    let error = parsed.version_x100().expect_err("must reject");
    assert!(error.to_string().contains("version"), "{error}");
    parsed.version = "NaN".to_string();
    assert!(parsed.version_x100().is_err());
}

#[test]
fn corrupt_numeric_field_is_reported_and_kept_atof_compatible() {
    // A non-numeric length field still reads as 0.0 (atof), but the parser
    // records a diagnostic instead of staying silent.
    let mut line: Vec<char> = chars(C_LINE);
    for (index, ch) in "abcdefgh".chars().enumerate() {
        line[69 + index] = ch;
    }
    let bad: String = line.into_iter().collect();
    let mut lines: Vec<&str> = HEADER_2009.to_vec();
    lines.extend([A_LINE, bad.as_str(), S_LINE]);
    let parsed = SprinkDat::parse(&file_bytes(&lines)).expect("parse");
    let pipe = parsed.pipes().nth(1).expect("corrupt pipe");
    assert_eq!(pipe.len3d_m, 0.0, "atof compatibility");
    assert!(
        parsed
            .field_diagnostics
            .iter()
            .any(|note| note.contains("len3d_m") && note.contains("not numeric")),
        "{:?}",
        parsed.field_diagnostics
    );
}

#[test]
fn round_trips_a_whole_sprink_dat_2009() {
    let bytes = synthetic_sprink_2009();
    let parsed = SprinkDat::parse(&bytes).unwrap();
    assert_eq!(parsed.variant, SprinkVariant::V2009);
    assert_eq!(parsed.version, "2.01");
    assert_eq!(parsed.version_x100().expect("version"), 201);
    assert_eq!(parsed.project.gebaeude, "Gerätehalle");
    assert_eq!(parsed.project.rohrrauigkeit, "1200");
    assert_eq!(parsed.line17.pumpen_kennlinie, 31);
    assert_eq!(parsed.line17.rohr_nr_hydrant, 4);
    assert_eq!(parsed.regelschutz.lagerhoehen_m.regalschutz1, 0.0);
    assert_eq!(
        parsed
            .regelschutz
            .wasser_beaufschlagung_l_min_m2
            .regalschutz1,
        24.0
    );
    assert_eq!(
        parsed.regelschutz.anz_sprinkler_in_wirkflaeche.deckenschutz,
        42
    );
    assert_eq!(parsed.regelschutz.max_sprinkler_abstand_m.regalschutz4, 4.0);
    assert_eq!(parsed.line27.anlagenart, 1);
    assert_eq!(parsed.line27.conversion_table_id, 2);
    assert_eq!(parsed.line27.legacy_field3, 0);
    assert_eq!(parsed.line27.fluid_dichte, 0.0);
    assert_eq!(parsed.key_node.feeding_point, 161);
    assert_eq!(parsed.key_node.berechnungsart_plus1, 1);
    assert_eq!(parsed.key_node.key_node_index, Some(0));
    assert_eq!(parsed.key_node.pump_pressure_bar, 6.5);
    assert_eq!(parsed.key_node.valve_or_nearest_pipe, None);
    assert_eq!(parsed.key_node.mode_flag, None);
    assert!(parsed.gitter_line.is_empty());
    assert_eq!(parsed.records.len(), 6);
    assert_eq!(parsed.sprinklers().count(), 2);
    assert_eq!(
        parsed.to_bytes().unwrap(),
        bytes,
        "2009 Sprink.dat must round-trip byte for byte"
    );
}

#[test]
fn round_trips_a_v6_method_line_with_premix_id() {
    // The later revision writes `Method` in field 6 (0/1/2) and adds the
    // premix id as field 9 at column 50. All three methods and the id must
    // survive a parse → write → parse cycle.
    for (method, text) in [(0, "0"), (1, "1"), (2, "2")] {
        let mut lines: Vec<&str> = HEADER_2009.to_vec();
        // 55 characters: eight 50-column fields plus the premix id at col 50.
        lines[26] = match method {
            2 => "    1    2    0    1    1    2     0.000     0.000   13",
            1 => "    1    2    0    1    1    1   998.200     1.306   13",
            _ => "    1    2    0    1    1    0  1000.000     1.566   13",
        };
        let bytes = file_bytes(&lines);
        let parsed = SprinkDat::parse(&bytes).expect(text);
        assert_eq!(parsed.line27.method(), method, "field 6 = {text}");
        assert_eq!(parsed.line27.premix_id, Some(13));
        // The 55-column line writes back with the premix id (not truncated).
        assert_eq!(parsed.to_bytes().unwrap(), bytes);
    }
}

#[test]
fn round_trips_a_whole_sprink_dat_v523() {
    let mut lines: Vec<&str> = HEADER_2009.to_vec();
    lines[27] = "  161    1    0     6.500    0    7    2"; // 7-field key-node line
    lines.extend([A523_LINE, C523_LINE, S_LINE]);
    let bytes = file_bytes(&lines);
    let parsed = SprinkDat::parse(&bytes).unwrap();
    assert_eq!(parsed.variant, SprinkVariant::V523);
    assert_eq!(parsed.key_node.valve_or_nearest_pipe, Some(7));
    assert_eq!(parsed.key_node.mode_flag, Some(2));
    assert_eq!(parsed.records.len(), 3);
    assert_eq!(parsed.to_bytes().unwrap(), bytes);
}

#[test]
fn round_trips_rohre_dat() {
    let lines = [
        "    Rohrdaten für das Projekt 99/01                     Seite 1",
        "",
        "    Bauvorhaben: Muster GmbH",
        "    Gebäude:     Halle A",
        "    Objekt:      Test",
        "",
        "     Durchmesser   Länge [m]   Kennung   Anfangsknoten   Endknoten   ",
        "         300          3.000   R 1-1             5              6     ",
        "                              R 1-2             6              7     ",
        "         150          4.125   Z 3-1             9             10     ",
    ];
    let mut bytes = file_bytes(&lines);
    bytes.push(0x0C); // the writer's form-feed page break

    let parsed = RohreDat::parse(&bytes).unwrap();
    assert_eq!(parsed.header.len(), 7);
    assert_eq!(parsed.rows.len(), 3);
    assert!(parsed.form_feed);
    assert!(parsed.rows[0].values_printed);
    assert_eq!(parsed.rows[0].dn, 300);
    assert_eq!(parsed.rows[0].length_m, 3.0);
    assert_eq!(parsed.rows[0].kennung, "R 1-1");
    assert_eq!(parsed.rows[0].start_node, 5);
    assert_eq!(parsed.rows[0].end_node, 6);
    assert!(
        !parsed.rows[1].values_printed,
        "continuation row blanks DN/len"
    );
    assert_eq!(parsed.rows[1].kennung, "R 1-2");
    assert_eq!(parsed.rows[2].dn, 150);
    assert_eq!(parsed.to_bytes().unwrap(), bytes);
}

#[test]
fn recomputes_rohre_value_suppression() {
    let mut dat = RohreDat {
        header: Vec::new(),
        rows: vec![
            RohreRow::with_values(100, 2.0, "R 1-1", 1, 2),
            RohreRow::with_values(100, 2.0, "R 1-2", 2, 3),
            RohreRow::with_values(80, 5.0, "F 2-1", 3, 4),
        ],
        form_feed: false,
    };
    dat.recompute_suppression();
    assert!(dat.rows[0].values_printed);
    assert!(!dat.rows[1].values_printed, "same (DN, len) run → blank");
    assert!(dat.rows[2].values_printed, "new (DN, len) → printed again");
}

#[test]
fn round_trips_formst_dat() {
    let lines = [
        "    Formstücksliste für das Projekt 99/01                  Seite 1",
        "",
        "    Bauvorhaben: Muster GmbH",
        "    Gebäude:     Halle A",
        "    Objekt:      Test",
        "",
        "     Anzahl          Typ         1. Durchm.  2. Durchm.  3. Durchm. ",
        "        34         Winkel            32          32           0     ",
        "         1                            0           0           0     ",
        "         2     Naßalarmventil       150          32           0     ",
    ];
    let mut bytes = file_bytes(&lines);
    bytes.push(0x0C);

    let parsed = FormStDat::parse(&bytes).unwrap();
    assert_eq!(parsed.header.len(), 7);
    assert_eq!(parsed.entries.len(), 3);
    assert!(parsed.form_feed);
    assert_eq!(parsed.entries[0].anzahl, 34);
    assert_eq!(parsed.entries[0].name, "Winkel");
    assert_eq!(parsed.entries[0].diameter1, 32);
    assert_eq!(parsed.entries[0].diameter2, 32);
    assert_eq!(parsed.entries[0].diameter3, 0);
    assert_eq!(parsed.entries[1].name, "", "empty names are legal (Q8)");
    assert_eq!(parsed.entries[2].name, "Naßalarmventil");
    assert_eq!(parsed.total_uses(), 37);
    assert_eq!(parsed.to_bytes().unwrap(), bytes);
}

#[test]
fn pads_formst_names_to_eighteen_columns() {
    // All eight display names come out 18 characters wide with the extra
    // space of an odd gap on the left.
    for (name, expected) in [
        ("Winkel", "      Winkel      "),
        ("Bogen", "       Bogen      "),
        ("T-Stück", "      T-Stück     "),
        ("Schieber", "     Schieber     "),
        ("Klappe", "      Klappe      "),
        ("Naßalarmventil", "  Naßalarmventil  "),
        ("Trockenalarmventil", "Trockenalarmventil"),
        ("Kreuzstück", "    Kreuzstück    "),
        ("", "                  "),
    ] {
        let entry = FormStEntry::new(1, name, 0, 0, 0);
        let line = entry.to_line();
        // Slice by characters: the file columns are characters, not UTF-8 bytes.
        let field: String = line.chars().skip(13).take(18).collect();
        assert_eq!(field, expected, "padding of {name:?}");
        assert_eq!(line.chars().count(), 68);
    }
}

#[test]
fn round_trips_pumpeakt_2009_single_field() {
    // The real shape: 5 bytes, no line terminator at all.
    let bytes: &[u8] = b"   31";
    let parsed = PumpeAktDat::parse(bytes).unwrap();
    assert_eq!(parsed, PumpeAktDat::Single { grid_id: 31 });
    assert_eq!(parsed.grid_id(), 31);
    assert_eq!(&parsed.to_bytes().unwrap()[..], bytes);
}

#[test]
fn round_trips_pumpeakt_v523_three_lines() {
    let curve = PumpCurveGrid {
        groups: vec![PumpCurveGroup {
            values: [12.5, 24.0, 36.5],
            indices: [3, 4],
        }],
    };
    let dat = PumpeAktDat::V523 {
        grid_id: 31,
        curve: Some(curve),
        tail_id: 2,
    };
    let bytes = dat.to_bytes().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert_eq!(
        text,
        "   31\r\n     12.50     24.00     36.50    3    4\r\n    2\r\n"
    );
    assert_eq!(PumpeAktDat::parse(&bytes).unwrap(), dat);

    // The empty-curve variant keeps an empty second line.
    let empty = PumpeAktDat::V523 {
        grid_id: 7,
        curve: None,
        tail_id: 7,
    };
    let bytes = empty.to_bytes().unwrap();
    assert_eq!(&bytes[..], b"    7\r\n\r\n    7\r\n");
    assert_eq!(PumpeAktDat::parse(&bytes).unwrap(), empty);
}

#[test]
fn round_trips_wasser_dat() {
    let bytes = file_bytes(&[
        "   1    2    -96.2     1.4773   -0.0322    1.5833",
        "   2    3     97.2     1.4770    0.0000    0.0000",
        "  96    0",
        "    6.143",
        " 6460.621",
    ]);
    let parsed = WasserDat::parse(&bytes).unwrap();
    assert_eq!(parsed.records.len(), 2);
    assert_eq!(parsed.records[0].node_a, 1);
    assert_eq!(parsed.records[0].node_b, 2);
    assert_eq!(parsed.records[0].flow_l_min, -96.2);
    assert_eq!(parsed.records[0].pressure_at_node_b_bar, 1.4773);
    assert_eq!(parsed.records[0].pressure_loss_a_to_b_bar, -0.0322);
    assert_eq!(parsed.records[0].velocity_m_s, 1.5833);
    assert_eq!(parsed.marker_node, 96);
    assert_eq!(parsed.marker_second, 0);
    assert_eq!(parsed.trailing, vec![6.143, 6460.621]);
    assert_eq!(parsed.to_bytes().unwrap(), bytes);
}

#[test]
fn round_trips_fertig_dat() {
    let bytes: &[u8] = b"Error No : 0\r\n";
    let parsed = FertigDat::parse(bytes).unwrap();
    assert_eq!(parsed.error_no, 0);
    assert!(parsed.extra_lines.is_empty());
    assert_eq!(&parsed.to_bytes().unwrap()[..], bytes);

    let negative = FertigDat::new(-1).to_bytes().unwrap();
    assert_eq!(&negative[..], b"Error No : -1\r\n");
}

#[test]
fn rejects_a_fertig_dat_without_the_error_prefix() {
    let error = FertigDat::parse(b"done\r\n").unwrap_err();
    assert!(error.to_string().contains("Error No"), "{error}");
}

// ---------------------------------------------------------------------------
// SPRINK.NEU
// ---------------------------------------------------------------------------

fn synthetic_neu() -> Vec<u8> {
    let lines = [
        // format A re-serialised with the 8-space spacer (101 chars)
        format!("{A_LINE}        "),
        // format C: spacer inserted before the %5i (106 chars)
        format!("{}        {}", &C_LINE[..93], &C_LINE[93..]),
        // format B stub: 7 spaces + "* " (102 chars)
        format!("{B_LINE}       * "),
        // format D without the prefix (one keeps none)
        D_LINE.to_string(),
        // format D with the 8-space prefix (92 chars)
        format!("        {D_LINE}"),
        // sprinkler record with the 8-space prefix (99 chars)
        format!("        {S_LINE}"),
        // the 8-space EOF line
        " ".repeat(8),
    ];
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    file_bytes(&refs)
}

#[test]
fn strips_the_sprink_neu_spacer() {
    let bytes = synthetic_neu();
    let parsed = SprinkNeu::parse(&bytes).unwrap();
    assert_eq!(parsed.records.len(), 6);
    assert_eq!(parsed.pipes().count(), 5);
    assert_eq!(parsed.sprinklers().count(), 1);
    assert_eq!(parsed.stub_count(), 2, "both format-D records");
    assert!(parsed.has_trailer());
    assert_eq!(parsed.trailer.as_deref(), Some("        "));

    let first = &parsed.records[0];
    assert_eq!(first.pipe().unwrap().kind, PipeKind::Branch);
    assert_eq!(first.pipe().unwrap().start_node, 5);
    // The prefixed sprinkler record keeps its columns after stripping.
    let sprinkler = parsed.sprinklers().next().unwrap();
    assert_eq!(sprinkler.node, 42);
    assert_eq!(sprinkler.curve_name, "Pumpe1");
    // The prefixed format-D record reads its nodes from the shifted columns.
    let stubs: Vec<_> = parsed
        .pipes()
        .filter(|p| p.kind == PipeKind::Stub)
        .collect();
    assert_eq!(stubs[0].start_node, 99);
    assert_eq!(stubs[1].start_node, 99);
}

// ---------------------------------------------------------------------------
// Error paths
// ---------------------------------------------------------------------------

#[test]
fn rejects_a_truncated_sprink_header() {
    let error = SprinkDat::parse(b"Version=2.01\r\nonly one line\r\n").unwrap_err();
    assert!(error.to_string().contains("32 lines"), "{error}");
}

#[test]
fn rejects_a_missing_version_line() {
    let mut lines: Vec<&str> = HEADER_2009.to_vec();
    lines[0] = "2.01";
    let error = SprinkDat::parse(&file_bytes(&lines)).unwrap_err();
    assert!(error.to_string().contains("Version="), "{error}");
}

#[test]
fn rejects_a_truncated_wasser_dat() {
    let error = WasserDat::parse(b"   1    2     96.2   5.0\r\n").unwrap_err();
    assert!(error.to_string().contains("expected 6 fields"), "{error}");
    let missing = WasserDat::parse(b"").unwrap_err();
    assert!(missing.to_string().contains("terminator"), "{missing}");
}

#[test]
fn rejects_unencodable_characters() {
    let mut dat = FormStDat::parse(&file_bytes(&[
        "h",
        "",
        "h",
        "h",
        "h",
        "",
        "h",
        "        34         Winkel            32          32           0     ",
    ]))
    .unwrap();
    // CP1252 `á` sits on byte 0xE1, which the reader rewrites to `ß`.
    dat.entries[0].name = "á".to_string();
    let error = dat.to_bytes().unwrap_err();
    assert!(matches!(error, DatError::Unencodable { .. }), "{error}");
}

// ---------------------------------------------------------------------------
// Env-gated test over external exchange sets
// ---------------------------------------------------------------------------

#[test]
fn synthetic_files_are_built_as_cp850() {
    // The fixtures must be real CP850 files, not UTF-8 source text.
    let bytes = file_bytes(&["ü", "ß"]);
    assert_eq!(bytes, vec![0x81, 13, 10, 0xDF, 13, 10]);
}
