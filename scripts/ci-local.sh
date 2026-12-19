#!/usr/bin/env bash
# Run the workspace quality checks locally, matching CI.
# Usage: scripts/ci-local.sh [--quick] [--bundle]

set -euo pipefail

cd "$(dirname "$0")/.."

usage() {
    cat <<'EOF'
Usage: scripts/ci-local.sh [--quick] [--bundle]

Run the workspace checks locally:
  1. cargo fmt --all -- --check
  2. cargo clippy --workspace --all-targets --locked -- -D warnings
  3. cargo test --workspace --locked

Options:
  --quick     Skip tests (runs fmt and clippy)
  --bundle    Also run scripts/bundle-macos.sh (after checks)
  -h, --help  Show this help

Stops at the first failing step, prints a clear summary and exits non-zero.
EOF
}

quick=0
bundle=0

while [ "$#" -gt 0 ]; do
    case "$1" in
        --quick)
            quick=1
            ;;
        --bundle)
            bundle=1
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            printf 'ci-local: error: unknown option %s\n' "$1" >&2
            usage >&2
            exit 2
            ;;
    esac
    shift
done

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
    cyan=$'\033[1;36m'
    green=$'\033[1;32m'
    red=$'\033[1;31m'
    yellow=$'\033[1;33m'
    reset=$'\033[0m'
else
    cyan=""
    green=""
    red=""
    yellow=""
    reset=""
fi

failing_step=""
failing_hint=""

summary_and_exit() {
    printf '\n%s==> Local CI failed%s\n' "$red" "$reset" >&2
    printf '  Failed step: %s\n' "$failing_step" >&2
    if [ -n "$failing_hint" ]; then
        printf '  Hint: %s\n' "$failing_hint" >&2
    fi
    exit 1
}

run_step() {
    local label="$1"
    shift
    printf '%s==>%s %s\n' "$cyan" "$reset" "$label"
    if "$@"; then
        printf '%s  PASS%s %s\n' "$green" "$reset" "$label"
    else
        local rc=$?
        printf '%s  FAIL%s %s\n' "$red" "$reset" "$label" >&2
        return "$rc"
    fi
}

if ! command -v cargo >/dev/null 2>&1; then
    failing_step="Cargo toolchain check"
    failing_hint="cargo was not found on PATH; install Rust from https://rustup.rs"
    summary_and_exit
fi

if ! run_step "Formatting check (cargo fmt --all -- --check)" cargo fmt --all -- --check; then
    failing_step="Formatting check"
    failing_hint="run 'cargo fmt --all' and commit the result"
    summary_and_exit
fi

if ! run_step "Lint check (cargo clippy --workspace --all-targets --locked -- -D warnings)" cargo clippy --workspace --all-targets --locked -- -D warnings; then
    failing_step="Lint check"
    failing_hint="fix the clippy warnings and re-run scripts/ci-local.sh"
    summary_and_exit
fi

if [ "$quick" -ne 1 ]; then
    if ! run_step "Workspace tests (cargo test --workspace --locked)" cargo test --workspace --locked; then
        failing_step="Workspace tests"
        failing_hint="fix the failing tests and re-run scripts/ci-local.sh"
        summary_and_exit
    fi
else
    printf '%s==>%s Skipping tests (--quick)\n' "$yellow" "$reset"
fi

if [ "$bundle" -eq 1 ]; then
    if [ ! -x scripts/bundle-macos.sh ]; then
        failing_step="Bundle packaging"
        failing_hint="scripts/bundle-macos.sh is missing or not executable"
        summary_and_exit
    fi
    if ! run_step "macOS bundle (scripts/bundle-macos.sh)" scripts/bundle-macos.sh; then
        failing_step="Bundle packaging"
        failing_hint="fix the bundle error above, then re-run scripts/ci-local.sh --bundle"
        summary_and_exit
    fi
fi

printf '\n%s==> Local CI passed%s\n' "$green" "$reset"
