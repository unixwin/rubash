#!/usr/bin/env python3
"""Run all Rubash unit tests and select integration tests across Cargo binaries.

Run at the root of a test worktree after the --no-run build in the report.
An optional path to another run's results.tsv compares fully qualified IDs.
"""
from collections import Counter
import json
from pathlib import Path
import re
import subprocess
import sys

OUT = Path("target/issue-suites/results/verify-pr5534")
# Include all tests in cat-named modules, individual cat-named tests, and
# less obvious cat option callers (host flag, dup'd fd and word expansion).
SELECT = re.compile(
    r"(?:^|[^a-z0-9])cat(?:$|[^a-z0-9])|^issue(?:2066_|3792_)|issue_1184_word_starting_with_two_decodes",
    re.I,
)


def run(key, exe, unit):
    inventory = subprocess.check_output([exe, "--list"], text=True, timeout=30)
    names = {line.removesuffix(": test") for line in inventory.splitlines()
             if line.endswith(": test")}
    chosen = sorted(n for n in names if unit or SELECT.search(n))
    if not chosen:
        return {}
    logfile = OUT / (key + ".log")
    args = [exe, "--test-threads=1", "--color=never", "--format=pretty"]
    if not unit:
        args.extend(["--exact", *chosen])
    with logfile.open("wb") as log:
        p = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=log,
                           stderr=subprocess.STDOUT, timeout=420)
    text = logfile.read_text(errors="replace")
    # Some unit tests spawn the test executable again with an exact filter.
    # Those child summaries come before the one for the entire process.
    end = text.rfind("\ntest result: ")
    assert end >= 0, logfile
    summary = re.match(r"\ntest result: \S+ (\d+) passed; (\d+) failed; (\d+) ignored;", text[end:])
    assert summary, logfile
    seen = set(re.findall(r"^test (\S+) \.\.\.", text[:end], re.M))
    assert set(chosen) <= seen, (logfile, set(chosen) - seen)
    ignored = set(re.findall(r"^test (\S+) \.\.\. ignored\b", text[:end], re.M))
    failed = set()
    if int(summary.group(2)):
        _, marker, listing = text[:end].rpartition("\nfailures:\n")
        assert marker, logfile
        failed = set(listing.split())
    assert (failed | ignored) <= set(chosen), logfile
    statuses = {n: "FAILED" if n in failed else "ignored" if n in ignored else "ok" for n in chosen}
    counts = Counter(statuses.values())
    assert tuple(map(int, summary.groups())) == (
        counts["ok"], counts["FAILED"], counts["ignored"]), logfile
    assert p.returncode == (101 if counts["FAILED"] else 0), (logfile, p.returncode)
    print(key, len(chosen), counts, flush=True)
    return {key + "::" + name: outcome for name, outcome in statuses.items()}


def failures(results):
    return {key for key, status in results.items() if status == "FAILED"}


def compare(results, previous):
    baseline = dict(line.split("\t") for line in Path(previous).read_text().splitlines())
    for label, left, right in (("baseline", baseline, results), ("current", results, baseline)):
        print(label, "only tests", sorted(left.keys() - right.keys()))
        print(label, "only failures", sorted(failures(left) - failures(right)))
    changed = {k: (baseline[k], results[k]) for k in results.keys() & baseline.keys()
               if results[k] != baseline[k]}
    print("changed outcomes", changed)
    return not changed and failures(results) == failures(baseline)


if __name__ == "__main__":
    records = [json.loads(line) for line in (OUT / "tests.jsonl").read_text().splitlines()]
    assert records[-1] == {"reason": "build-finished", "success": True}
    targets = {}
    for r in records:
        if not r.get("executable") or not r["profile"]["test"]:
            continue
        t = r["target"]
        kind, = t["kind"]
        key = kind + "-" + t["name"]
        assert key not in targets
        targets[key] = (r["executable"], kind in ("lib", "bin"))
    assert {"lib-rubash", "bin-rubash", "test-issues_0001_0399"} <= targets.keys()
    results = {}
    for key, args in sorted(targets.items()):
        results.update(run(key, *args))
    print("inventory", len(targets), "targets,", len(results), "selected tests", Counter(results.values()))
    print("failures", sorted(failures(results)))
    with (OUT / "results.tsv").open("w") as f:
        for name, outcome in sorted(results.items()):
            print(name, outcome, sep="\t", file=f)
    if len(sys.argv) > 1 and not compare(results, sys.argv[1]):
        sys.exit(1)
