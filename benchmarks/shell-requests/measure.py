#!/usr/bin/env python3
"""Compare GNU Bash 5.3.20 and Rubash on Linux with pinned request sizes.

Run taskset -c CPU python3 measure.py /path/to/bash /path/to/rubash.
A fresh process runs one request through exit. A persistent process handles
three warmups and then 31 measured replies. Both include pipe I/O. Alternate
the order of the two shells on each pair. Report nearest-rank percentiles.
"""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time
from contextlib import ExitStack, contextmanager

ROOT = Path(__file__).resolve().parent
COUNT = 31
LIMIT = 15
OPTIONS = "0ac73c307812ba42c715635e2ac33670910fee320a8a9247dc8d7e24dd6b2025"
FD = hashlib.sha256(b"32 hi\n").hexdigest()
# Each dynamic input request consumes 32 identical records (96 bytes).
CASES = {
    "stream": ("dynamic-input.sh", b"stream\n", FD),
    "replay": ("dynamic-input.sh", b"replay\n", FD),
    "options": ("enabled-options.sh", b"go\n", OPTIONS),
}


def fresh(argv, env, request):
    p = subprocess.run(argv, env=env, input=request, capture_output=True, timeout=LIMIT)
    if p.returncode or p.stderr:
        raise RuntimeError(f"{argv}: status={p.returncode}, stderr={p.stderr[:120]!r}")
    return p.stdout


@contextmanager
def resident(argv, env, request, size):
    with tempfile.TemporaryFile() as errors, subprocess.Popen(
        argv, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=errors, bufsize=0,
    ) as p:
        def receive():
            deadline = time.monotonic() + LIMIT
            if p.stdin.write(request) != len(request):
                raise RuntimeError("incomplete request")
            reply = bytearray()
            while len(reply) < size:
                wait = deadline - time.monotonic()
                if wait <= 0 or not select.select([p.stdout], [], [], wait)[0]:
                    raise TimeoutError(f"{argv}: incomplete reply")
                data = p.stdout.read(size - len(reply))
                if not data:
                    raise EOFError(f"{argv}: truncated reply")
                reply.extend(data)
            return reply

        try:
            yield receive
            extra, _ = p.communicate(timeout=LIMIT)
            errors.seek(0)
            if p.returncode or extra or errors.read(1):
                raise RuntimeError(f"{argv}: unexpected status or trailing output")
        finally:
            if p.poll() is None:
                p.kill()


def sample(arms, expected, warmups):
    times = {name: [] for name in arms}
    order = list(arms)
    for pair in range(warmups + COUNT):
        for name in order:
            start = time.perf_counter_ns()
            reply = arms[name]()
            elapsed = time.perf_counter_ns() - start
            if reply != expected:
                raise ValueError(f"{name}: stdout differs from the fixed response")
            if pair >= warmups:
                times[name].append(elapsed)
        order.reverse()
    stats = {}
    for name, ns in times.items():
        ordered = sorted(ns)
        stats[name] = {"ns": ns, "p50_ms": ordered[COUNT // 2] / 1e6,
                       "p95_ms": ordered[math.ceil(.95 * COUNT) - 1] / 1e6}
    return stats


def matches_shell(version, *, rubash):
    """Check Linux --version conventions, not the binary's provenance."""
    if not version.startswith(b"GNU bash, version 5.3.20("):
        return False
    lines = version.splitlines()
    stamps = [line for line in lines if line.lstrip().startswith(b"build:")]
    if not rubash:
        return not stamps
    if stamps != [lines[-1]]:
        return False
    fields = lines[-1].split()
    return len(fields) == 3 and fields[0] == b"build:" and fields[2] == b"(release)"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("gnu", "rubash"):
        parser.add_argument(name, type=Path)
    shells = {k: v.resolve(strict=True) for k, v in vars(parser.parse_args()).items()}
    hashes = {k: hashlib.sha256(v.read_bytes()).hexdigest() for k, v in shells.items()}
    if len(set(hashes.values())) != 2:
        parser.error("two different builds are required")
    report = {"binaries": hashes, "affinity": sorted(os.sched_getaffinity(0))}
    with tempfile.TemporaryDirectory() as home:
        env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": home}
        version = fresh([shells["gnu"], "--version"], env, b"")
        if not matches_shell(version, rubash=False):
            parser.error("use GNU Bash 5.3.20 from the pinned submodule")
        rubash = fresh([shells["rubash"], "--version"], env, b"")
        if not matches_shell(rubash, rubash=True):
            parser.error("expected a Rubash release build")
        for key, (file, request, digest) in CASES.items():
            argv = {k: [exe, ROOT / file] for k, exe in shells.items()}
            once = {k: lambda a=a: fresh(a, env, request) for k, a in argv.items()}
            expected = once["gnu"]()
            if hashlib.sha256(expected).hexdigest() != digest:
                raise ValueError(f"{key}: unexpected GNU build defaults or fixture")
            if once["rubash"]() != expected:
                raise ValueError(f"{key}: unequal baseline output")
            row = {"stdout_sha256": digest, "cold": sample(once, expected, 0)}
            with ExitStack() as stack:
                live = {k: stack.enter_context(resident(a, env, request, len(expected)))
                        for k, a in argv.items()}
                row["warm"] = sample(live, expected, 3)
            report[key] = row
    print(json.dumps(report))


if __name__ == "__main__":
    main()
