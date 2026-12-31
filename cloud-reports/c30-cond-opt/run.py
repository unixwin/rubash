#!/usr/bin/env python3
"""Generate self-contained scripts, check results and time the two shells."""
import argparse
import json
import os
import random
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parent
TARGET = HERE.parents[1] / "target"
RUBASH = TARGET / "release/rubash"
BASH = Path("/usr/bin/bash")
COUNTED = TARGET / "c30-alloc/release/rubash"
UNROLL = 8
CASES = sorted(p.stem for p in (HERE / "cases").glob("*.sh"))


def write_scripts(directory, *, checked):
    template = (HERE / "loop.sh.in").read_text()
    for case in CASES:
        body = (HERE / f"cases/{case}.sh").read_text().splitlines()
        if checked:
            # Exit on a wrong truth value. Omit the extra command list in timing.
            body[0] += " && exit 1" if case.startswith("and-") else " || exit 1"
        block = "\n".join("    " + line for line in body * UNROLL)
        (directory / f"{case}.sh").write_text(template.replace("@BODY@", block))


def prepare(directory):
    old, new = directory / "old.dat", directory / "new.dat"
    for path, stamp in [(old, 1600000000), (new, 1600000060)]:
        path.touch()
        os.utime(path, (stamp, stamp))
    link = directory / "link.dat"
    os.link(old, link)
    if old.stat().st_mtime >= new.stat().st_mtime or not old.samefile(link):
        raise RuntimeError("invalid file fixture")
    write_scripts(directory, checked=False)


def validate(case, loops, code, stdout, stderr):
    status = int(case.startswith("and-"))
    capture = "042" if case == "rematch" else "none"
    expected = f"{loops} {status} unset {capture}\n".encode()
    if code or stderr or stdout != expected:
        raise RuntimeError(f"{case}: wanted {expected!r}, got {code}, {stdout!r}, {stderr!r}")


def run(directory, shell, case, loops):
    env = {"LC_ALL": "C", "PATH": "/usr/bin:/bin", "HOME": str(directory)}
    stats = directory / "alloc.txt"
    if shell == COUNTED:
        stats.unlink(missing_ok=True)
        env["RUBASH_ALLOC_STATS"] = str(stats)
    command = [shell, "--noprofile", "--norc", f"{case}.sh", str(loops)]
    start = time.perf_counter_ns()
    p = subprocess.run(command, cwd=directory, env=env, stdin=subprocess.DEVNULL,
                       capture_output=True, timeout=60)
    elapsed = time.perf_counter_ns() - start
    validate(case, loops, p.returncode, p.stdout, p.stderr)
    if shell == COUNTED:
        return {k: int(v) for k, v in
                (field.split("=") for field in stats.read_text().split())}
    return elapsed


def measure(directory, loops, reps):
    def banner(shell):
        lines = subprocess.check_output([shell, "--version"], text=True).splitlines()
        return " ".join([lines[0]] + [line for line in lines if line.startswith("build:")])

    label = "UNCALIBRATED " + banner(BASH)
    print(label, file=sys.stderr)
    times = {case: {"rubash": [], "bash": []} for case in CASES}
    write_scripts(directory, checked=True)
    for case in CASES:
        for shell in (RUBASH, BASH):
            run(directory, shell, case, 3)
    write_scripts(directory, checked=False)
    # Warm each script in both shells. Each timed pair gets two fresh processes.
    for case in CASES:
        for shell in (RUBASH, BASH):
            run(directory, shell, case, loops)
    rng = random.Random(30)
    for r in range(reps):
        order = CASES.copy()
        rng.shuffle(order)
        for case in order:
            pair = [("rubash", RUBASH), ("bash", BASH)]
            if (r + CASES.index(case)) % 2:
                pair.reverse()
            for name, shell in pair:
                times[case][name].append(run(directory, shell, case, loops))
        print(f"round {r + 1}/{reps}", file=sys.stderr, flush=True)
    return {"comparison": label, "rubash": banner(RUBASH),
            "cpus": sorted(os.sched_getaffinity(0)), "loops": loops,
            "unroll": UNROLL, "reps": reps, "wall_ns": times}


def summarize(data):
    def show(values):
        mid = median(values)
        mad = median(abs(x - mid) for x in values)
        return f"{mid / 1e6:,.2f} ({mad / 1e6:.1f})"

    print(data["comparison"])
    print("case           rubash ms (MAD)     bash ms (MAD)     R/B   paired")
    rows = []
    for case, samples in data["wall_ns"].items():
        r, b = samples["rubash"], samples["bash"]
        paired = median(x / y for x, y in zip(r, b, strict=True))
        rows.append((median(r) / median(b), case, show(r), show(b), paired))
    for ratio, case, rub, bash, paired in sorted(rows, reverse=True):
        print(f"{case:<11} {rub:>18} {bash:>17} {ratio:7.2f} {paired:8.2f}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--prepare", action="store_true", help="keep fixtures and print path")
    mode.add_argument("--summary", type=Path, help="summarize saved timing JSON")
    mode.add_argument("--alloc", action="store_true", help="use the alloc-counter build")
    parser.add_argument("--loops", type=int, default=5000)
    parser.add_argument("--reps", type=int, default=9)
    args = parser.parse_args()
    if args.summary:
        summarize(json.loads(args.summary.read_text()))
        return
    if args.loops < 1 or args.reps < 1:
        parser.error("loops and reps must be positive")
    TARGET.mkdir(exist_ok=True)
    if args.prepare:
        directory = Path(tempfile.mkdtemp(dir=TARGET, prefix="c30-"))
        prepare(directory)
        print(directory)
        return
    with tempfile.TemporaryDirectory(dir=TARGET, prefix="c30-") as tmp:
        directory = Path(tmp)
        prepare(directory)
        if args.alloc:
            data = {"unroll": UNROLL, "stats": {
                case: {n: run(directory, COUNTED, case, n) for n in (1000, 2000)}
                for case in CASES
            }}
        else:
            data = measure(directory, args.loops, args.reps)
        print(json.dumps(data, indent=2))


if __name__ == "__main__":
    main()
