#!/usr/bin/env python3
"""Check paired results from run.sh, pin.sh and tap.py. Run without python -O."""
import json
from pathlib import Path
import sys

root = Path(sys.argv[1])
if not __debug__:
    raise SystemExit("Run without Python optimization to enable checks")
pin = Path("tests/fixtures/ecosuite/bats-core/own-suite/gnu-verdicts.tsv").read_bytes()


def read_jsonl(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


def ledger(path):
    assert (path / "driver.rc").read_text().strip() == "0"
    rows = [line.split("\t") for line in (path / "ledger.tsv").read_text().splitlines()[1:]]
    assert len(rows) == 422 and all(len(row) == 4 for row in rows)
    return rows


# The healthy streams should retain exactly the default rows. The other
# streams need a final marker, including those whose Bats process exited 0.
markers = {
    "partial-timeout": "rc=124 seen=2 plan=3",
    "short-success": "rc=0 seen=1 plan=2",
    "no-plan": "rc=0 seen=1 plan=",
    "duplicate-id": "rc=0 seen=2 plan=2",
    "bailout": "rc=0 seen=1 plan=1",
    "bad-plan": "rc=0 seen=1 plan=",
    "nonzero-green": "rc=1 seen=1 plan=1",
    "two-plans": "rc=0 seen=1 plan=1",
    "out-of-order": "rc=0 seen=2 plan=2",
    "signal-status": "rc=137 seen=1 plan=2",
}
defaults = []
for rev in ("main", "head"):
    folder = root / rev
    checks = folder / "checks"
    status = {p.stem: int(p.read_text()) for p in checks.glob("*.rc")}
    assert status["test-driver"] == (2 if rev == "main" else 0)
    if rev == "main":
        assert status["--full"] == status["--full-inherited-fds"] == 2
        assert status["paired-driver"] == 0
    assert status["test-inherited-fds"] == 0
    cases = read_jsonl(checks / "fds.jsonl")
    assert len(cases) == 8
    for case in cases:
        name = case["case"]
        if "jobs" in case:
            assert case["rc"] == int(name in ("original", "after-close")) and not case["stderr"]
            jobs = case["jobs"].values()
            assert len(jobs) == len({j["parent"] for j in jobs}) == 2
            for job in jobs:
                extra = {"42"} if name == "after-close" else set()
                assert set(job["child"]) == {"0", "1", "2"} | extra
        elif name == "prepare":
            assert case["changed"] == ["test/fixtures/bats/issue-205.bats"]
            assert case["added"] == ["inherited-fds.py"]
        elif name == "changed-hash":
            assert case["source_unchanged"] and not case["destination"] and case["rc"] == 1
        elif name == "sparse":
            assert case["rc"] == 0 and not case["stderr"]
            assert case["stdout"] == ("" if case["drop_stdin"] else "0\n") + "1\n2\n9\n71\n531\n"
    streams = read_jsonl(folder / "tap.jsonl")
    assert len(streams) == 13
    defaults.append([(s["case"], s["default"]) for s in streams])
    for stream in streams:
        name = stream["case"]
        full = stream["--full"]
        assert stream["default"]["rc"] == 0
        if rev == "main":
            assert full["rc"] == 2 and full["rows"] is None
            continue
        expected = stream["default"]["rows"].copy()
        if name == "partial-timeout":
            expected = [["kept", "ok", "-"], ["broken", "not-ok", "info\\n"]]
        if name in markers:
            verdict = "timeout" if name == "partial-timeout" else "error"
            expected.append(["<incomplete>", verdict, markers[name]])
        assert full["rc"] == 0 and full["rows"] == expected, name

    assert (folder / "default/ledger.tsv").read_bytes() == pin
    original = ledger(folder / "full")
    inherited = ledger(folder / "inherited")
    assert all(row in original for row in [line.split("\t") for line in pin.decode().splitlines()[1:]])
    assert all(row[2] == "ok" for row in inherited)
    assert [row[:2] for row in original] == [row[:2] for row in inherited]
    delta = [a for a, b in zip(original, inherited) if a != b]
    assert len(delta) == 1 and delta[0][2] == "not-ok" and "disowned background jobs" in delta[0][1]
    print(rev, "only changed row", original.index(delta[0]) + 1, *delta[0][:3], "-> ok")

assert defaults[0] == defaults[1]
a = ledger(root / "main/full")
b = ledger(root / "head/full")
assert [r[:3] for r in a] == [r[:3] for r in b]
assert ledger(root / "main/inherited") == ledger(root / "head/inherited")
print("Matching default outputs, original verdicts and inheritance ledgers")
