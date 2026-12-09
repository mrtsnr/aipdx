#!/usr/bin/env bash
# Checks that the network rules of clippy reach every workspace crate.
#
# The rules live in the root `clippy.toml`, and the workspace lints of the root
# `Cargo.toml` raise them to `forbid`. Two local changes would switch them off for
# one crate without touching either file:
# - a `clippy.toml` or `.clippy.toml` between the crate and the root, because clippy
#   uses the first configuration file it finds going up from the crate;
# - a crate manifest without `workspace = true` in its `[lints]` table.
#
# Usage: tools/lints/check-lint-scope.sh
# Exit status: 0 when every crate is covered, 1 when one is not or cargo fails,
# 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0"
readonly CONFIG_NAMES=(clippy.toml .clippy.toml)

if (($# > 0)); then
    echo "$USAGE" >&2
    exit 2
fi

# An empty CDPATH keeps `cd` from printing the directory into `root`; `pwd -P`
# matches the resolved paths that cargo prints.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd -P)
readonly ROOT=$root

# Prints the manifest path of every workspace member, one per line.
member_manifests() {
    local metadata
    metadata=$(cargo metadata --manifest-path "$ROOT/Cargo.toml" --locked --no-deps \
        --format-version 1) || return
    grep -o '"manifest_path":"[^"]*"' <<<"$metadata" | cut -d '"' -f 4
}

# Succeeds when the manifest has `workspace = true` in its `[lints]` table. Other
# spellings of the same setting fail the check, which only costs a rewrite.
inherits_workspace_lints() {
    local line table=""
    while IFS= read -r line || [[ -n $line ]]; do
        line=${line%%#*}
        if [[ $line =~ ^[[:space:]]*\[ ]]; then
            table=${line//[][[:space:]]/}
        elif [[ $table == lints && $line =~ ^[[:space:]]*workspace[[:space:]]*=[[:space:]]*true[[:space:]]*$ ]]; then
            return 0
        fi
    done <"$1"
    return 1
}

# Reports every member that misses the workspace lints or has its own clippy
# configuration on the way up to the root.
check_member() {
    local manifest=$1 dir name status=0
    dir=${manifest%/*}
    if [[ ! -f $manifest ]]; then
        echo "error: cannot read the manifest $manifest" >&2
        return 1
    fi
    if ! inherits_workspace_lints "$manifest"; then
        echo "error: $manifest does not set \`workspace = true\` in its [lints] table" >&2
        status=1
    fi
    if [[ $dir != "$ROOT" && $dir != "$ROOT"/* ]]; then
        echo "error: $manifest lies outside the workspace directory $ROOT" >&2
        return 1
    fi
    while [[ $dir != "$ROOT" ]]; do
        for name in "${CONFIG_NAMES[@]}"; do
            if [[ -e $dir/$name ]]; then
                echo "error: $dir/$name would replace the root clippy.toml for $manifest" >&2
                status=1
            fi
        done
        dir=${dir%/*}
    done
    return "$status"
}

status=0
if [[ ! -f $ROOT/clippy.toml || -e $ROOT/.clippy.toml ]]; then
    echo "error: the workspace root needs clippy.toml and no .clippy.toml" >&2
    status=1
fi
if ! manifests=$(member_manifests); then
    echo "error: cargo metadata failed" >&2
    exit 1
fi
while IFS= read -r manifest; do
    check_member "$manifest" || status=1
done <<<"$manifests"
exit "$status"
