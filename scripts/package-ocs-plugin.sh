#!/usr/bin/env bash
# Package the spri-ocs plugin for the Open CAD Studio Plugin Manager.
#
# Produces exactly the release assets `src/plugin/marketplace.rs` looks for on
# the *current* platform:
#
#   <plugin-id>-<os>-<arch>.<ext>   native library, e.g. spri-ocs-linux-x86_64.so
#   plugin.toml                     manifest, exact file name (marketplace.rs:68)
#
# `<os>-<arch>` is the `platform_suffix()` spelling from marketplace.rs:87-102:
# `linux-x86_64`, `windows-x86_64`, `windows-aarch64`, `macos-x86_64`,
# `macos-aarch64`. The library extension is marketplace.rs:104-113 (.so/.dll/.dylib).
#
# With --bundle it instead (or additionally) writes a marketplace bundle
# `<anything>-<platform>.zip` (marketplace.rs:72-78) containing
#   <plugin-id>/plugin.toml
#   <plugin-id>/<library>.<ext>
# i.e. one folder per plugin with both files at the folder root, the layout
# `bundle_packages()` accepts (marketplace.rs:358-414) and `write_package()`
# installs (marketplace.rs:479-508). Do NOT attach both the raw library and a
# bundle for the same plugin to one release: the host would install it twice.
#
# Usage:
#   scripts/package-ocs-plugin.sh [options]
#
# Options:
#   --bin PATH              prebuilt cdylib (default: auto-detect target/…/release)
#   --manifest PATH         plugin.toml (default: crates/spri-ocs/plugin.toml)
#   --out DIR               output directory (default: target/ocs-plugin)
#   --platform OS-ARCH      override detection (linux-x86_64, windows-aarch64, …)
#   --target TRIPLE         cargo --target triple (also changes target/… path)
#   --bundle                emit the per-platform bundle zip instead of the raw lib
#   --no-build              never invoke cargo; fail if the library is missing
#   --manifest-only         write just plugin.toml (release job, placeholder fill)
#   --rustc-version STR     value for __RUSTC_VERSION__ (default: `rustc --version`)
#   --acadrust-source STR   value for __ACADRUST_SOURCE__ (default: Cargo.lock)
#   -h, --help              this text
#
# Exit codes: 0 ok, 2 usage/configuration, 3 missing build artifact,
#             4 manifest invalid, 5 packaging/verification failed.

set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"

CRATE_DIR="${SPRI_OCS_DIR:-$ROOT/crates/spri-ocs}"
MANIFEST="$CRATE_DIR/plugin.toml"
OUT_DIR="$ROOT/target/ocs-plugin"
BIN=""
PLATFORM=""
TARGET_TRIPLE=""
BUNDLE=0
NO_BUILD=0
MANIFEST_ONLY=0
RUSTC_VERSION=""
ACADRUST_SOURCE=""

die() { printf 'package-ocs-plugin: error: %s\n' "$1" >&2; exit "${2:-5}"; }
# Windows runners expose `python`, not always `python3`; zip/TOML helpers are
# stdlib-only.
PYTHON="${PYTHON:-$(command -v python3 || command -v python || true)}"
[ -n "$PYTHON" ] || die "python3/python is required for packaging helpers" 2
info() { printf 'package-ocs-plugin: %s\n' "$1"; }
usage() { sed -n '2,/^$/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; }

while [ $# -gt 0 ]; do
    case "$1" in
        --bin) BIN="${2:?--bin needs a path}"; shift 2 ;;
        --manifest) MANIFEST="${2:?--manifest needs a path}"; shift 2 ;;
        --out) OUT_DIR="${2:?--out needs a path}"; shift 2 ;;
        --platform) PLATFORM="${2:?--platform needs OS-ARCH}"; shift 2 ;;
        --target) TARGET_TRIPLE="${2:?--target needs a triple}"; shift 2 ;;
        --bundle) BUNDLE=1; shift ;;
        --no-build) NO_BUILD=1; shift ;;
        --manifest-only) MANIFEST_ONLY=1; shift ;;
        --rustc-version) RUSTC_VERSION="${2:?--rustc-version needs a value}"; shift 2 ;;
        --acadrust-source) ACADRUST_SOURCE="${2:?--acadrust-source needs a value}"; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (try --help)" 2 ;;
    esac
done

