#!/usr/bin/env python3
"""Run each probe as a file, emitting lossless byte literals and exit status."""

import argparse
import subprocess
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shell", type=Path, help="path to the built shell")
    shell = parser.parse_args().shell.resolve(strict=True)
    directory = Path(__file__).resolve().parent
    for script in sorted(directory.glob("[0-9][0-9]-*.sh")):
        result = subprocess.run(
            [shell, script.name],
            cwd=directory,
            env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=5,
        )
        print(
            script.name,
            repr(result.stdout),
            repr(result.stderr),
            result.returncode,
            sep="\t",
            flush=True,
        )


if __name__ == "__main__":
    main()
