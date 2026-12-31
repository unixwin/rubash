#!/usr/bin/env python3
"""Count syscalls on the thread writing the two timer markers, outside timing runs."""
import argparse
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent


def profile(shape, jobs, loops):
    with tempfile.TemporaryDirectory(dir=HERE.parents[1] / "target") as tmp:
        # Tracing every ioctl changes the race between SIGSTOP and fg's poll.
        calls = "write,clock_nanosleep,restart_syscall" if shape == "cycle" else "write,wait4"
        cmd = ["strace", "-ff", "--seccomp-bpf", "-T", "-e", "trace=" + calls,
               "-o", tmp + "/trace"]
        subprocess.run([sys.executable, HERE / "run.py", shape, "--jobs", str(jobs),
                        "--loops", str(loops), "--turns", str(loops),
                        "--profile", shlex.join(cmd)], check=True)
        traces = (p.read_text() for p in Path(tmp).glob("trace.*"))
        trace, = (s for s in traces if 'write(1, "BEGIN ' in s)
    window, _ = trace.split('write(1, "BEGIN ')[1].split('write(1, "END ')
    waits = re.findall(r"^wait4\(.*", window, re.M)
    sleeps = re.findall(r"^(?:clock_nanosleep|restart_syscall)\(.*", window, re.M)
    durations = [float(re.search(r"<([.0-9]+)>$", s)[1]) for s in sleeps]
    if shape == "cycle":
        fields = ["-", "-", sum("tv_nsec=10000000" in s for s in sleeps),
                  sum(s.startswith("restart_syscall") for s in sleeps),
                  f"{sum(durations) * 1000:.3f}"]
    else:
        fields = [len(waits), sum(" = 0 <" in s for s in waits), "-", "-", "-"]
    print(shape, jobs, loops, *fields, sep="\t", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shapes", nargs="+")
    parser.add_argument("--jobs", type=int, default=128)
    parser.add_argument("--loops", type=int, nargs="+", default=[1, 33])
    args = parser.parse_args()
    print("shape", "jobs", "loops", "wait4", "wait4_zero", "sleep_10ms",
          "restarts", "sleep_and_restart_ms", sep="\t", flush=True)
    for case in args.shapes:
        counts = args.loops
        if case in ("disown", "wait-each"):
            counts = [args.jobs]
        elif case in ("wait-all", "wait-list"):
            counts = [1]
        for count in counts:
            profile(case, 1 if case == "cycle" else args.jobs, count)
