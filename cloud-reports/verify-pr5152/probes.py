#!/usr/bin/env python3
"""Run LF script files in fresh directories. Record every result as byte literals."""

import csv
import subprocess
import sys
import tempfile
from pathlib import Path

CASES = {
    "stderr-append": """printf seed >log
printf %d oops 2>>log
echo " rc=$?"
printf restored >&2
""",
    "noclobber": """printf keep >taken
set -C
: 6>taken 7>later
""",
    "ordered-failure": """printf old >first
echo hidden 5>first 2>diag 6<absent 7>later
echo "rc=$?"
echo back >&2
""",
    "same-fd": """printf old >a
exec 4>a 4>b 4>>a
printf A >&4
exec 4>&-
""",
    "subshell": """exec 7>outer
( exec 7>inner; printf child >&7 )
printf parent >&7
exec 7>&-
""",
    "restore-input": r"""printf 'first\nsecond\n' >data
exec 8<data
read -u 8 -r a
: 8<&-
read -u 8 -r b
exec 8<&-
echo "$a/$b"
""",
    "high-fd": """exec 12>outer
echo visible 12>inner 4</dev/null
printf kept >&12
exec 12>&-
""",
    "move": """exec 4>out
exec 6>&4-
printf moved >&6
exec 6>&-
printf closed >&4
""",
    "dynamic": """exec {slot}>auto 7>>log
printf A >&"$slot"
printf B >&7
exec {slot}>&- 7>&-
""",
    "arithmetic-target": """n=0
: 3>f$((++n)) 5>plain
echo "$n"
""",
    "quoted-target": """exec 6>'<(echo fake)'
printf literal >&6
exec 6>&-
""",
    "procsub-word": """/bin/cat <(printf payload) 4>empty
""",
    "heredoc": """exec 8<<'END' 9>sink
$literal
END
read -u 8 -r x
printf '%s' "$x" >&9
exec 8<&- 9>&-
""",
    "alias-cursor": r"""printf 'a\nb\n' >in
exec 3<in 5<&3
read -r -u 3 a
read -r -u 5 b
exec 3<&- 5<&-
echo "$a/$b"
""",
    "mixed-rw": r"""printf 'original\n' >old
exec 3>c3 5<>old
echo z >&3
read x <&5
echo "$x"
""",
    "clean-env": """exec 9>/dev/null
exec -c /usr/bin/env
""",
    "clean-write": """exec 6>out
exec -c /bin/sh -c 'printf inherited >&6'
""",
    "ordinary-env": """export V=kept
exec 9>/dev/null
exec /usr/bin/printenv V
""",
    "index-error": """declare -a a='([0]=ok [1/0]=bad)' later=2; echo same
echo "next $? ${later-unset}"
declare -p a
""",
}


def probe(binary, script):
    with tempfile.TemporaryDirectory() as name:
        cwd = Path(name)
        path = cwd / "case.sh"
        path.write_bytes(script.encode("ascii"))
        result = subprocess.run(
            [binary, "--noprofile", "--norc", path.name], cwd=cwd, timeout=10,
            env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(cwd)},
            stdin=subprocess.DEVNULL, capture_output=True,
        )
        files = {p.name: p.read_bytes() for p in sorted(cwd.iterdir()) if p != path}
        return result.returncode, result.stdout, result.stderr, files


if __name__ == "__main__":
    root = Path(sys.argv[1]).resolve()
    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    writer.writerow(["case", "build", "status", "stdout", "stderr", "files"])
    for case, script in CASES.items():
        for build in ("main", "head", "base", "control"):
            writer.writerow([case, build, *probe(root / build / "target/release/rubash", script)])
