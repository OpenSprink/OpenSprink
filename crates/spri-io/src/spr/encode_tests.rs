//! Encoder tests: stream-byte and model round trips.
//!
//! Three layers:
//! 1. **template test**: the export's empty project (`spr::template`) is
//!    encoded and read back — model equality, stream equality;
//! 2. **env-gated stream test**: for every `.SPR` below the configured test
//!    directory plus both demo files, every stream's encoded bytes equal the
//!    original stream bytes exactly;
//! 3. **env-gated file test**: `read_bytes(write_bytes(read(f)))` equals
//!    `read(f)` for every input file.
//!
//! Input files are only ever *read*; re-encoded buffers stay in memory and
//! are never written next to the originals.

use std::io::Read;
use std::path::{Path, PathBuf};

use super::model::StreamKind;
use super::{write_bytes, SprFile};

/// The test directory from the environment, or `None` when unset/not a dir.
fn env_dir(name: &str) -> Option<PathBuf> {
    let value = std::env::var_os(name)?;
    let path = PathBuf::from(value);
    path.is_dir().then_some(path)
}

/// Recursively collects `.SPR` files (case-insensitive) under `dir`, sorted.
fn collect_spr_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            collect_spr_files(&p, out);
        } else if p
            .extension()
            .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("spr"))
        {
            out.push(p);
        }
    }
}

/// Optional demo files shipped beside a test corpus.
fn demo_files(root: &Path) -> Vec<PathBuf> {
    let dir = root.join("spr/demos");
    ["demo1.SPR", "demo2.SPR"]
        .iter()
        .map(|n| dir.join(n))
        .filter(|p| p.is_file())
        .collect()
}

/// Offset of the first differing byte, or `None` when `a == b`.
fn first_diff(a: &[u8], b: &[u8]) -> Option<usize> {
    let common = a.len().min(b.len());
    (0..common)
        .find(|&i| a[i] != b[i])
        .or(if a.len() == b.len() {
            None
        } else {
            Some(common)
        })
}

