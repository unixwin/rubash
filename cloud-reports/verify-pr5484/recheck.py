#!/usr/bin/env python3
"""Replay head-only failures serially on both builds. Preserve the original totals."""
import csv
import os
from pathlib import Path
import subprocess
import sys

from compare import outcomes

main, head, summary = map(Path, sys.argv[1:])
with summary.open() as f:
    names = sorted(row["name"] for row in csv.DictReader(f, delimiter="\t")
                   if row["full_main"] == "PASS" and row["full_head"] != "PASS")
if not names:
    print("No head-only failures")
    sys.exit(0)

for key in ("BASH_ENV", "WINUXSH_ROOT", "TMPDIR"):
    os.environ.pop(key, None)
os.environ.update(CARGO_TERM_COLOR="never", LC_ALL="C.UTF-8")

targets = sorted({name.split("::", 1)[0] for name in names})
terms = []
for name in names:
    binary, test = name.split("::", 1)
    terms.append(f"(binary_id(=rubash::{binary}) & test(={test}))")
cmd = ["cargo", "nextest", "run", "--locked", "--profile", "ci", "--no-fail-fast",
       "--test-threads", "1", "--retries", "0", "--status-level", "pass",
       "--final-status-level", "none", "--failure-output", "immediate",
       "-E", " | ".join(terms)]
for target in targets:
    cmd.extend(["--test", target])

paired = []
for i in range(1, 4):
    for root in (main, head):
        out = root / "target/issue-suites/results/5484"
        label = f"recheck-{i}"
        with (out / f"{label}.log").open("wb") as f:
            proc = subprocess.run(cmd, cwd=root, stdout=f, stderr=subprocess.STDOUT)
        (out / f"{label}.rc").write_text(str(proc.returncode) + "\n")
        assert proc.returncode in (0, 100), out / f"{label}.log"
        paired.append(outcomes(out, label, set(names)))
print("case\tmain 1-3\thead 1-3")
for name in names:
    print(name, *(" ".join(run[name] for run in paired[i::2]) for i in range(2)), sep="\t")
