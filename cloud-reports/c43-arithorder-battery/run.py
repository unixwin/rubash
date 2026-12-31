"""Replay the C43 file probes and reductions. Write a byte-preserving TSV to stdout."""
import csv
from pathlib import Path
import subprocess
import sys


ROOT = Path(__file__).resolve().parent
RUBASH = ROOT.parents[1] / "target/debug/rubash"
BASH = Path("/usr/bin/bash")
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": "/nonexistent"}


def capture(shell, script):
    p = subprocess.run([shell, script.name], cwd=script.parent, env=ENV,
                       stdin=subprocess.DEVNULL, capture_output=True, timeout=5)
    if p.returncode < 0:
        raise RuntimeError(f"{shell} terminated by signal {-p.returncode} on {script}")
    return p.returncode, p.stdout, p.stderr


def version(shell):
    return subprocess.check_output([shell, "--version"], env=ENV).splitlines()[0].decode()


def main():
    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    reference = f"UNCALIBRATED {BASH} {version(BASH)}"
    writer.writerow(["file", "verdict", "rubash_status", "rubash_stdout_hex",
                     "rubash_stderr_hex", "bash_status", "bash_stdout_hex", "bash_stderr_hex",
                     "reference"])
    for directory in ("probes", "min"):
        for path in sorted((ROOT / directory).glob("*.sh")):
            r = capture(RUBASH, path)
            b = capture(BASH, path)
            writer.writerow([path.relative_to(ROOT), "MATCH" if r == b else "DIFFERENCE",
                             r[0], r[1].hex(), r[2].hex(), b[0], b[1].hex(), b[2].hex(),
                             reference])


if __name__ == "__main__":
    main()
