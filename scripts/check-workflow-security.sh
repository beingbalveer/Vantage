#!/usr/bin/env bash
# Validate supply-chain and script-injection safety invariants in the GitHub
# Actions workflows:
#   - every external action is pinned to a full 40-char commit SHA with a
#     version comment;
#   - pull_request_target is never used;
#   - top-level permissions default to contents: read;
#   - checkout steps disable persisted credentials;
#   - run blocks never interpolate ${{ ... }} expressions (pass via env:)
#     and never enable set -x.

set -euo pipefail

cd "$(dirname "$0")/.."

fail=0
error() {
    printf 'check-workflow-security: %s\n' "$*" >&2
    fail=1
}

shopt -s nullglob
workflows=(.github/workflows/*.yml)
if [ "${#workflows[@]}" -eq 0 ]; then
    echo "check-workflow-security: no workflow files found" >&2
    exit 1
fi

for file in "${workflows[@]}"; do
    while IFS=: read -r line_no line; do
        [ -n "$line_no" ] || continue
        uses="${line#*uses:}"
        uses="${uses%%#*}"
        uses="$(printf '%s' "$uses" | tr -d '[:space:]')"
        case "$uses" in
            ./*) continue ;;
        esac
        ref="${uses##*@}"
        action="${uses%@*}"
        if [ "$ref" = "$uses" ] \
            || ! printf '%s' "$ref" | grep -Eq '^[0-9a-f]{40}$'; then
            error "$file:$line_no action '$uses' is not pinned to a 40-char commit SHA"
        elif ! printf '%s' "$line" | grep -q '#'; then
            error "$file:$line_no action '$action' is missing a version comment"
        fi
    done < <(grep -nE '^[[:space:]]*(- )?uses:' "$file" || true)

    if grep -qE "^[[:space:]]*\"?pull_request_target\"?:" "$file"; then
        error "$file: uses pull_request_target; use pull_request instead"
    fi

    if grep -qE '^[[:space:]]*set -x([[:space:]]|$)' "$file"; then
        error "$file: enables set -x; do not trace commands that may read secrets"
    fi

    if ! awk -v file="$file" '
        BEGIN { in_top = 1; saw_perm = 0; saw_read = 0 }
        /^jobs:/ { in_top = 0 }
        in_top && /^permissions:[[:space:]]*$/ { saw_perm = 1 }
        in_top && /^[[:space:]]+contents:[[:space:]]*read[[:space:]]*$/ {
            saw_read = 1
        }
        END {
            if (!saw_perm || !saw_read) {
                print file ": top-level permissions must set contents: read"
                exit 1
            }
        }
    ' "$file"; then
        fail=1
    fi

    if ! awk -v file="$file" '
        /^[[:space:]]*- name:/ || /^[[:space:]]*- uses:/ {
            if (need) {
                print file ":" checkout_line ": checkout must set persist-credentials: false"
                bad = 1
                need = 0
            }
        }
        /uses: actions\/checkout@/ { need = 1; checkout_line = NR }
        /persist-credentials:[[:space:]]*false/ { if (need) need = 0 }
        END {
            if (need) {
                print file ":" checkout_line ": checkout must set persist-credentials: false"
                bad = 1
            }
            exit bad
        }
    ' "$file"; then
        fail=1
    fi

    if ! awk -v file="$file" '
        function leading(s,    n) {
            match(s, /^ */)
            return RLENGTH
        }
        {
            if (in_run) {
                if ($0 ~ /^[[:space:]]*$/) next
                if (leading($0) > run_indent) {
                    if (index($0, "${{") > 0) {
                        print file ":" NR ": expression interpolation inside run block; pass it via env:"
                        bad = 1
                    }
                    next
                }
                in_run = 0
            }
            if ($0 ~ /^[[:space:]]*(-[[:space:]]+)?run:/) {
                indent = leading($0)
                rest = $0
                sub(/^[[:space:]]*(-[[:space:]]+)?run:[[:space:]]*/, "", rest)
                if (rest ~ /^[|>]/) {
                    in_run = 1
                    run_indent = indent
                } else if (index(rest, "${{") > 0) {
                    print file ":" NR ": expression interpolation inside run; pass it via env:"
                    bad = 1
                }
            }
        }
        END { exit bad }
    ' "$file"; then
        fail=1
    fi
done

if [ "$fail" -ne 0 ]; then
    exit 1
fi

echo "check-workflow-security: ${#workflows[@]} workflow files passed"
