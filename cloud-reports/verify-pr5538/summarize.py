#!/usr/bin/env python3
"""Check the balanced build orders and regenerate the Markdown timing tables."""
import csv
import sys
from collections import Counter, defaultdict
from itertools import permutations
from statistics import median

from benchmark import CASES

cases = defaultdict(dict)
reader = csv.DictReader(sys.stdin)
extended = "cpu_ns" in (reader.fieldnames or [])
for row in reader:
    case = cases[row["case"]]
    key = int(row["round"]), row["revision"]
    times = [int(row["elapsed_ns"])]
    if extended:
        times.append(int(row["cpu_ns"]))
    if key in case or min(times) <= 0:
        raise ValueError(row)
    case[key] = (int(row["position"]), *times)

labels = ("main", "head", "base")
if set(cases) != set(CASES):
    raise ValueError("Unexpected set of cases")
if extended:
    print("| Loop body | Trips | Main wall | Head wall | Base wall | Main CPU | Head CPU | Base CPU | CPU wins vs main | CPU wins vs base |")
    print("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
else:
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
    if extended:
        count *= 10
        extra = " | ".join(f"{median(rows[r, rev][2] for r in rounds) / 1e6:.3f}"
                           for rev in labels)
    else:
        extra = f"{main/head:.3f}× | {base/head:.3f}×"
    wins = [sum(rows[r, "head"][-1] < rows[r, rev][-1] for r in rounds)
            for rev in ("main", "base")]
    print(f"| `{body}` | {count} | {main:.3f} | {head:.3f} | {base:.3f} | {extra} | "
          f"{wins[0]}/{len(rounds)} | {wins[1]}/{len(rounds)} |")