/// Head of `data` at `offset` as space-separated hex (at most 8 bytes), for
/// failure messages.
fn hex_at(data: &[u8], offset: usize) -> String {
    let end = (offset + 8).min(data.len());
    data[offset.min(data.len())..end]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reads the raw payload of every stream in `path` (the encoder's yardstick:
/// the bytes the decoder consumed).
fn original_streams(path: &Path) -> Vec<(String, Vec<u8>)> {
    let mut cfb = cfb::CompoundFile::open(std::fs::File::open(path).expect("open SPR"))
        .expect("open CFB container");
    // Collect the paths first: `walk()` borrows the container, `open_stream`
    // needs it mutably.
    let keys: Vec<String> = cfb
        .walk()
        .filter(|e| e.is_stream())
        .map(|e| {
            e.path()
                .components()
                .filter_map(|c| match c {
                    std::path::Component::Normal(s) => s.to_str(),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/")
        })
        .collect();
    let mut out = Vec::new();
    for key in keys {
        let mut stream = cfb.open_stream(&key).expect("open stream");
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).expect("read stream");
        out.push((key, buf));
    }
    out
}

/// Re-encodes every project stream of `file` and compares it with the
/// original bytes of the same stream in `path`; also verifies the root
/// `Contents` stream (which the typed model keeps outside `projects`).
///
/// Returns `(project streams compared, streams that matched)`; mismatches are
/// appended to `failures`.
fn compare_streams(path: &Path, file: &SprFile, failures: &mut Vec<String>) -> (usize, usize) {
    let originals = original_streams(path);
    let (mut total, mut exact) = (0usize, 0usize);
    for project in &file.projects {
        for ps in &project.streams {
            total += 1;
            let encoded =
                match super::encode::encode_stream(&ps.kind, project.file_version, &ps.path) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        failures.push(format!("{path:?}: {}: encode error: {e}", ps.path));
                        continue;
                    }
                };
            let Some((_, original)) = originals.iter().find(|(key, _)| *key == ps.path) else {
                failures.push(format!(
                    "{path:?}: {}: stream not found in the original container",
                    ps.path
                ));
                continue;
            };
            match first_diff(&encoded, original) {
                None => exact += 1,
                Some(off) => failures.push(format!(
                    "{path:?}: {}: first difference at offset {off} \
                     (lengths encoded {} / original {}; byte encoded {:02x?} / original {:02x?} \
                     — hex encoded {:?}, original {:?})",
                    ps.path,
                    encoded.len(),
                    original.len(),
                    encoded.get(off).copied(),
                    original.get(off).copied(),
                    hex_at(&encoded, off),
                    hex_at(original, off),
                )),
            }
        }
    }

    // Root `Contents`: present or absent exactly as in the model, and empty.
    match (
        &file.root_contents,
        originals.iter().find(|(key, _)| key == "Contents"),
    ) {
        (None, None) => {}
        (Some(_), Some((_, data))) if data.is_empty() => {}
        (Some(_), Some((_, data))) => failures.push(format!(
            "{path:?}: Contents: model says empty but the container has {} bytes",
            data.len()
        )),
        (Some(_), None) => failures.push(format!(
            "{path:?}: model has root Contents, container has none"
        )),
        (None, Some(_)) => failures.push(format!(
            "{path:?}: container has root Contents, model has none"
        )),
    }
    (total, exact)
}

/// Template test: the export's empty project survives encode + decode with the
/// same model and byte-identical streams.
#[test]
fn template_round_trip() {
    let first = super::template::empty_project();
    let bytes = write_bytes(&first).expect("encode the template");
    let second = super::read_bytes(&bytes).expect("decode the re-encoded template");
    assert_eq!(first, second, "template model changed after round trip");
    // CFB v3 header: magic, minor/major version (3), 512-byte sector shift.
    assert_eq!(
        &bytes[..8],
        &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1],
        "not an OLE/CFB file"
    );
    assert_eq!(
        u16::from_le_bytes([bytes[26], bytes[27]]),
        3,
        "CFB version is not 3"
    );
    assert_eq!(bytes.len() % 512, 0, "CFB v3 output not sector-aligned");
    // The public path-writing API must produce the same model, and the written
    // file's stream bytes must match the model's encoding.
    let tmp = std::env::temp_dir().join(format!("spri-io-spr-encode-{}.SPR", std::process::id()));
    super::write(&tmp, &first).expect("write template copy");
    let mut failures = Vec::new();
    let (streams, exact) = compare_streams(&tmp, &first, &mut failures);
    let third = super::read(&tmp).expect("decode written template copy");
    let _ = std::fs::remove_file(&tmp);
    assert!(
        failures.is_empty(),
        "template stream mismatch:\n{}",
        failures.join("\n")
    );
    assert_eq!(streams, exact, "not every template stream matched");
    assert_eq!(
        first, third,
        "written copy does not decode to the same model"
    );

    eprintln!(
        "template round trip: {streams}/{streams} streams stream-exact, model-equal, {} bytes",
        bytes.len()
    );
}

/// Clears the decoded stream-length fields: `size` is a decode artifact (the
/// length of the bytes that were read), not a wire field, so a model whose
/// values changed cannot keep the old sizes. The encoder ignores `size`.
fn zero_sizes(file: &mut SprFile) {
    for project in &mut file.projects {
        for ps in &mut project.streams {
            match &mut ps.kind {
                StreamKind::Contents(_) | StreamKind::Empty => {}
                StreamKind::Version(s) => s.size = 0,
                StreamKind::Projektdaten(s) => s.size = 0,
                StreamKind::Stempelfeld(s) => s.size = 0,
                StreamKind::Schutz(s) => s.size = 0,
                StreamKind::Sprinkler(s) => s.size = 0,
                StreamKind::ExtElem(s) => s.size = 0,
                StreamKind::PipeList(s) => s.size = 0,
                StreamKind::Kennungen(s) => s.size = 0,
                StreamKind::Druckseiten(s) => s.size = 0,
                StreamKind::Berechnung(s) => s.size = 0,
            }
        }
    }
}

