//! Tests for the open manufacturer data loaded by [`spri_catalog`].
//!
//! The data files and their loaders:
//!
//! * `data/pumps/<manufacturer>.json` — native pump-catalog JSON (schema 2)
//!   with a `source` object on every record; loaded by
//!   [`spri_catalog::open_pumps`].
//! * `data/premix/<manufacturer>.toml` — the small TOML subset with one
//!   `[[product]]` per fluid and a `[product.source]` table; loaded and
//!   unit-converted by [`spri_catalog::open_premix`].
//!
//! Every record must carry a public `https` source, a retrieval date and a
//! document title/revision, and the data must stay usable by the solver.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use spri_catalog::open_premix::{
    open_premix, open_premix_by_name, MODEL_MAX_SHEAR_RATE_1_S, MODEL_MIN_SHEAR_RATE_1_S,
};
use spri_catalog::open_pumps::{open_pump_catalogs, open_pumps_combined, OPEN_PUMP_FILES};
use spri_catalog::pumps::{PumpCatalog, PumpCurvePoint};
use spri_model::Severity;

/// `data/` of the `spri-catalog` crate.
fn data_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("data")
}

/// All data files directly inside `dir` with one of `extensions`, sorted.
fn data_files(dir: &Path, extensions: &[&str]) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| {
            path.extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extensions.contains(&extension))
        })
        .collect();
    files.sort();
    files
}

fn check_date(where_: &str, retrieved: &str) {
    assert!(
        retrieved.len() == 10
            && retrieved.as_bytes()[4] == b'-'
            && retrieved.as_bytes()[7] == b'-'
            && retrieved[..4]
                .chars()
                .all(|character| character.is_ascii_digit())
            && retrieved[5..7]
                .chars()
                .all(|character| character.is_ascii_digit())
            && retrieved[8..]
                .chars()
                .all(|character| character.is_ascii_digit()),
        "{where_}: retrieved is not YYYY-MM-DD: {retrieved}"
    );
}

fn check_method(where_: &str, method: &str) {
    assert!(
        matches!(method, "table" | "digitised"),
        "{where_}: method must be `table` or `digitised`, found `{method}`"
    );
}

