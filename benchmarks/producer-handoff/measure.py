#!/usr/bin/env python3
"""Time bounded consumers and verify the producer handoff on Linux."""
import argparse
from contextlib import contextmanager, ExitStack
import hashlib
import json
import math
import os
from pathlib import Path
import random
import select
import signal
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parent
LIMIT = 15
SAMPLES = 31
MAP = "d3737d2350c781640c205f5c8941ed475d7c8cbd:benchmarks/entry-costs/mapfile.sh"
FD = "04e413809e86e7095895fd51db6a262d12956134:benchmarks/shell-requests/dynamic-input.sh"


def expected(kind):
    lines = []
    for i in range(32):
        if kind == "map":
            lines.extend([f"callback 0 [build {i}] 0", f"callback 1 [job {i} ready] 1",
                          f"batch 2 [build {i}] [job {i} ready]"])
        else:
            lines.append(f"first [build {i}]")
        lines.append(f"producer {17 + i % 2}")
    return ("\n".join(lines) + "\n").encode()


def cases(directory, controls):
    for kind in ("map", "fd"):
        for mode in ("cold", "warm"):
            yield kind, mode, ROOT / "stream.sh", (kind + "\n").encode(), expected(kind)
    if controls:
        # Read the exact scripts from the local PR objects. No network access.
        def extract(spec):
            path = directory / Path(spec).name
            path.write_bytes(subprocess.check_output(["git", "show", spec], cwd=ROOT))
            return path

        source = extract(MAP)
        yield "5263", "cold", source, b"", b""
        loop = directory / "session.sh"
        loop.write_bytes(b"while IFS= read -r request; do\n" + source.read_bytes()
                         + b"printf 'ok\\n'\ndone\n")
        yield "5263", "warm", loop, b"go\n", b"ok\n"
        dynamic = extract(FD)
        for mode in ("cold", "warm"):
            yield "5266", mode, dynamic, b"stream\n", b"32 hi\n"


@contextmanager
def process(argv, cwd):
    env = {"LC_ALL": "C", "PATH": "/usr/bin:/bin", "HOME": str(cwd)}
    with tempfile.TemporaryFile() as err, subprocess.Popen(
        argv, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=err, bufsize=0, start_new_session=True,
    ) as child:
        try:
            yield child
            err.seek(0)
            diagnostic = err.read(256)
            if child.returncode != 0 or diagnostic:
                raise RuntimeError(f"{argv}: rc={child.returncode} stderr={diagnostic!r}")
        finally:
            if child.returncode is None:
                # A consumer that tries to drain to EOF can strand its producer.
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                child.wait()


def receive(child, request, size):
    deadline = time.monotonic() + LIMIT
    if child.stdin.write(request) != len(request):
        raise RuntimeError("short request write")
    response = bytearray()
    while len(response) < size:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([child.stdout], [], [], remaining)[0]:
            raise TimeoutError(f"no complete response after {LIMIT}s")
        data = child.stdout.read(size - len(response))
        if not data:
            raise EOFError("incomplete response")
        response.extend(data)
    return response


def measure(shells, script, request, reply, warm, rng):
    samples = {key: [] for key in shells}
    with ExitStack() as stack:
        commands = {}
        live = {}
        for key, shell in shells.items():
            cwd = Path(stack.enter_context(tempfile.TemporaryDirectory()))
            for gate in ("first.fifo", "accepted.fifo"):
                os.mkfifo(cwd / gate, 0o600)
            commands[key] = ([shell, script], cwd)
            if warm:
                live[key] = stack.enter_context(process(*commands[key]))

        # One untimed cold preflight or three warmups on the resident shell.
        for pair in range(-(3 if warm else 1), SAMPLES):
            for key in rng.sample(list(shells), len(shells)):
                start = time.perf_counter_ns()
                if warm:
                    output = receive(live[key], request, len(reply))
                else:
                    with process(*commands[key]) as child:
                        output, _ = child.communicate(request, timeout=LIMIT)
                elapsed = time.perf_counter_ns() - start
                if output != reply:
                    raise ValueError(f"{key} pair {pair}: unexpected stdout {output[:128]!r}")
                if pair >= 0:
                    samples[key].append(elapsed)
        for child in live.values():
            extra, _ = child.communicate(timeout=LIMIT)
            if extra:
                raise ValueError(f"trailing stdout: {extra[:128]!r}")

    return {k: {"ns": ns, "p50_ms": sorted(ns)[SAMPLES // 2] / 1e6,
                "p95_ms": sorted(ns)[math.ceil(.95 * SAMPLES) - 1] / 1e6}
            for k, ns in samples.items()}


def settings(timing=False):
    parser = argparse.ArgumentParser(description=__doc__ if timing else "Profile one streaming request")
    parser.add_argument("gnu", type=Path)
    parser.add_argument("rubash", type=Path)
    parser.add_argument("--revision", default="83db5d8587549a0a6efec1c15e0ab5c5b300298b",
                        help="expected full Rubash commit ID")
    if timing:
        parser.add_argument("--controls", action="store_true", help="include #5263 and #5266 from local git")
        parser.add_argument("--seed", type=int, default=3232)
    args = parser.parse_args()
    shells = {k: getattr(args, k).resolve(strict=True) for k in ("gnu", "rubash")}
    affinity = sorted(os.sched_getaffinity(0))
    if len(affinity) != 1:
        parser.error("pin one CPU with taskset -c CPU")
    if len(args.revision) != 40 or any(c not in "0123456789abcdef" for c in args.revision):
        parser.error("expected a full lowercase commit ID")
    result = {"cpu": affinity[0], "revision": args.revision, "builds": {}, "cases": {}}
    with tempfile.TemporaryDirectory() as tmp:
        for key, exe in shells.items():
            with process([exe, "--version"], Path(tmp)) as child:
                version, _ = child.communicate(timeout=LIMIT)
            if key == "gnu" and (not version.startswith(b"GNU bash, version 5.3.20(")
                                 or b"build:" in version):
                parser.error("GNU Bash 5.3.20 required")
            if key == "rubash":
                stamp = version.splitlines()[-1].split()
                if (len(stamp) != 3 or stamp[0] != b"build:" or stamp[2] != b"(release)"
                        or len(stamp[1]) < 7 or not args.revision.startswith(stamp[1].decode())):
                    parser.error("Rubash release stamp does not match the selected revision")
            result["builds"][key] = {"sha256": hashlib.sha256(exe.read_bytes()).hexdigest(),
                                     "version": version.decode().strip()}
    return shells, result, args


def main():
    shells, result, args = settings(timing=True)
    result["seed"] = args.seed
    rng = random.Random(args.seed)
    with tempfile.TemporaryDirectory() as tmp:
        for name, mode, script, request, reply in cases(Path(tmp), args.controls):
            row = measure(shells, script, request, reply, mode == "warm", rng)
            row["stdout_bytes"] = len(reply)
            row["stdout_sha256"] = hashlib.sha256(reply).hexdigest()
            result["cases"][f"{name}-{mode}"] = row
    print(json.dumps(result))


if __name__ == "__main__":
    main()
