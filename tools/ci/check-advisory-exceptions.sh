#!/usr/bin/env bash
# Checks the advisories that osv-scanner.toml tells the dependency scan to accept.
#
# - IgnoredVulns is the only key in osv-scanner.toml. The scanner reads others
#   too, PackageOverrides among them, which drops whole packages from the scan
#   and needs no expiry date; a file that sets any of them fails the check, even
#   with an empty value, so nothing narrows the scan past the rules below.
# - Every entry sets an `id`, a `reason` and an `effectiveUntil` date and no other
#   key (ENTRY_KEYS), so each exception expires. `ignoreUntil`, the deprecated
#   name of the date, does not count and fails the check. The scanner matches
#   entry keys regardless of case, so a second `EffectiveUntil` or `ID` in an
#   entry could replace the value this check reads; any such key fails it too.
# - The date is a plain TOML date after today, in UTC, and at most MAX_DAYS_AHEAD
#   days later: an expired exception fails the check, and no exception is set
#   far ahead.
# - Every advisory is either ignored in deny.toml as well, under the same ID (the
#   reasons may differ), or listed in LOCK_ONLY below with its crate.
# - No crate in LOCK_ONLY is built: `cargo tree -i` prints nothing for it on any
#   target, with all features and dev-dependencies. Once a crate is built, its
#   exception must be reviewed.
#
# Needs the crates in the cargo cache (`cargo fetch --locked`); reads no network.
# Usage: tools/ci/check-advisory-exceptions.sh
# ADVISORY_CHECK_TODAY=YYYY-MM-DD replaces today's date; it exists only for the
# test of this check, which needs a fixed date.
# Exit status: 0 when every exception holds; 1 when one does not or a file cannot
# be read as TOML; 2 on a usage error, a missing tool (TOOLS) or an
# ADVISORY_CHECK_TODAY that is not a date. A value whose TOML type the check does
# not expect, such as a string for IgnoredVulns, stops jq with its own status
# (5), so the check fails then as well.
set -euo pipefail

readonly USAGE="usage: $0"
# The commands the check runs besides bash and coreutils.
readonly -a TOOLS=(python3 jq cargo)
# The one key of osv-scanner.toml that the check reads and allows.
readonly ALLOWED_KEY=IgnoredVulns
# The keys an IgnoredVulns entry may set, spelled exactly so.
readonly -a ENTRY_KEYS=(id effectiveUntil reason)
# How many days after today an exception may expire at the latest.
readonly MAX_DAYS_AHEAD=180
# A plain TOML date as the TOML reader below prints it; it prints a date with a
# time or an offset differently, so those do not match.
readonly DATE_PATTERN='^[0-9]{4}-[0-9]{2}-[0-9]{2}$'
# Prints how many days the second date lies after the first, both YYYY-MM-DD;
# fails on a date that does not exist.
readonly DAYS_BETWEEN='import datetime, sys
first, second = (datetime.date.fromisoformat(arg) for arg in sys.argv[1:3])
print((second - first).days)'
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

for tool in "${TOOLS[@]}"; do
    if ! command -v "$tool" >/dev/null; then
        echo "error: $tool is not installed; this check needs ${TOOLS[*]}" >&2
        exit 2
    fi
done

today=${ADVISORY_CHECK_TODAY:-$(date -u +%Y-%m-%d)}
if [[ ! $today =~ $DATE_PATTERN ]] ||
    ! python3 -I -c "$DAYS_BETWEEN" "$today" "$today" >/dev/null 2>&1; then
    echo "error: ADVISORY_CHECK_TODAY is not a date (YYYY-MM-DD): $today" >&2
    exit 2
fi
readonly TODAY=$today

# An empty CDPATH keeps `cd` from printing the directory into `root`.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
readonly ROOT=$root

failed=false

# Prints a message and marks the check as failed.
fail() {
    echo "error: $1" >&2
    failed=true
}

# Checks that the effectiveUntil date of an advisory lies after today and at most
# MAX_DAYS_AHEAD days later.
check_until() {
    local id=$1 until=$2 days
    if [[ -z $until ]]; then
        fail "$id has no effectiveUntil date in osv-scanner.toml"
    elif [[ ! $until =~ $DATE_PATTERN ]] ||
        ! days=$(python3 -I -c "$DAYS_BETWEEN" "$TODAY" "$until" 2>/dev/null); then
        fail "$id has an effectiveUntil that is not a date (YYYY-MM-DD): $until"
    elif ((days <= 0)); then
        fail "$id expired: its effectiveUntil $until is not after today, $TODAY"
    elif ((days > MAX_DAYS_AHEAD)); then
        fail "$id expires on $until, more than $MAX_DAYS_AHEAD days after today, $TODAY"
    fi
}

osv=$(python3 -I -c "$TOML_TO_JSON" "$ROOT/osv-scanner.toml")
deny=$(python3 -I -c "$TOML_TO_JSON" "$ROOT/deny.toml")
deny_ids=$(jq -r '.advisories.ignore // [] | .[] | .id? // .' <<< "$deny")
# Keys of osv-scanner.toml other than ALLOWED_KEY, printed as JSON strings so that
# an empty key still prints a line and a key with a line break prints only one.
other_keys=$(jq -r --arg allowed "$ALLOWED_KEY" \
    'keys_unsorted[] | select(. != $allowed) | tojson' <<< "$osv")
# Keys of IgnoredVulns entries outside ENTRY_KEYS, printed the same way.
entry_keys=$(jq -r '.IgnoredVulns // [] | .[] | keys_unsorted[]
    | select(IN($ARGS.positional[]) | not) | tojson' --args "${ENTRY_KEYS[@]}" <<< "$osv")
# One line per entry; the unit separator keeps empty fields, which a tab would merge.
entries=$(jq -r '.IgnoredVulns // [] | .[]
    | [.id // "", .effectiveUntil // "", .reason // ""] | join("\u001f")' <<< "$osv")

while IFS= read -r key; do
    fail "osv-scanner.toml sets $key; only $ALLOWED_KEY may be set, so this check sees it all"
done < <([[ -z $other_keys ]] || printf '%s\n' "$other_keys")

while IFS= read -r key; do
    fail "an IgnoredVulns entry sets the key $key; an entry may set only ${ENTRY_KEYS[*]}"
done < <([[ -z $entry_keys ]] || printf '%s\n' "$entry_keys")

while IFS=$'\x1f' read -r id until reason; do
    if [[ -z $id ]]; then
        fail "an IgnoredVulns entry has no id"
        continue
    fi
    check_until "$id" "$until"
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
