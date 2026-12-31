"""Run each case as a script file and print reversible JSON records."""

import argparse
import json
from pathlib import Path
import subprocess


def capture(shell, case):
    proc = subprocess.run(
        [shell, case.name],
        cwd=case.parent,
        env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"},
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=10,
    )
    # One code point per byte, including invalid UTF-8, NUL and final LFs.
    return {
        "stdout": proc.stdout.decode("latin-1"),
        "stderr": proc.stderr.decode("latin-1"),
        "status": proc.returncode,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shell", type=Path, help="path to the executable under test")
    shell = parser.parse_args().shell.resolve(strict=True)
    cases = sorted(Path(__file__).resolve().parent.glob("*.sh"))
    if not cases:
        parser.error("no probe scripts found")
    print(json.dumps({case.name: capture(shell, case) for case in cases}, indent=2))
