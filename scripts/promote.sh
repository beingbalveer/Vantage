#!/usr/bin/env bash
# Open (or reuse) the staging -> main promotion pull request.
# Usage: scripts/promote.sh [--auto-merge | --no-auto-merge]

set -euo pipefail

cd "$(dirname "$0")/.."

usage() {
    cat <<'EOF'
Usage: scripts/promote.sh [options]

Fetch origin, then create or reuse the pull request from `staging` to `main`
titled `chore(release): promote staging to main`. The PR body lists the
commits included since origin/main.

Options:
  --auto-merge     Enable merge-commit auto-merge (default)
  --no-auto-merge  Do not enable auto-merge
  -h, --help       Show this help

Requires: gh authenticated (`gh auth status`) and changes on origin/staging
that are not already on origin/main.
EOF
}

die() {
    printf 'promote: error: %s\n' "$*" >&2
    exit 1
}

auto_merge=1

while [ "$#" -gt 0 ]; do
    case "$1" in
        --auto-merge)
            auto_merge=1
            ;;
        --no-auto-merge)
            auto_merge=0
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "unknown option '$1' (try --help)"
            ;;
    esac
    shift
done

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    die "not inside a Git working tree"
fi

if ! command -v gh >/dev/null 2>&1; then
    die "GitHub CLI (gh) is required; install it from https://cli.github.com"
fi
if ! gh auth status >/dev/null 2>&1; then
    die "gh is not authenticated; run 'gh auth login' first"
fi

printf 'promote: fetching origin (prune)...\n'
if ! git fetch origin --prune; then
    die "git fetch origin --prune failed"
fi

if ! git show-ref --verify --quiet "refs/remotes/origin/main"; then
    die "origin/main was not found"
fi
if ! git show-ref --verify --quiet "refs/remotes/origin/staging"; then
    die "origin/staging was not found"
fi

changes="$(git log origin/main..origin/staging --oneline)"
if [ -z "$changes" ]; then
    die "no changes between origin/main and origin/staging; nothing to promote"
fi

title='chore(release): promote staging to main'

build_body() {
    cat <<'EOF'
## Summary

Promote `staging` to `main`.

## Included changes

EOF
    printf '%s\n' "$changes" | sed 's/^/- /'
}

body="$(build_body)"

existing_pr="$(gh pr list --head staging --base main --state open --json url --jq '.[0].url // empty' 2>/dev/null | head -n 1 || true)"

pr_url=""
reused_pr=0
if [ -n "$existing_pr" ]; then
    pr_url="$existing_pr"
    reused_pr=1
    printf 'promote: reusing existing pull request: %s\n' "$pr_url"
else
    printf 'promote: creating pull request (staging -> main)...\n'
    create_output=""
    if create_output="$(gh pr create --base main --head staging --title "$title" --body "$body" 2>&1)"; then
        pr_url="$(printf '%s\n' "$create_output" | grep -Eo 'https?://[^[:space:]]+' | tail -n 1 || true)"
        if [ -z "$pr_url" ]; then
            pr_url="$(printf '%s\n' "$create_output" | tail -n 1)"
        fi
    else
        existing_pr="$(gh pr list --head staging --base main --state open --json url --jq '.[0].url // empty' 2>/dev/null | head -n 1 || true)"
        if [ -z "$existing_pr" ]; then
            printf '%s\n' "$create_output" >&2
            die "gh pr create failed"
        fi
        pr_url="$existing_pr"
        reused_pr=1
        printf 'promote: pull request already exists, reusing: %s\n' "$pr_url"
    fi
fi

if [ -z "$pr_url" ]; then
    die "could not determine the pull request URL"
fi

if [ "$reused_pr" -eq 1 ]; then
    if gh pr edit "$pr_url" --body "$body" >/dev/null 2>&1; then
        printf 'promote: refreshed pull request body with included commits\n'
    else
        printf 'promote: warning: could not refresh the pull request body.\n' >&2
    fi
fi

merge_failed=0
if [ "$auto_merge" -eq 1 ]; then
    printf 'promote: enabling auto-merge (merge commit)...\n'
    if ! gh pr merge "$pr_url" --auto --merge; then
        merge_failed=1
        printf 'promote: warning: could not enable auto-merge; enable it from the PR page.\n' >&2
    fi
else
    printf 'promote: auto-merge disabled (--no-auto-merge)\n'
fi

pr_status="$(gh pr view "$pr_url" --json state,mergeStateStatus --jq '.state + " (merge state: " + .mergeStateStatus + ")"' 2>/dev/null || true)"

printf '\nPull request: %s\n' "$pr_url"
if [ -n "$pr_status" ] && [ "$pr_status" != "null" ]; then
    printf 'Status: %s\n' "$pr_status"
fi
if [ "$auto_merge" -eq 1 ]; then
    if [ "$merge_failed" -eq 1 ]; then
        printf 'Auto-merge: not enabled (command failed)\n'
    else
        printf 'Auto-merge: enabled (merge commit)\n'
    fi
else
    printf 'Auto-merge: disabled\n'
fi

if [ "$merge_failed" -eq 1 ]; then
    exit 1
fi
