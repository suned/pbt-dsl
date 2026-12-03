#!/usr/bin/env bash
# Runs a command, keeping a Mac awake and its screen unlocked while it runs: macOS refuses to restore VMs
# while the screen is locked, and slows the VM tests while the display sleeps (see docs/open-questions.md,
# "How noisy time is in a VM"). Elsewhere it runs the command as it is.
# Usage: scripts/awake.sh <command> [args...]
set -euo pipefail

if command -v caffeinate >/dev/null 2>&1; then
  exec caffeinate -dims "$@"
fi
exec "$@"
