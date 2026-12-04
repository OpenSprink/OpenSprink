#!/usr/bin/env bash
# Self-test for the OCS plugin packaging against the Plugin Manager's own rules.
#
# Runnable on Linux with only bash + python3:
#   spri/scripts/test-package-ocs-plugin.sh
#
# It exercises `package-ocs-plugin.sh` with a synthetic spri-ocs artifact (the
# real crate is P-01's) and then feeds valid and deliberately broken packages to
# `verify-ocs-package.sh`. No cargo build, no network.

set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
PACKAGER="$SCRIPT_DIR/package-ocs-plugin.sh"
VERIFIER="$SCRIPT_DIR/verify-ocs-package.sh"
[ -x "$PACKAGER" ] || { echo "missing $PACKAGER" >&2; exit 1; }
[ -x "$VERIFIER" ] || { echo "missing $VERIFIER" >&2; exit 1; }
command -v python3 >/dev/null || { echo "python3 required" >&2; exit 1; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/spri-ocs-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

PLATFORM="linux-x86_64"
case "$(uname -m)" in
    aarch64|arm64) PLATFORM="linux-aarch64" ;;
esac
EXT=so
[ "$PLATFORM" = "linux-aarch64" ] && EXT=so

passed=0
failed=0
pass() { printf 'PASS  %s\n' "$1"; passed=$((passed + 1)); }
fail() { printf 'FAIL  %s\n' "$1" >&2; failed=$((failed + 1)); }

# make_manifest <path> <api> <id> [rustc] [acadrust] [extra-line]
make_manifest() {
    local path="$1" api="$2" id="$3" rustc="${4:-}" acadrust="${5:-}" extra="${6:-}"
    {
        cat <<EOF
[plugin]
id = "$id"
name = "Sprinkler (Open Sprink)"
version = "0.1.0"
description = "Wet sprinkler system design and calculation"
author = "Open Sprink"
license = "MIT OR Apache-2.0"
repository = "example/spri"

[opencad]
api_version = $api
EOF
        if [ -n "$rustc" ]; then printf 'rustc_version = "%s"\n' "$rustc"; fi
        if [ -n "$acadrust" ]; then printf 'acadrust_source = "%s"\n' "$acadrust"; fi
        if [ -n "$extra" ]; then printf '%s\n' "$extra"; fi
        true
    } > "$path"
}

fake_lib() { printf 'not-a-real-cdylib\n' > "$1"; }

# ---------------------------------------------------------------------------
# 1. The packager produces a valid raw package.
# ---------------------------------------------------------------------------
pkg="$WORK/pkg-raw"
crate="$WORK/crate"
mkdir -p "$pkg" "$crate"
make_manifest "$crate/plugin.toml" 15 spri-ocs
fake_lib "$crate/libspri_ocs.$EXT"
if "$PACKAGER" --no-build --bin "$crate/libspri_ocs.$EXT" \
        --manifest "$crate/plugin.toml" --out "$pkg" --platform "$PLATFORM" >/dev/null; then
    if [ -f "$pkg/spri-ocs-$PLATFORM.$EXT" ] && [ -f "$pkg/plugin.toml" ]; then
        pass "packager: raw assets named spri-ocs-$PLATFORM.$EXT + plugin.toml"
    else
        fail "packager: expected asset names missing in $pkg"
    fi
    if "$VERIFIER" --dist "$pkg" --platform "$PLATFORM" --quiet; then
        pass "verifier accepts the packaged raw release"
    else
        fail "verifier rejected the packaged raw release"
    fi
else
    fail "packager failed on a valid raw package"
fi

# ---------------------------------------------------------------------------
# 2. The packager's bundle mode: zip only, no duplicate raw library.
# ---------------------------------------------------------------------------
pkgb="$WORK/pkg-bundle"
if "$PACKAGER" --no-build --bin "$crate/libspri_ocs.$EXT" \
        --manifest "$crate/plugin.toml" --out "$pkgb" --platform "$PLATFORM" \
        --bundle >/dev/null; then
    if [ -f "$pkgb/spri-ocs-$PLATFORM.zip" ] && [ -f "$pkgb/plugin.toml" ] \
            && [ ! -f "$pkgb/spri-ocs-$PLATFORM.$EXT" ]; then
        pass "packager: bundle mode emits zip + plugin.toml (no raw duplicate)"
    else
        fail "packager: bundle mode output unexpected in $pkgb"
    fi
    if "$VERIFIER" --dist "$pkgb" --platform "$PLATFORM" --quiet; then
        pass "verifier accepts the packaged bundle release"
    else
        fail "verifier rejected the packaged bundle release"
    fi
else
    fail "packager failed in --bundle mode"
fi

# ---------------------------------------------------------------------------
# 2b. --manifest-only fills the template placeholders (the release job path).
# ---------------------------------------------------------------------------
tpl="$WORK/plugin-placeholder.toml"
make_manifest "$tpl" 13 spri-ocs "__RUSTC_VERSION__" "__ACADRUST_SOURCE__"
mo="$WORK/manifest-only"
if "$PACKAGER" --manifest-only --manifest "$tpl" --out "$mo" \
        --rustc-version "rustc 1.90.0 (1159e78c4 2025-09-14)" \
        --acadrust-source "git+https://github.com/HakanSeven12/acadrust.git#0123456789abcdef0123456789abcdef01234567" >/dev/null; then
    if grep -q '__[A-Z_]*__' "$mo/plugin.toml"; then
        fail "--manifest-only left an unresolved placeholder"
    elif [ ! -f "$mo/plugin.toml" ] || [ -e "$mo/spri-ocs-linux-x86_64.so" ]; then
        fail "--manifest-only wrote unexpected files"
    else
        pass "--manifest-only substitutes placeholders and writes only plugin.toml"
    fi
