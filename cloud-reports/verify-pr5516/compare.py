"""List changed fields in two run.py captures, ignoring death-notice PIDs only."""

import json
from pathlib import Path
import re
import sys


def read(path):
    rows = json.loads(Path(path).read_text(encoding="ascii"))
    for name, row in rows.items():
        # Leave the filename, line number, command, and trap output intact.
        prefix = rf"^({re.escape(name)}\.sh: line [0-9]+:) +[0-9]+ "
        row["stderr"] = re.sub(prefix, r"\1 PID ", row["stderr"], flags=re.M)
    return rows


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: python3 compare.py BEFORE.json AFTER.json")
    before, after = map(read, sys.argv[1:])
    if before.keys() != after.keys():
        sys.exit(f"different probe sets: {before.keys() ^ after.keys()}")
    changed = 0
    for name, row in before.items():
        fields = [k for k in ("stdout", "stderr", "status") if row[k] != after[name][k]]
        if fields:
            print(name, *fields)
            changed += 1
    print(f"{changed} of {len(before)} differ after masking notice PIDs")
