#!/usr/bin/env python3
"""Run from anywhere on Linux. Stdout is TSV. Progress and medians go to stderr."""

import argparse
import ctypes
from decimal import Decimal
import fcntl
import os
from pathlib import Path
import random
import re
import shlex
import signal
from statistics import median
import subprocess
import sys
import tempfile
import termios
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
RUBASH = ROOT / "target/release/rubash"
BASH = Path("/usr/bin/bash")
SHAPES = ["jobs", "long", "pid", "running", "stopped", "reject", "scan", "slot",
          "mark", "disown", "wait-all", "wait-list", "wait-each", "cycle", "control"]


def controlling_tty():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def kill_workers():
    # Once the shell has exited, the subreaper owns any stranded helpers,
    # including stopped jobs in their own process groups.
    me = os.getpid()
    for entry in Path("/proc").glob("[0-9]*/status"):
        try:
            if f"PPid:\t{me}\n" in entry.read_text():
                os.kill(int(entry.parent.name), signal.SIGKILL)
        except (FileNotFoundError, PermissionError, ProcessLookupError):
            pass
    while True:
        try:
            os.waitpid(-1, 0)
        except ChildProcessError:
            return


def drain_children():
    # The shell can exit before a disowned worker. Reap it here, not in PID 1.
    deadline = time.monotonic() + 2
    while True:
        try:
            pid, status = os.waitpid(-1, os.WNOHANG)
        except ChildProcessError:
            return
        if pid:
            if status:
                raise RuntimeError(f"orphan {pid} exited with wait status {status}")
        elif time.monotonic() < deadline:
            time.sleep(0.001)
        else:
            raise RuntimeError("worker failed to exit")


def check(output, shape, n, loops):
    lines = output.splitlines()
    start, stop = [i for i, line in enumerate(lines)
                   if line.startswith(("BEGIN ", "END "))]
    begin = Decimal(lines[start].removeprefix("BEGIN "))
    end = Decimal(lines[stop].removeprefix("END "))
    after = lines[stop+1:]
    middle = lines[start+1:stop]
    if shape == "cycle":
        if (start != 1 or "Stopped" not in lines[0] or after
                or len(middle) != 2 * loops
                or any(not s.endswith(" &") for s in middle[::2])
                or any(not s.startswith("./worker cycle") for s in middle[1::2])):
            raise ValueError("incomplete terminal handoff")
    else:
        pids = lines[:n]
        if (len(set(pids)) != n or not all(p.isdecimal() for p in pids)
                or lines[n] != "CHECK" or middle):
            raise ValueError("bad initial job table or unexpected output")
        example = lines[n+1:start]
        if shape in ("reject", "scan", "slot", "pid"):
            expected = {"reject": [], "scan": pids[:1], "slot": pids[:1], "pid": pids}[shape]
            if example != expected:
                raise ValueError("wrong PID selection")
        else:
            state = "Stopped" if shape == "stopped" else "Running"
            if len(example) != n or any(state not in s for s in example):
                raise ValueError(f"expected {n} {state} jobs")
        drained = shape.startswith("wait-") or shape == "disown"
        if after != ([] if drained else pids):
            raise ValueError("unexpected final job table")
    if end <= begin:
        raise ValueError("non-positive time interval")
    return int((end - begin) * 1_000_000)


def sample(cwd, binary, shape, n, loops, prefix):
    cycle = shape == "cycle"
    env = dict(PATH="/usr/bin:/bin", HOME=str(cwd), LC_ALL="C", TERM="dumb")
    cmd = [*prefix, str(binary), "--noprofile", "--norc"]
    if cycle:
        cmd.extend(["-i", str(HERE / "cycle.sh"), str(loops)])
        master, slave = os.openpty()
    else:
        cmd.extend([str(HERE / "table.sh"), shape, str(n), str(loops)])
    try:
        with subprocess.Popen(cmd, cwd=cwd, env=env,
                              stdin=slave if cycle else subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              text=True, start_new_session=not cycle,
                              preexec_fn=controlling_tty if cycle else None) as proc:
            try:
                out, err = proc.communicate(timeout=90 if prefix else 20)
            except BaseException:
                if proc.poll() is None:
                    os.killpg(proc.pid, signal.SIGKILL)
                raise
    finally:
        if cycle:
            os.close(master)
            os.close(slave)
    drain_children()
    try:
        if proc.returncode:
            raise ValueError(f"exit {proc.returncode}")
        if cycle:
            err = re.sub(r'(?m)^\[1\]\+\s+Stopped\s+\./worker cycle .*$', '', err)
        if err.strip() and not prefix:
            raise ValueError("unexpected stderr")
        if prefix and out.startswith("Creating experiment directory "):
            out = out.split("\n", 1)[1]  # gprofng banner
        if prefix and err.strip():
            print(err, file=sys.stderr)
        return check(out, shape, n, loops)
    except (ValueError, IndexError) as e:
        raise RuntimeError(f"{shape} {binary}: {e}\n{out[-1500:]}\n{err[-1000:]}") from e


