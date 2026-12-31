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
with (data / "allocations.tsv").open() as f:
    counts = list(csv.DictReader(f, delimiter="\t"))

assert len(counts) == len(CASES) * len(BUILDS) * 3
orders = Counter("".join(p) for p in itertools.permutations("mhc") for _ in range(4))


def summarize_times(path, suffix, scale):
    with path.open() as f:
        timings = list(csv.DictReader(f, delimiter="\t"))
    assert len(timings) == len(CASES) * 24
    print(path.name, suffix, "in milliseconds")
    print("case  main p50/p95    head p50/p95    control p50/p95   change vs main/wins   vs control/wins")
    for case in CASES:
        rows = [r for r in timings if r["case"] == case]
        assert [int(r["block"]) for r in rows] == list(range(1, 25))
        assert Counter(r["order"] for r in rows) == orders
        times = {b: [int(r[b + suffix]) for r in rows] for b in BUILDS}
        print(f"{case:4}", end="")
        for values in times.values():
            p95 = sorted(values)[math.ceil(.95 * len(values)) - 1]
            print(f"  {median(values)/scale:7.3f}/{p95/scale:7.3f}", end="")
        for other in ("main", "control"):
            change = median(times["head"]) / median(times[other]) - 1
            wins = sum(x < y for x, y in zip(times["head"], times[other]))
            print(f"  {change:+7.2%} {wins:2}/24", end="")
        print()


summarize_times(data / "timings.tsv", "_ns", 1e6)
summarize_times(data / "repeat.tsv", "_ns", 1e6)
summarize_times(data / "repeat.tsv", "_cpu_us", 1e3)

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


# Pair within a block. Keep both runs equally represented in each bootstrap draw.
def paired_summary():
    import random

    rng = random.Random(5152)
    runs = []
    for name in ("timings.tsv", "repeat.tsv"):
        with (data / name).open() as f:
            runs.append(list(csv.DictReader(f, delimiter="\t")))
    print("case  paired head/main and head/control medians [bootstrap 95% intervals], wins")
    for case in CASES:
        print(f"{case:4}", end="")
        for other in ("main", "control"):
            a, b = [[int(r["head_ns"]) / int(r[other + "_ns"])
                     for r in run if r["case"] == case] for run in runs]
            samples = sorted(median(rng.choices(a, k=24) + rng.choices(b, k=24))
                             for _ in range(10000))
            lo, hi = samples[249], samples[9749]
            wins = sum(r < 1 for r in a + b)
            print(f"  {median(a+b):.3f} [{lo:.3f}, {hi:.3f}] {wins:2}/48", end="")
        print()


paired_summary()
