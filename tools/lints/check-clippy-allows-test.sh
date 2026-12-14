#!/usr/bin/env bash
# Tests tools/lints/check-clippy-allows.sh on recorded clippy output and on live
# clippy runs: every use of a banned item in a file that the list does not name,
# every wrong list, every failed run, every path of clippy.toml that leads nowhere and
# every configuration that would make clippy read other bans or report less must fail
# the check, and uses in listed files must pass it.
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
#   In `generated-code` the build script writes the code that `src/lib.rs` includes;
#   in `error-with-several-places` a moved value is used, an error with three places.
# - `normal.jsonl` is the output of `cargo clippy --workspace --all-targets --locked
#   --message-format json -- -D warnings`. `misspelled-paths` bans
#   `std::fs::File::opn`, `std::net::TcpStrem` and `std::dbgg`; `path-of-wrong-kind`
#   bans only `std::fs::File`, a type, among the functions;
#   `path-silenced-by-allow-invalid` bans `std::fs::File::opn` with
#   `allow-invalid = true`; `misspelled-key` bans its path under the misspelled key
#   `disallowed-method`; `deprecated-fields` holds the fields `blacklisted-names`
#   and `cyclomatic-complexity-threshold`, which clippy no longer reads;
#   `normal-run-fails` holds an unused variable.
# - The root of each workspace became `/work` in the output, its target directory
#   `/work/target`, the directory of `shared-macros` `/elsewhere/shared-macros`.
# Cases that no run gives are made below from that output: a run without its last
# line, a line that is not JSON, and messages without a place.
# After a toolchain update that changes the output of clippy, which the live cases
# below show, the workspaces and runs are made again in the same way.
#
# The live cases build a workspace of their own in a temporary directory, with a
# copy of the check that takes it for its repository, and run the check there as CI
# does: it runs clippy itself, offline. Its core crate has the name and the feature
# of the core crate of this repository, as the check turns that feature on.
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
readonly CASES=90
# The reasons the check gives: a failing case must give the reason of the rule it was
# written for, not just fail.
readonly UNLISTED="a use of a banned item in a file that the allow list does not list for its lint"
readonly STALE="an allow list entry that no use matches"
readonly MISSING_FILE="an allow list entry for a file that does not exist"
readonly ELSEWHERE="a use of a banned item outside the workspace or where the check cannot read"
readonly FULL_PATH="a use of a banned item in a file that the compiler names by its full path"
readonly CLIPPY_FILE="a clippy configuration file that clippy reads in place of clippy.toml at the root"
readonly CARGO_CONFIGURATION="cargo configuration that may change what clippy reports"
readonly NO_METADATA="cargo does not tell the crates of the workspace, so the check cannot run clippy"
readonly NOT_A_PATH="is not a path from the root without"
readonly LIFTED_ERROR="an error of the clippy run with lifted bans"
readonly LIFTED_FAILS="the clippy run with lifted bans fails, so it may miss uses"
readonly NOT_JSON="a line of the clippy run that is not a JSON object"
readonly NO_LAST_LINE="the clippy run ended without its last line"
readonly NOWHERE="a clippy.toml entry that leads nowhere or draws a warning"
readonly RUN_FAILS="the clippy run fails; the Clippy step of CI shows why"
readonly ENVIRONMENT="is set, and it could change how the compiler reports the bans"

