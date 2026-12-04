#!/usr/bin/env bash
# Validate a packaged spri-ocs release against what the OCS Plugin Manager
# actually reads. Every rule below is traced to host source.
#
# Usage: scripts/verify-ocs-package.sh [--dist DIR] [--platform OS-ARCH]
#                                      [--expect-id ID] [--quiet]
#
# Defaults: --dist spri/target/ocs-plugin, platform from uname, any plugin id.
#
# Rules (source: OpenCADStudio/src/plugin/marketplace.rs):
#   * `plugin.toml` sits beside the platform asset with that exact name
#     (marketplace.rs:68-70). The release list reads it before install
#     (marketplace.rs:225-230), so it is required even for bundle-only releases.
#   * The native library is named `…-<os>-<arch>.<ext>` (marketplace.rs:55-66)
#     with `<os>-<arch>` and extension exactly as platform_suffix()/external_lib_ext()
#     spell them (marketplace.rs:87-113).
#   * A bundle is `…-<os>-<arch>.zip` (marketplace.rs:75-78); each plugin folder
#     or the zip root holds one `plugin.toml` plus a library with the platform
#     extension directly beside it (marketplace.rs:358-414, 479-495).
#   * `plugin.toml` needs [plugin] id/version and [opencad] api_version within
#     at least the host's minimum 3 (external.rs, manifest.rs API_VERSION_MIN_SUPPORTED). For API
#     4..13 the host additionally requires matching rustc/acadrust metadata
#     (version_info.rs:51-63, marketplace.rs:428-474); API 14+ does not.
#
# Exit: 0 valid, 1 invalid, 2 usage.

set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
DIST="$ROOT/target/ocs-plugin"
PLATFORM=""
EXPECT_ID=""
QUIET=0

while [ $# -gt 0 ]; do
    case "$1" in
        --dist) DIST="${2:?--dist needs a path}"; shift 2 ;;
        --platform) PLATFORM="${2:?--platform needs OS-ARCH}"; shift 2 ;;
        --expect-id) EXPECT_ID="${2:?--expect-id needs an id}"; shift 2 ;;
        --quiet|-q) QUIET=1; shift ;;
        -h|--help) sed -n '2,/^$/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "verify-ocs-package: unknown option: $1" >&2; exit 2 ;;
    esac
done

[ -d "$DIST" ] || { echo "verify-ocs-package: no such directory: $DIST" >&2; exit 1; }

python3 - "$DIST" "$PLATFORM" "$EXPECT_ID" "$QUIET" <<'PY'
import os
import re
import sys
import unicodedata
import zipfile

dist, platform, expect_id, quiet = sys.argv[1:5]
quiet = quiet == "1"
errors = []
checked = []

def fail(msg):
    errors.append(msg)

def ok(msg):
    checked.append(msg)
    if not quiet:
        print(f"  ok  {msg}")

def parse_toml(path):
    """The same deliberately-small reader as external.rs:271-335."""
    vals = {}
    section = None
    with open(path, encoding="utf-8") as fh:
        for raw in fh:
            # external.rs keeps `#` inside values (a codec source contains
            # `#<commit>`); only whole-line comments are skipped.
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            if line.startswith("[") and line.endswith("]"):
                section = line[1:-1].strip()
                continue
            if "=" not in line:
                continue
            key, value = (p.strip() for p in line.split("=", 1))
            if key in ("id", "name", "version", "description", "repository"):
                vals[f"plugin.{key}"] = value.strip().strip('"').strip("'")
            elif key == "api_version":
                vals["opencad.api_version"] = value.strip()
            elif key in ("rustc_version", "acadrust_source"):
                vals[f"{section}.{key}"] = value.strip().strip('"').strip("'")
    return vals

def check_manifest(path, where):
    if not os.path.isfile(path):
        fail(f"{where}: plugin.toml is missing")
        return None
    try:
        vals = parse_toml(path)
    except (OSError, UnicodeDecodeError) as exc:
        fail(f"{where}: cannot read plugin.toml: {exc}")
        return None
    text = open(path, encoding="utf-8").read()
    m = re.search(r"__[A-Z][A-Z0-9_]*__", text)
    if m:
        fail(f"{where}: unresolved placeholder {m.group(0)}")
    pid = vals.get("plugin.id", "")
    api = vals.get("opencad.api_version", "")
    if not pid:
        fail(f"{where}: [plugin] id missing")
    if not vals.get("plugin.version"):
        fail(f"{where}: [plugin] version missing")
    if not re.fullmatch(r"\d+", api or ""):
        fail(f"{where}: [opencad] api_version missing or not an integer ({api!r})")
        return vals
    api = int(api)
    # The host accepts API_VERSION_MIN_SUPPORTED (3) up to its own API_VERSION,
    # which grows with every host release: only the lower bound is fixed.
    if api < 3:
        fail(f"{where}: api_version {api} is below the host's minimum 3 (API_VERSION_MIN_SUPPORTED)")
    if 4 <= api <= 13:
        rustc = vals.get("opencad.rustc_version", "")
        codec = vals.get("opencad.acadrust_source", "")
        if not rustc:
            fail(f"{where}: api_version {api} needs [opencad] rustc_version (version_info.rs:51-63)")
        if not re.search(r"#[0-9a-fA-F]{40}$", codec):
            fail(f"{where}: api_version {api} needs an [opencad] acadrust_source ending in #<40-hex commit>")
    if expect_id and pid and pid != expect_id:
        fail(f"{where}: plugin id {pid!r} != expected {expect_id!r}")
    if pid:
        ok(f"{where}: plugin.toml id={pid} api_version={api}")
    return vals

