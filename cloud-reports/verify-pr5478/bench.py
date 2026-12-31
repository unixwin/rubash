#!/usr/bin/env python3
"""PR 5478: time release binaries in balanced blocks, or trace target file I/O."""
import argparse
import csv
import itertools
import os
from pathlib import Path
import random
import re
import resource
import subprocess
import sys
import tempfile
import time


# setup, read expression, value to check after the loop, expected value, file to trace
CASES = {
    "plain": ("", "read x < data", "$x", "alpha beta", "data"),
    "explicit0": ("", "read x 0< data", "$x", "alpha beta", "data"),
    "raw": ("", "read -r x < raw", "$x", r"one\two", "raw"),
    "char": ("", "read -n 1 x < data", "$x", "a", "data"),
    "csv": ("", "IFS=, read -r a b c < csv", "$a/$b/$c", "A/B/C", "csv"),
    "kv": ("", "IFS== read -r k v < kv", "$k/$v", "key/value", "kv"),
    "quoted": ("p='two words'", 'read x < "$p"', "$x", "spaced", "two words"),
    "nul": ("", "read -r -d '' x < nul", "$x", "record", "nul"),
    "stdin": ("exec < stream", "read -r x", "$x", "alpha beta", "stream"),
    "fd9": ("exec 9< stream", "read -r -u 9 x", "$x", "alpha beta", "stream"),
    "heredoc": ("", "read -r x <<'END'\nalpha beta\nEND", "$x", "alpha beta", None),
}


def prepare(root, n):
    files = {"data": b"alpha beta\ntail\n", "raw": b"one\\two\n", "csv": b"A,B,C\n",
             "kv": b"key=value\n", "two words": b"spaced\n", "nul": b"record\0rest\0",
             "stream": b"alpha beta\n" * n}
    for name, data in files.items():
        (root / name).write_bytes(data)
    for name, (setup, cmd, value, _, _) in CASES.items():
        # A failing read must abort even if a previous value would still match.
        command, newline, body = cmd.partition("\n")
        script = f"""{setup}
for ((i=0; i<{n}; i++)); do
{command} || exit 91{newline}{body}
done
printf '%s|%s\\n' "$i" "{value}"
"""
        (root / (name + ".sh")).write_text(script)


def child_cpu_us():
    r = resource.getrusage(resource.RUSAGE_CHILDREN)
    return round((r.ru_utime + r.ru_stime) * 1e6)


def run(root, name, binary, n, stdin, trace=False):
    argv = [binary, name + ".sh"]
    if trace:
        argv = ["strace", "-f", "-qq", "-yy", "-o", "calls", "-e",
                "trace=open,openat,openat2,close,newfstatat,stat,statx"] + argv
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(root)}
    cpu = child_cpu_us()
    t = time.perf_counter_ns()
    p = subprocess.run(argv, cwd=root, env=env, capture_output=True,
                       stdin=stdin, timeout=30)
    wall = time.perf_counter_ns() - t
    cpu = child_cpu_us() - cpu
    expected = f"{n}|{CASES[name][3]}\n".encode()
    if (p.returncode, p.stdout, p.stderr) != (0, expected, b""):
        raise RuntimeError(f"{name}: expected {expected!r}, got {p}")
    if not trace:
        return cpu, wall
    target = CASES[name][4]
    if not target:
        return "", "", ""
    path = str(root / target)
    calls = (root / "calls").read_text().splitlines()
    fd = f"<{path}>"
    opens = sum(bool(re.search(r'\bopen(?:at2?)?\(', s)) and
                bool(re.search(r'= \d+' + re.escape(fd) + '$', s)) for s in calls)
    closes = sum("close(" in s and fd + ")" in s and s.endswith("= 0") for s in calls)
    stats = sum(bool(re.search(r'\b(?:newfstatat|statx?)\(', s)) and
                (f'"{path}"' in s or f'"{target}"' in s) and s.endswith("= 0") for s in calls)
    if not opens:
        raise RuntimeError(f"no successful opens identified for {path}: check strace -yy format")
    return opens, closes, stats


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", nargs="+", help="LABEL=/path/to/rubash")
    parser.add_argument("-n", type=int, default=4000, help="reads per shell")
    parser.add_argument("-r", type=int, default=12, help="timed rounds after warmup")
    parser.add_argument("--trace", action="store_true", help="one untimed run per shape")
    parser.add_argument("--read-only", action="store_true", help="open /dev/null for reading only")
    args = parser.parse_args()
    if len(args.binaries) > 3:
        parser.error("use up to three revisions")
    bins = {label: Path(path).resolve(strict=True)
            for label, path in (item.split("=", 1) for item in args.binaries)}
    writer = csv.writer(sys.stdout, lineterminator="\n")
    mode = "rb" if args.read_only else "r+b"
    with tempfile.TemporaryDirectory() as tmp, open(os.devnull, mode) as stdin:
        root = Path(tmp).resolve()
        prepare(root, args.n)
        if args.trace:
            writer.writerow(["case", "rev", "n", "opens", "closes", "path_stats"])
            for case in CASES:
                for label, binary in bins.items():
                    counts = run(root, case, binary, args.n, stdin, trace=True)
                    writer.writerow([case, label, args.n, *counts])
            return
        writer.writerow(["case", "round", "position", "rev", "n", "cpu_us", "wall_ns"])
        for case in CASES:
            for binary in bins.values():
                run(root, case, binary, args.n, stdin)
        rng = random.Random(5478)
        cases = list(CASES)
        orders = list(itertools.permutations(bins))
        for i in range(args.r):
            rng.shuffle(cases)
            if i % len(orders) == 0:
                rng.shuffle(orders)
            for case in cases:
                for pos, label in enumerate(orders[i % len(orders)], 1):
                    result = run(root, case, bins[label], args.n, stdin)
                    writer.writerow([case, i + 1, pos, label, args.n, *result])
                sys.stdout.flush()


if __name__ == "__main__":
    main()
