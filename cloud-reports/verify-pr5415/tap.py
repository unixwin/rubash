#!/usr/bin/env python3
"""Feed the native driver deterministic TAP, including bad streams with rc=0."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

own = Path("tests/fixtures/ecosuite/bats-core/own-suite")
# The driver's env -i keeps us from passing test data through environment vars.
# Use one synthetic upstream executable per scenario, only on scratch copies.
streams = {
    "partial-timeout": (124, "1..3\nok 1 kept\nnot ok 2 broken\n# info\n"),
    "short-success": (0, "1..2\nok 1 kept\n"),
    "no-plan": (0, "ok 1 kept\n"),
    "duplicate-id": (0, "1..2\nok 1 kept\nok 1 again\n"),
    "bailout": (0, "1..1\nok 1 kept\nBail out! reason\n"),
    "bad-plan": (0, "1..one\nok 1 kept\n"),
    "ordinary-fail": (1, "1..1\nnot ok 1 failed\n# line 1\n# line\t2\n"),
    "trailing-plan": (0, "ok 1 first\nok 2 last\n1..2\n"),
    "empty-plan": (0, "1..0\n"),
    "nonzero-green": (1, "1..1\nok 1 kept\n"),
    "two-plans": (0, "1..1\nok 1 kept\n1..1\n"),
    "out-of-order": (0, "1..2\nok 2 second\nok 1 first\n"),
    "signal-status": (137, "1..2\nok 1 kept\n"),
}

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    driver = root / "own-suite/run-own-suite.sh"
    driver.parent.mkdir()
    shutil.copyfile(own / driver.name, driver)
    stub = root / "upstream/bin/bats"
    stub.parent.mkdir(parents=True)
    # Use the same full-file target in both selections. Other files are clean.
    for name, (status, tap) in streams.items():
        stub.write_text(
            "#!/usr/bin/python3\nimport sys\n"
            "if sys.argv[-1].endswith('/load.bats'):\n"
            f"    sys.stdout.write({tap!r})\n    sys.exit({status})\n"
            "print('1..1\\nok 1 normal')\n"
        )
        stub.chmod(0o755)
        result = {}
        for mode in ("default", "--full"):
            out = root / (name + mode)
            flag = [] if mode == "default" else [mode]
            p = subprocess.run(["/bin/bash", driver, *flag, "/bin/bash", out],
                               capture_output=True, timeout=30)
            rows = [row.split("\t")[1:] for row in out.read_text().splitlines()
                    if row.startswith("load.bats\t")] if out.exists() else None
            result[mode] = dict(rc=p.returncode, rows=rows, out=p.stdout.decode(),
                                err=p.stderr.decode().replace(tmp, "<tmp>"))
        print(json.dumps(dict(case=name, **result)))