# ---------------------------------------------------------------- platform ---
# Mirrors marketplace.rs::platform_suffix / external_lib_ext (the host's target,
# not the build machine's OS name).
detect_platform() {
    local os arch
    case "$(uname -s)" in
        Linux*) os=linux ;;
        Darwin*) os=macos ;;
        MINGW*|MSYS*|CYGWIN*|Windows_NT) os=windows ;;
        *) die "unsupported OS: $(uname -s); pass --platform" 2 ;;
    esac
    case "$(uname -m)" in
        x86_64|amd64|AMD64) arch=x86_64 ;;
        aarch64|arm64|ARM64) arch=aarch64 ;;
        *) die "unsupported architecture: $(uname -m); pass --platform" 2 ;;
    esac
    printf '%s-%s\n' "$os" "$arch"
}

lib_ext_for() {
    case "$1" in
        windows-*) printf 'dll\n' ;;
        macos-*) printf 'dylib\n' ;;
        linux-*) printf 'so\n' ;;
        *) die "bad platform '$1' (expected windows-*, macos-* or linux-*)" 2 ;;
    esac
}

[ -n "$PLATFORM" ] || PLATFORM="$(detect_platform)"
case "$PLATFORM" in
    windows-x86_64|windows-aarch64|linux-x86_64|linux-aarch64|macos-x86_64|macos-aarch64) ;;
    *) die "bad platform '$PLATFORM' (marketplace.rs:87-102 spells it windows-x86_64, linux-aarch64, macos-aarch64, …)" 2 ;;
esac
LIB_EXT="$(lib_ext_for "$PLATFORM")"

# --------------------------------------------------------------- manifest ---
[ -f "$MANIFEST" ] || die "plugin.toml not found at $MANIFEST (P-01 creates it). Pass --manifest." 3

toml_value() { # toml_value <key> <section|-> -> first matching value, unquoted
    local key="$1" section="$2" line sec="" value
    while IFS= read -r line; do
        # Keep `#` inside values (the codec source is `…git#<commit>`); the
        # host only skips lines that start with `#` (external.rs:281-284).
        case "${line#"${line%%[![:space:]]*}"}" in '#'*) continue ;; esac
        line="${line#"${line%%[![:space:]]*}"}"
        line="${line%"${line##*[![:space:]]}"}"
        [ -n "$line" ] || continue
        case "$line" in
            \[*\]) sec="${line#[}"; sec="${sec%]}"; sec="${sec// /}"; continue ;;
        esac
        case "$line" in
            "$key"[' ']*=*) ;;
            *) continue ;;
        esac
        if [ "$section" = "-" ] || [ "$sec" = "$section" ]; then
            value="${line#*=}"
            value="${value#"${value%%[![:space:]]*}"}"
            value="${value%"${value##*[![:space:]]}"}"
            value="${value%\"}"; value="${value#\"}"
            value="${value%\'}"; value="${value#\'}"
            printf '%s\n' "$value"
            return 0
        fi
    done < "$MANIFEST"
    return 1
}

PLUGIN_ID="$(toml_value id plugin || true)"
API_VERSION="$(toml_value api_version opencad || true)"
PLUGIN_NAME="$(toml_value name plugin || true)"
PLUGIN_VERSION="$(toml_value version plugin || true)"
RUSTC_DECLARED="$(toml_value rustc_version opencad || true)"
ACADRUST_DECLARED="$(toml_value acadrust_source opencad || true)"

[ -n "$PLUGIN_ID" ] || die "plugin.toml has no [plugin] id" 4
[ -n "$PLUGIN_VERSION" ] || die "plugin.toml has no [plugin] version" 4
[ -n "$API_VERSION" ] || die "plugin.toml has no [opencad] api_version" 4
case "$API_VERSION" in
    ''|*[!0-9]*) die "api_version '$API_VERSION' is not an integer" 4 ;;
esac
# The host accepts any API from API_VERSION_MIN_SUPPORTED (3) up to its own
# API_VERSION; the upper end grows with every host release, so only the lower
# bound is checked here (the crate's tests pin api_version to the API it is
# built against).
if [ "$API_VERSION" -lt 3 ]; then
    die "api_version $API_VERSION is below the host's minimum 3 (API_VERSION_MIN_SUPPORTED)" 4
fi

