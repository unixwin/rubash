"""Run LF script files in fresh directories. JSON strings map bytes via Latin-1."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from bench import binaries, environment


SCRIPTS = {
    # Replay the new test as a script on revisions that lack the Rust test too.
    "regression": r"""exec 7>&1
printf 'swap\n' 3>&1 1>&2 2>&3 3>&-
exec 8>&7-
printf 'moved\n' >&8
exec 8>&-
n=0
printf 'expanded\n' >&$((++n))
printf 'n=%d\n' "$n"
fd=2
printf 'variable\n' >&"$fd"
exec 6<<<'input'
read -r line 0<&6
exec 6<&-
printf '%s\n' "$line"
""",
    "zero-padded": r"""printf 'zero\n' 1>&002
printf 'back\n'
""",
    "quoted-digit": r"""printf 'quoted\n' >&'2'
""",
    "escaped-digit": r"""printf 'escaped\n' >&\2
""",
    "ampersand-file": r"""printf 'file\n' >'&2'
""",
    "digit-prefix-file": r"""both() { printf 'O\n'; printf 'E\n' >&2; }
both >&2log
cat 2log
""",
    "dynamic": r"""exec {sink}>&2
printf 'dynamic\n' >&"$sink"
exec {sink}>&-
printf 'restored\n'
""",
    "nested": r"""outer() {
    printf 'A\n'
    printf 'B\n' >&2
    printf 'C\n' 1>&2 2>&1
}
outer 3>&1 1>&2 2>&3 3>&-
printf 'D\n'
""",
    "input-offset": r"""exec 6<<<'first
second'
read -r a 7<&6 0<&7-
read -r b <&6
exec 6<&-
printf '%s/%s\n' "$a" "$b"
""",
    "command-subst": r"""printf 'sub\n' >&"$(printf X >>marks; printf 2)"
cat marks
""",
    "failed-first": r"""n=0
: 1>&9 2>&$((++n))
printf 'rc=%s n=%s\n' "$?" "$n"
""",
    "bad-move": r"""exec 7>&1 8>&7-
printf 'kept\n' >&8
printf 'closed\n' >&7
""",
    "binary": r"""printf 'A\000B\377\n' 3>&2 1>&3-
printf 'end\n'
""",
    # Main-only test from #5507, to separate baseline drift from this patch.
    "parked-fd": r"""printf 'OLDCONTENT\n' >old
exec 3>c3 5<>old
echo z >&3
cat c3
read x <&5
echo "$x"
""",
}


def capture(shell, script, content, stdin):
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        (work / script).write_bytes(content)
        env = dict(environment(work), TMPDIR=tmp, THIS_SH=str(shell))
        p = subprocess.run([shell, script], cwd=work, env=env, stdin=stdin,
                           capture_output=True, timeout=20)
        result = {"status": p.returncode, "stdout": p.stdout.decode("latin1"),
                  "stderr": p.stderr.decode("latin1")}
        files = {p.name: p.read_bytes().decode("latin1") for p in sorted(work.iterdir())
                 if p.name != script and p.is_file()}
        if files:
            result["files"] = files
        return result


def collect(shell, tests):
    results = {name: capture(shell, "case.sh", script.encode(), subprocess.DEVNULL)
               for name, script in SCRIPTS.items()}
    if tests:
        for num in (4, 8, 9, 11):
            script = f"redir{num}.sub"
            path = tests / script
            with (tests / "redir4.in1" if num == 4 else Path("/dev/null")).open("rb") as src:
                results[script] = capture(shell, script, path.read_bytes(), src)
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tests", type=Path, help="e.g. third_party/bash/tests")
    parser.add_argument("shell", nargs="+", metavar="LABEL=PATH")
    args = parser.parse_args()
    shells = binaries(args.shell)
    data = {k: collect(shell, args.tests) for k, shell in shells.items()}
    print(json.dumps(data, indent=2))
