#!/usr/bin/env python3
"""Profile the unmodified release binary, separately from bench.py timings."""
import argparse
from collections import Counter
from pathlib import Path
import re
import struct
import subprocess
import tempfile

from bench import COUNTS, SCRIPT, SHELLS, environment

BINARY = SHELLS["rubash"]
SAMPLER = Path("target/c34-sample.so").resolve()
RECORD = struct.Struct("=96Q")


def collect(case, runs):
    subprocess.run(["cc", "-Wall", "-O2", "-fPIC", "-shared", SCRIPT.with_name("sample.c"),
                    "-o", SAMPLER, "-l:libunwind.so.8"], check=True)
    with tempfile.TemporaryFile() as raw:
        fd = raw.fileno()
        env = dict(environment(case), LD_PRELOAD=str(SAMPLER), C34_FD=str(fd))
        for _ in range(runs):
            p = subprocess.run([BINARY, SCRIPT, case, str(COUNTS[case])], env=env,
                               pass_fds=(fd,), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                               stderr=subprocess.PIPE, timeout=90, check=True)
            if p.stderr:
                raise RuntimeError(p.stderr[:200])
        raw.seek(0)
        return Counter(RECORD.iter_unpack(raw.read()))


def symbolize(addresses):
    # addr2line reports the innermost frame first, then inline parents.
    text = subprocess.check_output(["addr2line", "-aCife", BINARY], text=True,
                                   input="".join(f"{x:x}\n" for x in sorted(addresses)))
    frames = {1: [("[external]", "-")]}
    for block in re.split(r"(?m)^0x", text)[1:]:
        addr, *pairs = block.splitlines()
        frames[int(addr, 16)] = [
            (re.sub(r"::h[0-9a-f]{16}$", "", name), loc.removeprefix(str(Path.cwd()) + "/"))
            for name, loc in zip(pairs[::2], pairs[1::2])
        ]
    return frames


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=COUNTS)
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    samples = collect(args.case, args.runs)
    symbols = symbolize({pc for stack in samples for pc in stack if pc > 1})
    total = samples.total()
    if not total:
        raise RuntimeError("no CPU samples")
    inclusive, leaf, sites = Counter(), Counter(), Counter()
    lost = truncated = 0
    for stack, count in samples.items():
        if not stack[0]:
            lost += count
            continue
        if stack[-1]:
            truncated += count
        frames = [frame for pc in stack if pc for frame in symbols[pc]]
        leaf[frames[0][0]] += count
        # Charge external calls and inlined std code to their nearest
        # in-tree caller for a disjoint source-site view.
        site = next(((name, loc) for name, loc in frames if loc.startswith("src/")), None)
        sites[site] += count
        for name in {name for name, loc in frames if loc.startswith("src/")}:
            inclusive[name] += count
    print(f"{args.case}: {args.runs} runs, {total} samples, {lost} lost, {truncated} truncated")
    for label, counts in [("inclusive", inclusive), ("nearest source", sites), ("leaf", leaf)]:
        print(label)
        for key, count in counts.most_common(80):
            print(f"{count:6d} {100 * count / total:6.2f}% {key}")


if __name__ == "__main__":
    main()
