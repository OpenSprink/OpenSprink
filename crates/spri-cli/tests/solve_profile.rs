//! `spri solve` uses the production profile by default and takes an explicit
//! `--profile` for comparisons.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::Command;

fn baseline() -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/data/calculation_baseline/01_hazen_williams_water.json");
    path.is_file().then_some(path)
}

fn solve_stdout(path: &PathBuf, extra: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_spri"))
        .arg("solve")
        .arg(path)
        .args(extra)
        .output()
        .expect("run spri solve");
    assert!(
        output.status.success(),
        "spri solve failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

#[test]
fn solve_defaults_to_the_plugin_profile_and_accepts_an_explicit_one() {
    let Some(path) = baseline() else {
        eprintln!("skipped: baseline project JSON is not present");
        return;
    };
    let default = solve_stdout(&path, &[]);
    assert!(
        default.contains("profile=Production"),
        "the CLI must use the plugin's profile by default:\n{default}"
    );
    assert!(!default.contains("profile=Classic2009"));

    let legacy = solve_stdout(&path, &["--profile", "classic2009"]);
    assert!(
        legacy.contains("profile=Classic2009"),
        "--profile classic2009 must restore the old rules:\n{legacy}"
    );
}
