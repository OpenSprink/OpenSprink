#!/usr/bin/env bash
# Retarget the plugin at a new Open CAD Studio release.
#
#   scripts/ocs-bump.sh <tag> <commit> <api_version>
#   e.g. scripts/ocs-bump.sh v2026.50 0123abc... 52
#
# * plugin.toml: api_version, the "built against" comment, patch version + 1
# * Cargo.toml (workspace): the same version
# * crates/spri-ocs/src/lib.rs: the API pin in the manifest test
# * README, docs, issue templates: "2026.xx" and "API vNN" text
# * crates/spri-ocs/Cargo.toml: the ocs_plugin_api git rev (only when the
#   dependency is a git dependency, as in the public repository)
#
# Cargo.lock and THIRD_PARTY_NOTICES.md are refreshed by the caller (they need
# cargo and network). Prints "old_tag old_api new_version" on success; exits 3
# when the plugin already targets <tag>.
set -euo pipefail

NEW_TAG="${1:?usage: ocs-bump.sh <tag> <commit> <api_version>}"
NEW_SHA="${2:?missing commit}"
NEW_API="${3:?missing api_version}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

die() { echo "ocs-bump: $*" >&2; exit "${2:-1}"; }
[[ "$NEW_TAG" =~ ^v[0-9]{4}\.[0-9]+$ ]] || die "tag '$NEW_TAG' is not vYYYY.NN"
[[ "$NEW_SHA" =~ ^[0-9a-f]{40}$ ]] || die "commit '$NEW_SHA' is not a full SHA"
[[ "$NEW_API" =~ ^[0-9]+$ ]] || die "api_version '$NEW_API' is not an integer"

PLUGIN_TOML=crates/spri-ocs/plugin.toml
OLD_API="$(sed -nE 's/^api_version = ([0-9]+).*/\1/p' "$PLUGIN_TOML")"
OLD_TAG="$(grep -oE 'release v[0-9]{4}\.[0-9]+' "$PLUGIN_TOML" | head -1 | cut -c9-)"
OLD_VERSION="$(sed -nE 's/^version = "([0-9]+\.[0-9]+\.[0-9]+)"/\1/p' "$PLUGIN_TOML")"
[ -n "$OLD_API" ] && [ -n "$OLD_TAG" ] && [ -n "$OLD_VERSION" ] \
    || die "cannot read api_version / release tag / version from $PLUGIN_TOML"
[ "$OLD_TAG" = "$NEW_TAG" ] && { echo "already targets $NEW_TAG"; exit 3; }
(( NEW_API >= OLD_API )) || die "api_version would go down ($OLD_API -> $NEW_API)"

IFS=. read -r MAJ MIN PAT <<<"$OLD_VERSION"
NEW_VERSION="$MAJ.$MIN.$((PAT + 1))"

old_rel="${OLD_TAG#v}"; new_rel="${NEW_TAG#v}"
old_rel_re="${old_rel//./\\.}"

# Version text in the user-facing files.
mapfile -t TEXT_FILES < <(ls README.md docs/*.md .github/ISSUE_TEMPLATE/*.yml "$PLUGIN_TOML" 2>/dev/null)
sed -i -E \
    -e "s/(^|[^0-9.])${old_rel_re}([^0-9]|$)/\1${new_rel}\2/g" \
    -e "s/\bv${OLD_API}\b/v${NEW_API}/g" \
    "${TEXT_FILES[@]}"

# Manifest.
sed -i -E \
    -e "s/^api_version = ${OLD_API}\b/api_version = ${NEW_API}/" \
    -e "s/^version = \"${OLD_VERSION//./\\.}\"/version = \"${NEW_VERSION}\"/" \
    "$PLUGIN_TOML"
sed -i -E "s/^version = \"${OLD_VERSION//./\\.}\"/version = \"${NEW_VERSION}\"/" Cargo.toml

# The manifest test pins the API it was built against.
sed -i -E \
    -e "s/major, ${OLD_API}\)/major, ${NEW_API})/g" \
    -e "s/api_version = ${OLD_API}\"/api_version = ${NEW_API}\"/g" \
    -e "s/v${old_rel_re} \(API v${OLD_API}\)/v${new_rel} (API v${NEW_API})/g" \
    crates/spri-ocs/src/lib.rs

# Public repository: move the git pin.
sed -i -E "s/^(ocs_plugin_api = \{ git = \"[^\"]+\", rev = \")[0-9a-f]{40}\"/\1${NEW_SHA}\"/" \
    crates/spri-ocs/Cargo.toml

# Every changed value must have landed.
grep -q "^api_version = ${NEW_API}$" "$PLUGIN_TOML" || die "plugin.toml api_version not updated"
grep -q "release ${NEW_TAG} " "$PLUGIN_TOML" || die "plugin.toml comment not updated"
grep -q "^version = \"${NEW_VERSION}\"" "$PLUGIN_TOML" || die "plugin.toml version not updated"
grep -q "^version = \"${NEW_VERSION}\"" Cargo.toml || die "Cargo.toml version not updated"
grep -q "major, ${NEW_API})" crates/spri-ocs/src/lib.rs || die "lib.rs API pin not updated"
if grep -q 'ocs_plugin_api = { git' crates/spri-ocs/Cargo.toml; then
    grep -q "rev = \"${NEW_SHA}\"" crates/spri-ocs/Cargo.toml || die "ocs_plugin_api rev not updated"
fi
if grep -rnE "(^|[^0-9.])${old_rel_re}([^0-9]|$)" "${TEXT_FILES[@]}" crates/spri-ocs/src/lib.rs; then
    die "old release ${old_rel} still mentioned (above)"
fi

# Changelog entry for the new version, above the newest one.
if [ -f CHANGELOG.md ]; then
    entry="## ${NEW_VERSION} — $(date -u +%Y-%m-%d)

Requires Open CAD Studio ${new_rel}.

- Built for Open CAD Studio ${new_rel} (plugin API v${NEW_API}). Builds for ${old_rel} do not
  load in ${new_rel}; earlier releases stay available for older Open CAD Studio versions.
"
    awk -v entry="$entry" '!done && /^## / { print entry; done = 1 } { print }' CHANGELOG.md > CHANGELOG.md.new
    mv CHANGELOG.md.new CHANGELOG.md
    grep -q "^## ${NEW_VERSION} " CHANGELOG.md || die "CHANGELOG.md entry not added"
fi

echo "$OLD_TAG $OLD_API $NEW_VERSION"
