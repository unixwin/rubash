#!/usr/bin/env python3
"""Generate identical script files for both shells. Run from anywhere in the checkout."""

import argparse
import hashlib
import json
import os
import platform
import random
import subprocess
from dataclasses import dataclass
from decimal import Decimal
from pathlib import Path
from statistics import median

ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / "target/c33-readarray-opt"
RUBASH = ROOT / "target/release/rubash"
BASH = Path("/usr/bin/bash")
ENV = {"LC_ALL": "C", "PATH": "/usr/bin:/bin", "HOME": str(WORK)}
SEED = 'readarray -t a < seed || exit 90\n[[ ${#a[@]} == 10000 ]] || exit 91\n'


@dataclass(frozen=True)
class Case:
    command: str
    expected: list[bytes]
    setup: str = ""
    status: int = 0


def prepare():
    WORK.mkdir(parents=True, exist_ok=True)
    rows = [b"row-%011d" % i for i in range(40000)]
    lf = [r + b"\n" for r in rows]
    for n in (1000, 10000, 40000):
        (WORK / f"lf{n}").write_bytes(b"".join(lf[:n]))
    short = rows[:10000]
    for name, delim in (("colon", b":"), ("nul", b"\0")):
        (WORK / name).write_bytes(delim.join(short) + delim)
    (WORK / "tail").write_bytes(b"\n".join(short))
    (WORK / "seed").write_bytes(b"".join(b"old-%011d\n" % i for i in range(10000)))

    cases = {
        "timer": Case(":", []),
        "plain1": Case("readarray a < lf1000", lf[:1000]),
        "plain10": Case("readarray a < lf10000", lf[:10000]),
        "plain40": Case("readarray a < lf40000", lf),
        "n1": Case("readarray -n 1000 a < lf40000", lf[:1000]),
        "n10": Case("readarray -n 10000 a < lf40000", lf[:10000]),
        "n40": Case("readarray -n 40000 a < lf40000", lf),
        "n0": Case("readarray -n 0 a < lf10000", lf[:10000]),
        "colon": Case("readarray -d : a < colon", [r + b":" for r in short]),
        "nul": Case("readarray -d '' a < nul", short),
        "skip": Case("readarray -s 30000 a < lf40000", lf[30000:]),
        "strip": Case("readarray -t a < lf10000", short),
        "skipStrip": Case("readarray -s 30000 -t a < lf40000", rows[30000:]),
        "map": Case("mapfile a < lf10000", lf[:10000]),
        "proc": Case("mapfile a < <(/usr/bin/cat lf10000)", lf[:10000]),
        "replace": Case("readarray a < lf10000", lf[:10000], SEED),
        "origin": Case("readarray -O 0 a < lf10000", lf[:10000]),
        "overwrite": Case("readarray -O 0 a < lf10000", lf[:10000], SEED),
        "tail": Case("readarray a < tail", lf[:9999] + [short[-1]]),
        "upperN": Case("readarray -N 1000 a < lf40000", [], status=2),
    }
    template = Path(__file__).with_name("timed.sh.in").read_text()
    for name, case in cases.items():
        script = template.replace("@setup@\n", case.setup).replace("@command@", case.command)
        script = script.replace("@last@", str(max(0, len(case.expected) - 1)))
        (WORK / f"{name}.sh").write_text(script)
        # Uninstrumented single invocation for the allocation and I/O probes.
        (WORK / f"{name}.bare.sh").write_text(case.setup + case.command + "\n")
    (WORK / "seed.bare.sh").write_text(SEED)
    return cases


def measure(binary, name, case, full):
    result = subprocess.run([binary, name + ".sh", "full" if full else "ends"],
                            cwd=WORK, env=ENV, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=30)
    header, _, data = result.stdout.partition(b"\n")
    begin, end, status, size = header.split()
    us = int((Decimal(end.decode()) - Decimal(begin.decode())) * 1000000)
    values = case.expected if full else case.expected[:1] + case.expected[-1:]
    expected = b"".join(v + b"\0" for v in values)
    diagnostic_ok = b"-N: invalid option" in result.stderr if case.status else not result.stderr
    if (us < 0 or result.returncode != case.status or int(status) != case.status
            or int(size) != len(case.expected) or data != expected or not diagnostic_ok):
        raise RuntimeError((binary, name, result.returncode, header, result.stderr,
                            len(data), data[:80], data[-80:]))
    return us, result.stderr.decode()


def identify(binary):
    banner = subprocess.check_output([binary, "--version"], env=ENV, timeout=10)
    return {"version": banner.decode().strip(), "path": str(binary),
            "sha256": hashlib.sha256(binary.read_bytes()).hexdigest()}


def run(cases, repetitions):
    shells = {"rubash": RUBASH, "bash": BASH}
    meta = {key: identify(binary) for key, binary in shells.items()}
    label = "UNCALIBRATED " + meta["bash"]["version"].splitlines()[0]
    results = {name: {"command": case.command, "setup": case.setup,
                      "status": case.status, "records": len(case.expected),
                      "rubash_us": [], "bash_us": []} for name, case in cases.items()}
    rng = random.Random(33)
    for block in range(-2, repetitions):
        order = list(cases)
        rng.shuffle(order)
        shell_order = list(shells) if block % 2 == 0 else list(reversed(shells))
        for name in order:
            for key in shell_order:
                elapsed, diagnostic = measure(shells[key], name, cases[name], block == -2)
                row = results[name]
                if diagnostic:
                    row[key + "_diagnostic"] = diagnostic
                if block >= 0:
                    row[key + "_us"].append(elapsed)
    return {"comparison": label, "binaries": meta, "platform": platform.platform(),
            "cpu_affinity": sorted(os.sched_getaffinity(0)), "env": ENV,
            "repetitions": repetitions, "cases": results}


def summary(report):
    print(report["comparison"])
    print("| Case | Status | Records | rubash ms | Bash ms | rubash / Bash |")
    print("|---|---:|---:|---:|---:|---:|")
    for name, row in report["cases"].items():
        r, b = (median(row[k + "_us"]) / 1000 for k in ("rubash", "bash"))
        ratio = f"{r/b:.2f}×" if b else "n/a"
        print(f'| {name} | {row["status"]} | {row["records"]} | {r:.4f} | {b:.4f} | {ratio} |')


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repetitions", type=int, default=20)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--prepare", action="store_true", help="only write fixtures and scripts")
    mode.add_argument("--show", type=Path, help="summarize a saved JSON run")
    args = parser.parse_args()
    if args.show:
        summary(json.loads(args.show.read_text()))
    elif args.prepare:
        prepare()
    else:
        if args.repetitions < 5:
            parser.error("need at least five repetitions")
        report = run(prepare(), args.repetitions)
        (WORK / "times.json").write_text(json.dumps(report, indent=2) + "\n")
        summary(report)
