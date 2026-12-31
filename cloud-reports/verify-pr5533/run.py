"""Run the script files or an already-built Rust test executable on Linux."""

import argparse
import collections
import ctypes
import os
from pathlib import Path
import signal
import subprocess


HERE = Path(__file__).resolve().parent
ENV = {"LC_ALL": "C", "PATH": "/usr/bin:/bin"}


def capture(args):
    # Kill the whole group on timeout: the Rust tests spawn rubash, which
    # can in turn keep spawning /bin/true, and may never close its pipes.
    with subprocess.Popen(
        args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, env=ENV, start_new_session=True,
    ) as child:
        try:
            out, err = child.communicate(timeout=5)
        except subprocess.TimeoutExpired:
            os.killpg(child.pid, signal.SIGKILL)
            out, err = child.communicate()
            # Collect any grandchildren adopted when libtest died.
            while True:
                try:
                    os.waitpid(-child.pid, 0)
                except ChildProcessError:
                    break
            return out, err, "TIMEOUT"
        return out, err, child.returncode


def run_tests(binary):
    # PID 1 in some containers does not reap orphaned processes. Have
    # Linux reparent this runner's orphaned descendants to us on timeout.
    PR_SET_CHILD_SUBREAPER = 36
    if ctypes.CDLL(None).prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) != 0:
        raise SystemExit("Could not enable child reaping")
    listed = subprocess.check_output(
        [binary, "--list", "--format", "terse"], env=ENV, text=True, timeout=5
    )
    names = [line.removesuffix(": test") for line in listed.splitlines()
             if line.endswith(": test")]
    if not names:
        raise SystemExit("No tests discovered")
    counts = collections.Counter()
    for name in names:
        out, err, status = capture([binary, "--exact", name])
        result = "pass" if status == 0 else "timeout" if status == "TIMEOUT" else "fail"
        counts[result] += 1
        print(name, result, status, sep="\t")
        if status != 0:
            print(out.decode(errors="backslashreplace"), err.decode(errors="backslashreplace"))
    print(dict(counts))
    return int(counts["pass"] != len(names))


def run_probes(binary, repeat):
    failed = False
    print("script", "count", "stdout", "stderr", "status", sep="\t")
    for script in sorted(HERE.glob("[PNX][0-9][0-9]-*.sh")):
        results = collections.Counter(capture([binary, script]) for _ in range(repeat))
        for (out, err, status), count in results.items():
            print(script.name, count, repr(out), repr(err), status, sep="\t")
            failed |= status == "TIMEOUT"
    return int(failed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--tests", action="store_true", help="run each libtest case in isolation")
    mode.add_argument("--repeat", type=int, default=1, help="attempts per script")
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("--repeat must be positive")
    binary = args.binary.resolve(strict=True)
    raise SystemExit(run_tests(binary) if args.tests else run_probes(binary, args.repeat))
