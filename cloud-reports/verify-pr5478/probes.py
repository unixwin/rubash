#!/usr/bin/env python3
"""Run LF script files independently. Output byte-exact Python repr strings in JSON."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile


CASES = {
    "stdin": """count() {
    local f n=0
    for f in /proc/$$/fd/*; do
        [ "$f" -ef in ] && n=$((n+1))
    done
    echo "$n"
}
exec < in
count
read x < data
count
read y < data
count
read z
echo "$x $y $z"
""",
    "limit8": """ulimit -n 8 || exit 90
read x < data
rc=$?
echo "$x"
exit "$rc"
""",
    "limit8_in": """exec < in
ulimit -n 8 || exit 90
read x < data
rc=$?
read y
echo "$x/$y"
exit "$rc"
""",
    "partial": """exec < in
read first
read -r x < partial
rc=$?
read second
echo "$first/$x/$second"
exit "$rc"
""",
    "exact": """read -N 5 x < data
rc=$?
printf '<%s>\\n' "$x"
exit "$rc"
""",
    "binary": """read -r -d '' x < binary
rc=$?
printf '%s' "$x"
exit "$rc"
""",
    "symlink": """read x < link && echo "$x"
""",
    "alias": """exec < in
exec 7<&0
read -u 7 a
read b < data
read c
read -u 7 d
echo "$a/$b/$c/$d"
""",
    "shadow": """read() { builtin read -r x; echo "fn/$x"; }
read < data
command read y < alt && echo "cmd/$y"
""",
    "subscript": """files=(data alt)
i=0
read x < "${files[i++]}"
echo "$i/$x"
""",
    "tilde": """read x < ~/data && echo "$x"
""",
    "ambiguous": """x=kept
read x < glob.*
rc=$?
echo "$x"
exit "$rc"
""",
    "nounset": """set -u
read x < "$missing"
echo unreachable
""",
    "missing": """x=kept
read x < missing
rc=$?
echo "$x"
exit "$rc"
""",
    "directory": """read x < dir
""",
    "closed": """exec 0<&-
read x < data && echo "$x"
read y
""",
    "multi": """exec < in
read x < data < alt
read y
echo "$x/$y"
""",
    "nonread": """exec 6< data
read -u 6 x
/bin/cat < alt
read -u 6 y
echo "$x/$y"
""",
    "null": """exec < in
read x < /dev/null
rc=$?
read y
echo "$x/$y"
exit "$rc"
""",
    "fifo": """exec < in
read -t 3 x < fifo || exit 92
read y
echo "$x/$y"
""",
    "loopback": """exec < in
read -t 3 x < /dev/tcp/127.0.0.1/PORT || exit 93
read y
echo "$x/$y"
""",
}


def probe(binary, name, script, trace_dir):
    with tempfile.TemporaryDirectory() as td, ExitStack() as files:
        root = Path(td)
        for path, data in {
            "data": b"one\ntwo\n", "alt": b"other\n", "in": b"a\nb\nc\n",
            "binary": b"hi\xff\0later\n", "partial": b"no LF",
            "glob.1": b"1\n", "glob.2": b"2\n",
        }.items():
            (root / path).write_bytes(data)
        (root / "dir").mkdir()
        (root / "link").symlink_to("data")
        # On Linux Python opens DEVNULL read/write. Rubash handles that
        # differently from inheriting a read-only stdin at low RLIMIT_NOFILE.
        stdin = subprocess.DEVNULL
        if name == "limit8_ro":
            stdin = files.enter_context(open(os.devnull, "rb"))
        elif name == "limit8_file":
            stdin = files.enter_context((root / "in").open("rb"))
        elif name == "limit8_pipe":
            stdin = subprocess.PIPE
        argv = [binary, "probe.sh"]
        if trace_dir:
            argv = ["strace", "-f", "-qq", "-yy", "-o", trace_dir / (name + ".trace"),
                    "-e", "trace=open,openat,openat2,close,dup,dup2,dup3,fcntl,prlimit64"] + argv
        writer = None
        server = None
        if name == "fifo":
            os.mkfifo(root / "fifo")
            writer = subprocess.Popen([sys.executable, "-c",
                                       "with open('fifo','wb') as f: f.write(b'pipe\\n')"],
                                      cwd=td)
        if name == "loopback":
            server = socket.socket()
            server.bind(("127.0.0.1", 0))
            server.listen(1)
            script = script.replace("PORT", str(server.getsockname()[1]))
            writer = subprocess.Popen([sys.executable, "-c",
                                       "import socket,sys; s=socket.socket(fileno=int(sys.argv[1])); "
                                       "c,_=s.accept(); c.sendall(b'local\\n'); c.close()",
                                       str(server.fileno())], pass_fds=(server.fileno(),))
        try:
            (root / "probe.sh").write_text(script)
            result = subprocess.run(argv, cwd=td, stdin=stdin,
                                    env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": td},
                                    capture_output=True, timeout=8)
            if writer and writer.wait(timeout=3) != 0:
                raise RuntimeError(f"{name} writer failed")
            return [repr(result.stdout), repr(result.stderr), result.returncode]
        finally:
            if writer and writer.poll() is None:
                writer.kill()
                writer.wait()
            if server:
                server.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--trace-dir", type=Path, help="save strace logs in a separate run")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    traces = args.trace_dir
    if traces:
        traces = traces.resolve()
        traces.mkdir(exist_ok=True, parents=True)
    cases = dict(CASES)
    for suffix in ("ro", "file", "pipe"):
        cases["limit8_" + suffix] = CASES["limit8"]
    results = {key: probe(binary, key, script, traces) for key, script in cases.items()}
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
