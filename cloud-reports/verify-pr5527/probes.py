"""Run from the repository root after cargo build --bin rubash."""
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory
import sys

binary = Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/rubash").resolve()
cases = {
    "output": ': {v}>$u',
    "append": 'exec {log}>>$u',
    "input": '{ :; } {src}<$u',
    "readwrite": "sp='p q'; echo {rw}<>$sp",
    "force": "sp='p q'; : {dest}>|$sp",
    "protect": 'set -C; echo keep >a; : {out}>a',
    "persistent": 'set -C; echo keep >a; exec {fd}>a',
    "group": 'set -C; echo keep >a; { :; } {x}>a',
    "quoted": """sp='p q'; exec {w}>"$sp"; echo ok >&$w; exec {w}>&-; cat "$sp" """.strip(),
    "missing": ': {rd}<absent',
    "numeric": 'set -C; echo keep >a; : 7>a',
    "override": 'set -C; echo keep >a; exec {z}>|a; echo new >&$z; cat a',
}
for name, script in cases.items():
    with TemporaryDirectory() as cwd:
        result = run([binary, "-c", script, "sh"], cwd=cwd, capture_output=True,
                     env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"}, timeout=5)
        files = {p.name: p.read_bytes() for p in sorted(Path(cwd).iterdir())}
        print(name, repr(script), result.returncode, repr(result.stdout),
              repr(result.stderr), files, sep="\t")
