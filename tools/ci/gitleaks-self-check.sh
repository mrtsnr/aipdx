#!/usr/bin/env bash
# Proves that the secret scanner still reports the synthetic token in
# tools/gitleaks-fixture/fake-token.txt, so that a clean history scan means
# something.
#
# Every scan runs on a copy in a new directory under the given scratch directory,
# without GITLEAKS_CONFIG* variables and .gitleaksignore files, and ignoring inline
# `gitleaks:allow` comments. The mode selects the rules:
#
#   builtin     The built-in rules only (no --config and no .gitleaks.toml next to
#               the copy). Proves that the installed scanner finds the token.
#   repository  The repository .gitleaks.toml, in two scans:
#               1. The fixture copied under a path the exemption does not cover must
#                  be reported. A configuration without rules, with the built-in
#                  rules or the GitHub token rule turned off, or with an exemption
#                  widened to other paths fails here.
#               2. The fixture at its exempt path, staged in a scratch git
#                  repository together with a copy whose token is altered, must yield
#                  exactly one finding: the altered token. An exemption that covers
#                  every secret in the fixture file, or no exemption at all, fails
#                  here.
#
# Usage: tools/ci/gitleaks-self-check.sh <builtin|repository> <scratch-dir>
# Exit status: 0 when the scans report what they must, 1 when one does not or the
# scanner fails, 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0 <builtin|repository> <scratch-dir>"
readonly EXPECTED_RULE=github-pat
# gitleaks exits with 1 on errors as well; a separate code tells "leaks found" apart.
readonly LEAKS_FOUND_EXIT=3
readonly FIXTURE_PATH=tools/gitleaks-fixture/fake-token.txt
# Name of the copy in the first repository scan; the exemption names the fixture
# path only.
readonly UNEXEMPT_NAME=leak.txt
# Replaces the last two characters of the fixture token, keeping the token shape.
readonly ALTER_TOKEN='s/(ghp_[A-Za-z0-9]{34})[A-Za-z0-9]{2}/\1ZZ/'

if (($# != 2)) || [[ ! -d $2 ]]; then
    echo "$USAGE" >&2
    exit 2
fi
readonly MODE=$1
readonly SCRATCH=$2

# An empty CDPATH keeps `cd` from printing the directory into `root`.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
readonly ROOT=$root
readonly FIXTURE="$ROOT/$FIXTURE_PATH"
readonly REPO_CONFIG="$ROOT/.gitleaks.toml"

# Runs gitleaks with the given subcommand and arguments; the source to scan comes
# last and is also the only place a .gitleaksignore file is looked for. Prints the
# number of findings and the number of findings of the expected rule.
count_findings() {
    local report=$1 target=$2 status=0
    shift 2
    env -u GITLEAKS_CONFIG -u GITLEAKS_CONFIG_TOML \
        gitleaks "$@" --no-banner --redact --ignore-gitleaks-allow \
        --gitleaks-ignore-path "$target" \
        --exit-code "$LEAKS_FOUND_EXIT" \
        --report-format json --report-path "$report" \
        "$target" >&2 || status=$?
    case $status in
        0) echo "0 0" ;;
        "$LEAKS_FOUND_EXIT")
            jq -r --arg rule "$EXPECTED_RULE" \
                '"\(length) \([.[] | select(.RuleID == $rule)] | length)"' "$report"
            ;;
        *)
            echo "error: the scanner ($MODE) failed with exit status $status" >&2
            return 1
            ;;
    esac
}

# Fails unless the scan reported the fixture token.
require_finding() {
    local label=$1 counts total found
    shift
    counts=$(count_findings "$@")
    read -r total found <<< "$counts"
    if ((found == 0)); then
        echo "error: no finding of rule $EXPECTED_RULE in $label ($total findings in all)" >&2
        exit 1
    fi
    echo "self-check passed: rule $EXPECTED_RULE reported $label"
}

# Fails unless the fixture token is exempt at its path and the altered copy is not.
require_exemption_for_the_token_only() {
    local repo="$work/repo" counts total found
    git init -q -- "$repo"
    mkdir -p -- "$repo/$(dirname -- "$FIXTURE_PATH")"
    cp -- "$FIXTURE" "$repo/$FIXTURE_PATH"
    sed -E "$ALTER_TOKEN" "$FIXTURE" >> "$repo/$FIXTURE_PATH"
    git -C "$repo" add -- "$FIXTURE_PATH"
    counts=$(count_findings "$work/staged.json" "$repo" git --staged --config "$REPO_CONFIG")
    read -r total found <<< "$counts"
    if ((total != 1 || found != 1)); then
        echo "error: the fixture file with an altered token yields $total findings" \
            "($found of rule $EXPECTED_RULE); expected exactly the altered token" >&2
        exit 1
    fi
    echo "self-check passed: the exemption covers the fixture token and nothing else"
}

work=$(mktemp -d "$SCRATCH/gitleaks-self-check-$MODE.XXXXXX")
readonly work

case $MODE in
    builtin)
        mkdir -- "$work/scan"
        cp -- "$FIXTURE" "$work/scan/"
        require_finding "the fixture (built-in rules)" "$work/builtin.json" "$work/scan" dir
        ;;
    repository)
        mkdir -- "$work/scan"
        cp -- "$FIXTURE" "$work/scan/$UNEXEMPT_NAME"
        require_finding "a copy of the fixture outside the exemption (repository rules)" \
            "$work/repository.json" "$work/scan" dir --config "$REPO_CONFIG"
        require_exemption_for_the_token_only
        ;;
    *)
        echo "$USAGE" >&2
        exit 2
        ;;
esac