if (($# > 0)); then
    echo "$USAGE" >&2
    exit 2
fi
if ! cargo clippy --version >/dev/null 2>&1; then
    echo "error: cargo clippy does not run, and the live cases need it" >&2
    exit 1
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
    local name=$1 wanted=$2 dir=$FIXTURES/$3 list=$4 json kind args=()
    for json in "$dir"/lifted*.jsonl "$dir"/normal*.jsonl; do
        if [[ -f $json ]]; then
            kind=${json##*/}
            args+=("--${kind%%[-.]*}-json" "$json")
        fi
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
lines 1
expect use-included-from-outside-the-root "$FAIL" "$CHECK" --root "$FIXTURES/include-from-outside/root" \
    --lifted-json "$FIXTURES/include-from-outside/root/lifted.jsonl" "$empty"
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
# Code that a build script writes has a full path below the target directory: no
# entry can name it, so the check fails it.
because "/work/target/debug/build/sample/b60da63c2174aa21/out/generated.rs:4:5: $FULL_PATH"
lines 1
fixture use-in-generated-code "$FAIL" generated-code "$empty"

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
# The place of an error is its primary place, not the first one it names.
because "src/lib.rs:6:19: $LIFTED_ERROR: borrow of moved value"
because "$LIFTED_FAILS"
lines 2
fixture error-with-several-places "$FAIL" error-with-several-places "$empty"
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

# Runs with the flags of CI: a path of clippy.toml that leads nowhere fails.
fixture normal-run-clean "$PASS" normal-run-clean "$empty"
fixture path-silenced-by-allow-invalid "$PASS" path-silenced-by-allow-invalid "$empty"
because "$NOWHERE"
because "std::fs::File::opn"
because "std::net::TcpStrem"
because "std::dbgg"
lines 3
fixture misspelled-paths "$FAIL" misspelled-paths "$empty"
because "$NOWHERE: expected a function, found a struct"
lines 1
fixture path-of-wrong-kind "$FAIL" path-of-wrong-kind "$empty"
because "normal-kind-without-places.jsonl: $NOWHERE: expected a function, found a struct"
lines 1
expect path-of-wrong-kind-without-a-place "$FAIL" "$CHECK" --root "$work/no-sources" --normal-json \
    "$(without_places "$FIXTURES/path-of-wrong-kind/normal.jsonl" normal-kind-without-places.jsonl)" "$empty"
# A warning about clippy.toml that says nothing of a path: its place counts.
because "clippy.toml:1:1: $NOWHERE"
because "clippy.toml:2:1: $NOWHERE"
lines 2
fixture deprecated-fields "$FAIL" deprecated-fields "$empty"
because "$NOWHERE: unknown field name"
because "$RUN_FAILS"
lines 2
fixture misspelled-key "$FAIL" misspelled-key "$empty"
because "$RUN_FAILS"
lines 1
fixture normal-run-fails "$FAIL" normal-run-fails "$empty"
grep -vF '"reason":"build-finished"' "$FIXTURES/normal-run-clean/normal.jsonl" >"$work/normal-cut.jsonl"
because "normal-cut.jsonl: $NO_LAST_LINE"
lines 1
expect normal-run-without-last-line "$FAIL" "$CHECK" --root "$work/no-sources" --normal-json "$work/normal-cut.jsonl" \
    "$empty"
because "normal-without-places.jsonl: $NOWHERE: \`std::dbgg\`"
lines 3
expect path-message-without-a-place "$FAIL" "$CHECK" --root "$work/no-sources" --normal-json \
    "$(without_places "$FIXTURES/misspelled-paths/normal.jsonl" normal-without-places.jsonl)" "$empty"
expect lifted-and-normal-runs-together "$PASS" "$CHECK" --root "$macros" --lifted-json "$macros/lifted.jsonl" \
    --normal-json "$FIXTURES/normal-run-clean/normal.jsonl" "$macros/allow.txt"

# Configuration that would make clippy read other bans or report less fails before
# the runs: a clippy configuration file beside clippy.toml (in DIR alone here), and
# cargo configuration of DIR that names clippy, rustc, rustflags or include, outside a
# comment and in any case, or holds an escape or a multi-line string.
clean=$FIXTURES/normal-run-clean/normal.jsonl
mkdir -p "$work/configured/sub"
printf 'disallowed-methods = []\n' | tee "$work/configured/clippy.toml" "$work/configured/sub/.clippy.toml" >/dev/null
expect root-with-clippy-toml "$PASS" "$CHECK" --root "$work/configured" --normal-json "$clean" "$empty"
cp -- "$work/configured/clippy.toml" "$work/configured/.clippy.toml"
because ".clippy.toml: $CLIPPY_FILE"
lines 1
expect root-with-dot-clippy-toml "$FAIL" "$CHECK" --root "$work/configured" --normal-json "$clean" "$empty"
# Runs the check on a directory whose cargo configuration file, `.cargo/` and the
# given name, holds standard input; the line of the given number must fail, and so
# many lines as the fourth argument says, one by default.
cargo_case() {
    local name=$1 file=$2 line=$3
    mkdir -p "$work/$name/.cargo"
    cat >"$work/$name/.cargo/$file"
    because ".cargo/$file:$line: $CARGO_CONFIGURATION"
    lines "${4:-1}"
    expect "$name" "$FAIL" "$CHECK" --root "$work/$name" --normal-json "$clean" "$empty"
}
mkdir -p "$work/cargo-comments/.cargo"
cat >"$work/cargo-comments/.cargo/config.toml" <<'TOML'
[env]
# Neither clippy nor rustc reads this; rustflags and include stay as they are.
TS_RS_EXPORT_DIR = { value = "src/lib/gen", relative = true } # "not for CLIPPY or RUSTFLAGS"
TOML
expect cargo-configuration-with-comments "$PASS" "$CHECK" --root "$work/cargo-comments" --normal-json "$clean" "$empty"
cargo_case cargo-env-clippy-conf-dir config.toml 2 <<'TOML'
[env]
CLIPPY_CONF_DIR = { value = "empty", relative = true }
TOML
cargo_case cargo-env-quoted-clippy-args-forced config.toml 3 <<'TOML'
[env]
TS_RS_EXPORT_DIR = "gen"
"CLIPPY_ARGS" = { value = "--cap-lints=allow__CLIPPY_HACKERY__", force = true }
TOML
cargo_case cargo-dotted-env-key config.toml 1 <<<'env.CLIPPY_CONF_DIR = "empty"'
cargo_case cargo-env-rustflags config.toml 2 <<'TOML'
[env]
RUSTFLAGS = "--cap-lints allow"
TOML
cargo_case cargo-build-rustflags config.toml 2 <<'TOML'
[build]
rustflags = ["--cap-lints", "allow"]
TOML
cargo_case cargo-dotted-target-rustflags config.toml 1 \
    <<<'target.x86_64-unknown-linux-gnu.rustflags = ["--cap-lints", "allow"]'
cargo_case cargo-rustc-wrapper config.toml 2 <<'TOML'
[build]
rustc-wrapper = "/usr/bin/env"
TOML
cargo_case cargo-alias-in-config-without-extension config 2 <<'TOML'
[alias]
clippy = "check"
TOML
cargo_case cargo-include config.toml 1 <<<'include = ["more.toml"]'
cargo_case cargo-escaped-key config.toml 2 <<'TOML'
[env]
"\u0043LIPPY_CONF_DIR" = "empty"
TOML
cargo_case cargo-hash-in-a-string config.toml 1 <<<'env = { "#" = "1", CLIPPY_CONF_DIR = "empty" }'
cargo_case cargo-hash-in-a-literal-string config.toml 1 <<<"env = { '#' = '1', CLIPPY_CONF_DIR = 'empty' }"
because ".cargo/config.toml:3: $CARGO_CONFIGURATION"
cargo_case cargo-multi-line-strings config.toml 2 2 <<'TOML'
[env]
NOTE = """a"""
OTHER = '''b'''
TOML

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
# A file of the list is a plain path from the root.
for case in from-dot:./app/src/calls.rs through-dot-dot:app/../app/src/calls.rs \
    with-a-leading-slash:/app/src/calls.rs; do
    because "\`${case#*:}\` $NOT_A_PATH"
    expect "list-entry-${case%%:*}" "$USAGE_ERROR" "$CHECK" "${run_macros[@]}" \
        "$(list_file "${case%%:*}" <<<"${case#*:} clippy::disallowed_methods")"
done
because "a byte order mark"
expect list-with-a-byte-order-mark "$USAGE_ERROR" "$CHECK" "${run_macros[@]}" \
    "$(printf '\357\273\277app/src/calls.rs clippy::disallowed_methods\n' | list_file bom)"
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
expect normal-json-without-root "$USAGE_ERROR" "$CHECK" --normal-json "$FIXTURES/normal-run-clean/normal.jsonl"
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

# Live clippy runs on a workspace of their own, whose root is a crate too. Its uses
# sit in every kind of target, under a feature and under its absence, so that each
# run of the check and each of its flags has a use to find; each must be listed.
live=$work/live
mkdir -p "$live/src" "$live/core/src" "$live/core/tests" "$live/core/examples" "$live/crates/user/src" "$live/tools/lints"
cp -- "$CHECK" "$live/tools/lints/"
readonly LIVE_LEVELS='[workspace.lints.clippy]
disallowed_methods = "deny"
disallowed_types = "deny"'
write_root_manifest() {
    printf '%s\n' '[package]' 'name = "live"' 'version = "0.1.0"' 'edition = "2024"' 'publish = false' '' \
        '[workspace]' 'resolver = "3"' 'members = ["core", "crates/user"]' '' "$1" '' '[lints]' 'workspace = true' \
        >"$live/Cargo.toml"
}
write_root_manifest "$LIVE_LEVELS"
printf '//! The root crate of the workspace.\n' >"$live/src/lib.rs"
printf '%s\n' '[package]' 'name = "aipdx-core"' 'version = "0.1.0"' 'edition = "2024"' 'publish = false' '' \
    '[features]' 'ts = []' '' '[lints]' 'workspace = true' >"$live/core/Cargo.toml"
write_user_manifest() {
    printf '%s\n' '[package]' 'name = "user"' "version = \"$1\"" 'edition = "2024"' 'publish = false' '' \
        '[dependencies]' 'aipdx-core = { path = "../../core" }' '' '[lints]' 'workspace = true' >"$live/crates/user/Cargo.toml"
}
write_user_manifest 0.1.0
readonly LIVE_BANS='disallowed-methods = [
    { path = "std::fs::File::open", reason = "files open through one gate" },
    { path = "std::fs::read", reason = "files open through one gate" },
]
disallowed-types = [
    { path = "std::net::TcpStream", reason = "the program makes no network connections" },
]
disallowed-macros = [
    { path = "std::dbg", reason = "debug output can carry private text" },
]'
printf '%s\n' "$LIVE_BANS" >"$live/clippy.toml"
readonly LIVE_LIBRARY='//! A core crate with uses of banned items in every kind of target.

#[cfg(feature = "ts")]
pub mod bindings;
pub mod debug;
pub mod net;
#[cfg(not(feature = "ts"))]
pub mod plain;
#[cfg(test)]
mod tests;

/// Opens a file through the one gate of the crate.
#[allow(clippy::disallowed_methods, reason = "the file gate of this crate")]
pub fn open(path: &str) -> std::io::Result<std::fs::File> {
    std::fs::File::open(path)
}'
printf '%s\n' "$LIVE_LIBRARY" >"$live/core/src/lib.rs"
# Writes a module that reads a file: its path, its doc comment, the attribute of its
# function and a line of the body.
write_reader() {
    printf '%s\n' "//! $2" '' '/// Reads a file.' "$3" 'pub fn read_input() -> std::io::Result<Vec<u8>> {' "$4" \
        '    std::fs::read("input")' '}' >"$live/$1"
}
# Writes the module of each feature set, with the given line in the body of each.
write_readers() {
    write_reader core/src/bindings.rs "Code for the bindings feature only." \
        '#[allow(clippy::disallowed_methods, reason = "the bindings read their input")]' "$1"
    write_reader core/src/plain.rs "Code for builds without the bindings feature." \
        '#[cfg_attr(not(feature = "ts"), allow(clippy::disallowed_methods))]' "$2"
}
readonly WARNING='    let unused = 1;'
write_readers "" ""
cat >"$live/core/src/debug.rs" <<'RS'
//! Debug output.

/// Doubles a number and prints it for debugging.
#[allow(warnings)]
pub fn doubled(value: u32) -> u32 {
    dbg!(value * 2)
}
RS
cat >"$live/core/src/net.rs" <<'RS'
//! Network types, named in a signature only.
#![allow(clippy::disallowed_types)]

/// Tells whether a connection is there.
pub fn connected(stream: Option<&std::net::TcpStream>) -> bool {
    stream.is_some()
}
RS
cat >"$live/core/src/tests.rs" <<'RS'
#[test]
#[allow(clippy::disallowed_methods, reason = "the test reads its own manifest")]
fn reads_the_manifest() {
    assert!(std::fs::read("Cargo.toml").is_ok());
}
RS
readonly LIVE_MAIN='#[allow(clippy::disallowed_methods, reason = "the program reads its input")]
fn main() {
    let _ = std::fs::read("input");
}'
for file in core/src/main.rs core/examples/demo.rs core/build.rs; do
    printf '%s\n' "$LIVE_MAIN" >"$live/$file"
done
printf '#[test]\n%s\n' "$(sed 's/fn main/fn reads/' <<<"$LIVE_MAIN")" >"$live/core/tests/reads.rs"
printf '//! Reads a file.\n\n/// Reads the input.\n%s\n' "$(sed 's/fn main/pub fn read_input/' <<<"$LIVE_MAIN")" \
    >"$live/crates/user/src/lib.rs"
live_list=$(list_file live <<'TXT'
core/src/lib.rs clippy::disallowed_methods
core/src/bindings.rs clippy::disallowed_methods
core/src/plain.rs clippy::disallowed_methods
core/src/debug.rs clippy::disallowed_macros
core/src/net.rs clippy::disallowed_types
core/src/tests.rs clippy::disallowed_methods
core/src/main.rs clippy::disallowed_methods
core/tests/reads.rs clippy::disallowed_methods
core/examples/demo.rs clippy::disallowed_methods
core/build.rs clippy::disallowed_methods
crates/user/src/lib.rs clippy::disallowed_methods
TXT
)
# A clippy configuration directory that bans nothing: the check must not read it.
mkdir -p "$work/other-configuration" "$work/check-temporary"
printf 'disallowed-methods = []\n' >"$work/other-configuration/clippy.toml"
live_check=(env CARGO_TARGET_DIR="$live/target" CARGO_NET_OFFLINE=true
    CLIPPY_CONF_DIR="$work/other-configuration" "$live/tools/lints/check-clippy-allows.sh")
cargo generate-lockfile --quiet --offline --manifest-path "$live/Cargo.toml"
# Clippy looks for its configuration from the directory of a crate up, so these files
# below a crate, in the target directory and among the fixtures of the tools count not.
mkdir -p "$live/core/src" "$live/target/sample" "$live/tools/lints/fixtures/sample"
printf 'disallowed-methods = []\n' | tee "$live/core/src/clippy.toml" "$live/target/sample/.clippy.toml" \
    "$live/tools/lints/fixtures/sample/clippy.toml" >/dev/null
expect live-listed-uses "$PASS" env TMPDIR="$work/check-temporary" "${live_check[@]}" "$live_list"
expect live-temporary-directory-removed "$PASS" empty_directory "$work/check-temporary"
# The runs set CLIPPY_CONF_DIR to the root, which wins over a cargo configuration
# without `force` above the repository, where the check does not look.
mkdir -p "$work/.cargo"
printf '[env]\nCLIPPY_CONF_DIR = { value = "other-configuration", relative = true }\n' >"$work/.cargo/config.toml"
expect live-cargo-configuration-above-the-repository "$PASS" "${live_check[@]}" "$live_list"
rm -r -- "$work/.cargo"
because "core/src/main.rs:3:13: $UNLISTED"
because "core/tests/reads.rs:4:13: $UNLISTED"
because "core/examples/demo.rs:3:13: $UNLISTED"
because "core/build.rs:3:13: $UNLISTED"
because "core/src/tests.rs:4:13: $UNLISTED"
because "core/src/plain.rs:7:5: $UNLISTED"
because "core/src/bindings.rs:7:5: $UNLISTED"
because "core/src/debug.rs:6:5: $UNLISTED: clippy::disallowed_macros"
because "core/src/net.rs:5:34: $UNLISTED: clippy::disallowed_types"
because "crates/user/src/lib.rs:6:13: $UNLISTED"
lines 10
expect live-unlisted-uses "$FAIL" "${live_check[@]}" "$(list_file live-library <<<'core/src/lib.rs clippy::disallowed_methods')"
# A warning in code of one feature set fails the run with the flags of CI for it only.
write_readers "$WARNING" ""
sed '3a\    { path = "std::fs::File::opn", reason = "a misspelled function" },' <<<"$LIVE_BANS" >"$live/clippy.toml"
because "error: clippy.toml:4:14: $NOWHERE: \`std::fs::File::opn\`"
because "error: normal-bindings.jsonl: $RUN_FAILS"
lines 2
expect live-run-with-the-flags-of-ci-and-bindings-fails "$FAIL" "${live_check[@]}" "$live_list"
write_readers "" "$WARNING"
printf '%s\n' "$LIVE_BANS" >"$live/clippy.toml"
because "error: normal.jsonl: $RUN_FAILS"
lines 1
expect live-run-with-the-flags-of-ci-fails "$FAIL" "${live_check[@]}" "$live_list"
write_readers "" ""
# A level of `allow` in the manifest lifts a ban without an attribute.
write_root_manifest "${LIVE_LEVELS/methods = \"deny\"/methods = \"allow\"}"
printf '%s\npub mod free;\n' "$LIVE_LIBRARY" >"$live/core/src/lib.rs"
printf '//! Reads without an attribute.\n\n/// Reads a file.\npub fn read_input() -> std::io::Result<Vec<u8>> {\n    std::fs::read("input")\n}\n' \
    >"$live/core/src/free.rs"
because "core/src/free.rs:5:5: $UNLISTED"
lines 1
expect live-level-allow-in-the-manifest "$FAIL" "${live_check[@]}" "$live_list"
# `--locked` fails on a lock file that does not match the manifests.
write_user_manifest 0.2.0
because "lifted.jsonl: $NO_LAST_LINE"
because "normal.jsonl: $NO_LAST_LINE"
lines 4
expect live-lock-file-out-of-date "$FAIL" "${live_check[@]}" "$live_list"
# A clippy configuration file in the root, in a crate or above one fails before the
# runs: for that crate clippy reads it in place of clippy.toml at the root.
for case in dot-clippy-toml-at-the-root:.clippy.toml clippy-toml-in-a-crate:core/clippy.toml \
    dot-clippy-toml-in-a-crate:crates/user/.clippy.toml clippy-toml-above-a-crate:crates/clippy.toml; do
    printf 'disallowed-methods = []\n' >"$live/${case#*:}"
    because "error: ${case#*:}: $CLIPPY_FILE"
    lines 1
    expect "live-${case%%:*}" "$FAIL" "${live_check[@]}" "$live_list"
    rm -- "$live/${case#*:}"
done
mkdir -p "$live/.cargo"
printf '[env]\nCLIPPY_CONF_DIR = { value = "elsewhere", relative = true }\n' >"$live/.cargo/config.toml"
because "error: .cargo/config.toml:2: $CARGO_CONFIGURATION"
lines 1
expect live-cargo-configuration "$FAIL" "${live_check[@]}" "$live_list"
rm -r -- "$live/.cargo"
# Without cargo the check says so and fails; without a temporary directory it stops.
mkdir -p "$work/without-cargo"
for tool in bash env dirname basename mktemp rm perl; do
    ln -s -- "$(command -v "$tool")" "$work/without-cargo/"
done
because "metadata.json: $NO_METADATA"
lines 1
expect live-without-cargo "$FAIL" env PATH="$work/without-cargo" "${live_check[@]}" "$live_list"
because "cannot make a temporary directory"
expect live-without-a-temporary-directory "$USAGE_ERROR" env TMPDIR="$work/missing" "${live_check[@]}" "$live_list"

if ((ran != CASES)); then
    echo "error: $ran cases ran, expected $CASES" >&2
    exit 1
fi
if ((failures > 0)); then
    echo "$failures case(s) failed" >&2
    exit 1
fi
echo "all cases behave as expected"
