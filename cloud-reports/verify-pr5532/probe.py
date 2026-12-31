#!/usr/bin/env python3
"""Run each adjacent script as s.sh and emit reversible byte literals."""

import argparse
import subprocess
import tempfile
from pathlib import Path


def probe(shell, script):
    with tempfile.TemporaryDirectory(prefix="pr5532-") as directory:
        Path(directory, "s.sh").write_bytes(script.read_bytes())
        result = subprocess.run(
            [shell, "s.sh"],
            cwd=directory,
            env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": "/home/x"},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=10,
        )
    return result.stdout, result.stderr, result.returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shell", type=Path, help="path to the executable under test")
    args = parser.parse_args()
    shell = args.shell.resolve(strict=True)
    for script in sorted(Path(__file__).resolve().parent.glob("*.sh")):
        print(script.stem, repr(probe(shell, script)), sep="\t")


if __name__ == "__main__":
    main()
