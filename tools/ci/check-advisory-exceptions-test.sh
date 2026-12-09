#!/usr/bin/env bash
# Tests tools/ci/check-advisory-exceptions.sh on small synthetic pairs of
# osv-scanner.toml and deny.toml: every way to accept an advisory past the rules
# must fail the check with its own message, and a valid pair must pass it. Each
# case runs a copy of the check in a directory of its own, written to a temporary
# directory and removed at the end, with today fixed through ADVISORY_CHECK_TODAY.
# A stand-in `cargo` that prints nothing answers the check's `cargo tree` calls,
# so the crates the check lists as lock-file-only count as not built; that part
# of the check is not tested here.
#
# Usage: tools/ci/check-advisory-exceptions-test.sh
# Exit status: 0 when every case behaves as expected, 1 when one does not, 2 on a
# usage error.
set -euo pipefail

readonly USAGE="usage: $0"
readonly FAIL=1
readonly PASS=0
readonly USAGE_ERROR=2
# The date every case treats as today, and dates counted from it.
readonly TODAY=2026-06-01
readonly TOMORROW=2026-06-02
readonly LAST_DAY_ALLOWED=2026-11-28
readonly FIRST_DAY_TOO_FAR=2026-11-29
# The advisory that the deny.toml of every case ignores, and one it does not.
readonly ADVISORY=RUSTSEC-2000-0001
readonly OTHER_ADVISORY=RUSTSEC-2000-0002

if (($# > 0)); then
    echo "$USAGE" >&2
    exit 2
fi

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
readonly CHECK=$script_dir/check-advisory-exceptions.sh
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/bin"
printf '#!/bin/sh\nexit 0\n' >"$work/bin/cargo"
chmod +x "$work/bin/cargo"
failures=0

# Creates the directory of a case with a copy of the check and a deny.toml that
# ignores ADVISORY, and prints its path.
new_case() {
    local dir=$work/$1
    mkdir -p "$dir/tools/ci"
    cp -- "$CHECK" "$dir/tools/ci/"
    printf '[advisories]\nignore = [{ id = "%s", reason = "test" }]\n' "$ADVISORY" >"$dir/deny.toml"
    printf '%s\n' "$dir"
}

# Reports a case that did not behave as expected, with the output of the check.
report() {
    echo "FAIL $1: $2" >&2
    sed 's/^/    /' "$work/$1.err" >&2
    failures=$((failures + 1))
}

# Runs the check of a case and compares its exit status with the expected one. A
# case expected to fail must print exactly one error, and that error must contain
# the expected text, so each case shows the rule it was written for.
expect() {
    local name=$1 wanted=$2 text=$3 today=$4 status=0 errors
    shift 4
    ADVISORY_CHECK_TODAY=$today PATH="$work/bin:$PATH" \
        "$work/$name/tools/ci/check-advisory-exceptions.sh" "$@" >/dev/null 2>"$work/$name.err" ||
        status=$?
    errors=$(grep -c '^error: ' "$work/$name.err" || true)
    if ((status != wanted)); then
        report "$name" "exit $status, expected $wanted"
    elif ((wanted == FAIL)) && ((errors != 1)); then
        report "$name" "$errors errors, expected 1"
    elif ((wanted == FAIL)) && ! grep -qF -- "$text" "$work/$name.err"; then
        report "$name" "the error does not contain '$text'"
    else
        echo "ok   $name"
    fi
}

# A case whose osv-scanner.toml is read from standard input, run on TODAY.
osv_case() {
    local name=$1 wanted=$2 text=${3:-}
    put_osv "$(new_case "$name")"
    expect "$name" "$wanted" "$text" "$TODAY"
}

# Writes standard input to the osv-scanner.toml of a case directory.
put_osv() {
    cat >"$1/osv-scanner.toml"
}

# Valid pairs: each one must pass.
osv_case accepted-in-both-files "$PASS" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
reason = "test"
TOML
osv_case expires-on-the-last-day-allowed "$PASS" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $LAST_DAY_ALLOWED
reason = "test"
TOML
osv_case no-exceptions "$PASS" <<'TOML'
# Nothing accepted.
TOML

# Keys other than IgnoredVulns: each one must fail. An empty PackageOverrides list
# changes nothing in the scan, but the check refuses it too: allowing exactly one
# key leaves no judgement about which values are harmless.
osv_case package-overrides "$FAIL" "sets PackageOverrides" <<TOML
[[PackageOverrides]]
name = "some-crate"
ecosystem = "crates.io"
ignore = true
effectiveUntil = $TOMORROW
reason = "test"
TOML
osv_case empty-package-overrides "$FAIL" "sets PackageOverrides" <<'TOML'
PackageOverrides = []
TOML
osv_case go-version-override "$FAIL" "sets GoVersionOverride" <<'TOML'
GoVersionOverride = "1.0.0"
TOML
osv_case unknown-key-beside-a-valid-entry "$FAIL" "sets Unknown" <<TOML
Unknown = true

[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
reason = "test"
TOML

# Expiry dates out of bounds or not dates: each one must fail.
osv_case expires-today "$FAIL" "$ADVISORY expired" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TODAY
reason = "test"
TOML
osv_case zero-date "$FAIL" "$ADVISORY expired" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = 0001-01-01
reason = "test"
TOML
osv_case expires-too-far-ahead "$FAIL" "$ADVISORY expires on $FIRST_DAY_TOO_FAR, more than" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $FIRST_DAY_TOO_FAR
reason = "test"
TOML
osv_case no-date "$FAIL" "$ADVISORY has no effectiveUntil" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
reason = "test"
TOML
osv_case deprecated-date-name-only "$FAIL" "$ADVISORY has no effectiveUntil" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
ignoreUntil = $TOMORROW
reason = "test"
TOML
osv_case date-as-words "$FAIL" "$ADVISORY has an effectiveUntil that is not a date" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = "next month"
reason = "test"
TOML
osv_case day-that-does-not-exist "$FAIL" "$ADVISORY has an effectiveUntil that is not a date" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = "2026-02-30"
reason = "test"
TOML
osv_case date-without-dashes "$FAIL" "$ADVISORY has an effectiveUntil that is not a date" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = "20260602"
reason = "test"
TOML
osv_case date-with-a-time "$FAIL" "$ADVISORY has an effectiveUntil that is not a date" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = ${TOMORROW}T00:00:00Z
reason = "test"
TOML

# Entries the rest of the check refuses.
osv_case no-reason "$FAIL" "$ADVISORY has no reason" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
TOML
osv_case not-ignored-in-deny "$FAIL" "$OTHER_ADVISORY is neither ignored in deny.toml" <<TOML
[[IgnoredVulns]]
id = "$OTHER_ADVISORY"
effectiveUntil = $TOMORROW
reason = "test"
TOML

# Usage errors.
put_osv "$(new_case too-many-arguments)" <<'TOML'
# Nothing accepted.
TOML
expect too-many-arguments "$USAGE_ERROR" "" "$TODAY" extra
put_osv "$(new_case today-not-a-date)" <<'TOML'
# Nothing accepted.
TOML
expect today-not-a-date "$USAGE_ERROR" "" 2026-13-01

if ((failures > 0)); then
    echo "$failures case(s) failed" >&2
    exit 1
fi
echo "all cases behave as expected"
