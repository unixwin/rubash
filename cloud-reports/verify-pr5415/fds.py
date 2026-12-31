#!/usr/bin/env python3
"""Probe the real outer Bats assertion, including an intentional leak."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

shell, tools = map(Path, sys.argv[1:])
source = Path("tests/fixtures/ecosuite/bats-core/upstream").resolve()
fixture = Path("test/fixtures/bats/issue-205.bats")
prep = tools / "prepare-inherited-fds.py"


def tree(path):
    # Bats itself creates ignored timestamped run logs during an outer test.
    return {p.relative_to(path): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in path.rglob("*") if p.is_file()
            and not p.match("test/.bats/run-logs/*.log")}


def descriptors(pid):
    base = Path("/proc") / str(pid)
    result = {}
    for fd in (base / "fd").iterdir():
        flags = next(s for s in (base / "fdinfo" / fd.name).read_text().splitlines()
                     if s.startswith("flags:"))
        result[int(fd.name)] = [os.readlink(fd), bool(int(flags.split()[1], 8) & os.O_CLOEXEC)]
    return result


def sample(session, seen):
    for p in Path("/proc").glob("[0-9]*"):
        pid = int(p.name)
        try:
            if pid in seen or os.getsid(pid) != session:
                continue
            argv = (p / "cmdline").read_bytes().split(b"\0")
            if os.path.basename(argv[0]) != b"sleep" or argv[1:] != [b"10", b""]:
                continue
            ppid = int((p / "stat").read_text().rsplit(")", 1)[1].split()[1])
            seen[pid] = dict(child=descriptors(pid), parent=ppid, waiting=descriptors(ppid))
        except (FileNotFoundError, PermissionError, ProcessLookupError):
            continue


def outer(label, upstream, scratch):
    with tempfile.TemporaryDirectory(dir=scratch) as tmp:
        home = Path(tmp)
        (home / "bash").symlink_to(shell)
        env = dict(PATH=f"{home}:{upstream}/bin:/usr/bin:/bin", HOME=tmp,
                   BATS_TMPDIR=tmp, LC_ALL="C.UTF-8", TERM="dumb")
        cmd = [upstream / "bin/bats", "--formatter", "tap", "--filter",
               "disowned background jobs", upstream / "test/bats.bats"]
        jobs = {}
        start = time.monotonic()
        with subprocess.Popen(cmd, env=env, start_new_session=True,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            try:
                while proc.poll() is None and time.monotonic() - start < 35:
                    if len(jobs) < 2:
                        sample(proc.pid, jobs)
                    time.sleep(.04)
                out, err = proc.communicate(timeout=5)
            finally:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
        print(json.dumps(dict(case=label, rc=proc.returncode, seconds=time.monotonic()-start,
                              stdout=out.decode(), stderr=err.decode(), jobs=jobs)), flush=True)


with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    orig = tree(source)
    outer("original", source, root)
    prepared = root / "prepared"
    subprocess.run([sys.executable, prep, source, prepared], check=True, timeout=30)
    copy = tree(prepared)
    print(json.dumps(dict(case="prepare", original=len(orig), copied=len(copy),
                          changed=sorted(str(p) for p in orig if orig[p] != copy.get(p)),
                          added=sorted(str(p) for p in copy.keys()-orig.keys()))))
    outer("inherited", prepared, root)
    path = prepared / fixture
    text = path.read_text()
    for name, where in [("before-close", "  close_non_std_fds\n"),
                        ("after-close", "  get_open_fds inherited\n")]:
        assert text.count(where) == 1
        path.write_text(text.replace(where, "  exec 42>/dev/null\n" + where))
        outer(name, prepared, root)
    path.write_text((source / fixture).read_text() + "\n")
    dest = root / "unexpected"
    changed = subprocess.run([sys.executable, prep, prepared, dest], capture_output=True, timeout=30)
    print(json.dumps(dict(case="changed-hash", rc=changed.returncode, stderr=changed.stderr.decode(),
                          destination=dest.exists(), source_unchanged=tree(source) == orig)))

    # Exercise non-contiguous high descriptors and a gap at fd 0 after exec.
    with open(os.devnull, "rb") as dev:
        passed = tuple(fcntl.fcntl(dev, fcntl.F_DUPFD_CLOEXEC, n) for n in (9, 71, 531))
        try:
            for drop_stdin in (False, True):
                p = subprocess.run([sys.executable, "-I", "-S", tools / "inherited-fds.py"],
                                   pass_fds=passed, capture_output=True, timeout=10,
                                   preexec_fn=(lambda: os.close(0)) if drop_stdin else None)
                print(json.dumps(dict(case="sparse", passed=passed, drop_stdin=drop_stdin,
                                      rc=p.returncode, stdout=p.stdout.decode(), stderr=p.stderr.decode())))
        finally:
            for fd in passed:
                os.close(fd)
