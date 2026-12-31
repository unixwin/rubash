"""Run with a rubash executable path. Each case gets fresh stdin and cwd."""
import os
import subprocess
import sys
import tempfile

binary = os.path.abspath(sys.argv[1])
cases = [
    "echo o 1<&-",
    "{ echo grouped; } 1<&-",
    "f() { echo function; } 1<&-; f",
    "( echo sub ) 1<&-",
    "cat 0>&-",
    "{ cat; } 0>&-",
    "cd /missing-5526 2<&-",
    "echo o 1>&-",
    "cat 0<&-",
    "cd /missing-5526 2>&-",
    "echo restored 1<&- 1>&2",
    "echo saved 3>&1 1<&- 1>&3",
    "cat 0>&- </dev/null",
    "echo visible 3>&1 3<&-",
    "echo later >&-; echo back",
]
for i, script in enumerate(cases, 1):
    with tempfile.TemporaryDirectory() as cwd:
        p = subprocess.run([binary, "-c", script, "sh"], cwd=cwd,
                           env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
                           input=b"payload\n", capture_output=True, timeout=5)
        print(f"{i}. `{script}`", flush=True)
        print(f"`{p.stdout!r}, {p.stderr!r}, {p.returncode}`")
