#!/usr/bin/env python3
"""Run LF script files under one built Rubash. Compare the two stdout logs with diff."""
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

FIXTURES = {
    "a": b"X\n\n",
    "b": b"\nY\tZ\ntail",
    "raw": b"\x00\x1f\t\x7f\x80\x89\x8a\xff\r\nQ",
    "-n": b"dash\n",
    ">": b"gt\n",
    "*.txt": b"star\n",
    "other.txt": b"not literal\n",
}
# Each tuple contains a script and, optionally, the inherited stdin payload.
CASES = {
    "P1": ("cat -nbE b",),
    "P2": ("cat -bnE b",),
    "P3": ("cat a -ns b",),
    "P4": ("cat --number --show-t b",),
    "P5": ("cat -A raw",),
    "P6": ("cat a --show-",),
    "P7": ("cat a -uZ",),
    "P8": ("cat -TE -- -n b",),
    "P9": (r"printf 'x\n\n\ny\t' | cat -nsA",),
    "N1": ("cat -u raw",),
    "N2": ("cat -E '>' '*.txt'",),
    "N3": ("cat -n a - b <<'END'\nmid\nEND",),
    "N4": ("cat -E missing a",),
    "N5": ("cat -nE - -", b"x\ny"),
}


def run(binary, case, script, stdin=b""):
    with tempfile.TemporaryDirectory(dir=binary.parent.parent) as tmp:
        root = Path(tmp)
        for name, payload in FIXTURES.items():
            (root / name).write_bytes(payload)
        (root / "case.sh").write_bytes((script + "\n").encode())
        env = {"HOME": tmp, "LC_ALL": "C", "PATH": "/usr/bin:/bin"}

        def invoke(*prefix):
            p = subprocess.run([*prefix, binary, "case.sh"], env=env, cwd=root,
                               input=stdin, capture_output=True, timeout=10)
            return p.stdout, p.stderr, p.returncode

        result = invoke()
        traced = invoke(shutil.which("strace"), "-f", "-qq", "-s", "4096",
                        "-e", "trace=execve,execveat", "-o", "trace")
        trace = (root / "trace").read_text()
        execs = [line for line in trace.splitlines() if re.search(r"\bexecve(at)?\(", line)]
        assert len(execs) == 1 and str(binary) in execs[0], (case, trace)
        assert result == traced and result[2] >= 0, (case, result, traced)
        print(case, *result)


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    for case, args in CASES.items():
        run(binary, case, *args)