def sizes(shape, args):
    if shape == "cycle":
        return 1, args.turns
    if shape in ("disown", "wait-each"):
        return args.jobs, args.jobs
    if shape in ("wait-all", "wait-list"):
        return args.jobs, 1
    return args.jobs, args.loops


def run(cwd, args):
    shapes = args.shapes or SHAPES.copy()
    if args.profile:
        # A separate diagnostic run, excluded from the paired timing data.
        if len(shapes) != 1:
            raise SystemExit("--profile requires exactly one shape")
        sample(cwd, RUBASH, shapes[0], *sizes(shapes[0], args), shlex.split(args.profile))
        return
    version = subprocess.check_output([BASH, "--version"], text=True,
                                      env={"LC_ALL": "C"}).splitlines()[0]
    label = f"UNCALIBRATED {version}"
    print(label, file=sys.stderr)
    print(f"shape\tjobs\titerations\tround\tfirst\trubash_us\t{label} (us)", flush=True)
    results = {s: ([], []) for s in shapes}
    rng = random.Random(29)
    for rep in range(args.reps + 1):
        rng.shuffle(shapes)
        for shape in shapes:
            n, loops = sizes(shape, args)
            pair = {}
            order = [RUBASH, BASH] if rep % 2 else [BASH, RUBASH]
            for binary in order:
                pair[binary] = sample(cwd, binary, shape, n, loops, [])
            if rep:  # Round zero warms both binaries and validates all selections.
                print(shape, n, loops, rep, order[0].name, pair[RUBASH], pair[BASH],
                      sep="\t", flush=True)
                results[shape][0].append(pair[RUBASH])
                results[shape][1].append(pair[BASH])
        print(f"finished round {rep}", file=sys.stderr)
    print(f"shape  rubash ms  {label} ms  ratio of medians", file=sys.stderr)
    for shape, (r, b) in results.items():
        print(f"{shape:12} {median(r)/1000:9.3f} {median(b)/1000:9.3f}"
              f" {median(r)/median(b):8.2f}x", file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shapes", nargs="*", help=", ".join(SHAPES))
    parser.add_argument("--jobs", type=int, default=128)
    parser.add_argument("--loops", type=int, default=2000)
    parser.add_argument("--turns", type=int, default=64)
    parser.add_argument("--reps", type=int, default=9)
    parser.add_argument("--profile", help="prefix for one rubash run, use absolute output paths")
    args = parser.parse_args()
    if (not set(args.shapes) <= set(SHAPES) or min(args.jobs, args.loops, args.turns, args.reps) < 1
            or len(set(args.shapes)) != len(args.shapes)):
        parser.error("expected unique known shapes and positive sizes")
    if ctypes.CDLL(None).prctl(36, 1, 0, 0, 0):  # Linux PR_SET_CHILD_SUBREAPER
        raise OSError("cannot enable subreaper")
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        cwd = Path(tmp)
        subprocess.run(["cc", "-O2", "-Wall", "-Wextra", HERE / "worker.c", "-o", cwd / "worker"],
                       check=True)
        anchors = []
        for name in ("gate", "ready"):
            os.mkfifo(cwd / name)
            anchors.append(os.open(cwd / name, os.O_RDWR))
        try:
            run(cwd, args)
        except BaseException:
            kill_workers()
            raise
        finally:
            for fd in anchors:
                os.close(fd)


if __name__ == "__main__":
    main()
