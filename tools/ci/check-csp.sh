#!/usr/bin/env bash
# Checks the Content Security Policy settings of the Tauri configuration.
#
# The policy in src-tauri/tauri.conf.json must be exactly the policy below, together
# with the two settings that belong to it: Tauri may not add hashes or nonces to
# `style-src` (they would make the browser ignore 'unsafe-inline'), and the object
# prototype stays frozen. No other tauri*.conf.json may set anything under
# `app.security`, because Tauri merges those files over the main one.
#
# Usage: tools/ci/check-csp.sh
# Exit status: 0 when the settings match, 1 when one differs or a file is
# unreadable, 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0"
readonly EXPECTED_CSP="default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self'; connect-src ipc: http://ipc.localhost; media-src 'none'; object-src 'none'; frame-src 'none'; child-src 'none'; worker-src 'self'; manifest-src 'none'; base-uri 'none'; form-action 'none'"
readonly EXPECTED_UNMODIFIED_DIRECTIVES='["style-src"]'

if (($# > 0)); then
    echo "$USAGE" >&2
    exit 2
fi

# An empty CDPATH keeps `cd` from printing the directory into `root`.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
readonly ROOT=$root
readonly MAIN_CONFIG="$ROOT/src-tauri/tauri.conf.json"

failed=false

# Prints a message and marks the check as failed.
fail() {
    echo "error: $1" >&2
    failed=true
}

csp=$(jq -er '.app.security.csp' "$MAIN_CONFIG") || {
    echo "error: no app.security.csp string in $MAIN_CONFIG" >&2
    exit 1
}
if [[ $csp != "$EXPECTED_CSP" ]]; then
    fail "app.security.csp differs from the expected policy"
    printf '  expected: %s\n  found:    %s\n' "$EXPECTED_CSP" "$csp" >&2
fi

unmodified=$(jq -c '.app.security.dangerousDisableAssetCspModification' "$MAIN_CONFIG")
if [[ $unmodified != "$EXPECTED_UNMODIFIED_DIRECTIVES" ]]; then
    fail "app.security.dangerousDisableAssetCspModification is $unmodified, expected $EXPECTED_UNMODIFIED_DIRECTIVES"
fi

if [[ $(jq '.app.security.freezePrototype' "$MAIN_CONFIG") != true ]]; then
    fail "app.security.freezePrototype must be true"
fi

for overlay in "$ROOT"/src-tauri/tauri*.conf.json; do
    [[ $overlay == "$MAIN_CONFIG" ]] && continue
    if ! jq -e '.app.security == null' "$overlay" > /dev/null; then
        fail "${overlay#"$ROOT"/} overrides app.security"
    fi
done

if [[ $failed == true ]]; then
    exit 1
fi
echo "CSP settings match"
