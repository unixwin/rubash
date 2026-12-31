#!/usr/bin/env python3
"""Recompute the report table from the interleaved timing CSV on stdin."""
import csv
import sys
from collections import Counter, defaultdict
from itertools import permutations
from statistics import median

from benchmark import CASES

cases = defaultdict(dict)
for row in csv.DictReader(sys.stdin):
    case = cases[row["case"]]
    key = int(row["round"]), row["revision"]
    if key in case or int(row["elapsed_ns"]) <= 0:
        raise ValueError(row)
    case[key] = int(row["position"]), int(row["elapsed_ns"])

labels = ("main", "head", "base")
if set(cases) != set(CASES):
    raise ValueError("Unexpected set of cases")
print("| Loop body | Trips | Main ms | Head ms | Base ms | Main / head | Base / head | Wins vs main | Wins vs base |")
print("|---|---:|---:|---:|---:|---:|---:|---:|---:|")
for name, (count, body) in CASES.items():
    rows = cases[name]
    rounds = range(1, max(r for r, rev in rows) + 1)
    positions = Counter(tuple(rows[r, rev][0] for rev in labels) for r in rounds)
    if (len(rounds) < 6 or len(rows) != 3 * len(rounds)
            or set(positions) != set(permutations([1, 2, 3]))
            or len(set(positions.values())) != 1):
        raise ValueError(f"Unbalanced build orders for {name}")
    main, head, base = (median(rows[r, rev][1] for r in rounds) / 1e6 for rev in labels)
    wins = [sum(rows[r, "head"][1] < rows[r, rev][1] for r in rounds)
            for rev in ("main", "base")]
    print(f"| `{body}` | {count} | {main:.3f} | {head:.3f} | {base:.3f} | {main/head:.3f}× | "
          f"{base/head:.3f}× | {wins[0]}/{len(rounds)} | {wins[1]}/{len(rounds)} |")
