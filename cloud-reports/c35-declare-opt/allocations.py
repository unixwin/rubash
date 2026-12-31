#!/usr/bin/env python3
"""Report process totals from the separate --features alloc-counter build."""
import json
import subprocess

from run import CASES, HERE, ROOT, environment, fingerprint


def measure(binary, case):
    child = subprocess.run([binary, HERE / f"{case}.sh"], cwd=ROOT, check=True,
                           env=environment(case) | {"RUBASH_ALLOC_STATS": "stderr"},
                           stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                           stderr=subprocess.PIPE, timeout=60, text=True)
    stats = dict(pair.split("=") for pair in child.stderr.split())
    return {key: int(stats[key]) for key in ("alloc_count", "realloc_count", "alloc_bytes")}


if __name__ == "__main__":
    binary = ROOT / "target/c35-alloc/release/rubash"
    print(json.dumps({"binary": fingerprint(binary),
                      "cases": {case: measure(binary, case) for case in CASES}}, indent=2))
