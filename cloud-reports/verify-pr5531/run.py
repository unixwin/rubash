#!/usr/bin/env python3
"""Run each sibling shell script as a file. Emit one lossless JSON row per case."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile


def probe(shell, script):
    with tempfile.TemporaryDirectory(prefix="heredoc-") as work:
        # Use the same name in diagnostics on every run.
        Path(work, "case.sh").write_bytes(script.read_bytes())
        result = subprocess.run(
            [shell, "case.sh"],
            cwd=work,
            env={"LC_ALL": "C", "HOME": "/home/x", "PATH": "/usr/bin:/bin"},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=5,
        )
    # Latin-1 is a reversible byte mapping. JSON escapes all non-ASCII bytes.
    return {
        "case": script.stem,
        "stdout": result.stdout.decode("latin-1"),
        "stderr": result.stderr.decode("latin-1"),
        "exit": result.returncode,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shell", type=Path, help="path to the executable under test")
    binary = parser.parse_args().shell.resolve(strict=True)
    for script in sorted(Path(__file__).resolve().parent.glob("*.sh")):
        print(json.dumps(probe(binary, script), ensure_ascii=True))
