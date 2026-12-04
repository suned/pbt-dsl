#!/usr/bin/env bash
# Records how long the requests and effects of the corpus entries with time bounds take in microVMs, with
# the CPU time the service used for each, under one or more conditions of the host (open question "How fast
# the host is"). Each condition appends to target/request-times/<host>-<condition>.jsonl; summarise them
# with scripts/summarise-request-times.py. Needs the guest (`devbox run build-guest`).
#
# Conditions:
#   alone   each test case's VMs restored when it starts (PBT_RESTORE_AHEAD=0)
#   ahead   the next test cases' VMs restored while one runs, as by default (ADR 0076)
#   busy    as ahead, with every CPU of the host kept busy by another process
#
# Usage: scripts/measure-request-times.sh [--host <name>] [condition...]   (default: alone ahead busy)
# PBT_SEEDS and PBT_CASES change the budgets; PBT_REQUEST_TIMES_SLACK how many times its bound a step waits
# for an effect (default 10).
set -euo pipefail

host="$(uname -s)-$(uname -m)"
if [ "${1:-}" = --host ]; then
  host="${2:?--host needs a name}"
  shift 2
fi
conditions=("$@")
[ ${#conditions[@]} -gt 0 ] || conditions=(alone ahead busy)

npm ci --prefix corpus/rooms --no-audit --no-fund
scripts/build-vmm.sh
cargo test -p pbt-corpus --test request_times_vm --no-run
out="$PWD/target/request-times"
mkdir -p "$out"

cpus="$(getconf _NPROCESSORS_ONLN)"
hogs=()
stop_hogs() {
  if [ ${#hogs[@]} -gt 0 ]; then kill "${hogs[@]}" 2>/dev/null || true; fi
  hogs=()
}
trap stop_hogs EXIT

for condition in "${conditions[@]}"; do
  file="$out/$host-$condition.jsonl"
  case "$condition" in
    alone) ahead=0 ;;
    ahead) ahead="" ;;
    busy)
      ahead=""
      for _ in $(seq "$cpus"); do
        yes >/dev/null &
        hogs+=($!)
      done
      ;;
    *)
      echo "unknown condition $condition: expected alone, ahead or busy" >&2
      exit 1
      ;;
  esac
  echo "== $condition: recording to $file"
  {
    echo "{\"condition\": \"$condition\", \"host\": \"$host\", \"cpus\": $cpus, \"started\": \"$(date -u +%FT%TZ)\", \"load\": \"$(uptime | sed 's/.*load average[s]*: //')\"}"
  } >>"$file"
  PBT_REQUEST_TIMES="$file" PBT_RESTORE_AHEAD="$ahead" scripts/awake.sh \
    cargo test -p pbt-corpus --test request_times_vm -- --ignored --nocapture --test-threads=1
  stop_hogs
done
