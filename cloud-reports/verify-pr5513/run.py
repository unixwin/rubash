#!/usr/bin/env python3
"""Run each sibling .sh as a file in a clean shell and emit lossless JSON."""
import argparse
import json
from pathlib import Path
import subprocess

HERE = Path(__file__).resolve().parent


def run(shell, case):
    result = subprocess.run(
        [shell, case.name],
        cwd=HERE,
        env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"},
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=10,
        start_new_session=True,
    )
    # Latin-1 maps each byte to the same code point. No newline conversion.
    return {
        "stdout": result.stdout.decode("latin-1"),
        "stderr": result.stderr.decode("latin-1"),
        "status": result.returncode,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shell", type=Path, help="path to the built shell")
    args = parser.parse_args()
    shell = args.shell.resolve(strict=True)
    cases = sorted(HERE.glob("*.sh"))
    if not cases:
        parser.error("no probe scripts found")
    print(json.dumps({case.stem: run(shell, case) for case in cases}, indent=2))


if __name__ == "__main__":
    main()
