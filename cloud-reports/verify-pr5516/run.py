"""Capture each sibling script as bytes, without starting an intervening shell."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def run(shell, script):
    with tempfile.TemporaryDirectory() as work:
        path = Path(work) / script.name
        path.write_bytes(script.read_bytes())
        p = subprocess.run(
            [shell, script.name],
            cwd=work,
            env={"LC_ALL": "C", "PATH": "/usr/bin:/bin", "HOME": work},
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            start_new_session=True,
            timeout=10,
        )
    # Latin-1 maps each octet to the same code point. JSON escapes control bytes.
    return {
        "stdout": p.stdout.decode("latin-1"),
        "stderr": p.stderr.decode("latin-1"),
        "status": p.returncode,  # Negative if the outer process died by signal.
    }


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: python3 run.py PATH_TO_SHELL")
    binary = Path(sys.argv[1]).resolve(strict=True)
    scripts = sorted(Path(__file__).resolve().parent.glob("*.sh"))
    results = {script.stem: run(binary, script) for script in scripts}
    print(json.dumps(results, ensure_ascii=True, indent=2))
