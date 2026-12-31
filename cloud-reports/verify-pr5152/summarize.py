#!/usr/bin/env python3
"""Check the recorded blocks, then calculate times (ms) and allocation counts."""

import csv
import itertools
import math
import sys
from collections import Counter
from pathlib import Path
from statistics import median

from bench import BUILDS, CASES

data = Path(sys.argv[1])
with (data / "timings.tsv").open() as f:
    timings = list(csv.DictReader(f, delimiter="\t"))
with (data / "allocations.tsv").open() as f:
    counts = list(csv.DictReader(f, delimiter="\t"))

assert len(timings) == len(CASES) * 24
assert len(counts) == len(CASES) * len(BUILDS) * 3
orders = Counter("".join(p) for p in itertools.permutations("mhc") for _ in range(4))
print("case  main p50/p95    head p50/p95    control p50/p95   change vs main/wins   vs control/wins")
for case in CASES:
    rows = [r for r in timings if r["case"] == case]
    assert [int(r["block"]) for r in rows] == list(range(1, 25))
    assert Counter(r["order"] for r in rows) == orders
    times = {b: [int(r[b + "_ns"]) for r in rows] for b in BUILDS}
    print(f"{case:4}", end="")
    for values in times.values():
        p95 = sorted(values)[math.ceil(.95 * len(values)) - 1]
        print(f"  {median(values)/1e6:7.3f}/{p95/1e6:7.3f}", end="")
    for other in ("main", "control"):
        change = median(times["head"]) / median(times[other]) - 1
        wins = sum(x < y for x, y in zip(times["head"], times[other]))
        print(f"  {change:+7.2%} {wins:2}/24", end="")
    print()

print("case  median malloc+calloc / realloc (main, head, control)   (control-head)/iteration")
for case, (n, _, _) in CASES.items():
    print(f"{case:4}", end="")
    totals = {}
    for b in BUILDS:
        rows = [r for r in counts if r["case"] == case and r["build"] == b]
        assert [int(r["rep"]) for r in rows] == [1, 2, 3]
        allocations = [int(r["malloc"]) + int(r["calloc"]) for r in rows]
        reallocs = [int(r["realloc"]) for r in rows]
        totals[b] = median(allocations)
        print(f"  {totals[b]:7}/{median(reallocs):5}", end="")
    print(f"  {(totals['control'] - totals['head']) / n:.3f}")
