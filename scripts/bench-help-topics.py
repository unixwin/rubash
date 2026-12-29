#!/usr/bin/env python3
"""Measure completion topic discovery against GNU Bash 5.3.20 on Linux.

Pass two executable paths (GNU Bash first). Cold includes process start and
exit, without evicting the OS page cache. Warm times a request and its full
response over pipes in an already running shell, including read/loop overhead.
The literal control prints the same topics without the pattern heading.
"""

import argparse
from contextlib import ExitStack, contextmanager
import hashlib
import json
import math
import os
from pathlib import Path
import select
import statistics
import subprocess
import tempfile
import time

CASES = {"pattern": "help -d 'comp*'", "literal": "help -d compgen complete compopt"}
ENV = {"LC_ALL": "C", "PATH": "/usr/bin:/bin"}
TIMEOUT = 5


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def cold(shell, script):
    result = subprocess.run(
        [shell, script], stdin=subprocess.DEVNULL, capture_output=True,
        timeout=TIMEOUT, env=ENV,
    )
    if result.returncode or result.stderr or not result.stdout:
        raise RuntimeError(f"{shell} {script}: {result!r}")
    return result.stdout


@contextmanager
def session(shell, script, expected):
    """One synchronous query at a time, with no prompts or output stripping."""
    with tempfile.TemporaryFile() as errors, subprocess.Popen(
        [shell, script], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=errors, env=ENV, bufsize=0,
    ) as proc:
        def query():
            proc.stdin.write(b"\n")
            response = bytearray()
            deadline = time.monotonic() + TIMEOUT
            while len(response) < len(expected):
                remaining = max(0, deadline - time.monotonic())
                if not select.select([proc.stdout], [], [], remaining)[0]:
                    raise TimeoutError(f"{shell} {script}: {response!r}")
                chunk = proc.stdout.read(4096)
                if not chunk:
                    raise RuntimeError(f"{shell} {script}: early EOF: {response!r}")
                response.extend(chunk)
            return response

        try:
            yield query
            proc.stdin.close()
            status = proc.wait(timeout=TIMEOUT)
            errors.seek(0)
            stderr = errors.read()
            extra = proc.stdout.read()
            if status or stderr or extra:
                raise RuntimeError(f"{shell} {script}: {status=} {stderr=!r} {extra=!r}")
        finally:
            if proc.poll() is None:
                proc.kill()


def sample(queries, expected, warmup, runs):
    times = {name: [] for name in queries}
    order = list(queries)
    for i in range(warmup + runs):
        for name in order:
            start = time.perf_counter_ns()
            actual = queries[name]()
            elapsed = time.perf_counter_ns() - start
            if actual != expected:
                raise RuntimeError(f"{name}: {actual=!r} {expected=!r}")
            if i >= warmup:
                times[name].append(elapsed)
        order.reverse()
    return {
        name: {"p50_ns": statistics.median(values),
               "p95_ns": sorted(values)[math.ceil(0.95 * runs) - 1],
               "samples_ns": values}
        for name, values in times.items()
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("gnu", type=Path)
    parser.add_argument("rubash", type=Path)
    parser.add_argument("--runs", type=int, default=60)
    parser.add_argument("--verify", action="store_true", help="check bytes only")
    args = parser.parse_args()
    if args.runs < 20:
        parser.error("use at least 20 samples for p95")
    shells = {"gnu": args.gnu.resolve(strict=True), "rubash": args.rubash.resolve(strict=True)}
    versions = {name: subprocess.check_output(
        [exe, "--version"], env=ENV, timeout=TIMEOUT
    ).decode().splitlines()[0] for name, exe in shells.items()}
    if not versions["gnu"].startswith("GNU bash, version 5.3.20("):
        parser.error("GNU Bash 5.3.20 required")

    report = {"versions": versions, "sha256": {k: sha256(v) for k, v in shells.items()}}
    if report["sha256"]["gnu"] == report["sha256"]["rubash"]:
        parser.error("GNU Bash and Rubash binaries must differ")
    with tempfile.TemporaryDirectory() as root:
        for name, command in CASES.items():
            once = Path(root) / f"{name}.sh"
            once.write_text(command + "\n")
            loop = Path(root) / f"{name}-session.sh"
            loop.write_text("while IFS= read -r request; do\n"
                            f"    {command} || exit $?\ndone\n")
            expected = cold(shells["gnu"], once)
            topics = [line.split(b" - ")[0] for line in expected.splitlines() if b" - " in line]
            if topics != [b"compgen", b"complete", b"compopt"]:
                raise RuntimeError(f"unexpected GNU help topics: {expected!r}")
            row = report[name] = {
                "command": command, "stdout": expected.decode(), "stderr": "", "rc": 0,
            }
            one = {k: lambda exe=exe: cold(exe, once) for k, exe in shells.items()}
            with ExitStack() as stack:
                warm = {k: stack.enter_context(session(exe, loop, expected))
                        for k, exe in shells.items()}
                if args.verify:
                    for k in shells:
                        for query in (one[k], warm[k]):
                            actual = query()
                            if actual != expected:
                                raise RuntimeError(f"{name} {k}: {actual=!r} {expected=!r}")
                else:
                    row["cold"] = sample(one, expected, 0, args.runs)
                    row["warm"] = sample(warm, expected, 5, args.runs)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