else
    fail "--manifest-only failed on a valid manifest"
fi

# ---------------------------------------------------------------------------
# 3. Deliberately broken packages must be rejected.
# ---------------------------------------------------------------------------
expect_reject() { # <label> <dir>
    local label="$1" dir="$2"
    if "$VERIFIER" --dist "$dir" --platform "$PLATFORM" --quiet >/dev/null 2>&1; then
        fail "$label (verifier accepted it)"
    else
        pass "$label"
    fi
}

d="$WORK/bad-generic-name"; mkdir -p "$d"
make_manifest "$d/plugin.toml" 15 spri-ocs
fake_lib "$d/libspri_ocs.$EXT"
expect_reject "rejects a library name without the platform suffix" "$d"

d="$WORK/bad-no-toml"; mkdir -p "$d"
fake_lib "$d/spri-ocs-$PLATFORM.$EXT"
expect_reject "rejects a package without plugin.toml" "$d"

d="$WORK/bad-placeholder"; mkdir -p "$d"
make_manifest "$d/plugin.toml" 15 spri-ocs "__RUSTC_VERSION__"
fake_lib "$d/spri-ocs-$PLATFORM.$EXT"
expect_reject "rejects an unresolved __PLACEHOLDER__" "$d"

d="$WORK/bad-api"; mkdir -p "$d"
make_manifest "$d/plugin.toml" 2 spri-ocs
fake_lib "$d/spri-ocs-$PLATFORM.$EXT"
expect_reject "rejects api_version below the host minimum 3" "$d"

d="$WORK/bad-v13"; mkdir -p "$d"
make_manifest "$d/plugin.toml" 13 spri-ocs
fake_lib "$d/spri-ocs-$PLATFORM.$EXT"
expect_reject "rejects API 4..13 without rustc/acadrust metadata" "$d"

d="$WORK/good-v13"; mkdir -p "$d"
make_manifest "$d/plugin.toml" 13 spri-ocs "rustc 1.90.0 (1159e78c4 2025-09-14)" \
    "git+https://github.com/HakanSeven12/acadrust.git#0123456789abcdef0123456789abcdef01234567"
fake_lib "$d/spri-ocs-$PLATFORM.$EXT"
if "$VERIFIER" --dist "$d" --platform "$PLATFORM" --quiet >/dev/null 2>&1; then
    pass "accepts API 13 with complete rustc/acadrust metadata"
else
    fail "rejected a valid API 13 package"
fi

d="$WORK/bad-both"; mkdir -p "$d"
make_manifest "$d/plugin.toml" 15 spri-ocs
fake_lib "$d/spri-ocs-$PLATFORM.$EXT"
python3 - "$d/spri-ocs-$PLATFORM.zip" "$PLATFORM" <<'PY'
import sys, zipfile
out, platform = sys.argv[1:3]
with zipfile.ZipFile(out, "w") as z:
    z.writestr("spri-ocs/plugin.toml", "[plugin]\nid = \"spri-ocs\"\nversion = \"0.1.0\"\n[opencad]\napi_version = 15\n")
    z.writestr(f"spri-ocs/spri-ocs-{platform}.so", b"x")
PY
expect_reject "rejects raw library + bundle together (double install)" "$d"

# bundle with the library nested one folder too deep: marketplace only takes a
# library directly beside the package's plugin.toml (marketplace.rs:487-495).
d="$WORK/bad-bundle-nested"; mkdir -p "$d"
make_manifest "$d/plugin.toml" 15 spri-ocs
python3 - "$d/spri-ocs-$PLATFORM.zip" "$PLATFORM" <<'PY'
import sys, zipfile
out, platform = sys.argv[1:3]
with zipfile.ZipFile(out, "w") as z:
    z.writestr("spri-ocs/plugin.toml", "[plugin]\nid = \"spri-ocs\"\nversion = \"0.1.0\"\n[opencad]\napi_version = 15\n")
    z.writestr(f"spri-ocs/lib/spri-ocs-{platform}.so", b"x")
PY
expect_reject "rejects a bundle whose library is nested below the plugin folder" "$d"

# bundle with no library at all.
d="$WORK/bad-bundle-empty"; mkdir -p "$d"
make_manifest "$d/plugin.toml" 15 spri-ocs
python3 - "$d/spri-ocs-$PLATFORM.zip" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("spri-ocs/plugin.toml", "[plugin]\nid = \"spri-ocs\"\nversion = \"0.1.0\"\n[opencad]\napi_version = 15\n")
PY
expect_reject "rejects a bundle without a library" "$d"

# zip-slip path.
d="$WORK/bad-zip-slip"; mkdir -p "$d"
make_manifest "$d/plugin.toml" 15 spri-ocs
python3 - "$d/spri-ocs-$PLATFORM.zip" "$PLATFORM" <<'PY'
import sys, zipfile
out, platform = sys.argv[1:3]
with zipfile.ZipFile(out, "w") as z:
    z.writestr("../plugin.toml", "[plugin]\nid = \"evil\"\nversion = \"0.1.0\"\n[opencad]\napi_version = 15\n")
    z.writestr(f"../spri-ocs-{platform}.so", b"x")
PY
expect_reject "rejects path traversal in a bundle" "$d"

printf '\n%d passed, %d failed\n' "$passed" "$failed"
[ "$failed" -eq 0 ]
