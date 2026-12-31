#!/usr/bin/env python3
"""Cross-check the complete ledger against the driver's raw per-file TAP."""
import collections
import hashlib
from pathlib import Path
import re
import sys

root = Path(sys.argv[1])
tsv = (root / "ledger.tsv").read_bytes()
lines = tsv.decode().splitlines()
assert lines[0] == "file\ttest\tverdict\tfailbody"
ledger = [row.split("\t") for row in lines[1:]]
assert all(len(row) == 4 for row in ledger)
print("sha256", hashlib.sha256(tsv).hexdigest(), "ledger", collections.Counter(row[2] for row in ledger))
taps = sorted((root / "raw").glob("*.tap"), key=lambda p: int(p.stem.split("-")[0]))
assert len(taps) in (9, 10)
default = len(taps) == 9
expected = []
incomplete = []
total = collections.Counter()
for path in taps:
    file = path.stem.split("-", 1)[1] + ".bats"
    tap = path.read_text()
    plans = re.findall(r"^1\.\.(\d+)$", tap, re.M)
    faces = re.findall(r"^(not ok|ok) (\d+) (.*)$", tap, re.M)
    valid = (plans == [str(len(faces))] and
             [int(n) for _, n, _ in faces] == list(range(1, len(faces) + 1)))
    if not valid:
        incomplete.append(file)
    counts = collections.Counter()
    for verdict, number, name in faces:
        state = "not-ok" if verdict == "not ok" else "ok"
        counts["skip" if re.search(r" # skip(?: |$)", name) else state] += 1
        if state == "not-ok" or "disowned background" in name or "via CTRL-C" in name:
            print(" ", state, number, name)
        if default and file == "file_setup_teardown.bats" and name.endswith("via CTRL-C"):
            continue
        expected.append([file, name.replace("\t", " "), state])
    total.update(counts)
    print(file, plans, dict(counts), "numbering", valid, path.with_suffix(".rc").read_text().strip())
print("raw totals", dict(total))
actual = [row[:3] for row in ledger if row[1] != "<incomplete>"]
assert expected == actual, "TAP name/order/verdict discrepancy"
print("all retained TAP names and verdicts match in order")
assert not incomplete, f"invalid plans or numbering: {incomplete}"
assert len(actual) == len(ledger), "driver marked incomplete rows"
