#!/usr/bin/env python3
"""Time standalone rubash script files. Write one CSV record per measured process."""
import argparse
import csv
import itertools
import os
from pathlib import Path
import random
from statistics import median
import subprocess
import tempfile
from time import perf_counter_ns


# (named workload, iterations, loop body, one-time setup)
CASES = [
    ("plain", 500, "shopt >/dev/null", ""),
    ("unset", 500, "shopt -u >/dev/null", ""),
    ("file", 500, "shopt >listing", ""),
    ("portable", 500, "shopt -p >/dev/null", ""),
    ("set", 500, "shopt -s >/dev/null", ""),
    ("capture", 200, "value=$(shopt)", ""),
    ("minus_o", 500, "shopt -o >/dev/null", ""),
    ("sp", 500, "shopt -sp >/dev/null", ""),
    ("ps", 500, "shopt -ps >/dev/null", ""),
    ("up", 500, "shopt -up >/dev/null", ""),
    ("pu", 500, "shopt -pu >/dev/null", ""),
    ("quiet", 500, "shopt -q", ""),
    ("populated", 500, "shopt >/dev/null",
     "shopt -s dotglob nullglob extglob globstar assoc_expand_once checkhash xpg_echo"),
    ("fd3", 500, "shopt >&3", "exec 3>listing"),
    ("query", 500, "shopt -q cmdhist", ""),
    ("empty", 500, ":", ""),
]


def script(name, count, body, setup):
    lines = [setup + " || exit 90"] if setup else []
    lines += [f"for ((i=0; i<{count}; i++)); do", f"  {body} || exit 91", "done",
              r"""printf '%d\n' "$i" """]
    if name == "capture":
        lines.append(r"""printf '%s\n' "$value" """)
    return "\n".join(lines) + "\n"


def run(binary, cwd):
    args = [binary, "--noprofile", "--norc", "case.sh"]
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(cwd), "TERM": "dumb"}
    start = perf_counter_ns()
    proc = subprocess.run(args, cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True,
                          env=env, timeout=20)
    elapsed = perf_counter_ns() - start
    if proc.returncode or proc.stderr:
        raise RuntimeError((binary, proc.returncode, proc.stdout, proc.stderr))
    return elapsed, proc.stdout


def measure(bins, repeats, writer, cwd):
    rng = random.Random(5535)
    path = cwd / "case.sh"
    sink = cwd / "listing"
    path.write_text("shopt\n")
    _, listing = run(next(iter(bins.values())), cwd)
    if not listing.startswith(b"array_expand_once") or not listing.endswith(b"\n"):
        raise RuntimeError("Missing plain listing")
    for case in CASES:
        name, count, body, setup = case
        path.write_text(script(*case))
        expected = f"{count}\n".encode() + (listing if name == "capture" else b"")
        output_file = {"file": listing, "fd3": listing * count}.get(name)
        samples = {label: [] for label in bins}
        orders = list(itertools.permutations(bins))
        for trial in range(repeats + 1):
            if trial == 0:
                order = list(bins)  # warm-up
            else:
                index = (trial - 1) % len(orders)
                if index == 0:
                    rng.shuffle(orders)
                order = orders[index]
            for position, label in enumerate(order, 1):
                sink.unlink(missing_ok=True)
                elapsed, stdout = run(bins[label], cwd)
                if stdout != expected:
                    raise RuntimeError((name, label, trial, stdout))
                if output_file is not None and sink.read_bytes() != output_file:
                    raise RuntimeError((name, label, trial, "file mismatch"))
                if trial:
                    samples[label].append(elapsed)
                    writer.writerow([name, count, trial, position, label, elapsed])
        print(name, *(f"{k}={median(v) / 1e6:.4f} ms" for k, v in samples.items()),
              flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("binaries", nargs="+", metavar="label=/path/to/rubash")
    parser.add_argument("--repeats", type=int, default=12)
    parser.add_argument("--cpu", type=int)
    args = parser.parse_args()
    bins = {label: Path(path).resolve(strict=True)
            for label, path in (item.split("=", 1) for item in args.binaries)}
    if len(bins) != len(args.binaries) or not 1 <= len(bins) <= 3 or args.repeats < 5:
        parser.error("Use 1 to 3 unique labels and at least 5 repetitions")
    if args.cpu is not None:
        os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory(dir=args.output.parent) as tmp, args.output.open(
            "x", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["shape", "iterations", "round", "position", "revision", "ns"])
        measure(bins, args.repeats, writer, Path(tmp).resolve())


if __name__ == "__main__":
    main()
