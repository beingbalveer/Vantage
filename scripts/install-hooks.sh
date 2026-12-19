#!/usr/bin/env bash
# Install this repository's git hooks from .githooks/.
# Usage: scripts/install-hooks.sh

set -euo pipefail

cd "$(dirname "$0")/.."

die() {
    printf 'install-hooks: error: %s\n' "$*" >&2
    exit 1
}

usage() {
    cat <<'EOF'
Usage: scripts/install-hooks.sh

Set this repository's core.hooksPath to .githooks, make the hooks executable,
and print the installed hooks and emergency bypass variables.
EOF
}

if [ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ]; then
    usage
    exit 0
fi

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    die "not inside a Git working tree"
fi

hooks_dir=".githooks"
[ -d "$hooks_dir" ] || die "$hooks_dir directory not found"

for hook in pre-commit commit-msg pre-push; do
    [ -f "$hooks_dir/$hook" ] || die "missing hook: $hooks_dir/$hook"
done

for hook in "$hooks_dir"/*; do
    [ -f "$hook" ] || continue
    chmod +x "$hook"
done

if ! git config core.hooksPath "$hooks_dir"; then
    die "could not set core.hooksPath to $hooks_dir"
fi

printf 'install-hooks: installed repository hooks\n'
printf '  core.hooksPath = %s\n' "$(git config --get core.hooksPath)"
printf '  hooks:\n'
for hook in pre-commit commit-msg pre-push; do
    printf '    %s/%s\n' "$hooks_dir" "$hook"
done
cat <<'EOF'

Hooks now enforce:
  pre-commit   blocks commits on main/staging and checks `cargo fmt --all -- --check`
  commit-msg   validates Conventional Commits headers
  pre-push     blocks direct pushes to main/staging
               (set RUN_CI_ON_PUSH=1 to run scripts/ci-local.sh before pushing)

Emergency bypasses (use sparingly):
  ALLOW_PROTECTED_COMMIT=1 git commit ...
  ALLOW_PROTECTED_PUSH=1 git push ...

See docs/WORKFLOW.md for details.
EOF
