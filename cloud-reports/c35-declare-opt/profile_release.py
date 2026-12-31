#!/usr/bin/env python3
"""Profile the timed release with GNU gprofng 2.44 on x86-64 Linux."""
import argparse
import os
import re
import struct
import subprocess
from pathlib import Path

from run import CASES, HERE, ROOT, SHELLS, environment


def coverage(folder):
    # gprofng can warn about the clock timer. Check actual packet timestamps
    # against experiment start and exit, independently of the CPU estimates.
    log = (folder / "log.xml").read_bytes().rstrip(b"\0").decode()
    start = float(re.search(r'kind="run" tstamp="([0-9.]+)"', log)[1])
    elapsed = float(re.search(r'kind="exit" tstamp="([0-9.]+)"', log)[1])
    data = (folder / "profile").read_bytes()
    ticks = []
    # In this collector's profile stream, 64 KiB blocks contain 56-byte
    # clock packets (kind 8, TSTAMP at offset 28 per log.xml) then padding.
    for block in range(0, len(data), 65536):
        for pos in range(block, block + 65536 - 55, 56):
            if struct.unpack_from("<HH", data, pos) != (56, 8):
                break
            ticks.append(struct.unpack_from("<Q", data, pos + 28)[0] / 1e9)
    if not ticks or min(ticks) < start or max(ticks) > start + elapsed + 0.001:
        raise RuntimeError(f"check packet format in {folder}")
    return len(ticks), max(ticks) - min(ticks), elapsed


def profile(case, runs, output):
    experiments = []
    for index in range(runs):
        folder = output / f"{case}-{index}.er"
        cmd = ["gprofng", "collect", "app", "-p", "4", "-F", "off", "-a", "off",
               "-o", folder, SHELLS["rubash"], HERE / f"{case}.sh"]
        subprocess.run(cmd, cwd=ROOT, env=environment(case), timeout=60, check=True,
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
        experiments.append(folder)
    counts, spans, lengths = zip(*(coverage(folder) for folder in experiments))
    print(f"{case}: {runs} launches, {sum(counts)} clock packets, "
          f"sum of first-to-last sample spans {sum(spans):.3f} s "
          f"over {sum(lengths):.3f} s of experiment time", flush=True)
    cmd = ["gprofng", "display", "text", "-limit", "25", "-functions", "-limit", "55",
           "-sort", "i.%totalcpu", "-functions", *experiments]
    result = subprocess.check_output(cmd, cwd=ROOT, timeout=120, text=True)
    print(result.rstrip())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--runs", type=int, required=True)
    parser.add_argument("--output", type=Path, required=True, help="new experiment directory")
    parser.add_argument("cases", nargs="+", choices=CASES)
    args = parser.parse_args()
    os.sched_setaffinity(0, {args.cpu})
    args.output.mkdir(parents=True)
    for case in args.cases:
        profile(case, args.runs, args.output.resolve())


if __name__ == "__main__":
    main()
