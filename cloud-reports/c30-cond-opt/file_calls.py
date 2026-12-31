#!/usr/bin/env python3
"""Count Linux metadata calls to the fixture files or directory, outside timing."""
import re
import subprocess
import tempfile
from collections import Counter
from pathlib import Path

from run import BASH, RUBASH, TARGET, UNROLL, prepare, validate


def trace(directory, shell, case, loops):
    log = directory / "calls.txt"
    command = ["strace", "-f", "-qq", "-e", "trace=%%stat", "-o", log,
               shell, "--noprofile", "--norc", f"{case}.sh", str(loops)]
    env = {"LC_ALL": "C", "PATH": "/usr/bin:/bin", "HOME": str(directory)}
    p = subprocess.run(command, cwd=directory, env=env, stdin=subprocess.DEVNULL,
                       capture_output=True, timeout=30)
    validate(case, loops, p.returncode, p.stdout, p.stderr)
    files = {"old.dat", "new.dat", "link.dat"}
    counts = Counter()
    for line in log.read_text().splitlines():
        match = re.search(r'\b(\w+)\([^"]*"([^"]+)"', line)
        if not match:
            continue
        syscall, name = match.groups()
        if name == str(directory):
            counts[syscall, "cwd"] += 1
        elif name in files:
            counts[syscall, "relative"] += 1
        elif Path(name).parent == directory and Path(name).name in files:
            counts[syscall, "absolute"] += 1
    return counts


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=TARGET, prefix="c30-") as tmp:
        directory = Path(tmp)
        prepare(directory)
        version = subprocess.check_output([BASH, "--version"], text=True).splitlines()[0]
        print("UNCALIBRATED " + version)
        print("shell case tests syscall path count")
        for shell in (RUBASH, BASH):
            for case in ("newer", "older", "same", "absolute"):
                # Remove startup probes by differencing two nonempty runs.
                delta = trace(directory, shell, case, 200)
                delta.subtract(trace(directory, shell, case, 100))
                for (syscall, path), count in sorted(delta.items()):
                    if count:
                        print(shell.name, case, 100 * UNROLL, syscall, path, count)
