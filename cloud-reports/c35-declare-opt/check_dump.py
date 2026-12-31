#!/usr/bin/env python3
"""Untimed output-volume and write-call checks for the full listing."""
import subprocess

from run import HERE, ROOT, SHELLS, environment, fingerprint

print("UNCALIBRATED", fingerprint(SHELLS["bash"])["version"])
for name, binary in SHELLS.items():
    command = [binary, HERE / "dump.sh"]
    options = dict(cwd=ROOT, env=environment("dump"), stdin=subprocess.DEVNULL,
                   stderr=subprocess.PIPE, timeout=60, check=True)
    output = subprocess.run(command, stdout=subprocess.PIPE, **options)
    if output.stderr:
        raise RuntimeError(output.stderr)
    print(name, len(output.stdout.splitlines()), "lines,",
          output.stdout.count(b"declare -x C35_"), "seeded lines")
    trace = subprocess.run(["strace", "-f", "-qq", "-c", "-e", "trace=write,writev", *command],
                           stdout=subprocess.DEVNULL, **options)
    # Ignore syscall timings, which include the effects of tracing.
    rows = [line.split() for line in trace.stderr.decode().splitlines()]
    counts = {row[-1]: int(row[3]) for row in rows if row and row[-1] in ("write", "writev")}
    if not counts:
        raise RuntimeError(trace.stderr)
    print(name, counts)
