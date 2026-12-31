#!/usr/bin/env python3
"""Separate CPU, allocation, and syscall probes. None of these runs contribute timings."""

import argparse
import re
import subprocess
from statistics import median

from bench import BASH, ENV, ROOT, RUBASH, WORK, identify, prepare

COUNTER = ROOT / "target/c33-alloc/release/rubash"


def invoke(*command, env=ENV, timeout=60):
    return subprocess.run(command, check=True, capture_output=True, cwd=WORK, env=env,
                          stdin=subprocess.DEVNULL, text=True, timeout=timeout)


def counts(cases):
    stats = WORK / "alloc.txt"
    env = dict(ENV, RUBASH_ALLOC_STATS=str(stats))
    keys = ["alloc_count", "realloc_count", "alloc_bytes", "peak_bytes"]
    with (WORK / "alloc.tsv").open("w") as out:
        print("case", *keys, file=out, sep="\t")
        for name in ["seed"] + [key for key, case in cases.items() if not case.status]:
            samples = []
            for _ in range(5):
                stats.write_text("")
                invoke(COUNTER, f"{name}.bare.sh", env=env)
                samples.append(dict(pair.split("=") for pair in stats.read_text().split()))
            values = [median(int(row[k]) for row in samples) for k in keys]
            print(name, *values, file=out, sep="\t")

    with (WORK / "io.tsv").open("w") as out:
        print("# UNCALIBRATED", identify(BASH)["version"].splitlines()[0], file=out)
        print("case", "shell", "read", "lseek", file=out, sep="\t")
        for name in ("timer", "plain1", "plain10", "plain40", "n1", "n10", "n40",
                     "skip", "map", "proc"):
            for binary in (RUBASH, BASH):
                trace = WORK / f"{name}.{binary.name}.trace"
                invoke("strace", "-f", "-qq", "-c", "-e", "trace=read,lseek",
                       "-o", trace, binary, f"{name}.bare.sh", timeout=180)
                calls = {f[-1]: int(f[3]) for line in trace.read_text().splitlines()
                         if (f := line.split()) and f[-1] in ("read", "lseek")}
                print(name, binary.name, calls["read"], calls.get("lseek", 0), file=out, sep="\t")
    # Check actual data transfer on the named file, excluding script and loader reads.
    with (WORK / "file-reads.tsv").open("w") as out:
        print("case", "positive_reads", "bytes_read", "last_seek_result", file=out, sep="\t")
        for name in ("plain40", "n1", "n10", "n40", "skip"):
            trace = WORK / f"{name}.file.trace"
            invoke("strace", "-f", "-qq", "-s", "0", "-e", "trace=read,lseek",
                   "-P", WORK / "lf40000", "-o", trace, RUBASH, f"{name}.bare.sh")
            entries = re.findall(r"\b(read|lseek)\(.*\)\s+= (\d+)", trace.read_text())
            reads = [int(n) for op, n in entries if op == "read" and int(n)]
            seeks = [n for op, n in entries if op == "lseek"]
            if not reads:
                raise RuntimeError(trace)
            print(name, len(reads), sum(reads), seeks[-1] if seeks else "-", file=out, sep="\t")


def profile(name, case, loops):
    # Amplify the same command. Reset a fresh target, or reuse the dense target
    # after one prefill. Keep expansion of array contents out of the profile.
    script = case.setup + f"for ((i=0; i<{loops}; i++)); do\n"
    if not case.setup:
        script += "    unset a\n"
    script += f"    {case.command} || exit 92\n"
    script += '    [[ ${#a[@]} == ' + str(len(case.expected)) + ' ]] || exit 93\ndone\n'
    path = WORK / f"{name}.profile.sh"
    path.write_text(script)
    experiment = f"{name}.er"
    invoke("gprofng", "collect", "app", "-p", "hi", "-F", "off", "-a", "off",
           "-O", experiment, RUBASH, path.name, timeout=240)
    report = invoke("gprofng", "display", "text", "-header", "all", "-functions",
                    "-lines", "-calltree", experiment, timeout=180)
    (WORK / f"{name}.profile.txt").write_text(report.stdout + report.stderr)
    coverage = invoke("gprofng", "display", "text", "-indxobj", "Seconds", experiment)
    (WORK / f"{name}.seconds").write_text(coverage.stdout)
    print(name, "profile written under", WORK)


def excerpt(name):
    """Keep the collector warnings, time coverage, top leaves and relevant callers."""
    report = (WORK / f"{name}.profile.txt").read_text()
    functions = report.split("Lines sorted", 1)[0]
    print(name, (WORK / f"{name}.profile.sh").read_text().splitlines()[0])
    for line in functions.splitlines():
        if line.startswith(("***", "Data Collection Duration", "  Clock-profiling")):
            print(line)
    print((WORK / f"{name}.seconds").read_text().strip())
    print("Selected functions (exclusive seconds, %, inclusive seconds, %, symbol)")
    for line in functions.splitlines():
        if not re.match(r"^\d+\.", line):
            continue
        fields = line.split(maxsplit=4)
        if float(fields[1]) >= 2 or fields[4].endswith((
            "::execute_mapfile", "::execute_unset", "::store_indexed_array",
            "::format_indexed_array_storage", "::push_indexed_segment", "::quote_array_value",
            "::ansic_shouldquote", "::ansic_quote_impl", "::locale_name",
            "::active_session_env_var", "::next_record", "::push_escaped_text_with_carriers",
        )):
            print(line)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--counts", action="store_true", help="requires the separate alloc-counter build")
    parser.add_argument("--excerpt", action="store_true", help="print excerpts of existing profiles")
    parser.add_argument("--loops", type=int, default=100)
    parser.add_argument("cases", nargs="*", help="case names for gprofng")
    args = parser.parse_args()
    if args.excerpt:
        for i, name in enumerate(args.cases):
            if i:
                print()
            excerpt(name)
        raise SystemExit
    cases = prepare()
    if args.counts:
        counts(cases)
    for name in args.cases:
        if name not in cases or not cases[name].expected or args.loops < 1:
            parser.error("choose a successful workload and a positive loop count")
        profile(name, cases[name], args.loops)
