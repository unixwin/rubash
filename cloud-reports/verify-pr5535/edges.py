"""Additional checks suggested by the pre-existing remote report."""
import sys
import tempfile
import subprocess
from pathlib import Path

with tempfile.TemporaryDirectory() as d:
    for cmd in ("shopt -q cmdhist", ":", "shopt -q", "shopt -q dotglob"):
        for last in ('[[ ${BASH_ARGV[0]} == final ]]', 'declare -p BASH_ARGV'):
            Path(d,"s.sh").write_text(f"set -- one two three\n{cmd}\nset -- final\nshopt -u extdebug\n{last}\n")
            for binary in sys.argv[1:]:
                p = subprocess.run([binary,"s.sh"], cwd=d, capture_output=True, timeout=5,
                                   env=dict(PATH="/usr/bin:/bin",LC_ALL="C",BASHOPTS="extdebug"))
                print(cmd, last, binary, (p.stdout,p.stderr,p.returncode))
    Path(d,"s.sh").write_text("shopt >/dev/full\n")
    for binary in sys.argv[1:]:
        p = subprocess.run([binary,"s.sh"], cwd=d, capture_output=True, timeout=5,
                           env=dict(PATH="/usr/bin:/bin",LC_ALL="C"))
        line = p.stderr.splitlines(True)[0]
        n = p.stderr.count(line)
        assert line*n == p.stderr
        print(binary,p.stdout,repr(line), "x", n, p.returncode)
