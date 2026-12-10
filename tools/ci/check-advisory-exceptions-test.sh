#!/usr/bin/env bash
# Tests tools/ci/check-advisory-exceptions.sh on small synthetic pairs of
# osv-scanner.toml and deny.toml: every way to accept an advisory past the rules
# must fail the check with its own message, and a valid pair must pass it. Each
# case runs a copy of the check in a directory of its own, written to a temporary
# directory and removed at the end, with today fixed through ADVISORY_CHECK_TODAY;
# the one case that reads today from the clock gets it from a stand-in `date`.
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
# An advisory ID that contains ADVISORY without being it.
readonly LONGER_ADVISORY=${ADVISORY}1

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
# A stand-in `date` for a time zone a day ahead of UTC: it prints TODAY when asked
# for UTC (-u) and TOMORROW otherwise, whatever the format asked for.
mkdir "$work/clock"
cat >"$work/clock/date" <<SH
#!/bin/sh
for arg; do [ "\$arg" = -u ] && { echo $TODAY; exit 0; }; done
echo $TOMORROW
SH
chmod +x "$work/clock/date"
# The PATH of every case, unless the variable search_path replaces it.
readonly SEARCH_PATH=$work/bin:$PATH
# A PATH with bash, jq and the stand-in cargo, but without python3.
mkdir "$work/no-python"
for tool in bash jq cargo; do
    ln -s -- "$(PATH=$SEARCH_PATH command -v "$tool")" "$work/no-python/$tool"
done
failures=0

# Creates the directory of a case with a copy of the check and a deny.toml that
# ignores ADVISORY, and prints its path.
new_case() {
    local dir=$work/$1
    mkdir -p "$dir/tools/ci"
    cp -- "$CHECK" "$dir/tools/ci/"
    put_deny "$dir" "$ADVISORY"
    printf '%s\n' "$dir"
}

# Writes a deny.toml that ignores the given advisory to a case directory.
put_deny() {
    printf '[advisories]\nignore = [{ id = "%s", reason = "test" }]\n' "$2" >"$1/deny.toml"
}

# Reports a case that did not behave as expected, with the output of the check.
report() {
    echo "FAIL $1: $2" >&2
    sed 's/^/    /' "$work/$1.err" >&2
    failures=$((failures + 1))
}

# Runs the check of a case and compares its exit status with the expected one.
# The expected text has one line per error the case must print: the check must
# print exactly that many errors, and each line must appear in them, so each case
# shows the rules it was written for; nothing else may be printed beside them,
# such as an error of bash itself. An empty text expects no error.
expect() {
    local name=$1 wanted=$2 text=$3 today=$4 status=0 errors others=0 wanted_errors=0 missing=''
    shift 4
    ADVISORY_CHECK_TODAY=$today PATH=${search_path:-$SEARCH_PATH} \
        "$work/$name/tools/ci/check-advisory-exceptions.sh" "$@" >/dev/null 2>"$work/$name.err" ||
        status=$?
    errors=$(grep -c '^error: ' "$work/$name.err" || true)
    if [[ -n $text ]]; then
        others=$(grep -vc '^error: ' "$work/$name.err" || true)
        wanted_errors=$(wc -l <<< "$text")
        missing=$(missing_text "$name" "$text")
    fi
    if ((status != wanted)); then
        report "$name" "exit $status, expected $wanted"
    elif ((errors != wanted_errors)); then
        report "$name" "$errors errors, expected $wanted_errors"
    elif ((others > 0)); then
        report "$name" "$others lines other than errors"
    elif [[ -n $missing ]]; then
        report "$name" "the errors do not contain '$missing'"
    else
        echo "ok   $name"
    fi
}

