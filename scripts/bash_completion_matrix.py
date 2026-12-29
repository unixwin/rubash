#!/usr/bin/env python3
"""Run the pinned #2905 suite on three local executables and join by test id."""

import argparse
from collections import Counter
import os
from pathlib import Path
import pwd
import re
import runpy
import socket
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
OWN = ROOT / "tests/fixtures/ecosuite/bash-completion/own-suite"
MECHANISM = runpy.run_path(str(OWN / "build-ledgers.py"))["mechanism"]
EDITORS = ("gnu", "rubash", "niu")
VERDICTS = {"ok": "pass", "not-ok": "fail", "xfail": "xfail", "skipped": "skip"}


def read_leg(path):
    rows = {}
    with path.open(encoding="utf-8") as stream:
        if stream.readline().rstrip() != "file\ttest\tverdict\tfailbody":
            raise ValueError(f"bad header in {path}")
        for line in stream:
            module, test, verdict, detail = line.rstrip("\n").split("\t")
            key = module, test
            if key in rows:
                raise ValueError(f"duplicate {key} in {path}")
            rows[key] = VERDICTS[verdict], detail
    return rows


def mask_host(text, account, hostname):
    if account.pw_dir and account.pw_dir != "/":
        text = text.replace(account.pw_dir, "<home>")
    text = text.replace("~" + account.pw_name, "~<user>")
    return text.replace(hostname, "<host>") if hostname else text


def join(out):
    # Only borrow the IDs from the historical pin, never its verdicts.
    expected = read_leg(OWN / "gnu-verdicts.tsv").keys()
    legs = {}
    for name in EDITORS:
        rows = read_leg(out / name / "bash-completion-verdicts.tsv")
        if rows.keys() != expected:
            raise ValueError(f"{name}: {len(expected - rows.keys())} missing, "
                             f"{len(rows.keys() - expected)} extra cases")
        counts = Counter(v for v, _ in rows.values())
        if not counts["pass"]:
            raise ValueError(f"{name}: no passing test, check fixture startup")
        print(name, dict(counts))
        legs[name] = rows
    account = pwd.getpwuid(os.getuid())
    hostname = socket.gethostname()
    with (out / "matrix.tsv").open("w", encoding="utf-8") as stream:
        print("file", "test", "gnu-5.3.20", "rubash", "niu",
              *(f"{name}-detail" for name in EDITORS), sep="\t", file=stream)
        for key in sorted(expected):
            cells = [leg[key] for leg in legs.values()]
            details = [f"{MECHANISM(body)} {body}" if result == "fail" else body
                       for result, body in cells]
            print(*key, *(result for result, _ in cells),
                  *(mask_host(detail, account, hostname) for detail in details),
                  sep="\t", file=stream)


def run(name, shell, out, jobs):
    shell = shell.absolute()
    dest = out / name
    dest.mkdir(parents=True, exist_ok=True)
    banner = subprocess.check_output([shell, "--version"], text=True, timeout=10)
    if name == "gnu" and (not re.match(r"GNU bash, version 5\.3\.20\(", banner)
                          or "build:" in banner):
        raise ValueError(f"expected GNU Bash 5.3.20, got {banner!r}")
    if name == "rubash" and not re.search(r"^build: ", banner, re.M):
        raise ValueError(f"expected rubash build stamp, got {banner!r}")
    if name == "niu" and not banner.lower().startswith("niubash "):
        raise ValueError(f"expected niu, got {banner!r}")
    print(name, banner, flush=True)
    (dest / "version.txt").write_text(banner)
    with tempfile.TemporaryDirectory() as home, (dest / "log").open("w") as log:
        env = dict(os.environ, HOME=home, RELAY_EDITOR=name, NIU_COMPLETION_STYLE="gnu",
                   BASH_COMPLETION_CHAIN_PYTHON=sys.executable,
                   BASH_COMPLETION_CHAIN_JOBS=str(jobs),
                   PYTEST_ADDOPTS="--tb=short --disable-warnings")
        for key in ("BASH_ENV", "WINUXSH_ROOT", "BASH_COMPLETION_SUITE",
                    "BASH_COMPLETION_TEST_BASH_COMPLETION", "RELAY_PROMPT_TAIL"):
            env.pop(key, None)
        subprocess.run(["bash", OWN / "run-behaviour-suite.sh", shell, dest],
                       env=env, stdout=log, stderr=subprocess.STDOUT, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in EDITORS:
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--out", type=Path, default=ROOT / "target/issue-suites/results/2905")
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    for name in EDITORS:
        run(name, getattr(args, name), args.out.resolve(), args.jobs)
    join(args.out)


if __name__ == "__main__":
    main()
