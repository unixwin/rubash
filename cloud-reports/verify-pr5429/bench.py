"""Release Rubash script benchmarks. CSV goes to stdout, median ms to stderr."""
import argparse
import csv
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time


# The first six are the PR's full loop matrix. /dev/null supplies fd 0.
LOOPS = {
    "exec": "exec 3>&1 4>&2 3>&- 4>&-",
    "swap": ": 3>&1 1>&2 2>&3 3>&-",
    "colon": ":",
    "here-doc": ": <<'EOF'\nx\nEOF",
    "here-string": ": <<<'x'",
    "null": ": >/dev/null",
    "input": "exec 5<&0 6<&5 5<&- 6<&-",
    "move-out": "exec 5>&1 6>&5- 6>&-",
    "move-in": ": 5<&0 6<&5- 6<&-",
    "dup": ": 2>&1",
    "word": ': 2>&"$fd"',
}


def loop(name, n):
    before = "fd=1\n" if name == "word" else ""
    return f"{before}for ((i=0;i<{n};i++)); do\n{LOOPS[name]}\ndone\n"


def binaries(arguments):
    result = {}
    for arg in arguments:
        label, path = arg.split("=", 1)
        if not label or label in result:
            raise ValueError(f"Invalid or repeated label {label!r}")
        result[label] = Path(path).resolve(strict=True)
    return result


def environment(work):
    return {"PATH": "/usr/bin:/bin", "HOME": str(work), "LC_ALL": "C"}


def cases(work):
    (work / "empty.sh").write_text("")
    (work / "defs.sh").write_text("".join(f"f{i}() {{ :; }}\n" for i in range(100)))
    yield "empty", 0, ["empty.sh"], 50
    yield "true", 0, ["-c", "true"], 50
    yield "defs", 0, ["defs.sh"], 50
    for n in (2000, 20000):
        for name in LOOPS:
            script = f"{name}-{n}.sh"
            (work / script).write_text(loop(name, n))
            yield name, n, [script], 1


def run(command, work, env):
    result = subprocess.run(command, cwd=work, env=env, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=30)
    if result.returncode or result.stdout or result.stderr:
        raise RuntimeError(result)


def benchmark(shells, work, rounds, short, only):
    env = environment(work)
    output = csv.writer(sys.stdout, lineterminator="\n")
    output.writerow(["shape", "iterations", "round", "revision", "launches", "total_ns"])
    labels = list(shells)
    for shape, n, args, launches in cases(work):
        if (short and n != 2000) or (only and shape not in only):
            continue
        samples = {label: [] for label in labels}
        for shell in shells.values():
            run([shell, *args], work, env)
        for r in range(rounds):
            start = r % len(labels)
            for label in labels[start:] + labels[:start]:
                command = [shells[label], *args]
                t0 = time.perf_counter_ns()
                for _ in range(launches):
                    run(command, work, env)
                elapsed = time.perf_counter_ns() - t0
                output.writerow([shape, n, r + 1, label, launches, elapsed])
                samples[label].append(elapsed / launches / 1e6)
        sys.stdout.flush()
        print(shape, n, *(f"{k}={statistics.median(v):.3f}" for k, v in samples.items()),
              file=sys.stderr, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=9)
    parser.add_argument("--cpu", type=int, default=2)
    parser.add_argument("--short", action="store_true", help="only the 2,000-iteration loops")
    parser.add_argument("--only", action="append", choices=[*LOOPS, "empty", "true", "defs"],
                        help="restrict to a shape (repeatable)")
    parser.add_argument("shell", nargs="+", metavar="LABEL=PATH")
    args = parser.parse_args()
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory() as tmp:
        benchmark(binaries(args.shell), Path(tmp), args.rounds, args.short, args.only)
