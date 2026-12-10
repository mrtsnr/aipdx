#!/usr/bin/env bash
# Decides which CI jobs run, and writes the decision as step outputs.
#
# - Push to main: every job.
# - Manual run: the jobs named by the `jobs` input: `all`, `linux` (everything but
#   the macOS and Windows tests) or `core-tests` (only those).
# - Pull request: the secret scan always; the lint, test, build and dependency scan
#   jobs unless every changed file is documentation (Markdown files at the top level,
#   docs/ and LICENSE); the macOS and Windows tests of the core crate only when a
#   changed file can change their result (CORE_TEST_PATHS below). When the changed
#   files cannot be listed, or there are none, every job runs.
#
# The pull request checkout must be the merge commit with its first parent, the
# base branch (actions/checkout with fetch-depth 2). A renamed file counts under
# both its old and its new path.
#
# Environment: EVENT_NAME (github.event_name), REF (github.ref), DISPATCH_JOBS (the
# `jobs` input of a manual run), GITHUB_OUTPUT.
# Usage: tools/ci/select-jobs.sh
# Exit status: 0 on success, 1 on an unknown event or input, 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0 (with EVENT_NAME, REF, DISPATCH_JOBS and GITHUB_OUTPUT set)"
readonly MAIN_REF=refs/heads/main
readonly JOBS=(lint_test distro_build core_tests gitleaks osv_scanner)
readonly LINUX_JOBS=(lint_test distro_build gitleaks osv_scanner)
# Changed paths that select the macOS and Windows tests on a pull request: every
# file that can change the result of `cargo test -p aipdx-core --locked` in the
# core-tests job. Patterns are shell globs; `*` also matches `/`.
readonly CORE_TEST_PATHS=(
    # The crate under test: sources, tests, the files they include, its manifest.
    'crates/aipdx-core/*'
    # Dependency versions, lints and profiles of the whole workspace.
    Cargo.toml
    # `--locked` builds the locked versions and fails when the lock file is stale.
    Cargo.lock
    # Cargo reads every member manifest and resolves the lock file for all of them.
    'crates/*/Cargo.toml'
    src-tauri/Cargo.toml
    # Cargo configuration: environment and compiler settings.
    '.cargo/*'
    # rustup prefers a toolchain file to the toolchain the job installs.
    rust-toolchain
    rust-toolchain.toml
    # Line endings of the checkout, which the Windows tests read.
    .gitattributes
    # The job itself, with the toolchain version it installs.
    .github/workflows/ci.yml
    # This selection.
    tools/ci/select-jobs.sh
)

if (($# > 0)) || [[ -z ${EVENT_NAME:-} || -z ${GITHUB_OUTPUT:-} ]]; then
    echo "$USAGE" >&2
    exit 2
fi

# An empty CDPATH keeps `cd` from printing the directory into `root`.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
readonly ROOT=$root

declare -A run=()

# Marks the given jobs to run and every other job to be skipped.
select_jobs() {
    local job
    for job in "${JOBS[@]}"; do
        run[$job]=false
    done
    for job in "$@"; do
        run[$job]=true
    done
}

# Succeeds when the path is documentation that no job reads.
is_documentation() {
    case $1 in
        docs/*) return 0 ;;
        */*) return 1 ;;
        *.md | LICENSE) return 0 ;;
        *) return 1 ;;
    esac
}

# Succeeds when a change to the path can change the result of the core tests.
is_core_test_input() {
    local pattern
    for pattern in "${CORE_TEST_PATHS[@]}"; do
        # shellcheck disable=SC2053 # the pattern is a glob on purpose
        [[ $1 == $pattern ]] && return 0
    done
    return 1
}

# Lists the files the pull request changes into `changed`; fails when the checkout
# is not a merge commit or the list is empty. Paths are read NUL-separated, so
# names with spaces, quotes or line breaks stay whole.
list_changed_files() {
    git -C "$ROOT" rev-parse -q --verify 'HEAD^2' > /dev/null || return 1
    mapfile -d '' -t changed < <(git -C "$ROOT" diff -z --name-only --no-renames 'HEAD^1' HEAD)
    wait "$!" || return 1
    ((${#changed[@]} > 0))
}

# Succeeds when every changed file is documentation.
documentation_only() {
    local path
    for path in "${changed[@]}"; do
        is_documentation "$path" || return 1
    done
}

# Succeeds when a changed file can change the result of the core tests.
touches_core_tests() {
    local path
    for path in "${changed[@]}"; do
        is_core_test_input "$path" && return 0
    done
    return 1
}

case $EVENT_NAME in
    push)
        if [[ ${REF:-} != "$MAIN_REF" ]]; then
            echo "error: push to ${REF:-an unknown ref}; the workflow runs on pushes to main only" >&2
            exit 1
        fi
        select_jobs "${JOBS[@]}"
        ;;
    workflow_dispatch)
        case ${DISPATCH_JOBS:-} in
            all) select_jobs "${JOBS[@]}" ;;
            linux) select_jobs "${LINUX_JOBS[@]}" ;;
            core-tests) select_jobs core_tests ;;
            *)
                echo "error: unknown jobs input '${DISPATCH_JOBS:-}'" >&2
                exit 1
                ;;
        esac
        ;;
    pull_request)
        changed=()
        if ! list_changed_files; then
            echo "changed files unknown or none: every job runs"
            select_jobs "${JOBS[@]}"
        elif documentation_only; then
            echo "documentation-only change: lint, test, build and dependency scan jobs skipped"
            select_jobs gitleaks
        elif touches_core_tests; then
            echo "change can affect the core tests: macOS and Windows tests run"
            select_jobs "${JOBS[@]}"
        else
            echo "change cannot affect the core tests: macOS and Windows tests skipped"
            select_jobs "${LINUX_JOBS[@]}"
        fi
        ;;
    *)
        echo "error: unexpected event $EVENT_NAME" >&2
        exit 1
        ;;
esac

for job in "${JOBS[@]}"; do
    echo "$job=${run[$job]}" | tee -a "$GITHUB_OUTPUT"
done
