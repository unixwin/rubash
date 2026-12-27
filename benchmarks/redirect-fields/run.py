#!/usr/bin/env python3
"""Measure a scalar IFS/read here-string workload on one Linux host.

Example: taskset -c 2 python3 benchmarks/redirect-fields/run.py \
    --gnu third_party/bash/bash --baseline target/release/rubash

Cold measures a fresh process through exit, with no OS cache flush. Warm
measures the second identical batch inside a new process via EPOCHREALTIME.
Every output byte in both warm passes is checked. The measured work includes
field projection via printf. These times do not isolate the redirect alone.
"""

import argparse
import hashlib
import itertools
import json
import math
import os
import statistics
import subprocess
import tempfile
import time
from decimal import Decimal
from pathlib import Path

SCRIPT = Path(__file__).resolve().with_name("workload.sh")
EXPECTED = b"core\t1.2.3\ntools\trelease build\nextras\t\ndocs\tpart:one\\two\n" * 256
MODES = ("cold", "warm")


def sample(binary, mode):
    with tempfile.TemporaryDirectory() as directory:
        clocks = Path(directory, "clocks")
        args = [binary, SCRIPT, mode, clocks]
        env = {"PATH": os.defpath, "LC_ALL": "C", "HOME": directory}
        start = time.perf_counter_ns()
        result = subprocess.run(args, env=env, cwd=directory, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=10)
        elapsed = (time.perf_counter_ns() - start) / 1_000_000
        expected = EXPECTED * (2 if mode == "warm" else 1)
        if (result.returncode, result.stdout, result.stderr) != (0, expected, b""):
            raise RuntimeError(
                f"{binary} {mode}: rc={result.returncode}, stdout={len(result.stdout)} B "
                f"sha256={hashlib.sha256(result.stdout).hexdigest()}, stderr={result.stderr!r}"
            )
        if mode == "warm":
            begin, end = map(Decimal, clocks.read_text(encoding="ascii").splitlines())
            elapsed = float((end - begin) * 1000)
            if not 0 < elapsed <= 10000:
                raise RuntimeError(f"invalid timestamps: {begin}, {end}")
        return elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gnu", type=Path, required=True)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--candidate", type=Path)
    args = parser.parse_args()
    arms = {k: p.resolve(strict=True) for k, p in vars(args).items() if p}
    version = subprocess.check_output([arms["gnu"], "--version"], timeout=5,
                                      env={"LC_ALL": "C", "PATH": os.defpath})
    if not version.startswith(b"GNU bash, version 5.3.20("):
        parser.error("expected GNU Bash 5.3.20")
    report = {
        "gnu": version.splitlines()[0].decode(),
        "sha256": {k: hashlib.sha256(p.read_bytes()).hexdigest()
                   for k, p in dict(arms, script=SCRIPT).items()},
        "batch_stdout_sha256": hashlib.sha256(EXPECTED).hexdigest(),
    }
    # Rotate all arm permutations equally. The first two blocks validate
    # both modes without contributing samples. Retain every subsequent run.
    orders = list(itertools.permutations(arms))
    for mode in MODES:
        times = {name: [] for name in arms}
        for block in range(-2, 24):
            for name in orders[block % len(orders)]:
                ms = sample(arms[name], mode)
                if block >= 0:
                    times[name].append(ms)
        report[mode] = {
            name: {
                "p50_ms": statistics.median(values),
                "p95_ms": sorted(values)[math.ceil(0.95 * len(values)) - 1],
                "samples_ms": values,
            } for name, values in times.items()
        }
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
