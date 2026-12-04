#!/usr/bin/env python3
"""Summarises the request times scripts/measure-request-times.sh recorded.

For each file (a host under one condition), each service (`<entry>/<variant>`) and each kind of request
(action, rule and status), it prints the distribution of:

  wall     from the first byte of the request sent to the last byte of the response read, on the host
  cpu      CPU time the service's processes used meanwhile, in the guest
  off      wall minus cpu: time the service was not on a CPU, waiting or not yet scheduled
  waited   time the service was ready to run but had no CPU (the guest's pressure stall information)
  steal    time the guest's kernel saw stolen by the host, to its 10 ms tick, summed over the group

and, for each effect line with a bound, when it first matched. Then, for each variant whose bug shows only
in time, how far its requests are from the correct service's on the same host and condition: the variant's
95th percentile and its largest, each over the correct service's largest. A test needs only some request
to exceed a bound the correct service never does, so a ratio above 1 means a fixed bound between them would
catch the bug on that host, and the margin above 1 is the room for noise and for slower hosts. Last, how the correct
service's 99th percentile moves between hosts and conditions.

Usage: scripts/summarise-request-times.py target/request-times/*.jsonl
"""

import json
import sys
from collections import defaultdict
from pathlib import Path


def pct(values, p):
    if not values:
        return None
    s = sorted(values)
    k = (len(s) - 1) * p / 100
    lo, hi = int(k), min(int(k) + 1, len(s) - 1)
    return s[lo] + (s[hi] - s[lo]) * (k - lo)


def ms(us):
    return "-" if us is None else f"{us / 1000:.1f}"


def load(path):
    """The requests of one file, by (label, kind), and its header lines."""
    groups = defaultdict(list)
    headers = []
    for line in Path(path).read_text().splitlines():
        if not line.strip():
            continue
        r = json.loads(line)
        if "condition" in r:
            headers.append(r)
            continue
        kind = f"{r['action']}#{r['rule']} {r.get('status') or r['outcome']}"
        if r.get("bound_us"):
            kind += f" ≤{ms(r['bound_us'])}"
        groups[(r["label"], kind)].append(r)
    return groups, headers


def metrics(rs):
    wall = [r["elapsed_us"] for r in rs]
    cpu = [r["cpu_response"]["usage_us"] for r in rs if r.get("cpu_response")]
    off = [
        r["elapsed_us"] - r["cpu_response"]["usage_us"] for r in rs if r.get("cpu_response")
    ]
    waited = [
        r["cpu_response"]["waited_us"]
        for r in rs
        if r.get("cpu_response") and r["cpu_response"].get("waited_us") is not None
    ]
    steal = sum(r["cpu_step"]["machine_steal_us"] for r in rs if r.get("cpu_step"))
    effects = defaultdict(list)
    bounds = {}
    for r in rs:
        for i, e in enumerate(r.get("effects", [])):
            if e.get("bound_us") is None:
                continue
            bounds[i] = e["bound_us"]
            effects[i].append(e.get("matched_us"))
    return {"wall": wall, "cpu": cpu, "off": off, "waited": waited, "steal": steal,
            "effects": effects, "bounds": bounds}


def dist(values):
    return f"{ms(pct(values, 50)):>7} {ms(pct(values, 95)):>7} {ms(pct(values, 99)):>7} {ms(max(values) if values else None):>7}"


def main(paths):
    files = {}
    for path in paths:
        groups, headers = load(path)
        files[Path(path).stem] = (groups, headers)

    for name, (groups, headers) in files.items():
        print(f"\n### {name}")
        for h in headers:
            print(f"  run started {h['started']} on {h['cpus']} CPUs, load {h['load']}")
        print(f"  {'service':<30} {'request':<34} {'n':>4}   {'wall p50  p95  p99  max':>31}   "
              f"{'cpu p50  p95  p99  max':>31}   {'off p50  p95  p99  max':>31}  {'waited p99':>10} {'steal':>7}")
        for (label, kind), rs in sorted(groups.items()):
            m = metrics(rs)
            print(f"  {label:<30} {kind:<34} {len(rs):>4}   {dist(m['wall'])}   {dist(m['cpu'])}   "
                  f"{dist(m['off'])}  {ms(pct(m['waited'], 99)):>10} {ms(m['steal']):>7}")
            for i, matched in sorted(m["effects"].items()):
                seen = [t for t in matched if t is not None]
                print(f"  {'':<30} {'  effect ' + str(i) + ' ≤' + ms(m['bounds'][i]):<34} {len(seen):>4}   "
                      f"{dist(seen)}   {len(matched) - len(seen)} never")

    print("\n### Separation: a variant's p95 and max over the correct service's max, same host and condition")
    print("  (rows where the variant's p95 is at least twice the correct service's, and 5 ms more than its max)")
    print(f"  {'file':<28} {'variant':<30} {'request':<34} {'wall p95 max':>13} {'cpu p95 max':>13} {'off p95 max':>13}")
    for name, (groups, _) in files.items():
        by_entry = defaultdict(dict)
        for (label, kind), rs in groups.items():
            entry, variant = label.split("/", 1)
            by_entry[(entry, kind)][variant] = metrics(rs)
        for (entry, kind), variants in sorted(by_entry.items()):
            correct = variants.get("correct")
            if not correct:
                continue
            for variant, m in sorted(variants.items()):
                if variant == "correct":
                    continue
                def ratios(bug, base):
                    if not bug or not base or not max(base):
                        return None, False
                    top = max(base)
                    return f"{pct(bug, 95) / top:>6.2f} {max(bug) / top:>6.2f}", \
                        pct(bug, 95) >= 2 * pct(base, 95) and pct(bug, 95) - top >= 5000

                cells, affected = {}, False
                for metric in ("wall", "cpu", "off"):
                    cells[metric], hit = ratios(m[metric], correct[metric])
                    affected |= hit
                for i, matched in m["effects"].items():
                    seen = [t for t in matched if t is not None]
                    base = [t for t in correct["effects"].get(i, []) if t is not None]
                    cell, hit = ratios(seen, base)
                    if hit:
                        print(f"  {name:<28} {entry + '/' + variant:<30} {kind + ' effect ' + str(i):<34} "
                              f"{cell:>13}")
                if affected:
                    print(f"  {name:<28} {entry + '/' + variant:<30} {kind:<34} "
                          + " ".join(f"{cells[x] or '-':>13}" for x in ("wall", "cpu", "off")))

    print("\n### The correct services' 99th percentile, across hosts and conditions (wall / cpu / off)")
    kinds = sorted({(label, kind) for groups, _ in files.values() for (label, kind) in groups
                    if label.endswith("/correct")})
    names = list(files)
    print(f"  {'service request':<64} " + " ".join(f"{n:>24}" for n in names))
    for label, kind in kinds:
        cells = []
        for n in names:
            rs = files[n][0].get((label, kind))
            if not rs:
                cells.append(f"{'':>24}")
                continue
            m = metrics(rs)
            cells.append(f"{ms(pct(m['wall'], 99)) + ' / ' + ms(pct(m['cpu'], 99)) + ' / ' + ms(pct(m['off'], 99)):>24}")
        print(f"  {label.split('/')[0] + ' ' + kind:<64} " + " ".join(cells))


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    main(sys.argv[1:])