# Fill the template's release-time placeholders. API v14+ does not compare
# rustc/codec (version_info.rs:51-63), but keeping the fields populated is
# harmless and documents the build.
needs_acadrust=0
case "$API_VERSION" in 4|5|6|7|8|9|10|11|12|13) needs_acadrust=1 ;; esac

extract_acadrust_source() { # from Cargo.lock, matching the template workflow's grep
    local lock
    for lock in "$ROOT/Cargo.lock" "$CRATE_DIR/Cargo.lock"; do
        [ -f "$lock" ] || continue
        "$PYTHON" - "$lock" <<'PY' && return 0
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
packages = re.split(r"\n\[\[package\]\]\n", text)
preferred = []
other = []
for p in packages:
    name = re.search(r'^name\s*=\s*"([^"]+)"', p, re.M)
    if not name:
        continue
    source = re.search(r'^source\s*=\s*"([^"]+)"', p, re.M)
    if not source:
        continue
    m = re.search(r'#([0-9a-fA-F]{40})$', source.group(1))
    if not m:
        continue
    entry = (name.group(1), source.group(1))
    (preferred if name.group(1) in ("opencadcodec", "acadrust") else other).append(entry)
for name, source in preferred + other:
    print(source)
    sys.exit(0)
sys.exit(1)
PY
    done
    return 1
}

if [ -z "$RUSTC_VERSION" ] && { [ "$needs_acadrust" -eq 1 ] || [ "$RUSTC_DECLARED" = "__RUSTC_VERSION__" ]; }; then
    command -v rustc >/dev/null 2>&1 || die "rustc not found; pass --rustc-version" 2
    RUSTC_VERSION="$(rustc --version)"
fi
if [ -z "$ACADRUST_SOURCE" ] && { [ "$needs_acadrust" -eq 1 ] || [ "$ACADRUST_DECLARED" = "__ACADRUST_SOURCE__" ]; }; then
    ACADRUST_SOURCE="$(extract_acadrust_source || true)"
    if [ -z "$ACADRUST_SOURCE" ]; then
        die "cannot resolve the codec source from Cargo.lock; pass --acadrust-source (api $API_VERSION needs it, version_info.rs:51-63)" 4
    fi
fi

# --------------------------------------------------------------- manifest out ---
mkdir -p "$OUT_DIR"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/spri-ocs-pkg.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# Literal placeholder substitution (injection-free, handles the slashes in a
# `git+https://…` acadrust source).
"$PYTHON" - "$MANIFEST" "$TMP/plugin.toml" "${RUSTC_VERSION:-}" "${ACADRUST_SOURCE:-}" <<'PY'
import sys
src, dst, rustc, acadrust = sys.argv[1:5]
text = open(src, encoding="utf-8").read()
text = text.replace("__RUSTC_VERSION__", rustc).replace("__ACADRUST_SOURCE__", acadrust)
open(dst, "w", encoding="utf-8", newline="\n").write(text)
PY

if grep -q '__[A-Z_]*__' "$TMP/plugin.toml"; then
    die "plugin.toml still contains an unresolved placeholder: $(grep -o '__[A-Z_]*__' "$TMP/plugin.toml" | sort -u | tr '\n' ' ')" 4
fi

if [ "$MANIFEST_ONLY" -eq 1 ]; then
    cp -f "$TMP/plugin.toml" "$OUT_DIR/plugin.toml"
    info "wrote $OUT_DIR/plugin.toml (id=$PLUGIN_ID version=$PLUGIN_VERSION api_version=$API_VERSION)"
    exit 0
fi

# Resolve the built cdylib. Cargo's default lib name for package `spri-ocs`
# is `spri_ocs`; accept the hyphen spelling too in case a lib.name overrides it.
if [ -z "$BIN" ]; then
    release_dir="$ROOT/target/release"
    [ -n "$TARGET_TRIPLE" ] && release_dir="$ROOT/target/$TARGET_TRIPLE/release"
    for candidate in \
        "$release_dir/libspri_ocs.$LIB_EXT" \
        "$release_dir/spri_ocs.$LIB_EXT" \
        "$release_dir/libspri-ocs.$LIB_EXT" \
        "$release_dir/spri-ocs.$LIB_EXT"; do
        [ -f "$candidate" ] && { BIN="$candidate"; break; }
    done
fi

