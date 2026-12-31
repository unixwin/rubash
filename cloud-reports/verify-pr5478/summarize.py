#!/usr/bin/env python3
"""Validate a bench.py three-revision CSV and print medians in milliseconds."""
import csv
from itertools import permutations
from statistics import median
import sys


def main():
    samples = {}
    sizes = set()
    revisions = ("main", "base", "head")
    for row in csv.DictReader(sys.stdin):
        sizes.add(int(row["n"]))
        case = samples.setdefault(row["case"], {})
        block = case.setdefault(int(row["round"]), {})
        rev = row["rev"]
        if rev in block:
            raise ValueError(f"duplicate: {row}")
        block[rev] = (int(row["cpu_us"]) / 1000, int(row["wall_ns"]) / 1e6,
                      int(row["position"]))
    if len(sizes) != 1 or min(sizes) < 1:
        raise ValueError("expected a uniform positive read count")
    rounds = len(next(iter(samples.values())))
    print(f"{rounds} rounds of {sizes.pop()} reads per case and revision")
    for metric, title in enumerate(["Child CPU", "Elapsed"]):
        print(f"\n{title} (ms)\n")
        print("| Case | Main | Base | Head | vs main | vs base | Head faster than main |")
        print("| --- | ---: | ---: | ---: | ---: | ---: | ---: |")
        for name, case in sorted(samples.items()):
            if set(case) != set(range(1, rounds + 1)):
                raise ValueError(f"missing rounds in {name}")
            for block in case.values():
                if set(block) != set(revisions):
                    raise ValueError(f"missing or unknown revision in {name}")
            orders = [tuple(block[r][2] for r in revisions) for block in case.values()]
            if sorted(orders) != sorted(list(permutations((1, 2, 3))) * (rounds // 6)):
                raise ValueError(f"unbalanced positions in {name}")
            m, b, h = (median(block[r][metric] for block in case.values()) for r in revisions)
            wins = sum(block["head"][metric] < block["main"][metric] for block in case.values())
            print(f"| {name} | {m:.3f} | {b:.3f} | {h:.3f} | "
                  f"{h/m-1:+.1%} | {h/b-1:+.1%} | {wins}/{rounds} |")


if __name__ == "__main__":
    main()
