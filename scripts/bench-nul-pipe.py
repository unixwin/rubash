#!/usr/bin/env python3
"""Time a file-list consumer with a real stdin pipe, never a regular file.

Cold means a fresh process, including start and exit, with no OS cache flush.
Warm means another identical list in the same process after one untimed list.
All durations include the parent's pipe transfers. Use the same CPU policy,
machine and workload for both builds. No command text comes from the input.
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

# Unambiguous end-of-list marker: a file name cannot be empty.
PROGRAM = b"""count=0
bytes=0
while IFS= read -r -d '' entry; do
    if [[ -z $entry ]]; then
        printf '%s %s\\n' "$count" "$bytes"
        count=0
        bytes=0
    else
        (( count += 1, bytes += ${#entry} ))
    fi
done
"""
RECORDS = [b"tree/%04d/sub dir/" % i + b"a" * (i % 48) + b".txt" for i in range(256)]
DATA = b"\x00".join(RECORDS) + b"\x00\x00"
EXPECTED = b"%d %d\n" % (len(RECORDS), sum(map(len, RECORDS)))


def report(samples):
    times = sorted(samples)
    return {f"p{p}_ms": times[math.ceil(len(times)*p/100)-1] / 1e6 for p in (50, 95)}


def check(actual, expected):
    if actual != (0, expected, b""):
        raise RuntimeError(f"unexpected status, stdout or stderr: {actual!r}")


def send_list(p, timeout):
    # An implementation which buffers until EOF must fail with a deadline.
    limit = time.monotonic() + timeout
    view = memoryview(DATA)
    while view:
        if not select.select([], [p.stdin], [], max(0, limit - time.monotonic()))[1]:
            raise TimeoutError("stdin pipe stalled")
        view = view[os.write(p.stdin.fileno(), view[:4096]):]
    buf = bytearray()
    while len(buf) < len(EXPECTED):
        if not select.select([p.stdout], [], [], max(0, limit - time.monotonic()))[0]:
            raise TimeoutError("no summary before EOF")
        chunk = os.read(p.stdout.fileno(), len(EXPECTED) - len(buf))
        if not chunk:
            break
        buf += chunk
    if buf != EXPECTED:
        raise RuntimeError(f"summary mismatch: {buf!r}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rubash", type=Path)
    parser.add_argument("gnu", type=Path, help="GNU Bash 5.3.20")
    parser.add_argument("--runs", type=int, default=31)
    parser.add_argument("--timeout", type=float, default=10)
    args = parser.parse_args()
    if args.runs < 20 or args.timeout <= 0:
        parser.error("at least 20 samples and a positive timeout are required")
    data = {"records": len(RECORDS), "bytes": len(DATA),
            "sha256": hashlib.sha256(DATA).hexdigest(), "runs": args.runs,
            "expected": EXPECTED.decode("ascii")}
    with tempfile.TemporaryDirectory() as tmp:
        script = Path(tmp) / "consume.sh"
        script.write_bytes(PROGRAM)
        env = {"HOME": tmp, "LC_ALL": "C", "PATH": "/usr/bin:/bin"}
        shells = {"gnu": args.gnu.resolve(strict=True), "rubash": args.rubash.resolve(strict=True)}
        for name, shell in shells.items():
            data[name] = {"binary": hashlib.sha256(shell.read_bytes()).hexdigest(),
                          "cold": [], "warm": []}
        if not subprocess.check_output([shells["gnu"], "--version"], env=env, timeout=args.timeout).startswith(b"GNU bash, version 5.3.20("):
            parser.error("expected GNU Bash 5.3.20")
        # Alternate the starting order so neither executable always goes first.
        names = list(shells)
        for i in range(args.runs):
            for name in names:
                start = time.perf_counter_ns()
                p = subprocess.run([shells[name], script], input=DATA, env=env, cwd=tmp,
                                   capture_output=True, timeout=args.timeout)
                elapsed = time.perf_counter_ns() - start
                check((p.returncode, p.stdout, p.stderr), EXPECTED)
                data[name]["cold"].append(elapsed)
            names.reverse()
        jobs = {}
        try:
            for name in names:
                jobs[name] = subprocess.Popen([shells[name], script], cwd=tmp, env=env,
                                              stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                              stderr=subprocess.PIPE, bufsize=0)
                send_list(jobs[name], args.timeout)
            for i in range(args.runs):
                for name in names:
                    start = time.perf_counter_ns()
                    send_list(jobs[name], args.timeout)
                    data[name]["warm"].append(time.perf_counter_ns() - start)
                names.reverse()
            for p in jobs.values():
                out, err = p.communicate(timeout=args.timeout)
                check((p.returncode, out, err), b"")
        finally:
            for p in jobs.values():
                if p.poll() is None:
                    p.kill()
                    p.wait()
        for name in names:
            for mode in ("cold", "warm"):
                series = data[name].pop(mode)
                data[name][mode] = {**report(series), "samples_ns": series}
    print(json.dumps(data, sort_keys=True))


if __name__ == "__main__":
    main()
