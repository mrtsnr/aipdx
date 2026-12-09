#!/usr/bin/env bash
# Checks the security settings of the Tauri configuration.
#
# Tauri reads src-tauri/tauri.conf.json and merges other configuration files over it
# with JSON Merge Patch (RFC 7396): the platform file (tauri.linux.conf.json and its
# siblings) on every build, and the files passed with `-c`/`--config` (the dev
# configuration used by `pnpm dev` and `pnpm build:debug`). A `null` in such a file
# deletes the key it names, so an overlay can remove the policy without setting one.
#
# The check therefore requires:
# - `app.security` of the main file to be exactly the expected block: the policy
#   below, no hashes or nonces added to `style-src` (they would make the browser
#   ignore 'unsafe-inline'), a frozen object prototype and the `default` capability
#   only. A missing, empty or extra key fails;
# - every other tauri*.conf.json in src-tauri to be one JSON object that sets
#   nothing under `app.security` and keeps `app` an object, and the main file merged
#   with it to still carry exactly the expected block;
# - every `-c`/`--config` argument of a `tauri` command in the package.json scripts
#   to name one of those files (an inline configuration fails);
# - no JSON5 or TOML configuration file in src-tauri, because this check reads JSON
#   only.
#
# Usage: tools/ci/check-csp.sh
# Exit status: 0 when the settings match, 1 when one differs or a file is
# unreadable, 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0"
readonly EXPECTED_CSP="default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self'; connect-src ipc: http://ipc.localhost; media-src 'none'; object-src 'none'; frame-src 'none'; child-src 'none'; worker-src 'self'; manifest-src 'none'; base-uri 'none'; form-action 'none'"
readonly TAURI_DIR_NAME=src-tauri
readonly MAIN_CONFIG_NAME=tauri.conf.json
# RFC 7396 as Tauri applies it (json-patch `merge`).
readonly JQ_MERGE_PATCH='
def merge_patch($patch):
  if ($patch | type) == "object" then
    reduce ($patch | to_entries[]) as $entry
      (if type == "object" then . else {} end;
       if $entry.value == null then del(.[$entry.key])
       else .[$entry.key] |= merge_patch($entry.value) end)
  else $patch end;'
readonly JQ_IS_SAFE_OVERLAY='
length == 1 and (.[0] | type == "object" and
  ((has("app") | not) or (.app | type == "object" and (has("security") | not))))'

if (($# > 0)); then
    echo "$USAGE" >&2
    exit 2
fi

# An empty CDPATH keeps `cd` from printing the directory into `root`.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
readonly ROOT=$root
readonly TAURI_DIR="$ROOT/$TAURI_DIR_NAME"
readonly MAIN_CONFIG="$TAURI_DIR/$MAIN_CONFIG_NAME"
expected=$(jq -cn --arg csp "$EXPECTED_CSP" '{
    csp: $csp,
    dangerousDisableAssetCspModification: ["style-src"],
    freezePrototype: true,
    capabilities: ["default"]
}')
readonly EXPECTED_SECURITY=$expected

failed=false

# Prints a message and marks the check as failed.
fail() {
    echo "error: $1" >&2
    failed=true
}

# Checks the `app.security` block of the main file merged with the given overlays.
check_merged_security() {
    local label=$1 found
    shift
    # /dev/null keeps jq from reading standard input when there is no overlay.
    if ! found=$(jq -cn --slurpfile main "$MAIN_CONFIG" "$JQ_MERGE_PATCH"'
        reduce inputs as $overlay ($main[0]; merge_patch($overlay)) | .app.security' \
        "$@" /dev/null); then
        found=unreadable
    fi
    if [[ $found != "$EXPECTED_SECURITY" ]]; then
        fail "app.security of $label differs from the expected block"
        printf '  expected: %s\n  found:    %s\n' "$EXPECTED_SECURITY" "$found" >&2
    fi
}

# Checks one overlay file on its own and merged over the main file.
check_overlay() {
    local overlay=$1 name=${1#"$ROOT"/}
    if ! jq -es "$JQ_IS_SAFE_OVERLAY" "$overlay" > /dev/null; then
        fail "$name must be one JSON object that sets nothing under app.security"
        return
    fi
    check_merged_security "$MAIN_CONFIG_NAME merged with $name" "$overlay"
}

# Prints the arguments of `-c`/`--config` options of `tauri` commands in the
# package.json scripts, one per line.
tauri_config_arguments() {
    local scripts script word after_tauri take_next words
    scripts=$(jq -r '.scripts // {} | .[]' "$ROOT/package.json") || return 1
    while IFS= read -r script; do
        after_tauri=false
        take_next=false
        read -ra words <<< "$script"
        for word in "${words[@]}"; do
            if [[ $take_next == true ]]; then
                printf '%s\n' "$word"
                take_next=false
            elif [[ $word == tauri ]]; then
                after_tauri=true
            elif [[ $after_tauri == true && ($word == -c || $word == --config) ]]; then
                take_next=true
            elif [[ $after_tauri == true && $word == --config=* ]]; then
                printf '%s\n' "${word#--config=}"
            fi
        done
    done <<< "$scripts"
}

# Prints the matching entries of the Tauri directory, sorted, one per line.
find_tauri_files() {
    find "$TAURI_DIR" -maxdepth 1 "$@" | LC_ALL=C sort
}

if ! jq -es 'length == 1 and (.[0] | type == "object")' "$MAIN_CONFIG" > /dev/null; then
    echo "error: $MAIN_CONFIG is not one JSON object" >&2
    exit 1
fi
check_merged_security "$MAIN_CONFIG_NAME"

unsupported=$(find_tauri_files \( -iname 'tauri*.conf.json5' -o -iname 'tauri*.toml' \))
while IFS= read -r file; do
    [[ -n $file ]] || continue
    fail "${file#"$ROOT"/} is a Tauri configuration format this check does not read"
done <<< "$unsupported"

overlay_list=$(find_tauri_files -iname 'tauri*.conf.json' ! -path "$MAIN_CONFIG")
overlays=()
if [[ -n $overlay_list ]]; then
    mapfile -t overlays <<< "$overlay_list"
fi
for overlay in "${overlays[@]}"; do
    check_overlay "$overlay"
done
if ((${#overlays[@]} > 0)); then
    check_merged_security "$MAIN_CONFIG_NAME merged with all overlays" "${overlays[@]}"
fi

if ! config_arguments=$(tauri_config_arguments); then
    echo "error: cannot read the scripts in package.json" >&2
    exit 1
fi
while IFS= read -r argument; do
    [[ -n $argument ]] || continue
    case " ${overlays[*]#"$ROOT"/} " in
        *" $argument "*) ;;
        *) fail "package.json passes '$argument' to tauri; expected a checked $TAURI_DIR_NAME/tauri*.conf.json" ;;
    esac
done <<< "$config_arguments"

if [[ $failed == true ]]; then
    exit 1
fi
echo "Tauri security settings match"
