#!/usr/bin/env python3
"""Small, independent process-start and fd-read controls for stream.sh."""
import json
import os
from pathlib import Path
import random
from statistics import median
import tempfile
import time

from diagnose import trace_summary
from measure import LIMIT, ROOT, expected, process, settings


def variants(cwd, shells):
    source = ROOT / "stream.sh"
    text = source.read_text()
    # Keep the GNU consumer. Replace its forked producer in place with a
    # Rubash image running the original function, preserving $! and wait.
    start = text.index("produce() {")
    end = text.index("mark() {")
    child = 'i=$1\nrequest=$2\n' + text[start:end] + 'produce\n'
    launch = cwd / "launch.sh"
    launch.write_text(text[:start] + 'shell=$1\nchild=$2\n'
                      'produce() { exec "$shell" -c "$child" produce "$i" "$request"; }\n'
                      + text[end:])
    # Keep the dynamic descriptor, pipe, early close and acknowledgement.
    # Only change how the consumer obtains the first complete record.
    read = 'IFS= read -r record <&"$fd" || exit 33'
    if text.count(read) != 1:
        raise ValueError("unexpected fd fixture")
    one = cwd / "one.sh"
    one.write_text(text.replace(read, 'mapfile -t -n 1 -u "$fd" one || exit 33\n'
                                 '                record=${one[0]}'))
    for kind in ("map", "fd"):
        yield kind + "-gnu", [shells["gnu"], source]
        yield kind + "-rubash", [shells["rubash"], source]
        yield kind + "-launch", [shells["gnu"], launch, shells["rubash"], child]
    for key, exe in shells.items():
        yield "fd-one-" + key, [exe, one]


def main():
    shells, report, _ = settings()
    rng = random.Random(3232)
    with tempfile.TemporaryDirectory() as tmp:
        cwd = Path(tmp)
        for name in ("first.fifo", "accepted.fifo"):
            os.mkfifo(cwd / name, 0o600)
        arms = dict(variants(cwd, shells))
        for name in arms:
            report["cases"][name] = {"ms": []}
        for iteration in range(4):
            for name in rng.sample(list(arms), len(arms)):
                kind = name.split("-")[0]
                trace = cwd / "trace"
                command = arms[name]
                if iteration == 3:
                    command = ["strace", "-f", "-qq", "-ttt", "-s", "512", "-o", trace,
                               "-e", "trace=execve,execveat,wait4,clock_nanosleep,write", *command]
                start = time.perf_counter_ns()
                with process(command, cwd) as child:
                    output, _ = child.communicate((kind + "\n").encode(), timeout=LIMIT)
                elapsed = time.perf_counter_ns() - start
                if output != expected(kind):
                    raise ValueError(f"{name}: unexpected stdout")
                row = report["cases"][name]
                if iteration == 3:
                    row["trace"] = trace_summary(trace)
                else:
                    row["ms"].append(round(elapsed / 1e6, 3))
    cases = report["cases"]
    for left, right in (("map-launch", "map-gnu"), ("fd-launch", "fd-gnu"),
                        ("fd-rubash", "fd-one-rubash"), ("fd-gnu", "fd-one-gnu")):
        differences = [a - b for a, b in zip(cases[left]["ms"], cases[right]["ms"])]
        cases[left]["median_difference_ms_vs_" + right] = round(median(differences), 3)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
