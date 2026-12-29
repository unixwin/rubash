#!/usr/bin/env python3
"""Measure an eight-result variable lookup in small and large shell contexts.

Run on Linux with taskset -c CPU python3 benchmarks/variable-completion.py GNU RUBASH.
GNU must be the pinned Bash 5.3.20. Cold spans a new shell, setup, one response
and exit. Warm spans a request and its complete reply after setup and three
untimed requests. Keep both measurements separate. This tests compgen directly,
without a terminal, readline or a consumer application.
"""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time

REQUEST = b"PROJECT_OP\n"
MATCHES = [f"PROJECT_OPTION_{i:04d}" for i in range(8)]
EXPECTED = "".join(k + "\n" for k in MATCHES).encode()
LIMIT = 15


def workload(count):
    # The number of names outside the prefix is the only input difference.
    names = MATCHES + [f"BUILD_SETTING_{i:04d}" for i in range(count - len(MATCHES))]
    setup = "".join(k + "=local_value\n" for k in names)
    return (setup + """while IFS= read -r stem; do
    compgen -A variable -- "$stem" || exit 1
done
""").encode()


def cold(command, env):
    p = subprocess.run(command, env=env, input=REQUEST, capture_output=True, timeout=LIMIT)
    if p.returncode or p.stderr:
        raise RuntimeError(f"{command}: rc={p.returncode}, stderr={p.stderr[:160]!r}")
    return p.stdout


@contextlib.contextmanager
def session(command, env):
    with tempfile.TemporaryFile() as errors, subprocess.Popen(
        command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=errors, bufsize=0,
    ) as p:
        def request():
            deadline = time.monotonic() + LIMIT
            if p.stdin.write(REQUEST) != len(REQUEST):
                raise RuntimeError("short request")
            reply = bytearray()
            while len(reply) < len(EXPECTED):
                wait = deadline - time.monotonic()
                if wait <= 0 or not select.select([p.stdout], [], [], wait)[0]:
                    raise TimeoutError("incomplete variable list")
                chunk = p.stdout.read(len(EXPECTED) - len(reply))
                if not chunk:
                    raise EOFError("unexpected EOF")
                reply.extend(chunk)
            return reply

        try:
            yield request
            extra, _ = p.communicate(timeout=LIMIT)
            errors.seek(0)
            if extra or errors.read(1) or p.returncode:
                raise RuntimeError(f"{command}: trailing output, errors or nonzero exit")
        finally:
            if p.poll() is None:
                p.kill()


def measure(arms, warmup, reverse):
    order = list(arms)
    if reverse:
        order.reverse()
    samples = {name: [] for name in arms}
    for i in range(31 + warmup):
        for name in order:
            start = time.perf_counter_ns()
            output = arms[name]()
            ns = time.perf_counter_ns() - start
            if output != EXPECTED:
                raise ValueError(f"{name}: wrong completion list {output[:80]!r}")
            if i >= warmup:
                samples[name].append(ns)
        order.reverse()
    # Nearest rank for 31 values is sample 16 (p50) and 30 (p95).
    return {k: {"ns": v, "p50_ms": sorted(v)[15] / 1e6, "p95_ms": sorted(v)[29] / 1e6}
            for k, v in samples.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("gnu", type=Path)
    parser.add_argument("rubash", type=Path)
    parser.add_argument("--reverse", action="store_true", help="reverse size and initial arm order")
    args = parser.parse_args()
    shells = {"gnu": args.gnu.resolve(strict=True), "rubash": args.rubash.resolve(strict=True)}
    hashes = {k: hashlib.sha256(v.read_bytes()).hexdigest() for k, v in shells.items()}
    if hashes["gnu"] == hashes["rubash"]:
        parser.error("supply two different shell builds")
    result = {"sha256": hashes, "affinity": sorted(os.sched_getaffinity(0)),
              "reverse": args.reverse, "reply_sha256": hashlib.sha256(EXPECTED).hexdigest()}
    with tempfile.TemporaryDirectory() as tmp:
        env = {"PATH": "/usr/bin:/bin", "HOME": tmp, "LC_ALL": "C"}
        version = subprocess.check_output([shells["gnu"], "--version"], env=env, timeout=LIMIT)
        if (not version.startswith(b"GNU bash, version 5.3.20(")
                or any(line.startswith(b"build:") for line in version.splitlines())):
            parser.error("expected GNU Bash 5.3.20")
        rubash = subprocess.check_output([shells["rubash"], "--version"], env=env, timeout=LIMIT)
        stamp = rubash.splitlines()[-1].split() if rubash else []
        if len(stamp) != 3 or stamp[0] != b"build:" or stamp[2] != b"(release)":
            parser.error("expected a Rubash release build")
        script = Path(tmp) / "query.sh"
        for count in ((2048, 64) if args.reverse else (64, 2048)):
            script.write_bytes(workload(count))
            commands = {k: [v, script] for k, v in shells.items()}
            once = {k: lambda cmd=cmd: cold(cmd, env) for k, cmd in commands.items()}
            row = {"fixture_sha256": hashlib.sha256(script.read_bytes()).hexdigest(),
                   "cold": measure(once, 0, args.reverse)}
            with contextlib.ExitStack() as stack:
                live = {k: stack.enter_context(session(cmd, env)) for k, cmd in commands.items()}
                row["warm"] = measure(live, 3, args.reverse)
            result[str(count)] = row
    print(json.dumps(result))


if __name__ == "__main__":
    main()
