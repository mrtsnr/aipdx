#!/usr/bin/env bash
# Checks the capabilities that grant the webview access to commands.
#
# The main Tauri configuration names the active capabilities in
# `app.security.capabilities`; an empty or missing list would enable every file in
# src-tauri/capabilities. The expected state is pinned here, so that widening it
# needs a deliberate change to this script:
# - the list is exactly ["default"] (tools/ci/check-csp.sh also keeps other
#   configuration files from changing it);
# - src-tauri/capabilities holds default.json and nothing else;
# - default.json grants exactly the permissions below to the main window, with no
#   remote URLs, no other windows or webviews and no platform list. Only `$schema`
#   and `description` may be added.
#
# Usage: tools/ci/check-capabilities.sh
# Exit status: 0 when the capabilities match, 1 when one differs or a file is
# unreadable, 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0"
readonly EXPECTED_LIST='["default"]'
readonly EXPECTED_FILES=(default.json)
readonly EXPECTED_CAPABILITY='{
  "identifier": "default",
  "windows": ["main"],
  "permissions": [
    "allow-get-session",
    "allow-index-status",
    "allow-list-projects",
    "allow-list-sessions",
    "allow-smoke-info",
    "core:default"
  ]
}'

if (($# > 0)); then
    echo "$USAGE" >&2
    exit 2
fi

# An empty CDPATH keeps `cd` from printing the directory into `root`.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
readonly ROOT=$root
readonly MAIN_CONFIG="$ROOT/src-tauri/tauri.conf.json"
readonly CAPABILITY_DIR="$ROOT/src-tauri/capabilities"

failed=false

# Prints a message and marks the check as failed.
fail() {
    echo "error: $1" >&2
    failed=true
}

# Compares one capability file with the expected capability; permission order is
# free, duplicates are not.
check_capability_file() {
    local file=$1
    if ! jq -es --argjson expected "$EXPECTED_CAPABILITY" '
        length == 1 and (.[0] | type == "object")
        and (.[0].permissions | type == "array" and length == (unique | length))
        and (.[0] | del(."$schema", .description) | .permissions |= sort)
            == ($expected | .permissions |= sort)' "$file" > /dev/null; then
        fail "${file#"$ROOT"/} differs from the expected capability"
        printf '  expected (plus $schema and description): %s\n' \
            "$(jq -c . <<< "$EXPECTED_CAPABILITY")" >&2
    fi
}

list=$(jq -c '.app.security.capabilities' "$MAIN_CONFIG") || list=unreadable
if [[ $list != "$EXPECTED_LIST" ]]; then
    fail "app.security.capabilities is $list, expected $EXPECTED_LIST"
fi

found_files=$(find "$CAPABILITY_DIR" -mindepth 1 -printf '%P\n' | LC_ALL=C sort) ||
    found_files=unreadable
expected_files=$(printf '%s\n' "${EXPECTED_FILES[@]}" | LC_ALL=C sort)
if [[ $found_files != "$expected_files" ]]; then
    fail "src-tauri/capabilities holds [${found_files//$'\n'/, }], expected [${expected_files//$'\n'/, }]"
fi

for name in "${EXPECTED_FILES[@]}"; do
    check_capability_file "$CAPABILITY_DIR/$name"
done

if [[ $failed == true ]]; then
    exit 1
fi
echo "capabilities match"
