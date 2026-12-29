#!/usr/bin/env python3
"""Run fixed shell workloads on Linux. Each arm gets the same script bytes.

Cold includes fresh process startup and exit. Warm is one request/response
on a live pipe after three untimed requests, including the pipe handshake.
Pin the parent to a quiet CPU. Each shell inherits its CPU affinity.
The file mapfile.sh is the N=32 hotloop.mapfile_c script from the generator
at unixwin/shellbench@815d1de3606dc122fe016c3839fff72a74c1d482. Its cold
measurement preserves the original bytes. The warm wrapper adds an ack.
"""
import argparse
import contextlib
import hashlib
import json
import math
import os
from pathlib import Path
import select
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parent
CASES = {
    "ny": ("timestamps.sh", ["ny"], "45fb3fb56b20b6ddcc9d1b36ff80a87f805e1e143033a66e81288d65d8858586"),
    "utc": ("timestamps.sh", ["utc"], "eb594a331cabc121c93daa186c6d2d92d199e20c151045031d196b70d84e39df"),
    "classify": ("classify.sh", [], "0fd26aaf1266fdd5c46aca034b0b017ed58c7abead5631da2c215370f0b1654d"),
    "mapfile": ("mapfile.sh", [], hashlib.sha256(b"").hexdigest()),
}
REQUEST = b"go\n"
TIMEOUT = 15


def cold(argv, env, data):
    run = subprocess.run(argv, input=data, env=env, capture_output=True, timeout=TIMEOUT)
    if run.returncode or run.stderr:
        raise RuntimeError(f"{argv} returned {run.returncode} with {run.stderr[:160]!r}")
    return run.stdout


@contextlib.contextmanager
def live(argv, env, size):
    with tempfile.TemporaryFile() as err, subprocess.Popen(
        argv, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err, bufsize=0
    ) as proc:
        def ask():
            proc.stdin.write(REQUEST)
            stop = time.monotonic() + TIMEOUT
            result = bytearray()
            while len(result) < size:
                if not select.select([proc.stdout], [], [], max(0, stop - time.monotonic()))[0]:
                    raise TimeoutError(f"{argv}: incomplete response")
                chunk = proc.stdout.read(size - len(result))
                if not chunk:
                    raise RuntimeError(f"{argv}: early EOF")
                result.extend(chunk)
            return result
        try:
            yield ask
            trailing, _ = proc.communicate(timeout=TIMEOUT)
            err.seek(0)
            if proc.returncode or trailing or err.read():
                raise RuntimeError(f"{argv}: unexpected output or status on exit")
        finally:
            if proc.poll() is None:
                proc.kill()


def measure(arms, expected, warmup, runs):
    samples = {key: [] for key in arms}
    order = list(arms)
    for i in range(warmup + runs):
        for key in order:
            start = time.perf_counter_ns()
            actual = arms[key]()
            ns = time.perf_counter_ns() - start
            if actual != expected:
                raise RuntimeError(f"{key}: stdout mismatch, got {len(actual)} bytes")
            if i >= warmup:
                samples[key].append(ns)
        order.reverse()
    return {k: {"p50_ms": sorted(v)[math.ceil(.5*runs)-1]/1e6,
                "p95_ms": sorted(v)[math.ceil(.95*runs)-1]/1e6,
                "ns": v} for k, v in samples.items()}


def verify_mapfile(shells, env, home):
    # Observe every callback and completed array outside the timed workload.
    source = (ROOT / "mapfile.sh").read_bytes()
    probe = source.replace(b"mcb() { :; }", b"""mcb() { printf 'cb:%s:%s\\n' "$1" "$2"; }""", 1)
    probe = probe.replace(b"\ndone\n", b""" || exit "$?"
printf 'array:%s\\n' "${#ma[@]}"
printf '<%s>\\n' "${ma[@]}"
done
""", 1)
    script = Path(home) / "verify-mapfile.sh"
    script.write_bytes(probe)
    expected = b"cb:0:a\ncb:1:b\ncb:2:c\narray:3\n<a>\n<b>\n<c>\n" * 32
    for name, exe in shells.items():
        if cold([exe, script], env, b"") != expected:
            raise RuntimeError(f"{name}: mapfile callback or array mismatch")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("gnu", type=Path)
    parser.add_argument("rubash", type=Path)
    parser.add_argument("--runs", type=int, default=31)
    args = parser.parse_args()
    if args.runs < 20:
        parser.error("at least 20 samples are required")
    shells = {k: getattr(args, k).resolve(strict=True) for k in ("gnu", "rubash")}
    hashes = {k: hashlib.sha256(v.read_bytes()).hexdigest() for k, v in shells.items()}
    if len(set(hashes.values())) != 2:
        parser.error("provide distinct executables")
    with tempfile.TemporaryDirectory() as home:
        env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": home}
        if not cold([shells["gnu"], "--version"], env, b"").startswith(b"GNU bash, version 5.3.20("):
            parser.error("GNU Bash 5.3.20 required")
        verify_mapfile(shells, env, home)
        report = {"binaries": hashes, "affinity": sorted(os.sched_getaffinity(0))}
        for name, (filename, flags, digest) in CASES.items():
            script = ROOT / filename
            data = b"" if name == "mapfile" else REQUEST
            once = {k: lambda exe=v: cold([exe, script, *flags], env, data)
                    for k, v in shells.items()}
            expected = once["gnu"]()
            if hashlib.sha256(expected).hexdigest() != digest:
                raise RuntimeError(f"{name}: reference bytes changed")
            score = report[name] = {"cold": measure(once, expected, 0, args.runs)}
            if name == "mapfile":
                # Completion is observable. The original workload discards the array.
                loop = Path(home) / "session.sh"
                loop.write_bytes(b"while IFS= read -r request; do\n" + script.read_bytes()
                                 + b"printf 'ok\\n'\ndone\n")
                expected = b"ok\n"
            else:
                loop = script
            with contextlib.ExitStack() as stack:
                active = {k: stack.enter_context(live([exe, loop, *flags], env, len(expected)))
                          for k, exe in shells.items()}
                score["warm"] = measure(active, expected, 3, args.runs)
    print(json.dumps(report))


if __name__ == "__main__":
    main()
