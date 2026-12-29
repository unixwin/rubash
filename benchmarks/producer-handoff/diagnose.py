#!/usr/bin/env python3
"""Run one instrumented request at a time, outside the latency samples."""
import json
import os
import re
from pathlib import Path
import statistics
import tempfile

from measure import LIMIT, ROOT, expected, process, settings


def trace_summary(path):
    # Measure the interval through the parent reporting the first record.
    # It includes scheduling and instrumentation, not just time asleep.
    starts = []
    handoffs = []
    spans = []
    images = children = waits = pauses = 0
    for line in path.read_text().splitlines():
        pid, timestamp, event = line.split(maxsplit=2)
        if event.startswith(("execve(", "execveat(")):
            images += 1
            children += int('"-c", "produce"' in event)
        if re.match(r'write\(\d+, "accepted\\n"', event):
            handoffs.append("ack")
        status = re.search(r"WEXITSTATUS\(s\) == (\d+)", event)
        if status:
            handoffs.append("reap " + status[1])
        printed = re.match(r'write\(1, "producer (\d+)\\n"', event)
        if printed:
            handoffs.append("print " + printed[1])
        if event.startswith("wait4("):
            waits += 1
        if event.startswith("clock_nanosleep(") and "tv_nsec=100000}" in event:
            pauses += 1
            starts.append((pid, float(timestamp)))
        if event.startswith('write(1, "first [build ') and starts:
            times = [t for owner, t in starts if owner == pid]
            if times:
                spans.append(round(1000 * (float(timestamp) - times[0]), 3))
            starts.clear()
    cycle = ["ack", "reap 17", "print 17", "ack", "reap 18", "print 18"]
    return {"exec_calls": images, "producer_exec_calls": children,
            "ack_reap_print_in_order": handoffs == cycle * 16, "wait4_calls": waits,
            "sleeps_100us": pauses, "first_sleep_to_fd_report_ms": spans,
            "median_ms": statistics.median(spans) if spans else None}


def main():
    shells, report, _ = settings()
    for kind in ("map", "fd"):
        for key, exe in shells.items():
            with tempfile.TemporaryDirectory() as tmp:
                cwd = Path(tmp)
                for name in ("first.fifo", "accepted.fifo"):
                    os.mkfifo(cwd / name, 0o600)
                script = ROOT / "stream.sh"
                log = cwd / "trace"
                commands = {"trace": [
                    "strace", "-f", "-qq", "-ttt", "-s", "512", "-o", log,
                    "-e", "trace=execve,execveat,wait4,clock_nanosleep,write", exe, script,
                ]}
                profile = cwd / "profile"
                if key == "rubash":
                    commands["profile"] = [exe, "--profile", "--profile-output", profile, script]
                row = report["cases"][f"{kind}-{key}"] = {}
                for tool, argv in commands.items():
                    with process(argv, cwd) as child:
                        reply, _ = child.communicate((kind + "\n").encode(), timeout=LIMIT)
                    if reply != expected(kind):
                        raise ValueError(f"{key} {kind} {tool}: unexpected stdout")
                    row[tool] = trace_summary(log) if tool == "trace" else profile.read_text()
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
