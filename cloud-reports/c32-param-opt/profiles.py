#!/usr/bin/env python3
"""Bundle the gprofng 2.44 summaries, checking clock coverage on this Linux host."""
from pathlib import Path
import re
from statistics import median
import struct
import sys


def collector_log(experiment):
    log = (experiment / "log.xml").read_bytes().rstrip(b"\0").decode()
    for warning in re.findall(r'<event kind="cwarn".*?</event>', log):
        print(warning)
    return log


def clock_coverage(experiment):
    # This collector emits 56-byte little-endian clock packets with padding
    # between pages. Confirm the metadata and reconcile the number of ticks
    # with gprofng's CPU total before reporting any time coverage.
    log = collector_log(experiment)
    for field, offset in (("TSTAMP", 28), ("NTICK", 48)):
        if not re.search(fr'<field name="{field}" [^>]*offset="{offset}"', log):
            raise ValueError(f"unexpected {field} layout")
    start = float(re.search(r'kind="run" tstamp="(.*?)"', log)[1])
    end = float(re.search(r'kind="exit" tstamp="(.*?)"', log)[1])
    period = int(re.search(r'ptimer="(\d+)"', log)[1])
    packets = (experiment / "profile").read_bytes()
    times = []
    for pos in range(0, len(packets) - 55, 8):
        if struct.unpack_from("<HHI", packets, pos) != (56, 8, 0):
            continue
        if struct.unpack_from("<I", packets, pos + 48)[0] != 1:
            raise ValueError("unexpected tick count")
        times.append(struct.unpack_from("<Q", packets, pos + 28)[0] / 1e9 - start)
    summary = experiment.with_suffix(".txt").read_text()
    total = float(next(line.split()[0] for line in summary.splitlines() if "<Total>" in line))
    if abs(total - len(times) * period / 1e6) > 0.00051:
        raise ValueError(f"packet count differs from gprofng for {experiment}")
    spacing = median(b - a for a, b in zip(times, times[1:]))
    print(f"{len(times)} samples, first {times[0]:.5f} s, last {times[-1]:.5f} s, "
          f"exit {end:.5f} s, median interval {spacing * 1000:.3f} ms")


if __name__ == "__main__":
    folder = Path(sys.argv[1])
    print("Use clock sample percentages only. The collector's nominal seconds undercount CPU time.")
    for source in sorted(folder.glob("*-cpu.txt")):
        print(f"\n=== {source.stem} ===")
        clock_coverage(source.with_suffix(".er"))
        print(source.read_text().strip())
        heap = source.with_name(source.name.removesuffix("-cpu.txt") + "-heap.txt")
        print(f"\n=== {heap.stem} ===")
        collector_log(heap.with_suffix(".er"))
        print(heap.read_text().strip())
