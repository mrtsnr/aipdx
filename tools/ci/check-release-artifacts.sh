#!/usr/bin/env bash
# Checks that a release build carries none of the debug-only smoke code.
#
# The `smoke_info` command is registered only when debug assertions are on, and the
# `#/__smoke` page with its probe worker is built only into debug front ends. A
# release profile override (for example CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true)
# or a front end built in debug mode would ship them. The check looks for marker
# strings in the binary and in the front-end build output.
#
# Every marker must still occur in the sources (file contents or paths), so that a
# rename fails here instead of silently turning the check into a no-op. For the same
# reason the inputs must look like a build: the binary must carry the application
# identifier and the front-end output must have a non-empty index.html.
#
# Usage: tools/ci/check-release-artifacts.sh <binary> <frontend-dist-dir>
# Exit status: 0 when no marker is found, 1 when one is found or an input is
# missing, 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0 <binary> <frontend-dist-dir>"
# Source path of the debug-only command (kept in panic locations), its name, the
# route of the smoke page and the name of its probe worker.
readonly MARKERS=(commands/smoke.rs smoke_info __smoke probe-worker)
readonly SOURCE_DIRS=(src src-tauri/src)
readonly MAIN_CONFIG=src-tauri/tauri.conf.json
readonly FRONTEND_ENTRY=index.html

if (($# != 2)); then
    echo "$USAGE" >&2
    exit 2
fi
readonly BINARY=$1
readonly DIST_DIR=$2

# An empty CDPATH keeps `cd` from printing the directory into `root`.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
readonly ROOT=$root

if [[ ! -f $BINARY || ! -s $BINARY ]]; then
    echo "error: no binary at $BINARY" >&2
    exit 1
fi
if [[ ! -d $DIST_DIR || ! -s $DIST_DIR/$FRONTEND_ENTRY ]]; then
    echo "error: no front-end build output with $FRONTEND_ENTRY at $DIST_DIR" >&2
    exit 1
fi

failed=false

# Prints a message and marks the check as failed.
fail() {
    echo "error: $1" >&2
    failed=true
}

# Succeeds when the marker occurs in a tracked source file or in a tracked path.
# The path list is read first: `grep -q` in a pipeline would end the writer early
# and pipefail would turn that into a failure.
marker_in_sources() {
    local marker=$1
    git -C "$ROOT" grep -qF -e "$marker" -- "${SOURCE_DIRS[@]}" && return 0
    grep -qF -e "$marker" <<< "$source_paths"
}

source_paths=$(git -C "$ROOT" ls-files -- "${SOURCE_DIRS[@]}")
identifier=$(jq -er '.identifier' "$ROOT/$MAIN_CONFIG")
binary_strings=$(strings -a "$BINARY")
dist_paths=$(cd -- "$DIST_DIR" && find . -type f)

if ! grep -qF -e "$identifier" <<< "$binary_strings"; then
    echo "error: $BINARY does not carry the application identifier $identifier" >&2
    exit 1
fi

for marker in "${MARKERS[@]}"; do
    if ! marker_in_sources "$marker"; then
        fail "marker '$marker' no longer occurs in the sources; update MARKERS"
        continue
    fi
    if grep -qF -e "$marker" <<< "$binary_strings"; then
        fail "binary contains '$marker'"
    fi
    if grep -rqF -e "$marker" -- "$DIST_DIR" || grep -qF -e "$marker" <<< "$dist_paths"; then
        fail "front-end build output contains '$marker'"
    fi
done

if [[ $failed == true ]]; then
    exit 1
fi
echo "no debug-only smoke code in the release build"
