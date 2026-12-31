#!/usr/bin/env python3
"""Run the same shell files on one build or interleave main, head and merge base."""
import argparse
import csv
import itertools
import random
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

# Only the loop body varies for 2k workloads. A brace expansion avoids an
# arithmetic expression in the interpreter on every trip around the loop.
CASES = {
    "bare": (2000, "jobs"),
    "lr": (2000, "jobs -lr"),
    "p": (2000, "jobs -p"),
    "l": (2000, "jobs -l"),
    "r": (2000, "jobs -r"),
    "s": (2000, "jobs -s"),
    "n": (2000, "jobs -n"),
    "split": (2000, "jobs -ln -pr -s"),
    "devnull": (2000, "jobs >/dev/null"),
    "comsub": (500, "x=$(jobs)"),
    "live": (200, "jobs -rp"),
    "endopts": (2000, "jobs --"),
    "noop": (2000, ":"),
}


def shell_file(name):
    count, body = CASES[name]
    loop = f'for i in {{1..{count}}}; do {body}; done\nrc=$?\n'
    if name == "live":
        # Report the expected PID, then require every listing to reproduce it.
        loop = ('sleep 10 </dev/null >/dev/null 2>&1 & p=$!\n'
                'printf "%s\\n" "$p"\n' + loop +
                'kill "$p" && wait "$p" 2>/dev/null\n')
    if name == "comsub":
        loop += '[[ -z $x ]] || exit 91\n'
    return loop + f'[[ $i == {count} ]] || exit 92\nexit "$rc"\n'


def measure(binary, name, directory):
    env = {"HOME": directory, "PATH": "/usr/bin:/bin", "LC_ALL": "C"}
    start = time.perf_counter_ns()
    p = subprocess.run([binary, name + ".sh"], cwd=directory, env=env,
                       stdin=subprocess.DEVNULL, capture_output=True, timeout=15)
    elapsed = time.perf_counter_ns() - start
    expected = b""
    if name == "live":
        pid = p.stdout.partition(b"\n")[0]
        if not pid.isdigit() or int(pid) <= 0:
            raise ValueError((name, p))
        expected = (pid + b"\n") * (1 + CASES[name][0])
    if p.returncode or p.stderr or p.stdout != expected:
        raise ValueError((name, p))
    return elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("main", type=Path)
    parser.add_argument("--head", type=Path)
    parser.add_argument("--base", type=Path)
    parser.add_argument("--rounds", type=int, default=24)
    args = parser.parse_args()
    builds = {k: v.resolve(strict=True) for k, v in vars(args).items()
              if isinstance(v, Path)}
    orders = list(itertools.permutations(builds))
    if args.rounds < 5 or args.rounds % len(orders):
        parser.error("use at least 5 rounds, in complete cycles of build orders")
    samples = {(k, b): [] for k in CASES for b in builds}
    rng = random.Random(5538)
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(["case", "round", "position", "revision", "elapsed_ns"])
    with tempfile.TemporaryDirectory() as directory:
        for name in CASES:
            (Path(directory) / (name + ".sh")).write_text(shell_file(name))
            for binary in builds.values():
                for _ in range(2):
                    measure(binary, name, directory)
        for i in range(args.rounds):
            names = list(CASES)
            rng.shuffle(names)
            for name in names:
                order = orders[(i + list(CASES).index(name)) % len(orders)]
                for slot, rev in enumerate(order, 1):
                    ns = measure(builds[rev], name, directory)
                    writer.writerow([name, i + 1, slot, rev, ns])
                    samples[name, rev].append(ns)
            sys.stdout.flush()
    for name in CASES:
        ms = {b: round(statistics.median(samples[name, b]) / 1e6, 4) for b in builds}
        print(name, ms, file=sys.stderr)


if __name__ == "__main__":
    main()
