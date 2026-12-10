#!/usr/bin/env bash
# Tests tools/ci/select-jobs.sh on small synthetic repositories. Each pull request
# case is a repository of its own, written to a temporary directory: a base commit,
# a topic branch with the change and a merge commit of the two, like the checkout of
# a pull request. The jobs the script selects are compared with the expected ones.
#
# Usage: tools/ci/select-jobs-test.sh
# Exit status: 0 when every case behaves as expected, 1 when one does not, 2 on a
# usage error.
set -euo pipefail

readonly USAGE="usage: $0"
readonly OK=0
readonly UNKNOWN_INPUT=1
readonly USAGE_ERROR=2
readonly JOBS=(lint_test distro_build core_tests gitleaks osv_scanner)
readonly ALL="lint_test distro_build core_tests gitleaks osv_scanner"
readonly LINUX="lint_test distro_build gitleaks osv_scanner"
readonly SCAN_ONLY=gitleaks
readonly NONE=""

if (($# > 0)); then
    echo "$USAGE" >&2
    exit "$USAGE_ERROR"
fi

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
readonly SCRIPT=$script_dir/select-jobs.sh
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
failures=0

# Runs git in a case repository, apart from the user's git configuration.
git_in() {
    local repo=$1
    shift
    GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git -C "$repo" \
        -c user.name=select-jobs-test -c user.email=select-jobs-test@example.invalid \
        -c init.defaultBranch=main "$@"
}

# Appends a line to each given file of a repository, creating it when missing. The
# line is a shell comment, so a changed copy of the script still runs.
edit() {
    local repo=$1 path
    shift
    for path in "$@"; do
        mkdir -p "$(dirname -- "$repo/$path")"
        printf '# change\n' >> "$repo/$path"
    done
}

# Creates a repository with a base commit on main, switches it to a topic branch
# and prints its path. The base holds the script and a few files to change.
pr_repo() {
    local repo=$work/$1
    mkdir -p "$repo/tools/ci"
    cp -- "$SCRIPT" "$repo/tools/ci/select-jobs.sh"
    edit "$repo" crates/aipdx-core/src/lib.rs crates/aipdx-core/src/notes.md \
        crates/aipdx-cli/src/main.rs src/App.svelte docs/guide.md README.md
    git_in "$repo" init -q
    git_in "$repo" add -A
    git_in "$repo" commit -q -m base
    git_in "$repo" switch -q -c topic
    printf '%s\n' "$repo"
}

# Commits the topic branch and merges it into main as a merge commit.
merge_topic() {
    local repo=$1
    git_in "$repo" add -A
    git_in "$repo" commit -q --allow-empty -m topic
    git_in "$repo" switch -q main
    git_in "$repo" merge -q --no-ff -m merge topic
}

# Prints the outputs the script writes when the given jobs run.
outputs_for() {
    local job state
    for job in "${JOBS[@]}"; do
        state=false
        [[ " $1 " == *" $job "* ]] && state=true
        printf '%s=%s\n' "$job" "$state"
    done
}

# Runs the script of a repository with the given environment assignments, then the
# arguments after `--`, and compares its exit status and outputs with the expected
# ones; a failing run must write no output.
expect() {
    local name=$1 repo=$2 wanted_status=$3 wanted_jobs=$4 status=0 got wanted
    local out=$work/$name.out err=$work/$name.err
    local -a assignments=() arguments=()
    shift 4
    while (($# > 0)) && [[ $1 != -- ]]; do
        assignments+=("$1")
        shift
    done
    (($# == 0)) || arguments=("${@:2}")
    : > "$out"
    env -u EVENT_NAME -u REF -u DISPATCH_JOBS GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
        GITHUB_OUTPUT="$out" "${assignments[@]}" "$repo/tools/ci/select-jobs.sh" "${arguments[@]}" \
        > /dev/null 2> "$err" || status=$?
    got=$(< "$out")
    wanted=""
    ((wanted_status != OK)) || wanted=$(outputs_for "$wanted_jobs")
    if ((status != wanted_status)) || [[ $got != "$wanted" ]]; then
        echo "FAIL $name: exit $status (expected $wanted_status); expected and written outputs:" >&2
        diff <(printf '%s\n' "$wanted") <(printf '%s\n' "$got") | sed 's/^/    /' >&2 || true
        sed 's/^/    /' "$err" >&2
        failures=$((failures + 1))
    else
        echo "ok   $name"
    fi
}

# Writes a stand-in for git whose `diff` prints its list and then fails, while every
# other command runs as it is, and prints the directory to put first in `PATH`.
git_with_failing_diff() {
    local dir=$work/git-with-failing-diff real_git
    real_git=$(command -v git)
    mkdir -p "$dir"
    cat > "$dir/git" << STAND_IN
#!/usr/bin/env bash
for argument in "\$@"; do
    if [[ \$argument == diff ]]; then
        "$real_git" "\$@"
        exit 1
    fi
done
exec "$real_git" "\$@"
STAND_IN
    chmod +x "$dir/git"
    printf '%s\n' "$dir"
}

# A pull request that changes the given files; the expected jobs come first.
pr_case() {
    local name=$1 wanted_jobs=$2 repo
    shift 2
    repo=$(pr_repo "$name")
    edit "$repo" "$@"
    merge_topic "$repo"
    expect "$name" "$repo" "$OK" "$wanted_jobs" EVENT_NAME=pull_request
}

# Pushes and manual runs do not read the history.
repo=$(pr_repo events)
expect push-to-main "$repo" "$OK" "$ALL" EVENT_NAME=push REF=refs/heads/main
expect push-to-another-branch "$repo" "$UNKNOWN_INPUT" "$NONE" EVENT_NAME=push REF=refs/heads/topic
expect push-without-a-ref "$repo" "$UNKNOWN_INPUT" "$NONE" EVENT_NAME=push
expect manual-run-of-all-jobs "$repo" "$OK" "$ALL" EVENT_NAME=workflow_dispatch DISPATCH_JOBS=all
expect manual-run-of-the-linux-jobs "$repo" "$OK" "$LINUX" \
    EVENT_NAME=workflow_dispatch DISPATCH_JOBS=linux
expect manual-run-of-the-core-tests "$repo" "$OK" core_tests \
    EVENT_NAME=workflow_dispatch DISPATCH_JOBS=core-tests
expect manual-run-of-unknown-jobs "$repo" "$UNKNOWN_INPUT" "$NONE" \
    EVENT_NAME=workflow_dispatch DISPATCH_JOBS=macos
expect manual-run-without-jobs "$repo" "$UNKNOWN_INPUT" "$NONE" EVENT_NAME=workflow_dispatch
expect unknown-event "$repo" "$UNKNOWN_INPUT" "$NONE" EVENT_NAME=schedule
expect missing-event "$repo" "$USAGE_ERROR" "$NONE"

# Pull requests that cannot change the result of the core tests.
pr_case documentation-only "$SCAN_ONLY" README.md SECURITY.md LICENSE docs/guide.md
pr_case front-end-only "$LINUX" src/App.svelte src/lib/i18n/messages.ts package.json
pr_case desktop-crate-sources "$LINUX" src-tauri/src/lib.rs src-tauri/build.rs
pr_case command-line-crate-sources "$LINUX" crates/aipdx-cli/src/main.rs
pr_case crate-with-a-similar-name "$LINUX" crates/aipdx-core-extra/src/lib.rs
pr_case lint-scripts-and-their-configuration "$LINUX" tools/lints/check-fs-gate.sh \
    clippy.toml deny.toml
pr_case other-github-configuration "$LINUX" .github/dependabot.yml
pr_case markdown-inside-a-directory "$LINUX" src/notes.md
pr_case documentation-with-special-characters "$SCAN_ONLY" 'docs/a b "c" ç.md' \
    $'docs/line\nbreak.md'

# Pull requests that can change it.
pr_case core-source "$ALL" crates/aipdx-core/src/lib.rs
pr_case core-fixture "$ALL" crates/aipdx-core/src/index/schema/v1.sql
pr_case core-manifest "$ALL" crates/aipdx-core/Cargo.toml
pr_case lock-file-only "$ALL" Cargo.lock
pr_case workspace-manifest "$ALL" Cargo.toml
pr_case member-manifest "$ALL" crates/aipdx-cli/Cargo.toml
pr_case desktop-crate-manifest "$ALL" src-tauri/Cargo.toml
pr_case cargo-configuration "$ALL" .cargo/config.toml
pr_case toolchain-file "$ALL" rust-toolchain.toml
pr_case legacy-toolchain-file "$ALL" rust-toolchain
pr_case line-ending-rules "$ALL" .gitattributes
pr_case workflow-only "$ALL" .github/workflows/ci.yml
pr_case job-selection-only "$ALL" tools/ci/select-jobs.sh
pr_case documentation-and-core "$ALL" README.md docs/guide.md crates/aipdx-core/src/lib.rs
pr_case front-end-and-core "$ALL" src/App.svelte crates/aipdx-core/src/lib.rs
pr_case core-file-with-special-characters "$ALL" 'crates/aipdx-core/tests/a b "c" ç.txt'
pr_case core-file-with-a-line-break "$ALL" $'crates/aipdx-core/tests/line\nbreak.txt'

# Deletions and renames count under every path they touch.
repo=$(pr_repo core-file-deleted)
git_in "$repo" rm -q crates/aipdx-core/src/notes.md
merge_topic "$repo"
expect core-file-deleted "$repo" "$OK" "$ALL" EVENT_NAME=pull_request

repo=$(pr_repo front-end-file-deleted)
git_in "$repo" rm -q src/App.svelte
merge_topic "$repo"
expect front-end-file-deleted "$repo" "$OK" "$LINUX" EVENT_NAME=pull_request

repo=$(pr_repo core-file-moved-to-documentation)
git_in "$repo" mv crates/aipdx-core/src/notes.md docs/notes.md
merge_topic "$repo"
expect core-file-moved-to-documentation "$repo" "$OK" "$ALL" EVENT_NAME=pull_request

repo=$(pr_repo documentation-moved-into-the-core)
git_in "$repo" mv docs/guide.md crates/aipdx-core/guide.md
merge_topic "$repo"
expect documentation-moved-into-the-core "$repo" "$OK" "$ALL" EVENT_NAME=pull_request

# When the changed files are unknown or there are none, every job runs.
repo=$(pr_repo no-changed-files)
merge_topic "$repo"
expect no-changed-files "$repo" "$OK" "$ALL" EVENT_NAME=pull_request

repo=$(pr_repo checkout-without-a-merge-commit)
edit "$repo" README.md
git_in "$repo" commit -q -am topic
expect checkout-without-a-merge-commit "$repo" "$OK" "$ALL" EVENT_NAME=pull_request

repo=$(pr_repo shallow-checkout-of-documentation)
edit "$repo" README.md
merge_topic "$repo"
git_in "$work" clone -q --depth 1 "file://$repo" shallow-clone
expect shallow-checkout-of-documentation "$work/shallow-clone" "$OK" "$ALL" EVENT_NAME=pull_request

repo=$(pr_repo failed-diff-of-documentation)
edit "$repo" README.md
merge_topic "$repo"
expect failed-diff-of-documentation "$repo" "$OK" "$ALL" EVENT_NAME=pull_request \
    PATH="$(git_with_failing_diff):$PATH"

# Usage errors.
expect argument-given "$repo" "$USAGE_ERROR" "$NONE" EVENT_NAME=push REF=refs/heads/main -- extra
expect missing-output-file "$repo" "$USAGE_ERROR" "$NONE" EVENT_NAME=push REF=refs/heads/main \
    GITHUB_OUTPUT=

if ((failures > 0)); then
    echo "$failures case(s) failed" >&2
    exit 1
fi
echo "all cases behave as expected"
