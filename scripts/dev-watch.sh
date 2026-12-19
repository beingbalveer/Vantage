#!/usr/bin/env bash
# Rebuild and relaunch Vantage whenever sources change.
#
# Rust has no hot reload, so this loop watches crates/ and, after every
# change, rebuilds the debug binary and restarts the app. A failed build
# leaves the last working app running.
#
#   scripts/dev-watch.sh
#
# Quit with Ctrl-C. Note that it stops any running Vantage window before
# relaunching the new build.
set -u

cd "$(dirname "$0")/.."

marker="$(mktemp -t vantage-dev)"
trap 'rm -f "$marker"; exit 0' INT TERM
touch "$marker"

restart() {
    pkill -x vantage 2>/dev/null || true
    sleep 0.3
    ./target/debug/vantage &
}

echo "watching crates/ for changes (Ctrl-C to stop)…"
if ! pgrep -x vantage >/dev/null; then
    restart
fi

while true; do
    sleep 1
    changed="$(find crates -newer "$marker" \
        \( -name '*.rs' -o -name '*.toml' -o -name '*.svg' -o -name '*.ttf' -o -name '*.png' \) \
        -print -quit 2>/dev/null)"
    [ -z "$changed" ] && continue

    # Mark before building so edits made during the build trigger another round.
    touch "$marker"
    echo "change: $changed → rebuilding"
    if cargo build -p vantage; then
        restart
    else
        echo "build failed; keeping the previous app running"
    fi
done
