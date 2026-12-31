#!/usr/bin/env python3
"""Measure three release builds in balanced blocks or count allocations separately."""

import argparse
import csv
import itertools
import os
import random
import resource
import subprocess
import sys
import tempfile
import time
from pathlib import Path

# First three bodies and the lines:50 fixture follow unixwin/shellbench 38cf094a.
# Each tuple specifies the loop count, loop body and stdout per iteration.
CASES = {
    "B1": (2048, "echo x 3>/dev/null; exec 3>&- 2>/dev/null", b"x\n"),
    "B2": (2048, "exec 3>/dev/null; exec 3>&-", b""),
    "B3": (2000, "exec 9<small.txt; read -u 9 -r x; exec 9<&-", b""),
    "B4": (2000, "exec 9<small.txt; exec 9<&-", b""),
    "B5": (2048, "exec 3>&-", b""),
    "B6": (2048, ": 2>>log", b""),
    "B7": (2048, "printf x 7>sink", b"x"),
    "B8": (2048, ": 6<small.txt 7>>log 8>&-", b""),
    "B9": (2048, "exec 4>sink 4>>log; exec 4>&-", b""),
    "B10": (2048, ": 2>log", b""),
    "C1": (2048, ": 3>&1", b""),
    "C2": (2048, ":", b""),
    "C3": (2048, ': 6>"$path"', b""),
}
BUILDS = ("main", "head", "control")
DATA = "".join(f"line {i} lorem ipsum dolor sit amet {i * 7 % 997}\n"
               for i in range(50)).encode()


def source(case):
    n, body, _ = CASES[case]
    script = ("set -e\npath=sink\n"
              f"for ((__bs_i=0; __bs_i<{n}; __bs_i++)); do\n  {body}\ndone\n"
              f"[[ $__bs_i == {n} ]]\n")
    if case == "B3":
        script += '[[ $x == "line 0 lorem ipsum dolor sit amet 0" ]]\n'
    return script.encode()


def run(root, work, case, build, counter, profile="release"):
    cwd = work / case
    n, _, out = CASES[case]
    for name in ("log", "sink"):
        (cwd / name).write_bytes(b"seed")
    env = {"LC_ALL": "C", "PATH": "/usr/bin:/bin", "HOME": str(cwd)}
    if counter:
        env["LD_PRELOAD"] = str(counter)
    argv = [root / build / "target" / profile / "rubash", "--noprofile", "--norc", "case.sh"]
    start = time.perf_counter_ns()
    p = subprocess.run(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                       capture_output=True, timeout=15)
    elapsed = time.perf_counter_ns() - start
    counts = None
    if counter:
        path = cwd / "counts"
        counts = tuple(map(int, path.read_text().split()))
        path.unlink()
        if len(counts) != 3 or counts[0] == 0:
            raise ValueError(counts)
    expected = {"case.sh": source(case), "small.txt": DATA,
                "sink": b"" if case in ("B7", "B9", "C3") else b"seed",
                "log": b"" if case == "B10" else b"seed"}
    actual = {f.name: f.read_bytes() for f in cwd.iterdir()}
    if (p.returncode, p.stdout, p.stderr, actual) != (0, out * n, b"", expected):
        raise RuntimeError(case, build, p, actual)
    return counts if counter else elapsed


def child_cpu_us():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return round((usage.ru_utime + usage.ru_stime) * 1_000_000)


def measure(root, work, counter, repeat):
    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    for case in CASES:
        cwd = work / case
        cwd.mkdir()
        (cwd / "case.sh").write_bytes(source(case))
        (cwd / "small.txt").write_bytes(DATA)
    if counter:
        writer.writerow(["case", "rep", "build", "malloc", "calloc", "realloc"])
        for case in CASES:
            for rep in range(1, 4):
                for build in BUILDS:
                    writer.writerow([case, rep, build, *run(root, work, case, build, counter)])
        return

    header = ["case", "block", "order", *(b + "_ns" for b in BUILDS)]
    if repeat:
        header.extend(b + "_cpu_us" for b in BUILDS)
    writer.writerow(header)
    rng = random.Random(5153 if repeat else 5152)
    orders = {}
    for case in CASES:
        for _ in range(2):
            for build in BUILDS:
                run(root, work, case, build, None)
        orders[case] = list(itertools.permutations(BUILDS)) * 4
        rng.shuffle(orders[case])
    for block in range(24):
        cases = list(CASES)
        rng.shuffle(cases)
        for case in cases:
            order = orders[case][block]
            times, cpu = {}, {}
            for b in order:
                if repeat:
                    before = child_cpu_us()
                times[b] = run(root, work, case, b, None)
                if repeat:
                    cpu[b] = child_cpu_us() - before
            row = [case, block + 1, "".join(b[0] for b in order), *(times[b] for b in BUILDS)]
            if repeat:
                row.extend(cpu[b] for b in BUILDS)
            writer.writerow(row)
        sys.stdout.flush()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="directory of release worktrees")
    parser.add_argument("--cpu", type=int, default=3)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--repeat-with-cpu", action="store_true",
                      help="second seed, include child user + system CPU time")
    mode.add_argument("--counter", type=Path, help="count.so for untimed runs only")
    args = parser.parse_args()
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory() as temp:
        measure(args.root.resolve(), Path(temp), args.counter and args.counter.resolve(),
                args.repeat_with_cpu)
