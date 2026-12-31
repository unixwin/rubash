"""Run from the repository root on Linux after cargo build --bin rubash."""
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory
import re

binary = Path("target/debug/rubash").resolve()
cases = ["set -C; ((1)) " + op for op in
         [">a", "2>a", "3>a", "&>a", ">&a", "7>a", ">a 2>b", ">'&a'"]]
cases += [
    "{ :; } >>dir",
    "((1)) >>dir",
    "echo keep >a; set -C; ((1)) >a",
    "echo keep >a; set -C; ((1)) >|a",
    "echo keep >a; set -C; ((0)) >>a",
    "((1/0)) 2>a; echo restored >&2",
    "set -C; ((x=4)) >a 2>&1; echo $x",
    "set -C; ((1)) >a >a",
    "((1)) >a",
]
for i, script in enumerate(cases, 1):
    with TemporaryDirectory() as tmp, TemporaryDirectory() as logs:
        root = Path(tmp)
        (root / "dir").mkdir()
        trace = Path(logs) / "opens"
        args = [binary, "-c", script, "sh"]
        result = run(args, cwd=root, capture_output=True, timeout=10)
        files = {p.name:p.read_bytes() for p in sorted(root.iterdir()) if p.is_file()}
        for name in files:
            (root / name).unlink()
        traced = run(["strace", "-f", "-e", "trace=open,openat,openat2", "-o", trace,
                      *args], cwd=root, capture_output=True, timeout=10)
        assert (result.stdout, result.stderr, result.returncode) == (
            traced.stdout, traced.stderr, traced.returncode), traced
        opens = re.findall(r'"(&?a|b|dir)".*?= (-?\d+)', trace.read_text().replace(str(root) + "/", ""))
        events = " ".join(name + ("!" if fd.startswith("-") else "+") for name, fd in opens)
        row = [str(i), script, repr(result.stdout), repr(result.stderr),
               str(result.returncode), repr(files), events]
        print("| " + " | ".join("`" + s.replace("|", "\\|") + "`" for s in row) + " |")
