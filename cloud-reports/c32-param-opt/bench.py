#!/usr/bin/env python3
"""Run the C32 script files or regenerate the median table from a saved run."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import random
from statistics import median
import subprocess
import sys
from time import perf_counter_ns

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
ENV = {"LC_ALL": "C", "PATH": "/usr/bin:/bin"}
SHELLS = {"rubash": ROOT / "target/release/rubash", "bash": Path("/usr/bin/bash")}
CASES = sorted((HERE / "cases").glob("*.sh"))
SEED = 32


def info(shell):
    banner = subprocess.check_output([shell, "--version"], env=ENV, timeout=10)
    with shell.open("rb") as binary:
        digest = hashlib.file_digest(binary, "sha256").hexdigest()
    return {"path": str(shell), "version": banner.decode().strip(), "sha256": digest}


def execute(shell, script, n):
    command = [SHELLS[shell], script, str(n)]
    start = perf_counter_ns()
    result = subprocess.run(command, env=ENV, capture_output=True, timeout=60, check=True)
    elapsed = perf_counter_ns() - start
    count, sep, value = result.stdout.partition(b"\n")
    if result.stderr or count != str(n).encode() or not sep or not value.endswith(b"\n"):
        raise RuntimeError(f"{command}: {result.stderr!r}, {result.stdout!r}")
    return elapsed, value[:-1].decode("ascii")


def collect(cases, n, reps):
    binaries = {key: info(path) for key, path in SHELLS.items()}
    label = "UNCALIBRATED " + binaries["bash"]["version"].splitlines()[0]
    print(label, file=sys.stderr)
    rows = {}
    for case in cases:
        _, expected = execute("bash", case, 1)
        _, actual = execute("rubash", case, 1)
        if not expected or actual != expected:
            raise RuntimeError(f"{label} {case}: rubash {actual!r}, bash {expected!r}")
        expr = case.read_text().split('out="')[1].split('"')[0]
        rows[case.stem] = {"expr": expr, "value": expected, "rubash": [], "bash": []}

    # Each pair is back-to-back. Change which shell goes first for each
    # workload each round, and shuffle the pair order between rounds.
    rng = random.Random(SEED)
    pairs = list(enumerate(cases))
    for r in range(reps + 1):
        rng.shuffle(pairs)
        for index, case in pairs:
            row = rows[case.stem]
            order = ("rubash", "bash") if (index + r) % 2 else ("bash", "rubash")
            for shell in order:
                elapsed, value = execute(shell, case, n)
                if value != row["value"]:
                    raise RuntimeError(f"{label} {case} {shell}: {value!r} != {row['value']!r}")
                if r:  # Round zero is a full-size warm-up, excluded for both shells.
                    row[shell].append(elapsed)
        print(f"completed round {r}/{reps}", file=sys.stderr)
    return {"comparison": label, "binaries": binaries, "environment": ENV,
            "cpus": sorted(os.sched_getaffinity(0)), "iterations": n, "repetitions": reps,
            "seed": SEED, "unit": "ns", "cases": rows}


def table(data):
    print(f"**{data['comparison']}**\n")
    print("| Script | Expansion | rubash ms | Bash ms | rubash / Bash |")
    print("|---|---|---:|---:|---:|")
    results = []
    for name, case in data["cases"].items():
        rubash, bash = (median(case[k]) / 1e6 for k in SHELLS)
        results.append((rubash / bash, name, case["expr"], rubash, bash))
    for ratio, name, expr, rubash, bash in sorted(results, reverse=True):
        print(f"| `{name}` | `{expr}` | {rubash:.2f} | {bash:.2f} | {ratio:.2f}× |")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--iterations", type=int, default=20000)
    parser.add_argument("--reps", type=int, default=9)
    parser.add_argument("--controls", action="store_true",
                        help="run matched-output @P, @E and substring controls")
    files = parser.add_mutually_exclusive_group(required=True)
    files.add_argument("--save", type=Path, help="run both shells and save raw nanoseconds")
    files.add_argument("--read", type=Path, help="render a previous run without timing")
    args = parser.parse_args()
    if args.read:
        data = json.loads(args.read.read_text())
    else:
        if args.iterations < 1 or args.reps < 5 or not CASES:
            parser.error("need positive iterations, at least five repetitions and case files")
        cases = CASES
        if args.controls:
            cases = [HERE / "cases" / f"{name}.sh" for name in ("prompt", "escapes", "slice", "negative")]
            cases += sorted((HERE / "controls").glob("*.sh"))
        data = collect(cases, args.iterations, args.reps)
        if args.controls:
            for group in (("prompt", "prompt-literal"), ("escapes", "escapes-literal"),
                          ("negative", "slice", "padded")):
                if len({data["cases"][name]["value"] for name in group}) != 1:
                    raise RuntimeError(f"{group}: control and active outputs differ")
        args.save.write_text(json.dumps(data, indent=2) + "\n")
    table(data)


if __name__ == "__main__":
    main()
