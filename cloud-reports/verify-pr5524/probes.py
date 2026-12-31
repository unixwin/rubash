#!/usr/bin/env python3
"""Run the PR 5524 script files with one shell. Emit reversible JSON Lines."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile


# Each line is run alone as probe.sh, including the final LF.
CASES = {
    # Failed compound appends.
    "A01": "{ :; } >>dir",
    "A02": "for i in 1; do :; done >>dir",
    "A03": "if :; then :; fi >>dir",
    "A04": "{ :; } &>>dir",
    "A05": "f() { :; }; f >>dir",
    "A06": "while false; do :; done >>dir",
    "A07": "case x in x) echo ran ;; esac 7>>dir",
    "A08": "p='two words'; { echo ran; } >>\"$p\"",
    "A09": "{ : >ran; } >>missing/log",
    "A10": "{ :; } &>>seed/log",
    "A11": "{ echo ran; } 2>>dir",
    "A12": "{ echo ran; } >>dir || printf 'caught=%s\\n' \"$?\"",
    # Other redirections, successful writes and restoration.
    "N01": "echo ran >>dir",
    "N02": "{ echo ran; } >dir",
    "N03": "{ echo ran; } >&dir",
    "N04": "set -C; { echo ran; } >seed",
    "N05": "set -C; { echo added; } >>seed; echo outside",
    "N06": "{ echo out; echo err >&2; } &>>seed; echo restored >&2",
    "N07": "exec 6>>seed; { echo via-alias; } >>/dev/fd/6",
    "N08": "exec 6<dir; { echo ran; } >>/dev/fd/6",
    "N09": "p='one two'; { echo ran; } >>$p",
    # An invalid service fails during lookup, before any connection.
    "S01": "{ :; } >>/dev/tcp/127.0.0.1/notaport",
    "S02": "{ :; } &>>/dev/udp/127.0.0.1/notaport",
    "S03": "exec 3>>/dev/tcp/127.0.0.1/notaport",
    "S04": "exec {fd}>>/dev/udp/127.0.0.1/notaport",
    "S05": "exec 3<>/dev/tcp/127.0.0.1/notaport",
    "S06": ": >>/dev/tcp/127.0.0.1/notaport",
    # TCP port zero on loopback passes service lookup and fails at connect.
    "C01": "{ :; } >>/dev/tcp/127.0.0.1/0",
    "C02": "{ :; } >&/dev/tcp/127.0.0.1/0",
    "C03": "exec 3>>/dev/tcp/127.0.0.1/0",
    "C04": "exec 3>/dev/tcp/127.0.0.1/0",
    "C05": "exec {fd}>>/dev/tcp/127.0.0.1/0",
}


def files(root):
    return {
        str(p.relative_to(root)): p.read_bytes().decode("latin1")
        for p in sorted(root.rglob("*"))
        if p.is_file()
    }


def run(shell, script):
    with tempfile.TemporaryDirectory(prefix="pr5524-") as tmp:
        root = Path(tmp)
        (root / "dir").mkdir()
        (root / "two words").mkdir()
        (root / "seed").write_bytes(b"prefix\n")
        (root / "probe.sh").write_bytes(script.encode("ascii"))
        before = files(root)
        result = subprocess.run(
            [shell, "probe.sh"],
            cwd=root,
            env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": tmp},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=10,
        )
        after = files(root)
        # Latin-1 maps each byte to the same code point. No text-mode reads
        # or newline conversion. A missing file after the run becomes null.
        return {
            "status": result.returncode,
            "stdout": result.stdout.decode("latin1"),
            "stderr": result.stderr.decode("latin1"),
            "changed_files": {
                p: after.get(p)
                for p in sorted(before.keys() | after.keys())
                if before.get(p) != after.get(p)
            },
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shell", type=Path, help="path to the binary to execute")
    args = parser.parse_args()
    shell = args.shell.resolve(strict=True)
    for name, line in CASES.items():
        script = line + "\n"
        row = {"id": name, "script": script, **run(shell, script)}
        print(json.dumps(row, ensure_ascii=True), flush=True)


if __name__ == "__main__":
    main()
