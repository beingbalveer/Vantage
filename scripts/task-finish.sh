#!/usr/bin/env bash
# Validate, push and open a pull request for the current task branch.
# Usage: scripts/task-finish.sh [--title "..."] [--body "..."] [--no-auto-merge]

set -euo pipefail

cd "$(dirname "$0")/.."

usage() {
    cat <<'EOF'
Usage: scripts/task-finish.sh [options]

Run local checks, push the current task branch and open (or reuse) a pull
request. By default the PR is created against staging (main for hotfix/*
branches) and squash auto-merge with branch deletion is enabled.

Options:
  --title "type(scope): summary"  PR title (defaults to latest commit subject)
  --body "..."                    PR body (defaults to Summary/Test plan template)
  --no-auto-merge                 Do not enable squash auto-merge
  -h, --help                      Show this help

Requires: clean working tree, a branch other than main/staging, commits ahead
of its base, and `gh auth status` to succeed.
EOF
}

die() {
    printf 'task-finish: error: %s\n' "$*" >&2
    exit 1
}

title=""
body=""
auto_merge=1

while [ "$#" -gt 0 ]; do
    case "$1" in
        --title)
            [ "$#" -ge 2 ] || die "--title requires a value"
            title="$2"
            shift
            ;;
        --title=*)
            title="${1#*=}"
            ;;
        --body)
            [ "$#" -ge 2 ] || die "--body requires a value"
            body="$2"
            shift
            ;;
        --body=*)
            body="${1#*=}"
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

current_branch="$(git symbolic-ref --quiet --short HEAD 2>/dev/null || true)"
if [ -z "$current_branch" ]; then
    die "HEAD is detached; switch to a task branch before finishing"
fi

case "$current_branch" in
    main|staging)
        die "refusing to finish directly from '$current_branch'; use a task branch created with scripts/task-start.sh"
        ;;
esac

if [ -n "$(git status --porcelain)" ]; then
    cat >&2 <<'EOF'
task-finish: error: working tree has uncommitted changes.

Commit or stash your work before finishing the task:
  git status
  git add -A && git commit -m "feat(scope): summary"
EOF
    exit 1
fi

if ! command -v gh >/dev/null 2>&1; then
    die "GitHub CLI (gh) is required; install it from https://cli.github.com"
fi
if ! gh auth status >/dev/null 2>&1; then
    die "gh is not authenticated; run 'gh auth login' first"
fi

if [ -z "$title" ]; then
    title="$(git log -1 --format=%s HEAD)"
fi
if [ -z "$title" ]; then
    die "could not determine a PR title; pass --title \"type(scope): summary\""
fi

title_re='^(feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert)(\([a-zA-Z0-9._/-]+\))?!?: .+'
if ! [[ "$title" =~ $title_re ]]; then
    cat >&2 <<EOF
task-finish: error: PR title must be a Conventional Commit header.

  Got: $title

Examples:
  feat(ui): add repo drawer shortcut
  fix(core): handle empty git status
  chore(release): promote staging to main
EOF
    exit 1
fi

if [[ "$current_branch" == hotfix/* ]]; then
    base_branch="main"
    base_ref="origin/main"
else
    base_branch="staging"
    base_ref="origin/staging"
fi

printf 'task-finish: fetching origin (prune)...\n'
if ! git fetch origin --prune; then
    die "git fetch origin --prune failed"
fi

if ! git show-ref --verify --quiet "refs/remotes/$base_ref"; then
    die "base branch '$base_ref' was not found on origin"
fi

ahead="$(git rev-list --count "$base_ref..HEAD")"
if [ "$ahead" -eq 0 ]; then
    die "branch '$current_branch' has no commits ahead of '$base_ref'"
fi

printf 'task-finish: running local checks (scripts/ci-local.sh)...\n'
if ! scripts/ci-local.sh; then
    die "local CI failed; fix the issues before pushing"
fi

printf 'task-finish: pushing %s to origin...\n' "$current_branch"
if ! git push -u origin HEAD; then
    die "git push failed"
fi

if [ -z "$body" ]; then
    body="$(cat <<EOF
## Summary

$title

## Test plan

- [x] \`scripts/ci-local.sh\`
EOF
)"
fi

existing_pr="$(gh pr list --head "$current_branch" --base "$base_branch" --state open --json url --jq '.[0].url // empty' 2>/dev/null | head -n 1 || true)"

pr_url=""
if [ -n "$existing_pr" ]; then
    pr_url="$existing_pr"
    printf 'task-finish: reusing existing pull request: %s\n' "$pr_url"
else
    printf 'task-finish: creating pull request (%s -> %s)...\n' "$current_branch" "$base_branch"
    create_output=""
    if create_output="$(gh pr create --base "$base_branch" --head "$current_branch" --title "$title" --body "$body" 2>&1)"; then
        pr_url="$(printf '%s\n' "$create_output" | grep -Eo 'https?://[^[:space:]]+' | tail -n 1 || true)"
        if [ -z "$pr_url" ]; then
            pr_url="$(printf '%s\n' "$create_output" | tail -n 1)"
        fi
    else
        existing_pr="$(gh pr list --head "$current_branch" --base "$base_branch" --state open --json url --jq '.[0].url // empty' 2>/dev/null | head -n 1 || true)"
        if [ -z "$existing_pr" ]; then
            fallback_info="$(gh pr view "$current_branch" \
              --json url,baseRefName,state \
              --jq 'select(.state == "OPEN") | "\(.url)\t\(.baseRefName)"' \
              2>/dev/null || true)"
            fallback_url=""
            fallback_base=""
            if [ -n "$fallback_info" ]; then
                IFS=$'\t' read -r fallback_url fallback_base <<<"$fallback_info"
            fi
            if [ "$fallback_url" = "null" ]; then
                fallback_url=""
            fi
            if [ -n "$fallback_url" ]; then
                if [ "$fallback_base" != "$base_branch" ]; then
                    printf 'task-finish: retargeting existing PR %s from %s to %s\n' \
                        "$fallback_url" "$fallback_base" "$base_branch"
                    if ! gh pr edit "$fallback_url" --base "$base_branch" >/dev/null; then
                        die "could not retarget pull request $fallback_url to $base_branch"
                    fi
                fi
                existing_pr="$fallback_url"
            fi
        fi
        if [ -z "$existing_pr" ]; then
            printf '%s\n' "$create_output" >&2
            die "gh pr create failed"
        fi
        pr_url="$existing_pr"
        printf 'task-finish: pull request already exists, reusing: %s\n' "$pr_url"
    fi
fi

if [ -z "$pr_url" ]; then
    die "could not determine the pull request URL"
fi

merge_failed=0
if [ "$auto_merge" -eq 1 ]; then
    printf 'task-finish: enabling auto-merge (squash, delete branch on merge)...\n'
    if ! gh pr merge "$pr_url" --auto --squash --delete-branch; then
        merge_failed=1
        printf 'task-finish: warning: could not enable auto-merge; enable it from the PR page.\n' >&2
    fi
else
    printf 'task-finish: auto-merge disabled (--no-auto-merge)\n'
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
        printf 'Auto-merge: enabled (squash; branch deleted on merge)\n'
    fi
else
    printf 'Auto-merge: disabled\n'
fi

if [ "$merge_failed" -eq 1 ]; then
    exit 1
fi
