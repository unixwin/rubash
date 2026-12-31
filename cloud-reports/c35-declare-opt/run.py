#!/usr/bin/env python3
"""Run from any directory. Write raw JSON to stdout, progress and medians to stderr."""
import argparse
import collections
import hashlib
import json
import os
import platform
import statistics
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SHELLS = {"rubash": ROOT / "target/release/rubash", "bash": Path("/usr/bin/bash")}
CASES = sorted(p.stem for p in HERE.glob("*.sh"))
BASE = {"HOME": "/nonexistent", "LC_ALL": "C", "PATH": "/usr/bin:/bin"}
SEED = {f"C35_{i:04d}": f"value_{i:04d}" for i in range(2048)}


def environment(case):
    return BASE | SEED if case == "dump" else BASE.copy()


def fingerprint(path):
    version = subprocess.check_output([path, "--version"], env=BASE, timeout=10)
    lines = version.decode().splitlines()
    return {"path": str(path), "version": lines[0],
            "build": next((line for line in lines if line.startswith("build:")), None),
            "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}


def run(shell, case, preflight=False):
    cmd = [SHELLS[shell], HERE / f"{case}.sh"]
    env = environment(case)
    sink = subprocess.DEVNULL if case == "dump" and not preflight else subprocess.PIPE
    start = time.perf_counter_ns()
    child = subprocess.run(cmd, cwd=ROOT, env=env, stdin=subprocess.DEVNULL,
                           stdout=sink, stderr=subprocess.PIPE, timeout=60)
    elapsed = time.perf_counter_ns() - start
    if child.returncode or child.stderr:
        raise RuntimeError(f"{cmd}: exit {child.returncode}, stderr={child.stderr[:300]!r}")
    if case == "dump":
        if preflight:
            # Shells also have different built-in and dynamic variables.
            actual = collections.Counter(line for line in child.stdout.splitlines()
                                         if b" C35_" in line)
            expected = {f'declare -x {k}="{v}"'.encode(): 32 for k, v in SEED.items()}
            if actual != expected:
                raise RuntimeError(f"{shell}: incomplete dump of seeded variables")
    else:
        expected = b'declare -- item="constant"\n' if case == "export" else b""
        if child.stdout != expected:
            raise RuntimeError(f"{cmd}: unexpected stdout {child.stdout[:160]!r}")
    return elapsed


def stats(ns):
    median = statistics.median(ns)
    mad = statistics.median(abs(t - median) for t in ns)
    return median / 1e6, mad / 1e6


def report(data):
    print("UNCALIBRATED", data["binaries"]["bash"]["version"], file=sys.stderr)
    print("case             rubash ms   bash ms    R/B     MAD R,B (ms)    R>B", file=sys.stderr)
    rows = []
    for case, ns in data["samples_ns"].items():
        (r, dr), (b, db) = stats(ns["rubash"]), stats(ns["bash"])
        slower = sum(x > y for x, y in zip(ns["rubash"], ns["bash"]))
        rows.append((r / b, case, r, b, dr, db, slower))
    for ratio, case, r, b, dr, db, slower in sorted(rows, reverse=True):
        print(f"{case:16} {r:9.3f} {b:9.3f} {ratio:6.2f}  {dr:7.3f} {db:7.3f} {slower:5}",
              file=sys.stderr)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    ap.add_argument("--runs", type=int, default=9)
    ap.add_argument("--resume", type=Path, help="include prior rounds towards --runs")
    ap.add_argument("--summary", type=Path, help="read existing JSON instead of measuring")
    args = ap.parse_args()
    if args.summary:
        report(json.loads(args.summary.read_text()))
        return
    if args.runs < 5:
        ap.error("at least five timed repetitions per shell required")
    os.sched_setaffinity(0, {args.cpu})
    samples = {case: {s: [] for s in SHELLS} for case in CASES}
    data = {"comparison": "UNCALIBRATED", "binaries": {s: fingerprint(p) for s, p in SHELLS.items()},
            "cpu": args.cpu, "python": platform.python_version(), "kernel": platform.release(),
            "samples_ns": samples}
    start = 0
    batches = []
    if args.resume:
        earlier = json.loads(args.resume.read_text())
        for key in ("cpu", "kernel", "python", "binaries"):
            if earlier[key] != data[key]:
                ap.error(f"changed {key} since prior batch")
        start = len(earlier["samples_ns"][CASES[0]]["rubash"])
        batches = earlier.get("batches", [start])
        for case in CASES:
            for shell in SHELLS:
                times = earlier["samples_ns"][case][shell]
                if len(times) != start:
                    ap.error("incomplete prior batch")
                samples[case][shell].extend(times)
        if start >= args.runs:
            ap.error("increase --runs to add rounds")
    data["batches"] = batches + [args.runs - start]
    for case in CASES:
        for shell in SHELLS:
            run(shell, case, preflight=True)
        print(f"checked {case}", file=sys.stderr)
    # Rotate the first case and reverse the order within each pair on each pass.
    for i in range(start, args.runs):
        k = i % len(CASES)
        for case in CASES[k:] + CASES[:k]:
            for shell in (list(SHELLS)[::-1] if i % 2 else SHELLS):
                samples[case][shell].append(run(shell, case))
        print(f"round {i+1}/{args.runs}", file=sys.stderr)
    json.dump(data, sys.stdout, indent=2)
    print()
    report(data)


if __name__ == "__main__":
    main()
