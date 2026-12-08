#!/usr/bin/env bash
# Proves that the installed secret scanner still reports the synthetic token in
# tools/gitleaks-fixture/fake-token.txt, so that a clean history scan means
# something.
#
# The fixture is copied into a new directory under the given scratch directory and
# scanned there without git and with the built-in rules only: no --config, no
# GITLEAKS_CONFIG* variables, no .gitleaks.toml next to the copy (so the path
# exemption of the repository does not apply), no .gitleaksignore and no inline
# `gitleaks:allow` comments.
#
# Usage: tools/ci/gitleaks-self-check.sh <scratch-dir>
# Exit status: 0 when the expected rule reports the token, 1 when it does not or the
# scan fails, 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0 <scratch-dir>"
readonly EXPECTED_RULE=github-pat
# gitleaks exits with 1 on errors as well; a separate code tells "leaks found" apart.
readonly LEAKS_FOUND_EXIT=3

if (($# != 1)) || [[ ! -d $1 ]]; then
    echo "$USAGE" >&2
    exit 2
fi

# An empty CDPATH keeps `cd` from printing the directory into `root`.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
readonly FIXTURE="$root/tools/gitleaks-fixture/fake-token.txt"

work=$(mktemp -d "$1/gitleaks-self-check.XXXXXX")
readonly WORK=$work
readonly SCAN_DIR="$WORK/scan"
readonly REPORT="$WORK/report.json"
mkdir -- "$SCAN_DIR"
cp -- "$FIXTURE" "$SCAN_DIR/"

status=0
env -u GITLEAKS_CONFIG -u GITLEAKS_CONFIG_TOML \
    gitleaks dir --no-banner --redact --ignore-gitleaks-allow \
    --gitleaks-ignore-path "$SCAN_DIR" \
    --exit-code "$LEAKS_FOUND_EXIT" \
    --report-format json --report-path "$REPORT" \
    "$SCAN_DIR" || status=$?

case $status in
    "$LEAKS_FOUND_EXIT") ;;
    0)
        echo "error: the scanner found nothing in the fixture" >&2
        exit 1
        ;;
    *)
        echo "error: the scanner failed with exit status $status" >&2
        exit 1
        ;;
esac

matches=$(jq --arg rule "$EXPECTED_RULE" '[.[] | select(.RuleID == $rule)] | length' "$REPORT")
if ((matches == 0)); then
    echo "error: no finding of rule $EXPECTED_RULE in the fixture" >&2
    exit 1
fi
echo "self-check passed: rule $EXPECTED_RULE reported the fixture token"