# Prints the first line of an expected text that the errors of a case lack.
missing_text() {
    local name=$1 text=$2 line
    while IFS= read -r line; do
        if ! grep -qF -- "$line" "$work/$name.err"; then
            printf '%s\n' "$line"
            return
        fi
    done <<< "$text"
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

# Valid pairs, whose entries set only id, effectiveUntil and reason: each one
# must pass.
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
osv_case package-overrides "$FAIL" 'sets "PackageOverrides"' <<TOML
[[PackageOverrides]]
name = "some-crate"
ecosystem = "crates.io"
ignore = true
effectiveUntil = $TOMORROW
reason = "test"
TOML
osv_case empty-package-overrides "$FAIL" 'sets "PackageOverrides"' <<'TOML'
PackageOverrides = []
TOML
osv_case go-version-override "$FAIL" 'sets "GoVersionOverride"' <<'TOML'
GoVersionOverride = "1.0.0"
TOML
osv_case unknown-key-beside-a-valid-entry "$FAIL" 'sets "Unknown"' <<TOML
Unknown = true

[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
reason = "test"
TOML
osv_case second-list-key-in-lower-case "$FAIL" 'sets "ignoredVulns"' <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
reason = "test"

[[ignoredVulns]]
id = "$ADVISORY"
effectiveUntil = 2099-12-31
reason = "test"
TOML
# A key that is empty or holds a line break is named whole, in one error.
osv_case empty-key "$FAIL" 'sets ""' <<'TOML'
"" = true
TOML
osv_case key-with-a-line-break "$FAIL" 'sets "a\nb"' <<'TOML'
"a\nb" = 1
TOML

# Entry keys other than id, effectiveUntil and reason: each one must fail. The
# scanner matches entry keys regardless of case, so a second key that differs
# only in case could replace the value the check reads.
osv_case second-date-key-in-upper-case "$FAIL" 'sets the key "EffectiveUntil"' <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
EffectiveUntil = 2099-12-31
reason = "test"
TOML
osv_case second-date-key-in-lower-case "$FAIL" 'sets the key "effectiveuntil"' <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
effectiveuntil = 0001-01-01
reason = "test"
TOML
osv_case second-id-key "$FAIL" 'sets the key "ID"' <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
ID = "$OTHER_ADVISORY"
effectiveUntil = $TOMORROW
reason = "test"
TOML
osv_case deprecated-date-name-beside-a-valid-date "$FAIL" 'sets the key "ignoreUntil"' <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
ignoreUntil = $TOMORROW
reason = "test"
TOML
osv_case empty-key-in-an-entry "$FAIL" 'sets the key ""' <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
reason = "test"
"" = true
TOML
osv_case unknown-key-in-a-second-entry "$FAIL" 'sets the key "note"' <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
reason = "test"

[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
reason = "test"
note = "test"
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
osv_case deprecated-date-name-only "$FAIL" \
    "$ADVISORY has no effectiveUntil"$'\n''sets the key "ignoreUntil"' <<TOML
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
osv_case entry-without-id "$FAIL" "an IgnoredVulns entry has no id" <<TOML
[[IgnoredVulns]]
effectiveUntil = $TOMORROW
reason = "test"
TOML
osv_case empty-id "$FAIL" "an IgnoredVulns entry has no id" <<TOML
[[IgnoredVulns]]
id = ""
effectiveUntil = $TOMORROW
reason = "test"
TOML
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
# deny.toml ignores only an advisory whose ID contains ADVISORY: IDs match whole.
case_dir=$(new_case id-inside-a-longer-deny-id)
put_deny "$case_dir" "$LONGER_ADVISORY"
put_osv "$case_dir" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
reason = "test"
TOML
expect id-inside-a-longer-deny-id "$FAIL" "$ADVISORY is neither ignored in deny.toml" "$TODAY"

# Today read from the clock: the check must take the day in UTC. The entry expires
# on the day after today in UTC, which is today where the stand-in date runs.
put_osv "$(new_case today-from-the-clock-in-utc)" <<TOML
[[IgnoredVulns]]
id = "$ADVISORY"
effectiveUntil = $TOMORROW
reason = "test"
TOML
search_path=$work/clock:$SEARCH_PATH expect today-from-the-clock-in-utc "$PASS" "" ""

# Usage errors.
put_osv "$(new_case too-many-arguments)" <<'TOML'
# Nothing accepted.
TOML
expect too-many-arguments "$USAGE_ERROR" "" "$TODAY" extra
put_osv "$(new_case today-not-a-date)" <<'TOML'
# Nothing accepted.
TOML
expect today-not-a-date "$USAGE_ERROR" "ADVISORY_CHECK_TODAY is not a date" 2026-13-01
put_osv "$(new_case python-not-installed)" <<'TOML'
# Nothing accepted.
TOML
search_path=$work/no-python expect python-not-installed "$USAGE_ERROR" "python3 is not installed" "$TODAY"

if ((failures > 0)); then
    echo "$failures case(s) failed" >&2
    exit 1
fi
echo "all cases behave as expected"
