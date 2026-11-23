#!/usr/bin/env bash
# Validate the in-tree symbol data of the spri-symbols crate.
#
# The symbol data lives in `crates/spri-symbols/data/<library>/`, one JSON
# file per symbol. The JSON files are embedded at compile time
# by `crates/spri-symbols/build.rs`, so the plugin never needs them at runtime.
# This script checks that the data is present and well formed before a build.
#
# Usage:
#   scripts/sync-symbols.sh [SPRI_ROOT]
#   SPRI_ROOT=/path/to/project scripts/sync-symbols.sh
set -euo pipefail

project_root="${1:-${SPRI_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}}"
data_root="$project_root/crates/spri-symbols/data"

if [ ! -d "$data_root" ]; then
    echo "sync-symbols: symbol data directory missing: $data_root" >&2
    exit 1
fi

status=0
for lib_dir in "$data_root"/*/; do
    [ -d "$lib_dir" ] || continue
    lib="$(basename "$lib_dir")"
    count=0
    for file in "$lib_dir"*.json; do
        [ -e "$file" ] || continue
        count=$((count + 1))
        if ! python3 -I -c 'import json, sys
with open(sys.argv[1], "r", encoding="utf-8") as handle:
    data = json.load(handle)
if not isinstance(data, dict) or not data.get("primitives"):
    raise SystemExit("missing non-empty \"primitives\"")
' "$file" 2>/dev/null; then
            echo "sync-symbols: $lib: invalid symbol file: $file" >&2
            status=1
        fi
    done
    if [ "$count" -eq 0 ]; then
        echo "sync-symbols: $lib: no JSON symbol files in $lib_dir" >&2
        status=1
    else
        echo "sync-symbols: $lib: $count JSON files validated"
    fi
done

if [ "$status" -ne 0 ]; then
    exit "$status"
fi

echo "sync-symbols: in-tree symbol data is valid"
