#!/usr/bin/env bash
# Start a short-lived task branch from the correct integration base.
# Usage: scripts/task-start.sh [--allow-dirty] <type> <slug>

set -euo pipefail

cd "$(dirname "$0")/.."

usage() {
    cat <<'EOF'
Usage: scripts/task-start.sh [--allow-dirty] <type> <slug>

Create and switch to a new short-lived task branch from origin/staging
(or from origin/main for hotfix).

Arguments:
  type    feat | fix | chore | docs | refactor | perf | test | ci | build | hotfix
  slug    lowercase kebab-case name, e.g. add-repo-drawer

Options:
  --allow-dirty   Allow starting with uncommitted changes (they move with you)
  -h, --help      Show this help

Branch name: <type>/<slug>
Base branch: origin/main for hotfix, otherwise origin/staging
EOF
}

die() {
    printf 'task-start: error: %s\n' "$*" >&2
    exit 1
}

allow_dirty=0
task_type=""
slug=""

while [ "$#" -gt 0 ]; do
    case "$1" in
        --allow-dirty)
            allow_dirty=1
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        --*)
            die "unknown option '$1' (try --help)"
            ;;
        *)
            if [ -z "$task_type" ]; then
                task_type="$1"
            elif [ -z "$slug" ]; then
                slug="$1"
            else
                die "too many arguments (try --help)"
            fi
            ;;
    esac
    shift
done

if [ -z "$task_type" ] || [ -z "$slug" ]; then
    usage >&2
    exit 2
fi

case "$task_type" in
    feat|fix|chore|docs|refactor|perf|test|ci|build|hotfix) ;;
    *)
        die "invalid type '$task_type'. Expected one of: feat, fix, chore, docs, refactor, perf, test, ci, build, hotfix"
        ;;
esac

if ! [[ "$slug" =~ ^[a-z0-9]+(-[a-z0-9]+)*$ ]]; then
    die "invalid slug '$slug'. Use lowercase kebab-case, e.g. add-repo-drawer"
fi

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    die "not inside a Git working tree"
fi

branch="$task_type/$slug"
dirty_status="$(git status --porcelain)"

if [ -n "$dirty_status" ]; then
    if [ "$allow_dirty" -ne 1 ]; then
        cat >&2 <<'EOF'
task-start: error: working tree has uncommitted changes.

Commit or stash your work first, for example:
  git status
  git add -A && git commit -m "feat(scope): summary"
  git stash push -u -m "wip before task-start"

Or re-run with --allow-dirty to carry the changes onto the new branch.
EOF
        exit 1
    fi
    printf 'task-start: warning: working tree is dirty; changes will carry over (--allow-dirty)\n' >&2
fi

printf 'task-start: fetching origin (prune)...\n'
if ! git fetch origin --prune; then
    die "git fetch origin --prune failed"
fi

if [ "$task_type" = "hotfix" ]; then
    base_branch="origin/main"
else
    base_branch="origin/staging"
fi

if ! git show-ref --verify --quiet "refs/remotes/$base_branch"; then
    die "base branch '$base_branch' was not found on origin"
fi

if git show-ref --verify --quiet "refs/heads/$branch"; then
    die "local branch '$branch' already exists; switch to it or choose another slug"
fi

if git show-ref --verify --quiet "refs/remotes/origin/$branch"; then
    die "remote branch 'origin/$branch' already exists; choose another slug or continue that branch's PR"
fi

printf 'task-start: creating branch %s from %s...\n' "$branch" "$base_branch"
if ! git switch -c "$branch" "$base_branch"; then
    die "could not create branch '$branch' from '$base_branch'"
fi

commit_type="$task_type"
if [ "$task_type" = "hotfix" ]; then
    commit_type="fix"
fi

cat <<EOF

Created and switched to '$branch' from '$base_branch'.

Next steps:
  1. Make your changes and commit using Conventional Commits:
       git add -A && git commit -m "$commit_type(scope): summary"
  2. Run local checks:
       scripts/ci-local.sh
  3. Push, open a pull request and enable auto-merge:
       scripts/task-finish.sh --title "$commit_type(scope): summary"
EOF

if [ "$task_type" = "hotfix" ]; then
    cat <<'EOF'

Hotfix PRs target main automatically. After merge, back-merge main into staging
(see docs/WORKFLOW.md).
EOF
fi
