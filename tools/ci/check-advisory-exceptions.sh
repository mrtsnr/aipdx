#!/usr/bin/env bash
# Checks the advisories that osv-scanner.toml tells the dependency scan to accept.
#
# - IgnoredVulns is the only key in osv-scanner.toml. The scanner reads others
#   too, PackageOverrides among them, which drops whole packages from the scan
#   and needs no expiry date; a file that sets any of them fails the check, even
#   with an empty value, so nothing narrows the scan past the rules below.
# - Every entry has a `reason` and an `effectiveUntil` date, so each exception
#   expires (`ignoreUntil`, its deprecated name, does not count).
# - Every advisory is either ignored in deny.toml as well, for the reason given
#   there, or listed in LOCK_ONLY below with its crate.
# - No crate in LOCK_ONLY is built: `cargo tree -i` prints nothing for it on any
#   target, with all features and dev-dependencies. Once a crate is built, its
#   exception must be reviewed.
#
# Needs the crates in the cargo cache (`cargo fetch --locked`); reads no network.
# Usage: tools/ci/check-advisory-exceptions.sh
# Exit status: 0 when every exception holds, 1 when one does not or a file is
# unreadable, 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0"
# The one key of osv-scanner.toml that the check reads and allows.
readonly ALLOWED_KEY=IgnoredVulns
# Advisories accepted because their crate is in Cargo.lock only: advisory ID, crate.
declare -rA LOCK_ONLY=([RUSTSEC-2026-0543]=chrono)
# Reads a TOML file and prints it as JSON; dates become strings.
readonly TOML_TO_JSON='import json, sys, tomllib
with open(sys.argv[1], "rb") as f:
    json.dump(tomllib.load(f), sys.stdout, default=str)'

if (($# > 0)); then
    echo "$USAGE" >&2
    exit 2
fi

# An empty CDPATH keeps `cd` from printing the directory into `root`.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
readonly ROOT=$root

failed=false

# Prints a message and marks the check as failed.
fail() {
    echo "error: $1" >&2
    failed=true
}

osv=$(python3 -I -c "$TOML_TO_JSON" "$ROOT/osv-scanner.toml")
deny=$(python3 -I -c "$TOML_TO_JSON" "$ROOT/deny.toml")
deny_ids=$(jq -r '.advisories.ignore // [] | .[] | .id? // .' <<< "$deny")
other_keys=$(jq -r --arg allowed "$ALLOWED_KEY" \
    'keys_unsorted[] | select(. != $allowed)' <<< "$osv")
# One line per entry; the unit separator keeps empty fields, which a tab would merge.
entries=$(jq -r '.IgnoredVulns // [] | .[]
    | [.id // "(entry without id)", .effectiveUntil // "", .reason // ""] | join("\u001f")' <<< "$osv")

while IFS= read -r key; do
    fail "osv-scanner.toml sets $key; only $ALLOWED_KEY may be set, so this check sees it all"
done < <([[ -z $other_keys ]] || printf '%s\n' "$other_keys")

while IFS=$'\x1f' read -r id until reason; do
    [[ -n $until ]] || fail "$id has no effectiveUntil date in osv-scanner.toml"
    [[ -n $reason ]] || fail "$id has no reason in osv-scanner.toml"
    grep -qxF -- "$id" <<< "$deny_ids" || [[ -n ${LOCK_ONLY[$id]:-} ]] ||
        fail "$id is neither ignored in deny.toml nor listed as lock-file-only"
done < <([[ -z $entries ]] || printf '%s\n' "$entries")

for id in "${!LOCK_ONLY[@]}"; do
    crate=${LOCK_ONLY[$id]}
    if ! users=$(cargo tree --manifest-path "$ROOT/Cargo.toml" --locked --offline -i "$crate" \
        --target all --all-features -e normal,build,dev); then
        fail "cargo tree failed for $crate ($id); is it still in Cargo.lock?"
    elif [[ -n $users ]]; then
        fail "$crate ($id) is built, so its exception no longer holds:"$'\n'"$users"
    fi
done

[[ $failed == false ]]