/// A model whose values were **changed** after decoding re-encodes to those
/// changed values (the encoder reads the model, it does not replay remembered
/// bytes). Covers all 13 section kinds of a representative project.
#[test]
fn mutated_model_round_trips() {
    let mut file = super::template::empty_project();
    let mut seen = Vec::new();
    for project in &mut file.projects {
        for ps in &mut project.streams {
            let kind = match &mut ps.kind {
                StreamKind::Version(s) => {
                    s.version_text = "4.25 (test)".to_string();
                    "Version"
                }
                StreamKind::Projektdaten(s) => {
                    s.proj.project_number = "TEST-42".to_string();
                    s.proj.operator = "Example Operator GmbH".to_string();
                    s.proj.unknown_obj_0x98 = 7;
                    if let Some(g) = s.gittmax.as_mut() {
                        g.min_water_density_mm_per_min = 12.5;
                    }
                    if let Some(t) = s.tail.as_mut() {
                        if let Some(row) = t.rows.first_mut() {
                            row.unknown_d1 = 1.25;
                        }
                    }
                    "Projektdaten"
                }
                StreamKind::Stempelfeld(s) => {
                    s.unknown_double_0x58 = 42.0;
                    "Stempelfeld"
                }
                StreamKind::Schutz(s) => {
                    if let Some(row) = s.rows.first_mut() {
                        row.design_area_m2 = 260.0;
                    }
                    "Schutz"
                }
                StreamKind::Sprinkler(s) => {
                    if let Some(rec) = s.records.first_mut() {
                        rec.name = "S9".to_string();
                        rec.design_area_m2 = 12.5;
                        rec.label = Some("Sprinkler S9 Test".to_string());
                    }
                    "Sprinkler"
                }
                StreamKind::ExtElem(s) => {
                    s.list_field1 = 0;
                    "ExtElem"
                }
                StreamKind::PipeList(s) => {
                    s.list_field1 = 11;
                    if let Some(pipe) = s.pipes.first_mut() {
                        pipe.element_name = "R99".to_string();
                        pipe.c_wert = 130.0;
                        if let Some(seg) = pipe.sub_pipes.first_mut() {
                            seg.length_m = 4.5;
                            seg.total_length_m = 4.75;
                            seg.dn = 32;
                            seg.elbow_count = 2;
                        }
                    }
                    "PipeList"
                }
                StreamKind::Kennungen(s) => {
                    if let Some(text) = s.strings.first_mut() {
                        *text = "Ausgabe-Protokolle (Test):".to_string();
                    }
                    if let Some(flag) = s.flags.first_mut() {
                        *flag = 3;
                    }
                    "Kennungen"
                }
                StreamKind::Druckseiten(_) => "Druckseiten",
                StreamKind::Berechnung(s) => {
                    s.unknown_double_0x1e8 = 0.75;
                    if let Some(row) = s.rows.first_mut() {
                        row.s1 = "R 1- 1".to_string();
                        row.length_m = 3.25;
                        row.c_wert = Some(120.0);
                    }
                    "Berechnung"
                }
                StreamKind::Contents(_) => "Contents",
                StreamKind::Empty => "Empty",
            };
            if !seen.contains(&kind) {
                seen.push(kind);
            }
        }
    }
    for expected in [
        "Version",
        "Projektdaten",
        "Stempelfeld",
        "Schutz",
        "Sprinkler",
        "ExtElem",
        "PipeList",
        "Kennungen",
        "Berechnung",
    ] {
        assert!(
            seen.contains(&expected),
            "fixture lacks a {expected} stream (seen: {seen:?})"
        );
    }

    let bytes = write_bytes(&file).expect("encode mutated template");
    let mut back = super::read_bytes(&bytes).expect("decode mutated template");
    // `size` is the decoded stream length; changed values change it.
    zero_sizes(&mut file);
    zero_sizes(&mut back);
    assert_eq!(file, back, "mutated model not preserved by write+read");

    // Spot checks: the mutated values survive as typed values.
    let proj = &back.projects[0];
    let StreamKind::Projektdaten(pd) = &proj.stream_by_name("Projektdaten").expect("stream").kind
    else {
        panic!("Projektdaten is not a Projektdaten stream")
    };
    assert_eq!(pd.proj.project_number, "TEST-42");
    assert_eq!(pd.proj.operator, "Example Operator GmbH");
}

