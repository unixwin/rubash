"""Run from anywhere with one shell executable as the argument."""
import os
from pathlib import Path
import subprocess
import sys

for path in sorted(Path(__file__).parent.glob("*.sh")):
    result = subprocess.run([sys.argv[1], path], capture_output=True,
                            env={"PATH": "/usr/bin:/bin", "HOME": "/home/x",
                                 "LC_ALL": "C"}, timeout=10)
    print(path.stem, repr((result.stdout, result.stderr, result.returncode)))
