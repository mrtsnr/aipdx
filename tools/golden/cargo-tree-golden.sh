#!/usr/bin/env bash
# Compares the feature trees of `tokio` and `mio` with the recorded golden files.
#
# Their `net` features reach the application through a known dependency path today.
# Any new path (a new dependent or a newly enabled feature) changes the tree and the
# check fails, so the change gets reviewed before the golden file is updated.
#
# Usage: tools/golden/cargo-tree-golden.sh [--update]
# Exit status: 0 when the trees match (or were updated), 1 when a tree differs or
# cargo fails, 2 on a usage error. A failed update leaves the golden files untouched.
set -euo pipefail

readonly USAGE="usage: $0 [--update]"
readonly CRATES=(tokio mio)
# Same targets as the `[graph]` section of deny.toml.
readonly TARGETS=(
    x86_64-unknown-linux-gnu
    aarch64-unknown-linux-gnu
    aarch64-apple-darwin
    x86_64-apple-darwin
    x86_64-pc-windows-msvc
)

# An empty CDPATH keeps `cd` from printing the directory into `root`.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
readonly ROOT=$root
readonly GOLDEN_DIR="$ROOT/tools/golden"

# Prints the inverted feature tree of one crate for all targets, without colours, with
# UTF-8 tree lines and with the checkout path replaced, so the output does not depend
# on the terminal settings or on where the repository lives.
feature_tree() {
    local crate=$1 target tree
    local target_args=()
    for target in "${TARGETS[@]}"; do
        target_args+=(--target "$target")
    done
    # `|| return` keeps a cargo failure fatal even where the caller tests the result.
    tree=$(cargo tree --manifest-path "$ROOT/Cargo.toml" --locked --color never \
        --charset utf8 -e features -i "$crate" "${target_args[@]}") || return
    printf '%s\n' "${tree//"$ROOT"/<workspace>}"
}

# Writes the current tree of every crate into the given directory.
write_trees() {
    local dir=$1 crate
    for crate in "${CRATES[@]}"; do
        if ! feature_tree "$crate" >"$dir/$crate-features.txt"; then
            echo "error: cargo tree failed for $crate" >&2
            return 1
        fi
    done
}

# Regenerates every golden file; nothing is replaced unless all trees were produced.
update() {
    local crate
    write_trees "$work_dir" || return
    for crate in "${CRATES[@]}"; do
        mv -f "$work_dir/$crate-features.txt" "$GOLDEN_DIR/$crate-features.txt"
        echo "updated $GOLDEN_DIR/$crate-features.txt"
    done
}

# Compares every current tree with its golden file.
check() {
    local crate golden status=0
    write_trees "$work_dir" || return
    for crate in "${CRATES[@]}"; do
        golden="$GOLDEN_DIR/$crate-features.txt"
        if ! diff -u "$golden" "$work_dir/$crate-features.txt"; then
            echo "error: feature tree of $crate differs from $golden" >&2
            status=1
        fi
    done
    return "$status"
}

mode=check
if (($# > 1)); then
    echo "$USAGE" >&2
    exit 2
elif (($# == 1)); then
    if [[ $1 != --update ]]; then
        echo "$USAGE" >&2
        exit 2
    fi
    mode=update
fi

# Created next to the golden files so the final `mv` stays on one file system.
work_dir=$(mktemp -d "$GOLDEN_DIR/.golden.XXXXXX")
readonly work_dir
trap 'rm -rf -- "$work_dir"' EXIT

"$mode"
