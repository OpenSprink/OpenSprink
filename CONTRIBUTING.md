# Contributing to Open Sprink

Thank you for helping. A few rules keep the calculation trustworthy:

* **Every change comes with a test.** A calculation change needs a test with a
  hand-calculated or published reference value; a bug fix needs a test that
  failed before the fix.
* **Cite your data.** Table values (equivalent lengths, pipe bores, valve or
  hose lengths, pump curves) must come from a published standard or a
  manufacturer's data sheet, cited next to the value (document, edition, page,
  table). Do not contribute values copied from other software's data files.
* **No private project data.** Tests and examples use synthetic networks only.
* `cargo fmt --all` and `cargo clippy --workspace --all-targets -- -D warnings`
  must be clean, and `cargo test --workspace` must pass; CI checks all three on
  Linux, Windows and macOS.

## Releases

Publishing a GitHub release builds the plugin for Linux, Windows and macOS
(x86_64 and aarch64) and attaches the files and `plugin.toml` to the release,
which is what the Open CAD Studio Plugin Manager installs.
