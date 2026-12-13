# Distributing the Sprinkler plugin (OCS Plugin Manager)

`spri-ocs` is distributed **only** through the Open CAD Studio (OCS) Plugin
Manager: GitHub Releases are the package store, and the curated
[`plugins/registry.json`](https://github.com/HakanSeven12/OpenCADStudio/blob/main/plugins/registry.json) is the
discovery list. Copying files by hand (what
[`scripts/install-ocs-plugin.sh`](../scripts/install-ocs-plugin.sh) does) is a developer
convenience and is **not** a supported user installation.

Everything below is derived from the host source, not guessed:

| Rule | Evidence |
|---|---|
| Registry URL fetched from the OCS repo's `main` branch | `OpenCADStudio/src/plugin/marketplace.rs:18-20` |
| Platform asset name suffix `-<os>-<arch>.<ext>` | `marketplace.rs:55-66`, `:87-113` |
| Manifest asset must be named exactly `plugin.toml` | `marketplace.rs:68-70` |
| Bundle assets are `<anything>-<platform>.zip` | `marketplace.rs:72-78` |
| A release is installable with `lib+toml` **or** a bundle | `marketplace.rs:80-84` |
| Bundle layout: one `plugin.toml` + library at a folder root | `marketplace.rs:358-414`, `:479-508` |
| `plugin.toml` keys the host reads | `OpenCADStudio/src/plugin/external.rs:271-335` |
| Host API range: `API_VERSION_MIN_SUPPORTED` (3) up to the host's `API_VERSION` (v46 in 2026.49) | `crates/ocs_plugin_api/src/manifest.rs` |
| API 4..13 needs matching rustc + codec commit; 14+ does not | `crates/ocs_plugin_api/src/version_info.rs:51-63`, `:108-143` |
| API gate runs before install and again at load | `marketplace.rs:417-477` |
| Install writes `plugins/<id>/plugin.toml`, library, `.source_repo` | `marketplace.rs:479-508` |

## 1. What a release must contain

One release (one tag) carries the plugin for every platform plus the separate
manifest asset. Exact asset names produced by
[`scripts/package-ocs-plugin.sh`](../scripts/package-ocs-plugin.sh):

```
spri-ocs-linux-x86_64.so
spri-ocs-linux-aarch64.so
spri-ocs-windows-x86_64.dll
spri-ocs-windows-aarch64.dll
spri-ocs-macos-x86_64.dylib
spri-ocs-macos-aarch64.dylib
plugin.toml
```

Notes that bite:

- The architecture token is **`aarch64`**, not `arm64`, because the host spells
  it that way (`marketplace.rs:96-101`). A `windows-arm64` asset is invisible.
- `plugin.toml` must be exactly that file name at the release level. The
  release list downloads it **before** offering Install, so it is mandatory on
  every release, even if every plugin also ships in a bundle
  (`marketplace.rs:219-274`).
- The host picks the first asset whose name ends in
  `-<platform>.<ext>`; it falls back to any `.<ext>` asset only if none carries
  the platform (`marketplace.rs:53-66`). Never rely on the fallback.
- The release's own library is enough for our single plugin. Do **not** also
  attach a bundle for the same plugin: `install()` would write it twice
  (`marketplace.rs:326-339`).

### Bundle form (optional, for multi-plugin releases)

A release may instead carry `<anything>-<platform>.zip`
(`marketplace.rs:72-78`). Inside, each plugin is one folder (or the zip root)
containing `plugin.toml` plus its `.so`/`.dll`/`.dylib` **directly beside it**:

```
spri-ocs-linux-x86_64.zip
└── spri-ocs/
    ├── plugin.toml
    └── spri-ocs-linux-x86_64.so
```

The library may not be in a sub-folder (`bundle_packages()` finds the package
root by `plugin.toml` and `write_package()` only accepts a library whose parent
is that root: `marketplace.rs:487-495`). A bundle release still needs the
separate `plugin.toml` asset.

Generate a bundle locally with:

```console
$ scripts/package-ocs-plugin.sh --bundle
```

## 2. Building and packaging

The GitHub workflow
[`.github/workflows/release-ocs-plugin.yml`](../.github/workflows/release-ocs-plugin.yml)
runs on any `v*` tag (or manually) and does the whole matrix. It lives at the
repository-root `.github/workflows/` (the only location GitHub reads).

| Platform | Runner | Cargo target |
|---|---|---|
| `linux-x86_64` | `ubuntu-22.04` | `x86_64-unknown-linux-gnu` |
| `linux-aarch64` | `ubuntu-22.04-arm` | `aarch64-unknown-linux-gnu` |
| `windows-x86_64` | `windows-latest` | `x86_64-pc-windows-msvc` |
| `windows-aarch64` | `windows-latest` | `aarch64-pc-windows-msvc` |
| `macos-x86_64` | `macos-15` | `x86_64-apple-darwin` |
| `macos-aarch64` | `macos-15` | `aarch64-apple-darwin` |

The **host contract** (`ocs_plugin_api`) comes from the official Open CAD Studio
release `v2026.49`, pinned by commit in `crates/spri-ocs/Cargo.toml`. Move that pin
(and `api_version` in `plugin.toml`) when the target host release changes.

This happens automatically every Monday morning, after the weekly Open CAD Studio release on Sunday (each Open CAD Studio release changes the wire format, so an older build stops loading):

- `.github/workflows/ocs-bump.yml` checks for a new Open CAD Studio release. If
  there is one, `scripts/ocs-bump.sh` moves the pin, the API version, the
  version text in the docs and the patch version. The job then refreshes
  `Cargo.lock` and `THIRD_PARTY_NOTICES.md` and runs fmt, clippy and the tests.
- If they pass, it opens a pull request with auto-merge enabled. If they fail,
  it opens an issue with a link to the log.
- It needs the repository secret `OCS_BUMP_TOKEN`: a fine-grained personal
  access token for this repository with read/write access to Contents, Pull
  requests and Issues. GitHub does not run CI on pull requests opened with the
  built-in token, so without this secret the required checks never report and
  the pull request never merges.
- `.github/workflows/release-on-version.yml` publishes a release whenever the
  `plugin.toml` version on `main` has no tag yet. It then starts
  `release-ocs-plugin.yml` on that tag, which builds the platform libraries.
  The same applies to a version you bump by hand.

Local packaging on Linux (or any developer machine):

```console
$ export PATH=$HOME/.cargo/bin:$PATH
$ cargo build --release -p spri-ocs
$ scripts/package-ocs-plugin.sh --no-build
# → target/ocs-plugin/spri-ocs-linux-x86_64.so
#   target/ocs-plugin/plugin.toml
```

Useful flags: `--target <triple>`, `--platform <os>-<arch>`, `--out <dir>`,
`--bin <path>`, `--bundle`, `--manifest-only`. The script refuses to emit a
package whose `plugin.toml` still has `__RUSTC_VERSION__` /
`__ACADRUST_SOURCE__` placeholders.

Validate a package (and the packager itself) on Linux:

```console
$ scripts/verify-ocs-package.sh --dist target/ocs-plugin --platform linux-x86_64
$ scripts/test-package-ocs-plugin.sh
```

The verifier checks the asset names, the exact `plugin.toml` name, the bundle
layout, the API range, and the rustc/codec metadata required for API 4..13.

## 3. Versioning and `api_version`

- Tags are SemVer with a `v` prefix: `v0.1.0`, `v0.2.0`, `v1.0.0`.
  `plugin.toml` `[plugin] version` is the same number without the `v`.
- `[plugin] id` is `spri-ocs` and **must never change**: the host installs into
  `plugins/<id>/` (`marketplace.rs:481-485`), and users upgrade that folder in
  place. A renamed id is a new, separately installed plugin.
- `[opencad] api_version` is the **host API major**, not the plugin version.
  The plugin is built against Open CAD Studio 2026.49 (plugin API v46); newer hosts load it too.
  Raise it only when the plugin starts using newer host API surface, and only
  after the minimum supported host has that API. The host can additionally cap
  the accepted maximum with `OCS_PLUGIN_MAX_API_VERSION` (`manifest.rs:154-180`),
  so a plugin declaring a too-new API simply cannot be installed.
- **API 14+ (our case, 28)** runs the plugin's own runner loop over the
  serialized IPC wire; no Rust types cross the library boundary, so the host
  does **not** compare `rustc_version`/`acadrust_source`. What matters is the
  codec wire schema (`version_info.rs:21-26,51-63`). The workflow's test suite
  still fills those fields if a template has them, and `plugin.toml` may keep
  them for documentation.
- **API 4..13** are stricter: `[opencad] rustc_version` must equal the host's
  full `rustc --version` line token-by-token, and `acadrust_source` must end in
  the same 40-hex codec commit (`version_info.rs:108-143`). Only then use a
  pinned toolchain and the exact codec revision; otherwise users see a load
  refusal.
- Upgrade = publish a newer release. Reinstall = pick the same release again.
  The host stashes the old loaded library aside and writes the new one, so the
  running session keeps working until restart (`marketplace.rs:510-568`).
- Mark a release as a GitHub *pre-release* while testing; the host still lists
  installable releases, so be deliberate about what you publish.

## 4. Reaching users through the curated registry

The host fetches
`https://raw.githubusercontent.com/HakanSeven12/OpenCADStudio/main/plugins/registry.json`
at runtime (`marketplace.rs:18-20`). A merged entry appears for every user with
no app update.

### Registry pull request

Fork `HakanSeven12/OpenCADStudio`, then add one object to the array in
`plugins/registry.json` (format per
[`plugins/README.md`](https://github.com/HakanSeven12/OpenCADStudio/blob/main/plugins/README.md)):

```json
{
  "repo": "OpenSprink/OpenSprink",
  "name": "Sprinkler (Open Sprink)",
  "description": "Wet sprinkler system design and hydraulic calculation (VdS/NFPA/FM) with .SPR/.DAT file interchange."
}
```

Suggested PR title and body:

> **Title:** Add Sprinkler (Open Sprink) to the plugin registry
>
> Adds `OpenSprink/OpenSprink` to `plugins/registry.json`. It publishes per-platform
> `spri-ocs-<os>-<arch>.{so,dll,dylib}` assets plus `plugin.toml` on `v*`
> releases, targets host `api_version = 46`, and is built with the Open CAD Studio
> 2026.49 plugin API (v46). Latest release: `https://github.com/OpenSprink/OpenSprink/releases/latest`.

Requirements the PR must satisfy (also enforced by
`plugins/README.md`): the repo builds a `cdylib` against `ocs_plugin_api`,
exports the host symbols via `ocs_plugin_api::export_plugin!` (P-01's
`spri-ocs/src/lib.rs` does), publishes per-platform binaries **plus**
`plugin.toml` as release assets, and declares a compatible `api_version`.

### "Add a repository" (testing / unlisted repos)

Before the registry PR merges — or for a private/fork build — users can link the
repository directly:

1. Open **Plugin Manager** (`PLUGINS` / `PLUGINMANAGER`, or the Start page).
2. **Add a repository** and enter `OpenSprink/OpenSprink` (the `owner/repo` form).
3. Pick the release and press **Install**.
4. Restart Open CAD Studio.

The link persists in `settings.json` (`plugin-architecture.md` §Marketplace).

## 5. What users see

1. **Available plugins** lists the registry entry (name + description), or the
   manually linked repository.
2. The release dropdown shows installable releases; incompatible ones are
   reported with the host's API range before Install is offered
   (`marketplace.rs:219-274,417-477`).
3. **Install** downloads the platform library + `plugin.toml` into
   `<config>/OpenCADStudio/plugins/spri-ocs/`, plus a `.source_repo` marker.
   Reinstall overwrites, a newer release upgrades, and stale libraries are
   stashed (`marketplace.rs:479-568`).
4. After a restart the plugin loads in its own runner process and adds the
   **Sprinkler** ribbon tab and the `SPRI_*` commands.
5. The Plugin Manager can **enable/disable** the plugin without uninstalling,
   and **uninstall** deletes the package folder (effective on next restart).
6. If the host refuses the plugin, the error names the reason (API range,
   rustc mismatch, codec commit mismatch, missing library) — these come from
   `checked_manifest()` / the runner's API check.

## 6. Troubleshooting

| Symptom | Cause / fix |
|---|---|
| Repository has "no installable releases" | No asset ends in `-<platform>.<ext>` with a `plugin.toml` beside it, and no `-<platform>.zip` (`marketplace.rs:80-84`). Check the asset list spelling (`aarch64`, not `arm64`). |
| Release appears but Install is missing | `plugin.toml` is absent/misnamed, or its `api_version` is outside the host range (`marketplace.rs:219-274`). |
| "API version N is incompatible" | `[opencad] api_version` is below 3 or above the host's max. Rebuild against the target host tag. |
| "Plugin built with … host requires …" | Only API 4..13. Rebuild with the host's exact `rustc` and codec commit, or move to API 14+. |
| Plugin loads twice / duplicate entry | A release carries both the raw library and a bundle for the same plugin. Ship one form. |
| Bundle installed but plugin not found | Library not directly beside `plugin.toml` inside the bundle folder (`marketplace.rs:487-495`). |
| New version not active | Restart: the loaded library stays resident for the session (`plugin-architecture.md` §Marketplace). |

## 7. Status

- `crates/spri-ocs/` is the plugin crate: `plugin.toml` id `spri-ocs`,
  `api_version = 46`, `[plugin] repository = "OpenSprink/OpenSprink"`. The plugin
  API is a Git dependency pinned to a revision in `crates/spri-ocs/Cargo.toml`.
- A local build produces `libspri_ocs.so` exporting `ocs_plugin_api_version`,
  `ocs_plugin_register` and `ocs_plugin_run`; the packager produces
  `spri-ocs-linux-x86_64.so` + `plugin.toml` (raw and bundle forms), and
  `verify-ocs-package.sh` accepts both. The packaging self-test runs without
  cargo: `scripts/test-package-ocs-plugin.sh`.
- **Before the first binary release:** publish a test release (or run the
  workflow manually on a test tag) to check the six-platform build and the
  release attachment, then install it via **Add a repository**.
