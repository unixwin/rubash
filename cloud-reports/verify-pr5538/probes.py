#!/usr/bin/env python3
"""Record exact byte strings from shell files. Fail on drift across runs or builds."""
import argparse
import csv
import subprocess
import sys
import tempfile
from pathlib import Path

PROBES = {
    "bare": "jobs",
    "long": "jobs -l",
    "pid": "jobs -p",
    "running": "jobs -r",
    "stopped": "jobs -s",
    "changed": "jobs -n",
    "cluster": "jobs -lr",
    "split": "jobs -ln -pr -s",
    "invalid": "jobs -lz",
    "missing": "jobs %99",
    "execute": "jobs -x echo ok",
    "endopts": "jobs --",
    "devnull": "jobs >/dev/null",
    "live": """sleep 5 </dev/null >/dev/null 2>&1 & p=$!
jobs -rp >pid
rc=$?
read -r found <pid
[[ $found == "$p" ]] && printf 'found\\n'
kill "$p" && wait "$p" 2>/dev/null
exit "$rc" """,
    "reaped": "true & p=$!; wait \"$p\"; jobs -lp",
    "via_args": 'set -- -nn -pl -sr; builtin jobs "$@"',
    "shadow": """jobs() { echo shadow; }
jobs -p
command jobs -p
builtin jobs -p""",
    "errexit": "set -e; false || jobs -ns; printf 'continued\\n'",
    "pipeline": """set -o pipefail
jobs -n | read -r ignored
printf '%s\\n' "${PIPESTATUS[*]}" """,
    "subshell": """sleep 5 </dev/null >/dev/null 2>&1 & p=$!
(jobs -lp; echo child)
kill "$p" && wait "$p" 2>/dev/null
jobs -lp""",
    "truncate": "printf seed >out; jobs -ln >out",
    "append": "printf seed >out; jobs -rp >>out",
    "noclobber": "printf seed >out; set -C; jobs -p >out",
    "bad_sink": "jobs -nl >missing/out",
    "closed": "jobs -rs >&-",
    "bad_form": "jobs -lx echo unreachable",
    "x_first": "jobs -xl printf 'ok\\n'",
    "after_end": "jobs -p -- -r",
    "bare_dash": "jobs -",
    "empty_arg": "jobs -l ''",
    "help": "jobs --help",
    "retired": """sleep 0.02 &
sleep 0.2
jobs
jobs -ln
wait %1""",
    "coproc_eof": """coproc C { printf 'data\\n'; }
p=$!
read -r first <&"${C[0]}"
printf 'read=%s:%s\\n' "$?" "$first"
wait "$p"
printf 'wait=%s\\n' "$?"
jobs -n""",
}


def run(binary, body):
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        (root / "case.sh").write_text(body.rstrip() + "\n")
        p = subprocess.run([binary, "case.sh"], cwd=root, capture_output=True,
                           timeout=10, stdin=subprocess.DEVNULL,
                           env={"HOME": directory, "PATH": "/usr/bin:/bin", "LC_ALL": "C"})
        out = root / "out"
        return p.returncode, p.stdout, p.stderr, out.read_bytes() if out.exists() else None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("main", type=Path)
    parser.add_argument("--head", type=Path)
    parser.add_argument("--repeat", type=int, default=3)
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("--repeat must be positive")
    builds = {"main": args.main.resolve(strict=True)}
    if args.head:
        builds["head"] = args.head.resolve(strict=True)
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(["case", "revision", "repeat", "exit", "stdout", "stderr", "file_out"])
    mismatches = set()
    for name, body in PROBES.items():
        reference = None
        for trial in range(1, args.repeat + 1):
            for label, path in builds.items():
                result = run(path, body)
                writer.writerow([name, label, trial, result[0], *map(repr, result[1:])])
                if reference is None:
                    reference = result
                if result != reference:
                    mismatches.add(name)
    print(f"{len(PROBES)} cases, differences in {sorted(mismatches)}", file=sys.stderr)
    return int(bool(mismatches))


if __name__ == "__main__":
    sys.exit(main())