def ext_for(platform):
    if platform.startswith("windows-"):
        return "dll"
    if platform.startswith("macos-"):
        return "dylib"
    if platform.startswith("linux-"):
        return "so"
    fail(f"bad platform {platform!r}")
    return "so"

def check_zip(path, want_id):
    where = os.path.basename(path)
    try:
        zf = zipfile.ZipFile(path)
    except zipfile.BadZipFile as exc:
        fail(f"{where}: not a zip: {exc}")
        return
    files = {}
    texts = {}
    with zf:
        for info in zf.infolist():
            name = info.filename
            norm = unicodedata.normalize("NFC", name.replace("\\", "/"))
            if name.startswith("/") or re.match(r"^[A-Za-z]:", name):
                fail(f"{where}: absolute path in zip: {name}")
                continue
            parts = [p for p in norm.split("/") if p not in ("", ".")]
            if any(p == ".." for p in parts):
                fail(f"{where}: path traversal in zip: {name}")
                continue
            if info.is_dir():
                continue
            key = "/".join(parts)
            files[key] = info
            if key.rsplit("/", 1)[-1] == "plugin.toml":
                try:
                    texts[key] = zf.read(info).decode("utf-8")
                except UnicodeDecodeError:
                    texts[key] = None
    toml_roots = [p.rsplit("/", 1)[0] if "/" in p else ""
                  for p in files if p.rsplit("/", 1)[-1] == "plugin.toml"]
    if not toml_roots:
        fail(f"{where}: bundle has no plugin.toml (marketplace.rs:374-381)")
        return
    if len(toml_roots) != 1:
        fail(f"{where}: expected one plugin folder in this release bundle, found {len(toml_roots)}")
    root = toml_roots[0]
    prefix = f"{root}/" if root else ""
    libs = [p for p in files if p.startswith(prefix)
            and "/" not in p[len(prefix):]
            and p.rsplit(".", 1)[-1] == ext_for(platform)]
    if len(libs) != 1:
        fail(f"{where}: bundle root {root or '<zip root>'!r} needs exactly one .{ext_for(platform)} "
             f"library beside plugin.toml (marketplace.rs:487-495), found {len(libs)}")
    for p in files:
        if p.startswith(prefix) and "/" in p[len(prefix):] and p.rsplit(".", 1)[-1] == ext_for(platform):
            fail(f"{where}: library nested below the plugin folder is not installed: {p}")
    vals = check_manifest_text(texts.get(f"{prefix}plugin.toml"), where)
    if vals and want_id and vals.get("plugin.id") and vals["plugin.id"] != want_id:
        fail(f"{where}: bundled plugin id {vals['plugin.id']!r} != release plugin.toml id {want_id!r}")
    if libs:
        ok(f"{where}: bundle folder {root or '<root>'!r} with plugin.toml + {libs[0].rsplit('/',1)[-1]}")

def check_manifest_text(text, where):
    if text is None:
        fail(f"{where}: plugin.toml missing from zip or not UTF-8")
        return None
    tmp_vals = {}
    section = None
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1].strip()
            continue
        if "=" not in line:
            continue
        key, value = (p.strip() for p in line.split("=", 1))
        if key in ("id", "name", "version"):
            tmp_vals[f"plugin.{key}"] = value.strip().strip('"').strip("'")
        elif key == "api_version":
            tmp_vals["opencad.api_version"] = value.strip()
        elif key in ("rustc_version", "acadrust_source"):
            tmp_vals[f"{section}.{key}"] = value.strip().strip('"').strip("'")
    m = re.search(r"__[A-Z][A-Z0-9_]*__", text)
    if m:
        fail(f"{where}: unresolved placeholder in bundled plugin.toml: {m.group(0)}")
    api = tmp_vals.get("opencad.api_version", "")
    if not tmp_vals.get("plugin.id"):
        fail(f"{where}: bundled plugin.toml has no id")
    if not re.fullmatch(r"\d+", api or "") or not 3 <= int(api) <= 15:
        fail(f"{where}: bundled plugin.toml api_version invalid: {api!r}")
    return tmp_vals

ext = ext_for(platform)
entries = sorted(os.listdir(dist))
manifest = os.path.join(dist, "plugin.toml")
vals = check_manifest(manifest, "plugin.toml") if "plugin.toml" in entries else None
if "plugin.toml" not in entries:
    fail("plugin.toml asset missing (must be named exactly 'plugin.toml'; marketplace.rs:68-70)")

raw_libs = [e for e in entries if e.endswith(f"-{platform}.{ext}")]
generic_libs = [e for e in entries if e.endswith(f".{ext}") and e not in raw_libs]
zips = [e for e in entries if e.endswith(f"-{platform}.zip")]
if generic_libs:
    fail(f"library name(s) without the platform suffix: {', '.join(generic_libs)} "
         f"(want *-{platform}.{ext}; marketplace.rs:55-66)")
if raw_libs and zips:
    fail("release has both a raw library and a bundle for this platform; "
         "install() would install the plugin twice (marketplace.rs:326-339)")
if not raw_libs and not zips:
    fail(f"no installable asset for {platform}: want *-{platform}.{ext} or *-{platform}.zip")

want_id = (vals or {}).get("plugin.id") or expect_id
if raw_libs and vals:
    for name in raw_libs:
        ok(f"{name}: platform library asset")

for name in zips:
    check_zip(os.path.join(dist, name), want_id)

if errors:
    print("verify-ocs-package: FAILED", file=sys.stderr)
    for e in errors:
        print(f"  - {e}", file=sys.stderr)
    sys.exit(1)

print(f"verify-ocs-package: PASS ({len(checked)} check(s), platform {platform})")
PY
