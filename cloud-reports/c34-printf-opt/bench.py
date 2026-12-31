#!/usr/bin/env python3
"""Run from the checkout root. See ../c34-printf-opt.md for the recorded run."""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import random
import statistics
import subprocess
import time

SCRIPT = Path(__file__).with_name("workload.sh").resolve()
SHELLS = {"rubash": Path("target/release/rubash").resolve(), "bash": Path("/usr/bin/bash")}
CASES = {
    "noop": "", "string": "123456", "decimal": "123456", "hex": "1e240",
    "quote": r"a\ b\*\$", "width": "        1234", "stars": "        1234",
    "negative": "-123456", "zero": "0000123456", "negzero": "-000123456",
    "argv": "", "reuse": "".join(f"{i}," for i in range(100000, 100256)),
    "lines": "".join(f"{i}\n" for i in range(100000, 100256)),
    "date": "2023-11-14T22:13:20",
}
DATES = "".join(datetime.datetime.fromtimestamp(i, datetime.timezone.utc)
                .strftime("%Y-%m-%dT%H:%M:%S") for i in range(1700000000, 1700000064))
CASES.update({"dates": DATES, "dates-empty": DATES})
# Only the last assignment, array length and a non-target cell are printed.
BIND = {"scalar": "", "index8": "8 0 ", "index256": "256 0 ", "assoc": "2 keep "}
COUNTS = dict.fromkeys([*CASES, *BIND], 40000)
COUNTS.update({"argv": 2048, "reuse": 2048, "lines": 2048, "dates": 1024, "dates-empty": 1024})


def expected(case, n):
    body = BIND[case] + f"{n - 1}\n" if case in BIND else CASES[case] * n
    return (body + f"#{n}\n").encode()


def environment(case):
    return {"LC_ALL": "C", "TZ": "" if case == "dates-empty" else "UTC",
            "PATH": "/usr/bin:/bin"}


def run(shell, case, n, verify=False):
    command = [SHELLS[shell], SCRIPT, case, str(n)]
    env = environment(case)
    sink = subprocess.PIPE if verify else subprocess.DEVNULL
    start = time.perf_counter_ns()
    proc = subprocess.run(command, env=env, stdin=subprocess.DEVNULL, stdout=sink,
                          stderr=subprocess.PIPE, timeout=60)
    elapsed = time.perf_counter_ns() - start
    if proc.returncode or proc.stderr:
        raise RuntimeError(f"{command}: status {proc.returncode}, stderr {proc.stderr[:200]!r}")
    if verify and proc.stdout != expected(case, n):
        raise RuntimeError(f"{command}: unexpected stdout ({len(proc.stdout)} bytes), "
                           f"starts {proc.stdout[:80]!r}, ends {proc.stdout[-80:]!r}")
    return elapsed


def summarize(report):
    print(report["comparison"])
    print("case         calls   rubash ms    bash ms   ratio    MAD ms (R, B)")
    for case, row in report["cases"].items():
        timings = [row["rubash"], row["bash"]]
        r, b = map(statistics.median, timings)
        dr, db = (statistics.median(abs(x - m) for x in samples)
                  for samples, m in zip(timings, (r, b)))
        print(f"{case:11} {row['n']:6} {r/1e6:11.3f} {b/1e6:10.3f} {r/b:7.2f}x"
              f"   {dr/1e6:7.3f} {db/1e6:7.3f}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--summary", type=Path, help="read an existing timing JSON")
    parser.add_argument("--output", type=Path, default=Path("target/printf-times.json"))
    parser.add_argument("--rounds", type=int, default=9)
    args = parser.parse_args()
    if args.summary:
        summarize(json.loads(args.summary.read_text()))
        return
    if args.rounds < 5:
        parser.error("use at least five rounds")
    versions = {k: subprocess.check_output([path, "--version"], env=environment(""),
                                           text=True).splitlines()
                for k, path in SHELLS.items()}
    # Rubash's first line is a compatibility banner. Record its actual build stamp.
    stamp = next((line for line in versions["rubash"] if line.startswith("build: ")), "")
    if not stamp.endswith("(release)"):
        parser.error("expected a release rubash with build provenance")
    rows = {case: {"n": n, "rubash": [], "bash": []} for case, n in COUNTS.items()}
    report = {
        "comparison": "UNCALIBRATED vs " + versions["bash"][0],
        "rubash": stamp, "affinity": sorted(os.sched_getaffinity(0)),
        "sha256": {k: hashlib.sha256(path.read_bytes()).hexdigest()
                   for k, path in {**SHELLS, "workload": SCRIPT}.items()},
        "units": "wall ns per process, chronological by round", "cases": rows,
    }
    print(report["comparison"], flush=True)
    # Full-size preflight doubles as one warmup per shell and shape.
    for case, n in COUNTS.items():
        for shell in SHELLS:
            run(shell, case, n, verify=True)
    print("Verified all workloads", flush=True)
    rng = random.Random(34)
    for i in range(args.rounds):
        order = list(COUNTS)
        rng.shuffle(order)
        for case in order:
            pair = list(SHELLS)
            if (i + list(COUNTS).index(case)) % 2:
                pair.reverse()
            for shell in pair:
                rows[case][shell].append(run(shell, case, COUNTS[case]))
        print(f"Round {i + 1}/{args.rounds}", flush=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    summarize(report)


if __name__ == "__main__":
    main()
