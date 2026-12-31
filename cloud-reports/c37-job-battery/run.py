#!/usr/bin/env python3
"""Run the c37 file corpus in isolated Linux sessions. No output filtering."""
import argparse
import ctypes
import fcntl
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import termios
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
OUT = ROOT / "target/issue-suites/results/c37"
RUBASH = ROOT / "target/debug/rubash"
BASH = Path("/usr/bin/bash")


def flags(name):
    if "-hup-login-" in name:
        return ["-il"]
    if "-notice-" in name or "-hup-interactive-" in name:
        return ["-i"]
    return []


def acquire(slave):
    os.setsid()
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
    os.close(slave)


def reap(grace=0):
    # PR_SET_CHILD_SUBREAPER makes remaining jobs our children, including
    # disowned jobs in separate process groups. Never signal the outer shell.
    deadline = time.monotonic() + grace
    while True:
        try:
            while os.waitpid(-1, os.WNOHANG)[0]:
                pass
        except ChildProcessError:
            return
        now = time.monotonic()
        if now > deadline + 2:
            raise RuntimeError("child cleanup failed")
        if now >= deadline:
            for file in Path("/proc").glob("[0-9]*/stat"):
                try:
                    parent = file.read_text().rsplit(")", 1)[1].split()[1]
                    if int(parent) == os.getpid():
                        os.kill(int(file.parent.name), signal.SIGKILL)
                except (FileNotFoundError, PermissionError, ProcessLookupError):
                    continue
        time.sleep(.003)


def execute(exe, source, mode, bindir):
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        home = Path(tmp)
        script = home / "p"
        script.write_bytes(source)
        env = dict(PATH=f"{bindir}:/usr/bin:/bin", LC_ALL="C", TERM="dumb",
                   HOME=tmp, PS1="", PS2="", HISTFILE="/dev/null")
        args = [exe, "--noprofile", "--norc", *mode]
        if not mode:
            args.append("p")
        # A private controlling tty, independent byte streams for fd 1 and 2.
        # Interactive shells read p on stdin so each line gets a prompt cycle.
        master, slave = os.openpty()
        try:
            with script.open("rb") as inp, (home / "out").open("wb") as out, \
                    (home / "err").open("wb") as err:
                child = subprocess.Popen(args, cwd=home, env=env, pass_fds=(slave,),
                                         stdin=inp if mode else slave, stdout=out,
                                         stderr=err, preexec_fn=lambda: acquire(slave))
                try:
                    status = child.wait(timeout=3)
                finally:
                    if child.poll() is None:
                        child.kill()
                        child.wait()
                if b"tick watch" in source:
                    # The watcher writes to inherited stdout only after exit.
                    if not (home / "ready").exists():
                        raise RuntimeError("watcher did not start")
                    (home / "released").touch()
                    reap(.15)
        finally:
            reap()
            os.close(slave)
            os.close(master)
        stdout = (home / "out").read_bytes()
        stderr = (home / "err").read_bytes()
        if b"tick watch" in source and stdout.splitlines()[-1:] not in ([b"HUP"], [b"clear"]):
            raise RuntimeError(f"no observer result from {exe}: {stdout!r} {stderr!r}")
        if b"tick timed out" in stderr:
            raise RuntimeError(stderr)
        return stdout, stderr, status


def digest(data):
    return hashlib.sha256(data).hexdigest()


def record(triple):
    out, err, status = triple
    return dict(stdout_hex=out.hex(), stderr_hex=err.hex(), returncode=status)


def version(exe):
    return subprocess.check_output([exe, "--version"], env={"LC_ALL": "C"}).decode().splitlines()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", choices=["probes", "min"])
    parser.add_argument("glob", nargs="?", default="*.sh")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    files = sorted((HERE / args.directory).glob(args.glob))
    if not files:
        parser.error("empty selection")
    if ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) != 0:
        raise RuntimeError("PR_SET_CHILD_SUBREAPER unavailable")
    rv = version(RUBASH)
    results = {}
    data = dict(reference="UNCALIBRATED " + version(BASH)[0], rubash=[rv[0], rv[-1]],
                bash_sha256=digest(BASH.read_bytes()), rubash_sha256=digest(RUBASH.read_bytes()),
                fixture_sha256=digest((HERE / "tick.c").read_bytes()), cases=results)
    print(data["reference"], data["rubash"], flush=True)
    with tempfile.TemporaryDirectory(dir=OUT) as bindir:
        subprocess.run(["cc", "-Wall", "-Wextra", "-O2", HERE / "tick.c",
                        "-o", Path(bindir) / "tick"], check=True)
        for file in files:
            mode = flags(file.name)
            source = file.read_bytes()
            print(file.stem, end=" ", flush=True)
            r = execute(RUBASH, source, mode, bindir)
            b = execute(BASH, source, mode, bindir)
            verdict = "MATCH" if r == b else "DIFFERENCE"
            print(verdict, repr(r), "" if r == b else repr(b), flush=True)
            results[file.stem] = dict(mode=mode, sha256=digest(source), verdict=verdict,
                                      rubash=record(r), bash=record(b))
    dest = args.output or OUT / (args.directory + ".json")
    dest.write_text(json.dumps(data, indent=2) + "\n")
    print(len(results), "probes,", sum(r["verdict"] == "MATCH" for r in results.values()),
          "matches. Wrote", dest)


if __name__ == "__main__":
    main()