if [ -z "$BIN" ] && [ "$NO_BUILD" -eq 0 ]; then
    command -v cargo >/dev/null 2>&1 || die "cargo not found and no --bin given" 2
    info "building spri-ocs (release, $PLATFORM)"
    build_args=(build --release -p spri-ocs)
    [ -n "$TARGET_TRIPLE" ] && build_args+=(--target "$TARGET_TRIPLE")
    if (cd "$ROOT" && cargo "${build_args[@]}"); then :; else
        build_args=(build --release --manifest-path "$CRATE_DIR/Cargo.toml")
        [ -n "$TARGET_TRIPLE" ] && build_args+=(--target "$TARGET_TRIPLE")
        (cd "$ROOT" && cargo "${build_args[@]}") || die "cargo build failed" 3
    fi
    for candidate in \
        "$ROOT/target/release/libspri_ocs.$LIB_EXT" \
        "$ROOT/target/release/spri_ocs.$LIB_EXT" \
        "$ROOT/target/${TARGET_TRIPLE:+$TARGET_TRIPLE/}release/libspri_ocs.$LIB_EXT" \
        "$ROOT/target/${TARGET_TRIPLE:+$TARGET_TRIPLE/}release/spri_ocs.$LIB_EXT" \
        "$CRATE_DIR/target/release/libspri_ocs.$LIB_EXT" \
        "$CRATE_DIR/target/release/spri_ocs.$LIB_EXT"; do
        [ -f "$candidate" ] && { BIN="$candidate"; break; }
    done
fi

[ -n "$BIN" ] || die "built library not found for $PLATFORM; pass --bin (expected libspri_ocs.$LIB_EXT)" 3
[ -f "$BIN" ] || die "--bin '$BIN' does not exist" 3
case "$BIN" in
    *."$LIB_EXT") ;;
    *) die "--bin '$BIN' does not end in .$LIB_EXT (needed for $PLATFORM)" 3 ;;
esac

# ---------------------------------------------------------------- assets ---
asset_base="$PLUGIN_ID-$PLATFORM"
LIB_ASSET="$OUT_DIR/$asset_base.$LIB_EXT"
cp -f "$TMP/plugin.toml" "$OUT_DIR/plugin.toml"

if [ "$BUNDLE" -eq 0 ]; then
    cp -f "$BIN" "$LIB_ASSET"
    info "wrote $LIB_ASSET"
else
    # Bundle mode ships the library *inside* the zip only; attaching the raw
    # library beside it would make `install()` write the same plugin twice.
    rm -f "$LIB_ASSET"
    stage="$TMP/bundle/$PLUGIN_ID"
    mkdir -p "$stage"
    cp -f "$TMP/plugin.toml" "$stage/plugin.toml"
    cp -f "$BIN" "$stage/$asset_base.$LIB_EXT"
    ZIP_ASSET="$OUT_DIR/$asset_base.zip"
    rm -f "$ZIP_ASSET"
    "$PYTHON" - "$stage" "$ZIP_ASSET" <<'PY'
import os, sys, zipfile
stage, out = sys.argv[1], sys.argv[2]
root = os.path.dirname(stage.rstrip(os.sep))
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for dirpath, _dirs, files in os.walk(stage):
        for name in sorted(files):
            full = os.path.join(dirpath, name)
            rel = os.path.relpath(full, root).replace(os.sep, "/")
            z.write(full, rel)
PY
    # A bundle release still needs the separate plugin.toml asset: the release
    # list reads it (marketplace.rs:219-274), and installable() demands it.
    info "wrote $ZIP_ASSET (bundle root: $PLUGIN_ID/)"
fi
info "wrote $OUT_DIR/plugin.toml (id=$PLUGIN_ID version=$PLUGIN_VERSION api_version=$API_VERSION)"

# ---------------------------------------------------------------- verify ---
VERIFY="$SCRIPT_DIR/verify-ocs-package.sh"
if [ -x "$VERIFY" ]; then
    "$VERIFY" --dist "$OUT_DIR" --platform "$PLATFORM" || die "package verification failed" 5
else
    info "warning: verify-ocs-package.sh not found; skipping self-check" >&2
fi

info "done. Asset names (marketplace.rs:55-78):"
if [ "$BUNDLE" -eq 1 ]; then
    printf '  %s\n  plugin.toml\n' "$(basename "$ZIP_ASSET")"
else
    printf '  %s\n  plugin.toml\n' "$(basename "$LIB_ASSET")"
fi
exit 0
