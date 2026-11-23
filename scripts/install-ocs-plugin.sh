#!/usr/bin/env bash
# Build the `spri-ocs` Open CAD Studio plugin and install it into the user's
# OCS plugins folder.
#
# Layout (see OpenCADStudio/docs/plugin-architecture.md):
#   ${OCS_PLUGINS_DIR:-$HOME/.config/OpenCADStudio/plugins}/spri-ocs/
#       spri-ocs/plugin.toml
#       spri-ocs/libspri_ocs.so      (Linux; .dylib on macOS, .dll on Windows)
#
# The script is idempotent: re-running rebuilds and overwrites the package
# folder. It never edits OpenCADStudio/ and never touches the GUI.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SPRI_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
CRATE_DIR="$SPRI_ROOT/crates/spri-ocs"
TARGET_DIR="${CARGO_TARGET_DIR:-$SPRI_ROOT/target}"

export PATH="${HOME}/.cargo/bin:${PATH}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

echo "==> building spri-ocs (release, CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS)"
cargo build --release -p spri-ocs --manifest-path "$SPRI_ROOT/Cargo.toml"

case "$(uname -s)" in
    Linux)  LIB_NAME="libspri_ocs.so" ;;
    Darwin) LIB_NAME="libspri_ocs.dylib" ;;
    MINGW*|MSYS*|CYGWIN*) LIB_NAME="spri_ocs.dll" ;;
    *)
        echo "error: unsupported platform $(uname -s)" >&2
        exit 1
        ;;
esac

LIB_PATH="$TARGET_DIR/release/$LIB_NAME"
if [[ ! -f "$LIB_PATH" ]]; then
    echo "error: expected library not found: $LIB_PATH" >&2
    exit 1
fi

if [[ "$(uname -s)" == "Darwin" ]]; then
    DEFAULT_PLUGINS_DIR="$HOME/Library/Application Support/OpenCADStudio/plugins"
else
    DEFAULT_PLUGINS_DIR="$HOME/.config/OpenCADStudio/plugins"
fi
PLUGINS_DIR="${OCS_PLUGINS_DIR:-$DEFAULT_PLUGINS_DIR}"
DEST_DIR="$PLUGINS_DIR/spri-ocs"

echo "==> installing into $DEST_DIR"
mkdir -p "$DEST_DIR"
# Replace atomically: a running Open CAD Studio maps the old library; overwriting it in
# place can crash that session, a rename leaves the mapped file intact.
cp -f "$LIB_PATH" "$DEST_DIR/.$LIB_NAME.new" && mv -f "$DEST_DIR/.$LIB_NAME.new" "$DEST_DIR/$LIB_NAME"
cp -f "$CRATE_DIR/plugin.toml" "$DEST_DIR/plugin.toml"

echo "==> installed:"
echo "    $DEST_DIR/plugin.toml"
echo "    $DEST_DIR/$LIB_NAME"
echo "==> restart Open CAD Studio; the ribbon tab \"Sprinkler\" and its commands appear."
