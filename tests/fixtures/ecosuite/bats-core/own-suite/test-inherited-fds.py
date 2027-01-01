"""Observe the real sleep processes in the unmodified Linux issue-205 fixture."""

import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time


HERE = Path(__file__).resolve().parent
UPSTREAM = HERE.parent / "upstream"
FIXTURE = "test/fixtures/bats/issue-205.bats"


def snapshot(pid):
    proc = Path("/proc") / str(pid)
    result = {}
    for fd in (proc / "fd").iterdir():
        info = (proc / "fdinfo" / fd.name).read_text()
        flags = int(info.split("flags:")[1].split()[0], 8)
        result[fd.name] = {
            "target": os.readlink(fd),
            "cloexec": bool(flags & os.O_CLOEXEC),
        }
    return result


def observe(session, seen):
    # The two sleepers can outlive bats. Restrict inspection to this
    # invocation's session, including the job that disown removed.
    for proc in Path("/proc").glob("[0-9]*"):
        pid = int(proc.name)
        try:
            if pid in seen or os.getsid(pid) != session:
                continue
            argv = (proc / "cmdline").read_bytes().split(b"\0")
            if os.path.basename(argv[0]) != b"sleep" or argv[1:] != [b"10", b""]:
                continue
            parent = int((proc / "status").read_text().split("PPid:")[1].split()[0])
            seen[pid] = {
                "child": snapshot(pid),
                "shell_pid": parent,
                "shell": snapshot(parent),
            }
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            # Short-lived processes may vanish mid-scan. Both long-lived
            # children are mandatory at the final check.
            continue


def check_observer():
    # A real inherited pipe above stderr must be reported, even when the
    # observer's own temporary directory descriptor has a lower number.
    read_end, write_end = os.pipe()
    try:
        argv = [sys.executable, "-I", "-S", str(HERE / "inherited-fds.py")]
        data = subprocess.check_output(argv, pass_fds=(write_end,))
        if set(map(int, data.split())) != {0, 1, 2, write_end}:
            raise SystemExit(f"inherited descriptor control failed: {data!r}")
    finally:
        os.close(read_end)
        os.close(write_end)


def run(shell, scratch):
    (scratch / "bash").symlink_to(shell)
    log = scratch / "jobs.log"
    env = {
        "HOME": str(scratch),
        "PATH": f"{scratch}:{UPSTREAM}/bin:/usr/bin:/bin",
        "LOG_FILE": str(log),
        "TERM": "dumb",
        "LC_ALL": "C.UTF-8",
    }
    seen = {}
    start = time.monotonic()
    with subprocess.Popen(
        [str(UPSTREAM / "bin/bats"), "--tap", FIXTURE],
        cwd=UPSTREAM, env=env, start_new_session=True, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, text=True,
    ) as proc:
        try:
            while proc.poll() is None and time.monotonic() - start < 15:
                if len(seen) < 2:
                    observe(proc.pid, seen)
                time.sleep(0.02)
            output, _ = proc.communicate(timeout=2)
        finally:
            # Only this test session. The original jobs sleep for ten
            # seconds, longer than the expected test runtime.
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
    elapsed = time.monotonic() - start
    report = log.read_text()
    print(json.dumps(dict(shell=str(shell), seconds=elapsed, tap=output,
                          jobs=report, processes=seen), indent=2))
    if proc.returncode or elapsed >= 10 or "ok 1 min bg" not in output:
        raise SystemExit("unmodified fixture failed or waited for the sleepers")
    for name in ("setup_file", "otherfunc"):
        if f"{name} fds after:" not in report:
            raise SystemExit(f"missing observation for {name}")
    if len(seen) != 2 or len({p["shell_pid"] for p in seen.values()}) != 2:
        raise SystemExit("expected two independently observed sleeping jobs")
    for job in seen.values():
        if set(job["child"]) != {"0", "1", "2"}:
            raise SystemExit("a sleeper inherited an unexpected descriptor")
        for fd, info in job["shell"].items():
            if int(fd) > 2 and (not info["cloexec"] or info["target"].startswith("pipe:")):
                raise SystemExit("parent retained an inheritable fd or pipe")


if __name__ == "__main__":
    check_observer()
    with tempfile.TemporaryDirectory() as tmp:
        run(Path(sys.argv[1]).resolve(strict=True), Path(tmp))
