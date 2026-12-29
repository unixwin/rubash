#!/usr/bin/env python3
"""Linux CLI benchmark for replacing positional arguments and forwarding "$@"."""

import argparse
import contextlib
import hashlib
import json
import math
import os
from pathlib import Path
import random
import select
import statistics
import subprocess
import tempfile
import time

SCRIPT = Path(__file__).resolve().with_name("jobs.sh")
AUDIT_SHA256 = "67c09b6a822dea130676623395c6e32bc57e2b646151bb27a8c87c12d62c5a35"
REQUEST = b"go\n"
ANSWER = b"7680\n"  # 128 * (1 * 12 + 2 * 24)
TIMEOUT = 10
WARMUP = 5


def direct_control(path):
    # Keep the same argument words, loop and receiver, bypassing both set
    # and "$@". The argv audit below also runs against this generated file.
    source = SCRIPT.read_bytes()
    dispatch = b'        enqueue "$@"\n'
    assignment = b"        set -- "
    if source.count(dispatch) != 2 or source.count(assignment) != 2:
        raise ValueError("jobs.sh changed, review the direct call control")
    path.write_bytes(source.replace(dispatch, b"").replace(assignment, b"        enqueue "))
    return path


def check_end(argv, status, stderr):
    if status != 0 or stderr != b"":
        raise RuntimeError(f"{argv}: exit={status}, stderr={stderr[:200]!r}")


def once(argv, env, data=REQUEST):
    run = subprocess.run(argv, env=env, cwd=env["HOME"], input=data,
                         capture_output=True, timeout=TIMEOUT)
    check_end(argv, run.returncode, run.stderr)
    return run.stdout


@contextlib.contextmanager
def session(argv, env):
    # A file for stderr avoids blocking a child that reports an error.
    with tempfile.TemporaryFile() as err, subprocess.Popen(
        argv, env=env, cwd=env["HOME"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=err, bufsize=0
    ) as child:
        def request():
            child.stdin.write(REQUEST)
            deadline = time.monotonic() + TIMEOUT
            result = bytearray()
            while len(result) < len(ANSWER):
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not select.select([child.stdout], [], [], remaining)[0]:
                    raise TimeoutError(f"{argv}: incomplete response")
                part = child.stdout.read(len(ANSWER) - len(result))
                if not part:
                    raise RuntimeError(f"{argv}: unexpected EOF")
                result.extend(part)
            return result

        try:
            yield request
            extra, _ = child.communicate(timeout=TIMEOUT)
            err.seek(0)
            check_end(argv, child.returncode, err.read())
            if extra:
                raise RuntimeError(f"{argv}: trailing stdout {extra[:80]!r}")
        finally:
            if child.poll() is None:
                child.kill()


def measure(calls, rng, runs, warmup):
    samples = {key: [] for key in calls}
    orders = []
    for i in range(-warmup, runs):
        order = list(calls)
        rng.shuffle(order)
        if i >= 0:
            orders.append(order)
        for key in order:
            start = time.perf_counter_ns()
            actual = calls[key]()
            elapsed = time.perf_counter_ns() - start
            if actual != ANSWER:
                raise RuntimeError(f"{key}: stdout {actual[:80]!r}, expected {ANSWER!r}")
            if i >= 0:
                samples[key].append(elapsed)
    return {
        "order": orders,
        "arms": {
            key: {"p50_ms": statistics.median(ns) / 1e6,
                  "p95_ms": sorted(ns)[math.ceil(0.95 * runs) - 1] / 1e6,
                  "samples_ns": ns}
            for key, ns in samples.items()
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gnu", type=Path, required=True)
    parser.add_argument("--rubash", type=Path, required=True)
    parser.add_argument("--runs", type=int, default=61)
    parser.add_argument("--seed", type=int, default=3232)
    args = parser.parse_args()
    if args.runs < 20:
        parser.error("at least 20 measured rounds required")
    rng = random.Random(args.seed)
    shells = {k: getattr(args, k).resolve(strict=True) for k in ("gnu", "rubash")}
    with tempfile.TemporaryDirectory() as home:
        env = {"HOME": home, "LC_ALL": "C", "PATH": "/usr/bin:/bin"}
        # Rubash deliberately shares the GNU banner, but adds a build stamp.
        versions = {k: once([exe, "--version"], env, b"").decode().splitlines()
                    for k, exe in shells.items()}
        if (not versions["gnu"][0].startswith("GNU bash, version 5.3.20(")
                or any(line.startswith("build:") for line in versions["gnu"])):
            parser.error("GNU Bash 5.3.20 required")
        stamp = versions["rubash"][-1]
        if not stamp.startswith("build: ") or not stamp.endswith("(release)"):
            parser.error("expected a Rubash release build")
        scripts = {"forward": SCRIPT, "direct": direct_control(Path(home) / "direct.sh")}
        hashes = {k: hashlib.sha256(p.read_bytes()).hexdigest()
                  for k, p in {**shells, **scripts}.items()}
        if hashes["gnu"] == hashes["rubash"]:
            parser.error("use two distinct executables")
        commands = {f"{k}/{mode}": [exe, script] for k, exe in shells.items()
                    for mode, script in scripts.items()}

        audit = once([*commands["gnu/forward"], "audit"], env)
        if hashlib.sha256(audit).hexdigest() != AUDIT_SHA256:
            raise RuntimeError("GNU argv trace changed")
        for key, cmd in commands.items():
            if once([*cmd, "audit"], env) != audit:
                raise RuntimeError(f"{key}: argc/argv bytes differ from GNU")
        report = {"gnu": versions["gnu"][0], "rubash": stamp,
                  "sha256": hashes, "audit_sha256": AUDIT_SHA256,
                  "affinity": sorted(os.sched_getaffinity(0)), "seed": args.seed,
                  "runs": args.runs, "warmup": WARMUP}
        cold = {key: lambda c=cmd: once(c, env) for key, cmd in commands.items()}
        report["cold"] = measure(cold, rng, args.runs, 0)
        with contextlib.ExitStack() as stack:
            live = {key: stack.enter_context(session(cmd, env)) for key, cmd in commands.items()}
            report["warm"] = measure(live, rng, args.runs, WARMUP)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
