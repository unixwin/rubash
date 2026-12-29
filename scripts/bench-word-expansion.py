"""Run with python3 scripts/bench-word-expansion.py BASH53 SYSTEM_BASH BEFORE AFTER."""

import os
from pathlib import Path
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import perf_counter


CASES = [
    ("control", 5000, '"$v"'),
    ("parameter", 5000, '"${v#foo}" "${v%bar}" "${v:2:6}" "${v:-x}"'),
    ("brace", 1000, 'p{01..50}{a,b,c,d}'),
    ("literal", 6000, '"${v//foo/X}"'),
    ("class", 3000, '"${v//[a-z]/X}"'),
    ("alternatives", 200, '"${v//@(foo|bar)/X}"'),
    ("no-match", 200, '"${v//@(dog|cat)/X}"'),
]


def run(shell, script):
    result = subprocess.run(
        [shell, script], capture_output=True, timeout=60, check=True,
        env={"PATH": os.defpath, "LC_ALL": "C"},
    )
    if result.stderr:
        raise RuntimeError(result.stderr)
    return result.stdout


def benchmark(shells, script):
    print("median ms", *shells, sep="\t")
    for name, count, words in CASES:
        setup = "shopt -s extglob\nv=" + "foo12bar" * 12 + "\n"
        # Check actual argument boundaries before timing a silent builtin.
        script.write_text(setup + "printf '%s\\0' " + words + "\n")
        expected = run(shells[0], script)
        for shell in shells[1:]:
            if run(shell, script) != expected:
                raise RuntimeError(f"{shell} differs from {shells[0]} on {name}")

        script.write_text(setup + f"for ((i=0;i<{count};i++)); do\n  : {words}\ndone\n")
        times = [[] for _ in shells]
        for i in range(len(shells)):
            run(shells[i], script)
        for round_no in range(7):
            for offset in range(len(shells)):
                i = (round_no + offset) % len(shells)
                start = perf_counter()
                output = run(shells[i], script)
                times[i].append((perf_counter() - start) * 1000)
                if output:
                    raise RuntimeError(output)
        print(name, *(f"{median(t):.2f}" for t in times), sep="\t", flush=True)


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    with TemporaryDirectory() as tmp:
        benchmark(sys.argv[1:], Path(tmp) / "probe.sh")
