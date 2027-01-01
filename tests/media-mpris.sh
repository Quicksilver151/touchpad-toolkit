#!/usr/bin/env bash
# Private-session-bus mock MPRIS2 test. Never touches the live session bus.
set -euo pipefail
cd "$(dirname "$0")/.."
dbus-run-session -- cargo test --test media_mpris -- --ignored --nocapture --test-threads=1
echo "media-mpris: OK"
