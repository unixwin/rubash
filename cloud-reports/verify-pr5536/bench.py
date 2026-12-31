#!/usr/bin/env python3
"""Interleave whole-process history benchmarks, or measure listing allocations."""

import argparse
import csv
import itertools
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time

from probes import environment, prepare


def seed(size, stamped=False):
    prefix = "#1234567890\n" if stamped else ""
    return {"seed": "".join(f"{prefix}item-{i}\n" for i in range(1, size + 1))}


def rows(first, last, stamp=""):
    return "".join(f"{i:5}  {stamp}item-{i}\n" for i in range(first, last + 1))


def save(size):
    return f'for ((i=1; i<={size}; i++)); do history -s "item-$i" || exit 91; done\n'


def listing(size, count, repeats, source):
    stamped = source == "stamped"
    setup = "HISTSIZE=-1\n"
    if stamped:
        setup += "HISTTIMEFORMAT='%Y|'\n"
    if source == "save":
        setup += save(size)
        files = {}
    else:
        setup += "history -r seed || exit 92\n"
        files = seed(size, stamped)
    command = "history" if count is None else f"history {count}"
    script = setup + f"for ((j=0; j<{repeats}; j++)); do {command} || exit 93; done\n"
    first = 1 if count is None else size - count + 1
    expected = rows(first, size, "2009|" if stamped else "") * repeats
    if count == 0:
        return script, files, expected, rows(1, size)
    return script, files, expected


def cases():
    yield "save_tail500", listing(500, 20, 200, "save")
    yield "save_tail2000", listing(2000, 20, 200, "save")
    yield "save_full500", listing(500, None, 100, "save")
    yield "file_full500", listing(500, None, 50, "file")
    for size in (500, 2000, 8000):
        yield f"file_tail{size}", listing(size, 20, 200, "file")
    yield "stamped_tail2000", listing(2000, 20, 200, "stamped")
    yield "empty_tail8000", listing(8000, 0, 200, "file")
    # Start with N+4 and record once under a five-entry cap: exactly N evictions.
    for drop in (2500, 5000, 10000, 20000):
        size = drop + 4
        script = ("HISTSIZE=-1\nhistory -r seed || exit 92\nHISTSIZE=5\n"
                  "history -s sentinel || exit 91\nhistory\n")
        expected = rows(drop + 1, size) + f"{size + 1:5}  sentinel\n"
        yield f"drop{drop}", (script, seed(size), expected)
    # Same read and append as drop20000, with no cut. Avoid a final list clone.
    yield "load20004", ("HISTSIZE=-1\nhistory -r seed || exit 92\nhistory -s sentinel\n",
                        seed(20004), "", rows(1, 20004) + "20005  sentinel\n")
    for cap in (500, -1):
        script = f"HISTSIZE={cap}\n" + save(2000)
        first = 1501 if cap == 500 else 1
        name = "push500" if cap == 500 else "push_unlimited"
        yield name, (script, {}, "", rows(first, 2000))
    script = ("HISTSIZE=-1\nhistory -r seed || exit 92\n"
              "for ((i=0; i<200; i++)); do history -d 1 || exit 94; done\n")
    expected = "".join(f"{i:5}  item-{i + 200}\n" for i in range(1, 301))
    yield "delete200", (script, seed(500), "", expected)


def run(binary, directory, *, capture=False, counter=False):
    env = environment(directory)
    if counter:
        env["RUBASH_ALLOC_STATS"] = "stats"
        (directory / "stats").unlink(missing_ok=True)
    output = subprocess.PIPE if capture else subprocess.DEVNULL
    start = time.perf_counter_ns()
    result = subprocess.run([binary, "probe.sh"], cwd=directory, env=env,
                            stdin=subprocess.DEVNULL, stdout=output,
                            stderr=subprocess.PIPE, timeout=30)
    elapsed = time.perf_counter_ns() - start
    if result.returncode != 0 or result.stderr:
        raise RuntimeError((binary, result.returncode, result.stderr))
    if counter:
        fields = (directory / "stats").read_text().split()
        return {k: int(v) for k, v in (field.split("=") for field in fields)}
    return result.stdout if capture else elapsed


def timings(binaries, rounds, writer, controls):
    orders = list(itertools.permutations(binaries))
    writer.writerow(["case", "round", "position", "revision", "elapsed_ns"])
    for case, (script, files, expected, *check) in cases():
        if controls and case not in {"load20004", "push500", "push_unlimited", "delete200"}:
            continue
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            # Observe mutations without timing an extra history listing.
            prepare(directory, script + ("history\n" if check else ""), files)
            want = (expected + "".join(check)).encode()
            for label, binary in binaries.items():
                got = run(binary, directory, capture=True)
                if got != want:
                    raise ValueError((case, label, len(got), len(want), got[:160], want[:160]))
            if rounds == 0:
                print(case, "checked", file=sys.stderr)
                continue
            prepare(directory, script, files)
            samples = {label: [] for label in binaries}
            for binary in binaries.values():
                run(binary, directory)  # untimed warm-up
            for i in range(rounds):
                for position, label in enumerate(orders[i % len(orders)], 1):
                    ns = run(binaries[label], directory)
                    samples[label].append(ns)
                    writer.writerow([case, i + 1, position, label, ns])
            medians = {k: statistics.median(v) / 1e6 for k, v in samples.items()}
            print(case, medians, file=sys.stderr, flush=True)
            sys.stdout.flush()


def allocations(binaries, writer):
    writer.writerow(["source", "size", "listings", "revision", "alloc_count", "alloc_bytes"])
    for source, size in (("file", 500), ("file", 2000), ("file", 8000), ("stamped", 2000)):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            # Use equal-width loop bounds so only the iteration count changes.
            for repeats in (100, 200):
                script, files, _ = listing(size, 20, repeats, source)
                prepare(directory, script, files)
                for label, binary in binaries.items():
                    stats = run(binary, directory, counter=True)
                    writer.writerow([source, size, repeats, label,
                                     stats["alloc_count"], stats["alloc_bytes"]])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("main", type=Path)
    parser.add_argument("head", type=Path, nargs="?")
    parser.add_argument("base", type=Path, nargs="?")
    parser.add_argument("--rounds", type=int, default=12, help="0 checks outputs only")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--controls", action="store_true", help="run just the load, push and delete cases")
    mode.add_argument("--alloc", action="store_true", help="requires --features alloc-counter")
    args = parser.parse_args()
    binaries = {k: v.resolve() for k, v in vars(args).items() if isinstance(v, Path)}
    writer = csv.writer(sys.stdout, lineterminator="\n")
    if args.alloc:
        allocations(binaries, writer)
    else:
        timings(binaries, args.rounds, writer, args.controls)


if __name__ == "__main__":
    main()
