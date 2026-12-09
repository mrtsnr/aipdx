#!/usr/bin/env bash
# Decides which CI jobs run, and writes the decision as step outputs.
#
# - Push to main: every job.
# - Manual run: the jobs named by the `jobs` input: `all`, `linux` (everything but
#   the macOS and Windows tests) or `core-tests` (only those).
# - Pull request: the secret scan always; the lint, test, build and dependency scan
#   jobs unless every changed file is documentation (Markdown files at the top level,
#   docs/ and LICENSE). The macOS and Windows tests never run on pull requests while
#   the repository is private (runner minutes). When the changed files cannot be
#   listed, every Linux job runs.
#
# The pull request checkout must be the merge commit with its first parent, the
# base branch (actions/checkout with fetch-depth 2).
#
# Environment: EVENT_NAME (github.event_name), REF (github.ref), DISPATCH_JOBS (the
# `jobs` input of a manual run), GITHUB_OUTPUT.
# Usage: tools/ci/select-jobs.sh
# Exit status: 0 on success, 1 on an unknown event or input, 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0 (with EVENT_NAME, REF, DISPATCH_JOBS and GITHUB_OUTPUT set)"
readonly MAIN_REF=refs/heads/main
readonly JOBS=(lint_test distro_build core_tests gitleaks osv_scanner)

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

# Succeeds when the pull request changes only documentation.
documentation_only() {
    local changed path
    git -C "$ROOT" rev-parse -q --verify 'HEAD^2' > /dev/null || return 1
    changed=$(git -C "$ROOT" diff --name-only --no-renames 'HEAD^1' HEAD) || return 1
    [[ -n $changed ]] || return 1
    while IFS= read -r path; do
        is_documentation "$path" || return 1
    done <<< "$changed"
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
            linux) select_jobs lint_test distro_build gitleaks osv_scanner ;;
            core-tests) select_jobs core_tests ;;
            *)
                echo "error: unknown jobs input '${DISPATCH_JOBS:-}'" >&2
                exit 1
                ;;
        esac
        ;;
    pull_request)
        if documentation_only; then
            echo "documentation-only change: lint, test, build and dependency scan jobs skipped"
            select_jobs gitleaks
        else
            select_jobs lint_test distro_build gitleaks osv_scanner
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
