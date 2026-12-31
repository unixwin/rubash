#!/usr/bin/env python3
"""Run each adjacent script as s.sh and emit reversible byte literals."""

import argparse
import re
import subprocess
import tempfile
from pathlib import Path


def probe(shell, source):
    with tempfile.TemporaryDirectory(prefix="pr5532-") as directory:
        Path(directory, "s.sh").write_bytes(source)
        result = subprocess.run(
            [shell, "s.sh"],
            cwd=directory,
            env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": "/home/x"},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=10,
        )
    return result.stdout, result.stderr, result.returncode


def check_fixtures(shell, path):
    """Replay the literal check() arguments in the PR's Rust test file."""
    source = path.read_bytes()
    cases = re.findall(
        rb'check\(\s+"(h11_\w+)",\s+r##"(.*?)"##,\s+(\d+),'
        rb'\s+r##"(.*?)"##,\s+r##"(.*?)"##,\s+\);',
        source,
        re.DOTALL,
    )
    if not cases or len(cases) != source.count(b"#[test]"):
        raise ValueError(f"Cannot read all test cases from {path}")
    passed = 0
    for name, script, status, stdout, stderr in cases:
        actual = probe(shell, script)
        matches = actual == (stdout, stderr, int(status))
        passed += matches
        print(name.decode(), "ok" if matches else "FAILED", repr(actual), sep="\t")
    print(f"{passed} passed, {len(cases) - passed} failed")
    return int(passed != len(cases))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shell", type=Path, help="path to the executable under test")
    parser.add_argument(
        "--fixtures", type=Path,
        help="instead replay and check the PR's heredoc_unterminated_brace.rs",
    )
    args = parser.parse_args()
    shell = args.shell.resolve(strict=True)
    if args.fixtures:
        return check_fixtures(shell, args.fixtures)
    for script in sorted(Path(__file__).resolve().parent.glob("*.sh")):
        print(script.stem, repr(probe(shell, script.read_bytes())), sep="\t")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
