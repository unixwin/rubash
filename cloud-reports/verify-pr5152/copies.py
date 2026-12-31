#!/usr/bin/env python3
"""Count executions of one cmd.clone() in throwaway, untimed debug builds."""

import csv
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from bench import CASES, DATA, run, source

# A byte per visit, immediately before the clone. Use a separate file since
# some cases rebind stderr. The benchmark's private working directory is one
# level below the marker and the scripts never change directory.
CLONE = "        let mut rewritten = cmd.clone();"
MARK = """        std::io::Write::write_all(
            &mut std::fs::OpenOptions::new().create(true).append(true)
                .open("../calls").unwrap(), b"x",
        ).unwrap();
"""


def diagnostic(tree, dest):
    dest.mkdir()
    for name in ("Cargo.toml", "Cargo.lock", "build.rs"):
        shutil.copyfile(tree / name, dest / name)
    for name in ("src", "crates", ".cargo"):
        shutil.copytree(tree / name, dest / name)
    path = dest / "src/executor/external_setup/procsub_materialize.rs"
    code = path.read_text()
    if code.count(CLONE) != 1:
        raise RuntimeError("expected one clone site")
    path.write_text(code.replace(CLONE, MARK + CLONE))
    subprocess.run(
        ["cargo", "build", "--locked", "--offline", "--bin", "rubash", "-j1"],
        cwd=dest, env=dict(os.environ, CARGO_PROFILE_DEV_DEBUG="0", CARGO_INCREMENTAL="0",
                           CARGO_TARGET_DIR=str(dest / "target")),
        check=True,
    )


def measure(root, work):
    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    writer.writerow(["case", "build", "iterations", "copies"])
    for case in CASES:
        (work / case).mkdir()
        (work / case / "case.sh").write_bytes(source(case))
        (work / case / "small.txt").write_bytes(DATA)
    for build in ("main", "head"):
        diagnostic(root / build, work / build)
        for case, (n, _, _) in CASES.items():
            marker = work / "calls"
            marker.write_bytes(b"")
            run(work, work, case, build, None, profile="debug")
            writer.writerow([case, build, n, marker.stat().st_size])
        sys.stdout.flush()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        measure(Path(sys.argv[1]).resolve(), Path(temp))
