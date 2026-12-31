#!/usr/bin/env python3
"""Audit nextest lists and outcomes from run.sh MAIN and HEAD worktrees."""
from collections import Counter
import csv
import json
from pathlib import Path
import re
import sys


def read_list(path):
    # The shell script prints its exclusion summary before the JSON.
    raw = path.read_text()
    suites = json.loads(raw[raw.index("{"):])["rust-suites"]
    return {
        f"{binary.removeprefix('rubash::')}::{name}"
        for binary, suite in suites.items()
        for name, meta in suite["testcases"].items()
        if not meta["ignored"] and meta["filter-match"]["status"] == "matches"
    }


def group(names, keys):
    return {name for name in names if name.split("::")[0] in keys
            or "::".join(name.split("::")[:2]) in keys}


def outcomes(out, label, expected):
    log = (out / f"{label}.log").read_text(errors="replace")
    assert "Summary " in log
    rows = re.findall(
        r"^ *(PASS|FAIL|TIMEOUT|ABORT|LEAK) +\[.*?\].*? rubash::(\S+) (\S+) *$",
        log, re.M)
    result = {binary + "::" + name: state for state, binary, name in rows}
    assert len(rows) == len(result), "duplicate results"
    delta = result.keys() ^ expected
    assert not delta, (out, label, len(delta), sorted(delta)[:5])
    print(label, (out / f"{label}.rc").read_text().strip(), Counter(result.values()))
    return result


def tally(result, names):
    return dict(Counter(result[name] for name in names))


def echo_evidence(out, pattern):
    """Inspect the transcript on each live Ctrl-C discard assertion failure."""
    counts = Counter()
    for path in out.glob(pattern):
        lines = path.read_text(errors="replace").splitlines()
        for line in lines:
            m = re.search(r'"(\w+)" ran despite the Ctrl-C discard; transcript: "(.*)"', line)
            if m:
                marker, text = m.groups()
                typed = text.split(r"\r\n", 1)[0]
                counts[(text.count(typed), marker in text.replace(typed, ""),
                        "NEXT_130" in text)] += 1
    print(pattern, "(echoes, marker remaining, NEXT_130)", dict(counts))


def compare(main, head, output):
    def keys(path):
        return set((main / path).read_text().splitlines())

    restored = keys("restored")
    retained = keys("pr.pins")
    assert keys("base.pins") == restored | retained and restored.isdisjoint(retained)
    all_tests = read_list(main / "six.json")
    assert all_tests == read_list(head / "six.json")
    scope = group(all_tests, restored)
    neighbors = group(all_tests, keys("neighbors"))
    pty = group(scope, keys("pty"))
    before, after = [read_list(p / "census.txt") for p in (main, head)]
    print("census", len(before), len(after), "added", len(after - before),
          "lost", len(before - after))
    print("scope", len(scope), "selected", len(scope & before), len(scope & after))
    print("retained exclusion leaks", len(group(before, retained)), len(group(after, retained)))
    assert not group(before | after, retained)
    assert after - before == scope and not before - after
    assert neighbors <= before & after
    for out, selected, excluded in [(main, before, keys("base.pins")), (head, after, retained)]:
        assert all_tests - selected == group(all_tests, excluded)
        print((out / "revision").read_text().strip())
        print((out / "validate").read_text().splitlines()[-1])
        for pattern in ("scoped.log", "full.log", "pty-*.log"):
            echo_evidence(out, pattern)
        for i in range(1, 6):
            outcomes(out, f"pty-{i}", pty)
    focused = {}
    for label, names, groups in [
        ("scoped", scope, restored),
        ("adjacent", neighbors, keys("neighbors")),
        ("full", all_tests, {name.split("::")[0] for name in all_tests}),
    ]:
        a, b = [outcomes(p, label, names) for p in (main, head)]
        for key in sorted(groups):
            cases = group(names, {key})
            assert cases, key
            print(key, len(cases & before), len(cases & after), tally(a, cases), tally(b, cases))
        if label != "full":
            focused.update({name: (label, a[name], b[name]) for name in names})
            continue
        for subset in (scope, neighbors, all_tests - scope - neighbors):
            print("full subset", len(subset), tally(a, subset), tally(b, subset))
        for name in sorted(names - scope):
            if a[name] != b[name]:
                print("changed outside scope", a[name], b[name], name)
        # Keep the report small without dropping any red or targeted test.
        with output.open("w", newline="") as f:
            writer = csv.writer(f, delimiter="\t", lineterminator="\n")
            writer.writerow(["name", "census_main", "census_head", "group", "direct_main",
                             "direct_head", "full_main", "full_head"])
            for name in sorted(names):
                if name in focused or a[name] != "PASS" or b[name] != "PASS":
                    writer.writerow([name, int(name in before), int(name in after),
                                     *focused.get(name, ("other", "-", "-")), a[name], b[name]])


if __name__ == "__main__":
    _, main, head, output = sys.argv
    results = Path("target/issue-suites/results/5484")
    compare(Path(main) / results, Path(head) / results, Path(output))