/// Env-gated: every stream of every input file re-encodes byte-exactly.
#[test]
fn corpus_stream_round_trip() {
    let Some(samples) = env_dir("SPRI_TEST_CORPUS") else {
        eprintln!("skipping encoder corpus test: SPRI_TEST_CORPUS is not set");
        return;
    };
    let root = samples.parent().unwrap_or(&samples).to_path_buf();
    let mut files = Vec::new();
    collect_spr_files(&samples.join("spr"), &mut files);
    files.extend(demo_files(&root));

    let (mut streams, mut exact_streams, mut contents) = (0usize, 0usize, 0usize);
    let mut failures = Vec::new();
    for f in &files {
        let file = match super::read(f) {
            Ok(file) => file,
            Err(e) => {
                failures.push(format!("{}: decode error: {e}", f.display()));
                continue;
            }
        };
        contents += usize::from(file.root_contents.is_some());
        let (total, exact) = compare_streams(f, &file, &mut failures);
        streams += total;
        exact_streams += exact;
    }
    assert!(
        failures.is_empty(),
        "{} stream(s) differ ({} of {streams} exact):\n{}",
        failures.len(),
        exact_streams,
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(exact_streams, streams);
    eprintln!(
        "encoder stream round trip: {exact_streams}/{streams} project streams byte-exact + \
         {contents} root Contents streams verified, across {} files",
        files.len()
    );
}

/// Env-gated: `read_bytes(write_bytes(read(f))) == read(f)` for every file.
#[test]
fn corpus_file_round_trip() {
    let Some(samples) = env_dir("SPRI_TEST_CORPUS") else {
        eprintln!("skipping encoder file test: SPRI_TEST_CORPUS is not set");
        return;
    };
    let root = samples.parent().unwrap_or(&samples).to_path_buf();
    let mut files = Vec::new();
    collect_spr_files(&samples.join("spr"), &mut files);
    files.extend(demo_files(&root));

    let mut failures = Vec::new();
    let mut ok = 0usize;
    for f in &files {
        let first = match super::read(f) {
            Ok(file) => file,
            Err(e) => {
                failures.push(format!("{}: decode error: {e}", f.display()));
                continue;
            }
        };
        let bytes = match write_bytes(&first) {
            Ok(bytes) => bytes,
            Err(e) => {
                failures.push(format!("{}: encode error: {e}", f.display()));
                continue;
            }
        };
        match super::read_bytes(&bytes) {
            Ok(second) if second == first => ok += 1,
            Ok(second) => failures.push(format!(
                "{}: model differs after round trip (first project {:?}, \
                 {} vs {} streams)",
                f.display(),
                first.projects.first().map(|p| p.name.as_str()),
                first.projects.first().map_or(0, |p| p.streams.len()),
                second.projects.first().map_or(0, |p| p.streams.len()),
            )),
            Err(e) => failures.push(format!("{}: re-decode error: {e}", f.display())),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} files failed the model round trip:\n{}",
        failures.len(),
        files.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(ok, files.len());
    eprintln!(
        "encoder file round trip: {ok}/{} files model-equal after write+read",
        files.len()
    );
}

/// Unit test of the primitive escapes: `st`/`count16`/class frames produce
/// exactly the byte forms the reader accepts.
#[test]
fn writer_primitives_mirror_reader() {
    use super::writer::Writer;

    // MFC string escapes: 0xFF + WORD, 0xFF + 0xFFFF + DWORD.
    let mut w = Writer::new("<test>");
    w.st("").unwrap();
    w.st("abc").unwrap();
    let long = "x".repeat(300);
    w.st(&long).unwrap();
    let very_long = "y".repeat(0xFFFE);
    w.st(&very_long).unwrap();
    let bytes = w.finish();
    assert_eq!(&bytes[..1], &[0x00]);
    assert_eq!(&bytes[1..5], &[0x03, b'a', b'b', b'c']);
    assert_eq!(bytes[5], 0xFF);
    assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 300);
    let tail = &bytes[8 + 300..];
    assert_eq!(&tail[..3], &[0xFF, 0xFF, 0xFF]);
    assert_eq!(
        u32::from_le_bytes([tail[3], tail[4], tail[5], tail[6]]),
        0xFFFE
    );

    // MFC counts: WORD, 0xFFFF + DWORD above the escape threshold.
    let mut w = Writer::new("<test>");
    w.count16(3);
    w.count16(0xFFFF);
    w.count16(0x1_0000);
    let bytes = w.finish();
    assert_eq!(&bytes[..2], &[3, 0]);
    assert_eq!(&bytes[2..4], &[0xFF, 0xFF]);
    assert_eq!(
        u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        0xFFFF
    );
    assert_eq!(&bytes[8..10], &[0xFF, 0xFF]);
    assert_eq!(
        u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]),
        0x1_0000
    );

    // Class map: first class → FFFF frame, second → index 3 (the reader's
    // index 2 back-fill), then 1 and 3 for repeats.
    let mut w = Writer::new("<test>");
    w.record_frame("CRohrObj").unwrap();
    w.record_frame("CSubRohr").unwrap();
    w.record_frame("CRohrObj").unwrap();
    w.record_frame("CSubRohr").unwrap();
    let bytes = w.finish();
    let ids = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect::<Vec<_>>();
    assert_eq!(ids[0], 0xFFFF);
    assert_eq!(ids[1], 0);
    assert_eq!(ids[2], 8); // nameLen("CRohrObj")
    assert_eq!(ids[7], 0xFFFF); // second class: full frame again
    assert_eq!(ids[9], 8); // nameLen("CSubRohr")
    assert_eq!(ids[14], 0x8001); // CRohrObj repeat → index 1
    assert_eq!(ids[15], 0x8003); // CSubRohr repeat → index 3 (idx 2 skipped)

    // Read everything back with the real `Reader`: the escapes are the ones
    // the decoder accepts, not just plausible bytes.
    use super::reader::Reader;
    let cases = vec![
        String::new(),
        "abc".to_string(),
        "Äquivalentlängen".to_string(),
        "x".repeat(300),
        "y".repeat(0xFFFE),
    ];
    for text in &cases {
        let mut w = Writer::new("<test>");
        w.st(text).unwrap();
        let bytes = w.finish();
        let mut r = Reader::new("<test>", &bytes, false);
        assert_eq!(&r.st("s").unwrap(), text);
        assert!(
            r.is_eof(),
            "string escape left bytes unread for len {}",
            text.len()
        );
    }
    let mut w = Writer::new("<test>");
    w.count16(3);
    w.count16(0xFFFF);
    w.count16(0x1_0000);
    let bytes = w.finish();
    let mut r = Reader::new("<test>", &bytes, false);
    assert_eq!(r.count16("c").unwrap(), 3);
    assert_eq!(r.count16("c").unwrap(), 0xFFFF);
    assert_eq!(r.count16("c").unwrap(), 0x1_0000);
    assert!(r.is_eof());
}

/// Unit test: a string CP1252 cannot represent is rejected, not substituted.
#[test]
fn writer_rejects_unencodable_strings() {
    use super::writer::Writer;

    let mut w = Writer::new("PROJEKTE/PROJEKT 1/VERSION/Version");
    let err = w.st("project \u{1F600}").unwrap_err();
    assert!(
        matches!(err, super::SprError::StringNotEncodable { .. }),
        "expected StringNotEncodable, got {err}"
    );
}
