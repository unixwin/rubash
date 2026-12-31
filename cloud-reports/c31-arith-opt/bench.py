#!/usr/bin/env python3
"""Run in the checkout, or summarize a saved JSON run with --show."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import random
from statistics import median
import subprocess
import sys
import time


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SHELLS = {"rubash": ROOT / "target/release/rubash", "bash": Path("/usr/bin/bash")}
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": "/nonexistent"}


def expected(n):
    """Compute independent output checks outside all timing intervals."""
    a = [2, 3, 5, 7, 11, 13, 17, 19]
    updates = a.copy()
    fixed = a.copy()
    triangular = n * (n + 1) // 2
    fixed[3] += triangular
    for i in range(n):
        updates[i % 8] += i + 1
    return {
        "counter": [n],
        "counter-expr": [n],
        "scalar": [n, triangular - n],
        "flat": [n, triangular - n],
        "ternary": [n, sum(i + i % 4 for i in range(n))],
        "comma": [n, n, 3 * n, 3 * triangular],
        "let": [n, n, 3 * n, 3 * triangular],
        "decimal": [n, (45 + 175 + 4031) * n],
        "radix": [n, (0b101101 + 0xaf + 62 * 64 + 63) * n],
        "increment": [n, n, n, 4 * triangular - n],
        "fixed": [n, a[3]],
        "subscript": [n, a[((n - 1) * 5 + 3) % 8]],
        "literal-update": [n, *fixed],
        "name-update": [n, *fixed],
        "update": [n, *updates],
        "dot": [n, sum(a[i % 8] * (i % 8 + 1) ** 2 for i in range(n))],
    }


def launch(shell, name, n, check):
    cmd = [SHELLS[shell], HERE / (name + ".sh"), str(n)]
    start = time.perf_counter_ns()
    result = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True,
                            cwd=ROOT, env=ENV, timeout=60)
    elapsed = time.perf_counter_ns() - start
    if result.returncode or result.stderr or result.stdout != check:
        raise RuntimeError(f"{cmd}: {result}, expected {check!r}")
    return elapsed


def measure(n, reps, cpu, index_probe):
    os.sched_setaffinity(0, {cpu})
    cases = expected(n)
    if index_probe:
        cases = {name: cases["subscript"] for name in ("subscript", "wrapped")}
    meta = {}
    for shell, path in SHELLS.items():
        version = subprocess.check_output([path, "--version"], env=ENV, text=True)
        meta[shell] = {"version": version.splitlines()[0],
                       "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}
        if shell == "rubash":
            stamp = next((s for s in version.splitlines() if s.startswith("build:")), "")
            if "(release)" not in stamp:
                raise RuntimeError(f"Missing release build stamp in {version!r}")
            meta[shell]["build"] = stamp
    run = {"comparison": "UNCALIBRATED " + meta["bash"]["version"],
           "utc": datetime.now(timezone.utc).isoformat(), "shells": meta,
           "cpu": cpu, "iterations": n, "repetitions": reps, "cases": {}}
    rng = random.Random(31)
    for name, values in cases.items():
        check = " ".join(map(str, values))
        run["cases"][name] = {"stdout": check, "rubash_ns": [], "bash_ns": []}
        for shell in SHELLS:
            launch(shell, name, n, (check + "\n").encode())
    # Pair the two launches, alternate who goes first, shuffle pairs per round.
    pairs = list(enumerate(cases))
    for r in range(reps):
        rng.shuffle(pairs)
        for idx, name in pairs:
            sample = run["cases"][name]
            order = list(SHELLS)
            if (r + idx) % 2:
                order.reverse()
            for shell in order:
                ns = launch(shell, name, n, (sample["stdout"] + "\n").encode())
                sample[shell + "_ns"].append(ns)
        print(f"Round {r + 1}/{reps} complete", file=sys.stderr, flush=True)
    return run


def summarize(run):
    print(run["comparison"])
    print(f"{run['iterations']} iterations, {run['repetitions']} repetitions per shell")
    print("case            rubash ms   bash ms    ratio    gap ms")
    rows = []
    for name, sample in run["cases"].items():
        r = median(sample["rubash_ns"]) / 1e6
        b = median(sample["bash_ns"]) / 1e6
        rows.append((r / b, name, r, b))
    for ratio, name, r, b in sorted(rows, reverse=True):
        print(f"{name:16} {r:8.3f} {b:9.3f} {ratio:7.3f}x {r-b:9.3f}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iterations", type=int, default=20000)
    parser.add_argument("--reps", type=int, default=7)
    parser.add_argument("--cpu", type=int, default=max(os.sched_getaffinity(0)))
    parser.add_argument("--index-probe", action="store_true",
                        help="only compare bare and explicitly expanded array indices")
    files = parser.add_mutually_exclusive_group()
    files.add_argument("--save", type=Path)
    files.add_argument("--show", type=Path)
    args = parser.parse_args()
    if args.show:
        data = json.loads(args.show.read_text())
    else:
        if args.iterations <= 0 or args.reps <= 0:
            parser.error("iterations and reps must be positive")
        data = measure(args.iterations, args.reps, args.cpu, args.index_probe)
        if args.save:
            args.save.write_text(json.dumps(data, indent=2) + "\n")
    summarize(data)