/// No open data file may point at vendor-specific files.
#[test]
fn open_files_do_not_cite_idat() {
    for directory in ["pumps", "premix"] {
        let dir = data_dir().join(directory);
        for path in data_files(&dir, &["json", "toml"]) {
            let text = std::fs::read_to_string(&path).expect("read open data file");
            for forbidden in [
                concat!("extracted", "/"),
                "PUMPKENN",
                "premix.dat",
                "PREMIX.DAT",
            ] {
                assert!(
                    !text.contains(forbidden),
                    "{}: cites vendor data (`{forbidden}`)",
                    path.display()
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Pumps
// ---------------------------------------------------------------------------

#[test]
fn every_pump_record_loads_with_its_source() {
    let sources = open_pump_catalogs().expect("open pump data");
    assert_eq!(sources.len(), OPEN_PUMP_FILES.len());
    assert_eq!(
        sources
            .iter()
            .map(|source| source.info.manufacturer)
            .collect::<Vec<_>>(),
        vec!["KSB", "Grundfos", "Wilo", "Ebara", "SPP"]
    );

    let mut total = 0;
    let mut seen_files = BTreeSet::new();
    for source in &sources {
        seen_files.insert(source.info.file);
        assert!(
            !source.catalog.pumps.is_empty(),
            "{}: empty catalog",
            source.info.file
        );
        let errors: Vec<_> = source
            .catalog
            .validate()
            .into_iter()
            .filter(|issue| issue.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "{}: catalog validation errors: {errors:?}",
            source.info.file
        );

        for entry in &source.catalog.pumps {
            total += 1;
            let where_ = format!("{} pump {}", source.info.file, entry.id);
            let citation = entry
                .source
                .as_ref()
                .unwrap_or_else(|| panic!("{where_}: no source block"));
            assert!(
                citation.url.starts_with("https://"),
                "{where_}: source URL is not public https: {}",
                citation.url
            );
            for (key, value) in [
                ("document", &citation.document),
                ("revision", &citation.revision),
            ] {
                assert!(!value.trim().is_empty(), "{where_}: source.{key} is empty");
            }
            assert!(
                citation.page.is_some() || citation.table.is_some(),
                "{where_}: source names neither page nor table"
            );
            check_date(&where_, &citation.retrieved);
            check_method(&where_, &citation.method);

            assert!(
                entry.curve.len() >= 3,
                "{where_}: fewer than 3 curve points"
            );
        }
    }
    assert_eq!(total, 51, " published 51 pump records");
    let files_on_disk: BTreeSet<String> = data_files(&data_dir().join("pumps"), &["json"])
        .iter()
        .map(|path| {
            path.file_name()
                .expect("file name")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        seen_files
            .iter()
            .map(|file| (*file).to_string())
            .collect::<BTreeSet<_>>(),
        files_on_disk,
        "the include_str! registry must cover every pump data file"
    );
}

/// The data files name a shut-off peak; from that peak the head must fall
/// (monotone non-increasing). A few published/digitised curves are flat or
/// wiggle by less than 2 % *before* the peak — that is recorded in
/// `data/README.md` and not hidden by the loader.
#[test]
fn pump_head_falls_monotonically_after_the_shut_off_peak() {
    for source in open_pump_catalogs().expect("open pump data") {
        for entry in &source.catalog.pumps {
            let where_ = format!("{} pump {}", source.info.file, entry.id);
            assert!(
                entry.pressure_is_strictly_increasing_flow(),
                "{where_}: flow is not strictly increasing"
            );

            let points = entry.curve_points_l_min_bar();
            let peak = points
                .iter()
                .enumerate()
                .max_by(|left, right| left.1 .1.total_cmp(&right.1 .1))
                .map(|(index, _)| index)
                .expect("curve has points");
            for pair in points[peak..].windows(2) {
                assert!(
                    pair[1].1 <= pair[0].1 + 1e-9,
                    "{where_}: head rises from {} bar to {} bar after the peak",
                    pair[0].1,
                    pair[1].1
                );
            }
            // Before the peak only digitisation noise is acceptable; a real
            // rise would mean the data file names the wrong shut-off point.
            let peak_head = points[peak].1;
            for pair in points[..=peak].windows(2) {
                assert!(
                    pair[1].1 <= pair[0].1 + 0.02 * peak_head,
                    "{where_}: pre-peak head rises from {} bar to {} bar by more than 2 %",
                    pair[0].1,
                    pair[1].1
                );
            }
            let first = points.first().expect("first point").1;
            let last = points.last().expect("last point").1;
            assert!(
                last < first,
                "{where_}: head does not fall over the curve ({first} -> {last} bar)"
            );
        }
    }
}

/// Small helper on `PumpEntry` so the test expresses the solver invariant.
trait StrictlyIncreasingFlow {
    fn pressure_is_strictly_increasing_flow(&self) -> bool;
}

impl StrictlyIncreasingFlow for spri_catalog::pumps::PumpEntry {
    fn pressure_is_strictly_increasing_flow(&self) -> bool {
        let mut previous = f64::NEG_INFINITY;
        for PumpCurvePoint { flow, pressure } in &self.curve {
            if !flow.m3_s().is_finite()
                || !pressure.pa().is_finite()
                || flow.m3_s() <= previous
                || pressure.pa() <= 0.0
            {
                return false;
            }
            previous = flow.m3_s();
        }
        true
    }
}

#[test]
fn pump_json_round_trips_with_its_source() {
    for source in open_pump_catalogs().expect("open pump data") {
        let json = source.catalog.to_json().expect("serialise pump catalog");
        let back = PumpCatalog::from_json(&json).expect("parse pump catalog");
        assert_eq!(
            back, source.catalog,
            "{}: JSON round trip",
            source.info.file
        );

        for (before, after) in source.catalog.pumps.iter().zip(&back.pumps) {
            assert_eq!(
                before.source, after.source,
                "{}: source lost",
                source.info.file
            );
            let citation = after.source.as_ref().expect("source survives");
            assert!(
                json.contains(&citation.url),
                "{}: serialised JSON lacks the source URL",
                source.info.file
            );
        }
    }

    // The registry is the same data as the files on disk.
    let combined = open_pumps_combined().expect("combined open catalog");
    let disk_total: usize = OPEN_PUMP_FILES
        .iter()
        .map(|file| {
            let text = std::fs::read_to_string(data_dir().join("pumps").join(file.file))
                .expect("read pump file");
            PumpCatalog::from_json(&text)
                .expect("file parses")
                .pumps
                .len()
        })
        .sum();
    assert_eq!(combined.pumps.len(), disk_total);

    let mut ids: BTreeSet<u32> = BTreeSet::new();
    for pump in &combined.pumps {
        assert!(ids.insert(pump.id), "combined ids must be unique");
        assert!(
            pump.source.is_some(),
            "combined pump {} lost its source",
            pump.id
        );
    }
}

// ---------------------------------------------------------------------------
// Premix
// ---------------------------------------------------------------------------

#[test]
fn every_premix_record_loads_with_its_source() {
    let products = open_premix().expect("open premix data");
    assert_eq!(products.len(), 7, " published 7 products");

    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut seen_files = BTreeSet::new();
    for product in &products {
        seen_files.insert(product.file);
        let where_ = format!("{} product `{}`", product.file, product.name);
        assert!(ids.insert(product.id), "{where_}: duplicate id");
        assert!(
            names.insert(product.name.clone()),
            "{where_}: duplicate name"
        );
        assert!(!product.name.trim().is_empty(), "{where_}: empty name");
        assert!(
            (900.0..=1400.0).contains(&product.density_kg_m3),
            "{where_}: implausible density {} kg/m³",
            product.density_kg_m3
        );
        assert!(
            (0.0..=10.0).contains(&product.mixing_ratio_percent),
            "{where_}: implausible mixing ratio {} %",
            product.mixing_ratio_percent
        );
        assert!(
            product.source.url.starts_with("https://"),
            "{where_}: source URL is not https: {}",
            product.source.url
        );
        for (key, value) in [
            ("document", &product.source.document),
            ("revision", &product.source.revision),
        ] {
            assert!(!value.trim().is_empty(), "{where_}: source.{key} is empty");
        }
        check_date(&where_, &product.source.retrieved);
        check_method(&where_, &product.source.method);

        assert!(!product.points.is_empty(), "{where_}: no model points");
        for point in &product.points {
            assert!(
                point.shear_rate_1_s > 0.0
                    && point.shear_rate_1_s.is_finite()
                    && point.dynamic_viscosity_pa_s > 0.0
                    && point.dynamic_viscosity_pa_s.is_finite(),
                "{where_}: invalid point {point:?}"
            );
        }
        product
            .fluid()
            .power_law_fit()
            .unwrap_or_else(|error| panic!("{where_}: model fit failed: {error}"));
    }

    let files_on_disk: BTreeSet<String> = data_files(&data_dir().join("premix"), &["toml"])
        .iter()
        .map(|path| {
            path.file_name()
                .expect("file name")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        seen_files
            .iter()
            .map(|file| (*file).to_string())
            .collect::<BTreeSet<_>>(),
        files_on_disk,
        "the include_str! registry must cover every premix data file"
    );
}

#[test]
fn premix_conversions_match_hand_calculation_for_two_products() {
    // Kinematic -> dynamic: μ = ν [mm²/s] × 10⁻⁶ × ρ [kg/m³].
    let sthamer = open_premix_by_name("STHAMEX FXS IAF 3% F-10 #2355").expect("STHAMEX");
    let expected_sthamer: f64 = 15.0 * 1e-6 * 1020.0;
    assert!((expected_sthamer - 0.0153).abs() < 1e-15);
    for point in &sthamer.points {
        assert!(
            (point.dynamic_viscosity_pa_s - expected_sthamer).abs() < 1e-15,
            "STHAMEX: {} != {expected_sthamer}",
            point.dynamic_viscosity_pa_s
        );
    }
    assert_eq!(
        sthamer
            .points
            .iter()
            .map(|point| point.shear_rate_1_s)
            .collect::<Vec<_>>(),
        vec![MODEL_MIN_SHEAR_RATE_1_S, MODEL_MAX_SHEAR_RATE_1_S],
        "a Newtonian value without a printed shear rate uses the model anchors"
    );

    // Printed range: midpoint ν = (2 + 6) / 2 = 4 mm²/s, then the same
    // conversion with the published midpoint density 1024.5 kg/m³.
    let solberg = open_premix_by_name("ARCTIC 3% AFFF Foam Concentrate").expect("ARCTIC");
    assert_eq!(solberg.kinematic_viscosity_mm2_s_range, Some((2.0, 6.0)));
    let expected_solberg: f64 = 4.0 * 1e-6 * 1024.5;
    assert!((expected_solberg - 0.004098).abs() < 1e-15);
    for point in &solberg.points {
        assert!(
            (point.dynamic_viscosity_pa_s - expected_solberg).abs() < 1e-15,
            "ARCTIC: {} != {expected_solberg}",
            point.dynamic_viscosity_pa_s
        );
    }

    // Dynamic data needs no conversion: the published Pa·s values are used
    // as-is (Fomtec's 20 °C flow curve).
    let fomtec = open_premix_by_name("Fomtec Enviro USP").expect("Fomtec");
    assert!((fomtec.points[0].shear_rate_1_s - 10.7).abs() < 1e-12);
    assert!((fomtec.points[0].dynamic_viscosity_pa_s - 3.728).abs() < 1e-12);
    assert_eq!(
        fomtec.points.len(),
        11,
        "only the 20 °C rows are isothermal"
    );
}
