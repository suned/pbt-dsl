#!/usr/bin/env bash
# Checks one corpus entry: `test-entry <entry>` with plain processes (its Node or Go dependencies, its
# acceptance test, and its own variant tests); `test-entry <entry> vm` with every test case in a microVM,
# one test at a time, which needs the guest (`devbox run build-guest`). CI runs both for every entry.
# PBT_TESTS, if set, names the tests of the entry's microVM test binary to run (a cargo test filter).
set -euo pipefail

entry="${1:?usage: test-entry <corpus entry> [vm]}"
mode="${2:-process}"
dir="corpus/$entry"
test="${entry//-/_}"
[ -d "$dir" ] || { echo "no corpus entry $entry" >&2; exit 1; }

if [ -f "$dir/package.json" ]; then npm ci --prefix "$dir" --no-audit --no-fund; fi

case "$mode" in
  process)
    if [ -f "$dir/go.mod" ]; then go -C "$dir" build -o bin/ ./...; fi
    if [ -f "crates/pbt-corpus/tests/$test.rs" ]; then cargo test -p pbt-corpus --test "$test"; fi
    shopt -s nullglob
    for t in "$dir"/test_*.py; do python3 "$t"; done
    for t in "$dir"/test_*.js; do node "$t"; done
    ;;
  vm)
    scripts/build-vmm.sh
    # shellcheck disable=SC2086 # PBT_TESTS is a list of test names
    cargo test -p pbt-corpus --test "${test}_vm" -- --ignored --nocapture --test-threads=1 ${PBT_TESTS:-}
    ;;
  *)
    echo "unknown mode $mode: expected vm or nothing" >&2
    exit 1
    ;;
esac
