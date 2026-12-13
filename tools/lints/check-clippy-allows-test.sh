#!/usr/bin/env bash
# Tests tools/lints/check-clippy-allows.sh on recorded clippy output: every use of
# a banned item in a file that the list does not name, every wrong list and every
# failed run must fail the check, and uses in listed files must pass it.
#
# The recorded output, in tools/lints/fixtures/clippy-allows/<case>/, comes from
# clippy 1.100.1 on small workspaces made for these cases outside the repository,
# holding the sources that the case holds. Their clippy.toml bans
# `std::fs::File::open`, `std::fs::read`, `std::net::TcpStream` and `std::dbg`, and
# their manifests set `clippy::disallowed_methods` and `clippy::disallowed_types` to
# `deny` (`forbid` in `allow-of-a-forbidden-ban` and `use-at-forbid-level`).
# - `lifted*.jsonl` is the output of `cargo clippy --workspace --all-targets --locked
#   --message-format json -- --force-warn clippy::disallowed_methods --force-warn
#   clippy::disallowed_types --force-warn clippy::disallowed_macros`, the runs with
#   lifted bans of the check; `lifted-extra.jsonl` adds `--features store/extra`.
#   In `macro-calls` the crate `shared-macros` lies outside the workspace, in
#   `include-from-outside` the file `outside/opener.rs` lies outside its root `root/`.
# - The root of each workspace became `/work` in the output, its target directory
#   `/work/target`, the directory of `shared-macros` `/elsewhere/shared-macros`.
# Cases that no run gives are made below from that output: a run without its last
# line, a line that is not JSON, and messages without a place.
# After a toolchain update that changes the output of clippy, the workspaces and
# runs are made again in the same way.
#
# Usage: tools/lints/check-clippy-allows-test.sh
# Exit status: 0 when every case behaves as expected, 1 when one does not, 2 on a
# usage error.
set -euo pipefail

readonly USAGE="usage: $0"
readonly FAIL=1
readonly PASS=0
readonly USAGE_ERROR=2
# The number of cases below: a case that goes missing fails the test.
readonly CASES=41
# The reasons the check gives: a failing case must give the reason of the rule it was
# written for, not just fail.
readonly UNLISTED="a use of a banned item in a file that the allow list does not list for its lint"
readonly STALE="an allow list entry that no use matches"
readonly MISSING_FILE="an allow list entry for a file that does not exist"
readonly ELSEWHERE="a use of a banned item outside the workspace or where the check cannot read"
readonly LIFTED_ERROR="an error of the clippy run with lifted bans"
readonly LIFTED_FAILS="the clippy run with lifted bans fails, so it may miss uses"
readonly NOT_JSON="a line of the clippy run that is not a JSON object"
readonly NO_LAST_LINE="the clippy run ended without its last line"
readonly ENVIRONMENT="is set, and it could change how the compiler reports the bans"

