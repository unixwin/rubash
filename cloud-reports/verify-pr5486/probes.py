#!/usr/bin/env python3
"""Run LF script files directly with the supplied rubash. Output is Python bytes repr."""
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory
import os
import shlex
import shutil
import sys

# Real ELF child. Report the called name, final operand and *every* environment
# entry, including empty values. Never use a remote client or contact a host.
CHILD = r"""
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int cmp(const void *a, const void *b) {
    return strcmp(*(char *const *)a, *(char *const *)b);
}

int main(int argc, char **argv, char **envp) {
    char *slash = strrchr(argv[0], '/');
    printf("%s %s\n", slash ? slash + 1 : argv[0], argc > 1 ? argv[argc-1] : "-");
    size_t n = 0;
    while (envp[n]) ++n;
    qsort(envp, n, sizeof(*envp), cmp);
    for (size_t i = 0; i < n; ++i) puts(envp[i]);
    if (argc > 1 && !strcmp(argv[argc-1], "status")) {
        fputs("child diagnostic\n", stderr);
        return 37;
    }
    return 0;
}
"""
EXPORTS = """export SystemRoot=parent WINDIR=parent APPDATA=x USERPROFILE=x HOME=x
export ComSpec=x BASH_ENV=x LEAK=x WINUXCMD_HOME="$PWD/tools"
"""
CASES = {
    "L01": "exec -c ./ssh.exe /home/guest",
    "L02": "env -i REMOTE=/var/log/x ./ssh.exe /var/log/x",
    "L03": "exec -c ./scp.exe /tmp/x",
    "L04": "env -i ./sftp.exe /mnt/c/x",
    "L05": "exec -c ./wsl.exe /home/guest",
    "L06": "env -i ./wsl.exe /dev/null",
    "L07": "exec -c ./native.test exec",
    "L08": "env -i ./native.test env",
    "L09": "env -i -- WinDir= SystemRoot=first SystemRoot=last ./native.exe",
    "L10": "env -i ./tools/applet.exe",
    "L11": "exec -c ./tools/winuxcmd.exe",
    "L12": "unset SystemRoot WINDIR; env -i ./native.exe",
    "L13": "env -i ./shell.test",
    "L14": "exec -c ./shell.test",
    "L15": "env -i WINUXCMD_HOME=/other ./tools/applet.exe",
    "L16": "env -i ./tools/other.exe",
    "L17": "env -i WinDir= ./ssh.exe",
    "L18": "env -i ./applet.test via-script",
    "L19": "exec -c ./native.exe",
    "L20": 'exec -c "$N" -e "$q"',
    "L21": 'env -i "$N" -e "$q"',
    "L22": """env -i "$P" -I -c 'import socket; socket.socket(); print("ok")'""",
    "L23": 'env -i SYSTEMROOT=\'C:\\WINDOWS\' "$N" -e "$q"',
    "A01": 'env -i "$PWD/tools/applet.exe"',
    "A02": 'env -i WINUXCMD_HOME=/other "$PWD/tools/applet.exe"',
    "A03": "unset WINUXCMD_HOME; env -i ./tools/applet.exe",
    "A04": "env -i -C . ./tools/applet.exe",
    "A05": "exec -c ./tools/applet.exe",
    "A06": 'unset WINUXCMD_HOME; export WINUXCMD="$PWD/tools/winuxcmd.exe"; env -i ./tools/applet.exe',
    "A07": 'env -i "$PWD/tools/other.exe"',
    "A08": "env -i tools/applet.exe",
    "A09": "export WINUXCMD_HOME=./tools; env -i ./tools/applet.exe",
    "N01": "env -i -0 B=two A=one B=last",
    "N02": "env -i -C / /usr/bin/pwd",
    "N03": "env -u HOME /usr/bin/printenv LEAK HOME",
    "N04": "exec -c -a renamed ./native.exe status",
    "N05": "env -i ./no-such-command-5486",
    "N06": "env -i ./MoSh.ExE /var/log/x",
    "N07": "env -i ONE=1 ./native.exe 9>fd.out",
    "N08": "exec /usr/bin/printenv LEAK SystemRoot WINDIR",
    "N09": "env -i __RUBASH_ARGV_DIALECT=legacy ./tools/applet.exe",
    "N10": "export __RUBASH_ARGV_DIALECT=legacy; exec -c ./tools/winuxcmd.exe",
    "N11": "env -i WINUXCMD_HOME=/other ./tools/other.exe",
    "N12": "env -i -0 ./native.exe",
}


def main(binary):
    with TemporaryDirectory(prefix="pr5486-") as temp:
        d = Path(temp)
        run(["cc", "-Wall", "-Werror", "-x", "c", "-", "-o", "native.exe"],
            cwd=d, input=CHILD.encode(), check=True, timeout=30)
        for stem in ["ssh.exe", "scp.exe", "sftp.exe", "wsl.exe", "MoSh.ExE"]:
            os.link(d / "native.exe", d / stem)
        (d / "tools").mkdir()
        dispatcher = d / "tools/winuxcmd.exe"
        shutil.copy2(d / "native.exe", dispatcher)
        os.link(dispatcher, d / "tools/applet.exe")
        shutil.copy2(dispatcher, d / "tools/other.exe")
        for name, content in [
            ("applet.test", f"#!{d}/tools/applet.exe\n"),
            ("native.test", f"#!{d}/native.exe\n"),
            ("shell.test", '#!/bin/dash\nprintf "shell <%s><%s><%s>\\n" "$SystemRoot" "$WINDIR" "$LEAK"\n'),
        ]:
            (d / name).write_bytes(content.encode())
            (d / name).chmod(0o755)
        node = shlex.quote(str(Path(shutil.which("node")).resolve(strict=True)))
        python = shlex.quote(str(Path(sys.executable).resolve(strict=True)))
        setup = f"N={node}\nP={python}\nq='console.log(Object.keys(process.env).sort().join())'\n"
        for label, command in CASES.items():
            script = d / (label + ".sh")
            script.write_bytes((EXPORTS + setup + command + "\n").encode())
            result = run([binary, "--noprofile", "--norc", script.name],
                         env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"}, cwd=d,
                         capture_output=True, timeout=10)
            print(f"{label}  {result.stdout!r}  {result.stderr!r}  {result.returncode}")


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve(strict=True))
