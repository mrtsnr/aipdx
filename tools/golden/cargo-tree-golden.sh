#!/bin/sh
# Compares the feature trees of `tokio` and `mio` with the recorded golden files.
#
# Their `net` features reach the application through a known dependency path today.
# Any new path (a new dependent or a newly enabled feature) changes the tree and the
# check fails, so the change gets reviewed before the golden file is updated.
#
# Usage: tools/golden/cargo-tree-golden.sh [--update]
set -eu

root=$(cd "$(dirname "$0")/../.." && pwd)
golden_dir="$root/tools/golden"
# Same release targets as the `[graph]` section of deny.toml.
targets="x86_64-unknown-linux-gnu aarch64-apple-darwin x86_64-apple-darwin x86_64-pc-windows-msvc"

# Prints the inverted feature tree of one crate for all release targets, with the
# checkout path replaced so the output does not depend on where the repository lives.
feature_tree() {
    set -- "$1"
    for target in $targets; do
        set -- "$@" --target "$target"
    done
    crate=$1
    shift
    # Captured first so a failing `cargo tree` is not hidden behind the pipe.
    tree=$(cargo tree --manifest-path "$root/Cargo.toml" --locked -e features -i "$crate" "$@")
    printf '%s\n' "$tree" | sed "s|$root|<workspace>|g"
}

status=0
for crate in tokio mio; do
    golden="$golden_dir/$crate-features.txt"
    if [ "${1:-}" = "--update" ]; then
        feature_tree "$crate" >"$golden"
        echo "updated $golden"
    elif ! feature_tree "$crate" | diff -u "$golden" -; then
        echo "feature tree of $crate differs from $golden" >&2
        status=1
    fi
done
exit "$status"