if (($# > 0)); then
    echo "$USAGE" >&2
    exit 2
fi

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
readonly CHECK=$script_dir/check-clippy-allows.sh
readonly FIXTURES=$script_dir/fixtures/clippy-allows
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
failures=0
ran=0
# The reasons that the next case must give, and the number of `error:` lines it must
# print, set by `because` and `lines` and used up by `expect`.
reasons=()
error_lines=""

# Adds a reason that the next case must give.
because() {
    reasons+=("$1")
}

# Sets the number of `error:` lines that the next case must print: each failure once,
# however often the runs give it.
lines() {
    error_lines=$1
}

# Counts a failed case and shows what the check printed.
fail_case() {
    echo "FAIL $1" >&2
    sed 's/^/    /' "$work/$2.err" >&2
    failures=$((failures + 1))
}

# Runs a command and compares its exit status with the expected one, its message
# with the reasons set by `because` and its number of `error:` lines with the one set
# by `lines`, if any.
expect() {
    local name=$1 wanted=$2 status=0 reason count wanted_reasons=("${reasons[@]}") wanted_lines=$error_lines
    reasons=()
    error_lines=""
    ran=$((ran + 1))
    shift 2
    "$@" >/dev/null 2>"$work/$name.err" || status=$?
    if ((status != wanted)); then
        fail_case "$name: exit $status, expected $wanted" "$name"
        return
    fi
    for reason in "${wanted_reasons[@]}"; do
        if ! grep -qF -- "$reason" "$work/$name.err"; then
            fail_case "$name: the reason \"$reason\" is missing" "$name"
            return
        fi
    done
    # The lines of the check, not those of cargo: `error: <place>: <reason>`.
    count=$(grep -cE '^error: [^ ]+: ' "$work/$name.err" || true)
    if [[ -n $wanted_lines && $count != "$wanted_lines" ]]; then
        fail_case "$name: $count error lines, expected $wanted_lines" "$name"
        return
    fi
    echo "ok   $name"
}

# Runs the check on the recorded output of a case, every run of it, with its sources
# as the root and the given allow list.
fixture() {
    local name=$1 wanted=$2 dir=$FIXTURES/$3 list=$4 json args=()
    for json in "$dir"/lifted*.jsonl; do
        [[ -f $json ]] && args+=(--lifted-json "$json")
    done
    if ((${#args[@]} == 0)); then
        : >"$work/$name.err"
        ran=$((ran + 1))
        reasons=()
        error_lines=""
        fail_case "$name: no recorded run in $dir" "$name"
        return
    fi
    expect "$name" "$wanted" "$CHECK" --root "$dir" "${args[@]}" "$list"
}

# Writes standard input to an allow list of the test and prints its path.
list_file() {
    cat >"$work/$1.txt"
    printf '%s\n' "$work/$1.txt"
}

# Succeeds when a directory is empty, and lists what it holds when not.
empty_directory() {
    local left
    left=$(ls -A -- "$1")
    [[ -z $left ]] || { echo "error: left behind: $left" >&2; return 1; }
}

# Writes a recorded run without the places of its messages and prints its path.
without_places() {
    perl -MJSON::PP -ne 'my $o = decode_json($_); $o->{message}{spans} = [] if $o->{message};
        print encode_json($o), "\n"' "$1" >"$work/$2"
    printf '%s\n' "$work/$2"
}

empty=$(list_file empty </dev/null)
uses=$FIXTURES/uses-in-every-target
uses_list=$uses/allow.txt
macros=$FIXTURES/macro-calls

# Uses in listed files, in every kind of target, under every kind of allow.
fixture uses-in-listed-files "$PASS" uses-in-every-target "$uses_list"
fixture macro-calls-listed-where-called "$PASS" macro-calls "$macros/allow.txt"
# Each use once, however many targets and runs report it.
because "$UNLISTED"
because "store/tests/reads.rs:4:13"
because "store/src/main.rs:3:13"
because "store/examples/demo.rs:3:13"
because "store/build.rs:3:13"
because "store/src/net.rs:5:34: $UNLISTED: clippy::disallowed_types"
because "store/src/debug.rs:6:5: $UNLISTED: clippy::disallowed_macros"
because "tool/src/lib.rs:6:5"
because "tool/src/lib.rs:12:5"
because "tool/src/lib.rs:18:5"
lines 9
fixture uses-in-unlisted-targets "$FAIL" uses-in-every-target "$(list_file library-only <<'TXT'
store/src/lib.rs clippy::disallowed_methods
store/src/extra.rs clippy::disallowed_methods
TXT
)"
because "store/src/lib.rs:11:5: $UNLISTED"
because "store/src/lib.rs:19:17: $UNLISTED"
lines 2
fixture use-in-unit-test-module-unlisted "$FAIL" uses-in-every-target \
    "$(grep -v '^store/src/lib.rs' "$uses_list" | list_file without-library)"
because "store/src/net.rs:5:34: $UNLISTED"
because "$STALE: store/src/net.rs clippy::disallowed_methods"
lines 2
fixture use-listed-for-another-lint "$FAIL" uses-in-every-target \
    "$(sed 's|^store/src/net.rs .*|store/src/net.rs clippy::disallowed_methods|' "$uses_list" | list_file other-lint)"
because "$STALE: store/src/extra.rs clippy::disallowed_methods"
lines 1
expect use-in-a-feature-run-only "$FAIL" "$CHECK" --root "$uses" --lifted-json "$uses/lifted.jsonl" "$uses_list"
because "$STALE: store/src/lib.rs clippy::disallowed_types"
lines 1
fixture stale-entry "$FAIL" uses-in-every-target \
    "$({ cat "$uses_list"; echo 'store/src/lib.rs clippy::disallowed_types'; } | list_file stale)"
because "$MISSING_FILE: store/src/gone.rs clippy::disallowed_methods"
lines 1
fixture entry-for-a-missing-file "$FAIL" uses-in-every-target \
    "$({ cat "$uses_list"; echo 'store/src/gone.rs clippy::disallowed_methods'; } | list_file gone)"
# A use that a macro writes counts where the outermost call is, not where the macro is.
because "app/src/calls.rs:3:1: $UNLISTED"
because "written at app/src/macros.rs:8 by opener!"
because "app/src/nested.rs:3:1: $UNLISTED"
because "written at app/src/macros.rs:8 by outer!"
because "app/src/other.rs:3:1: $UNLISTED"
because "written at helpers/src/lib.rs:9 by helpers::reader!"
because "app/src/far.rs:3:1: $UNLISTED"
because "written at /elsewhere/shared-macros/src/lib.rs:9 by shared_macros::far_opener!"
because "$STALE: app/src/macros.rs"
because "$STALE: helpers/src/lib.rs"
lines 6
fixture macro-calls-listed-where-defined "$FAIL" macro-calls "$(list_file definitions <<'TXT'
app/src/macros.rs clippy::disallowed_methods
helpers/src/lib.rs clippy::disallowed_methods
TXT
)"
because "src/../../outside/opener.rs:4:5: $ELSEWHERE"
because "$STALE"
lines 2
expect use-included-from-outside-the-root "$FAIL" "$CHECK" --root "$FIXTURES/include-from-outside/root" \
    --lifted-json "$FIXTURES/include-from-outside/root/lifted.jsonl" \
    "$(list_file outside <<<'src/../../outside/opener.rs clippy::disallowed_methods')"
# Its directories are there, its files are not.
mkdir -p "$work/no-sources/app/src"
because "app/src/calls.rs:3:1: $ELSEWHERE"
because "app/src/far.rs:3:1: $ELSEWHERE"
lines 4
expect use-in-a-file-that-cannot-be-read "$FAIL" "$CHECK" --root "$work/no-sources" \
    --lifted-json "$macros/lifted.jsonl" "$empty"
because "lifted-without-places.jsonl: $ELSEWHERE"
lines 2
expect use-without-a-place "$FAIL" "$CHECK" --root "$macros" \
    --lifted-json "$(without_places "$macros/lifted.jsonl" lifted-without-places.jsonl)" "$empty"

# Runs with lifted bans that fail or break off show no uses, so an entry of the list
# without one is no failure of its own then.
because "src/lib.rs:4:9: $LIFTED_ERROR: allow(clippy::disallowed_methods) incompatible with previous forbid"
because "lifted.jsonl: $LIFTED_FAILS"
lines 2
fixture allow-of-a-forbidden-ban "$FAIL" allow-of-a-forbidden-ban \
    "$(list_file forbidden <<<'src/lib.rs clippy::disallowed_methods')"
# A use without an allow at `forbid` fails the run, and counts as a use too.
because "src/lib.rs:5:5: $UNLISTED"
because "lifted.jsonl: $LIFTED_FAILS"
lines 2
fixture use-at-forbid-level "$FAIL" use-at-forbid-level "$empty"
because "src/lib.rs:6:22: $LIFTED_ERROR: mismatched types"
because "$LIFTED_FAILS"
lines 2
fixture code-that-does-not-build "$FAIL" code-that-does-not-build "$empty"
grep -vF '"reason":"build-finished"' "$uses/lifted.jsonl" >"$work/lifted-cut.jsonl"
because "lifted-cut.jsonl: $NO_LAST_LINE"
lines 1
expect lifted-run-without-last-line "$FAIL" "$CHECK" --root "$uses" --lifted-json "$work/lifted-cut.jsonl" \
    --lifted-json "$uses/lifted-extra.jsonl" "$uses_list"
{
    cat "$uses/lifted.jsonl"
    echo "plain text"
} >"$work/lifted-text.jsonl"
because "lifted-text.jsonl:30: $NOT_JSON"
lines 1
expect line-that-is-not-json "$FAIL" "$CHECK" --root "$uses" --lifted-json "$work/lifted-text.jsonl" \
    --lifted-json "$uses/lifted-extra.jsonl" "$uses_list"

# Usage errors.
run_macros=(--root "$macros" --lifted-json "$macros/lifted.jsonl")
because "expected \`<file> <lint>\`"
expect list-entry-with-a-number "$USAGE_ERROR" "$CHECK" "${run_macros[@]}" \
    "$(list_file number <<<'app/src/calls.rs clippy::disallowed_methods 1')"
because "expected \`<file> <lint>\`"
expect list-entry-without-lint "$USAGE_ERROR" "$CHECK" "${run_macros[@]}" "$(list_file one-field <<<'app/src/calls.rs')"
because "unknown lint \`clippy::style\`"
expect list-entry-with-unknown-lint "$USAGE_ERROR" "$CHECK" "${run_macros[@]}" \
    "$(list_file unknown-lint <<<'app/src/calls.rs clippy::style')"
because "\`app/src/calls.rs clippy::disallowed_methods\` has an entry already"
expect list-entry-repeated "$USAGE_ERROR" "$CHECK" "${run_macros[@]}" "$(list_file repeated <<'TXT'
app/src/calls.rs clippy::disallowed_methods
app/src/calls.rs clippy::disallowed_methods # once more
TXT
)"
because "cannot read $work/missing.txt"
expect missing-allow-list "$USAGE_ERROR" "$CHECK" "${run_macros[@]}" "$work/missing.txt"
because "cannot read $work/missing.jsonl"
expect missing-json "$USAGE_ERROR" "$CHECK" --root "$macros" --lifted-json "$work/missing.jsonl" "$empty"
because "usage:"
expect unknown-option "$USAGE_ERROR" "$CHECK" --root "$macros" --forced-json "$macros/lifted.jsonl" "$empty"
because "usage:"
expect option-without-value "$USAGE_ERROR" "$CHECK" --root "$macros" --lifted-json
because "usage:"
expect two-allow-lists "$USAGE_ERROR" "$CHECK" "${run_macros[@]}" "$empty" "$empty"
because "usage:"
expect json-without-root "$USAGE_ERROR" "$CHECK" --lifted-json "$macros/lifted.jsonl"
because "usage:"
expect root-without-json "$USAGE_ERROR" "$CHECK" --root "$macros"
because "is not a directory"
expect root-not-a-directory "$USAGE_ERROR" "$CHECK" --root "$work/missing" --lifted-json "$macros/lifted.jsonl"
# Without --root the check runs cargo on its repository; each of these must stop it
# before that. A copy of the check in a directory without a workspace makes cargo
# fail at once where one does not.
bare=$work/bare
mkdir -p "$bare/tools/lints"
cp -- "$CHECK" "$bare/tools/lints/"
for variable in RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER \
    CARGO_BUILD_RUSTC CARGO_BUILD_RUSTC_WRAPPER CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER; do
    because "$variable $ENVIRONMENT"
    expect "environment-sets-$variable" "$USAGE_ERROR" env "$variable=--cap-lints=allow" \
        "$bare/tools/lints/check-clippy-allows.sh" "$empty"
done
because "$work/missing.txt is not a file"
expect missing-allow-list-of-the-repository-run "$USAGE_ERROR" "$bare/tools/lints/check-clippy-allows.sh" \
    "$work/missing.txt"
# Without a list the check reads the one next to it, which the copy lacks.
because "/tools/lints/clippy-allow.txt is not a file"
expect default-allow-list-missing "$USAGE_ERROR" "$bare/tools/lints/check-clippy-allows.sh"

if ((ran != CASES)); then
    echo "error: $ran cases ran, expected $CASES" >&2
    exit 1
fi
if ((failures > 0)); then
    echo "$failures case(s) failed" >&2
    exit 1
fi
echo "all cases behave as expected"
