"""Replay C40 from script files. Default output is JSON Lines. Use --check to
compare the captured streams, status, source hashes and verdicts to results.jsonl.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys

HERE = Path(__file__).resolve().parent
SHELLS = {"rubash": HERE.parents[1] / "target/debug/rubash", "bash": Path("/usr/bin/bash")}
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC", "HOME": "/nonexistent"}


def run(shell, script):
    with subprocess.Popen(
        [shell, script.name], cwd=script.parent, env=ENV, stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True,
    ) as proc:
        try:
            out, err = proc.communicate(timeout=5)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.communicate()
            raise
        if proc.returncode < 0:
            raise RuntimeError(f"{shell} {script} terminated by signal {-proc.returncode}")
        return {"stdout": out, "stderr": err, "status": proc.returncode}


def measure(script):
    pair = {name: run(exe, script) for name, exe in SHELLS.items()}
    different = [k for k in pair["rubash"] if pair["rubash"][k] != pair["bash"][k]]
    return {
        "script": script.relative_to(HERE).as_posix(),
        "sha256": hashlib.sha256(script.read_bytes()).hexdigest(),
        "verdict": "DIFFERENCE" if different else "MATCH",
        "different": different,
        **pair,
    }


def reference():
    line = subprocess.check_output([SHELLS["bash"], "--version"], env=ENV).splitlines()[0]
    return "UNCALIBRATED " + line.decode("ascii")


def records():
    label = reference()
    for group in ("probes", "repros"):
        for script in sorted((HERE / group).glob("*.sh")):
            yield json.dumps({"reference": label, **measure(script)}, default=bytes.hex)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    if not args.check:
        for line in records():
            print(line, flush=True)
        return
    old = [json.loads(line) for line in (HERE / "results.jsonl").read_text().splitlines()]
    new = [json.loads(line) for line in records()]
    if new != old:
        expected = {r["script"]: r for r in old}
        current = {r["script"]: r for r in new}
        for path in sorted(expected.keys() | current.keys()):
            if expected.get(path) != current.get(path):
                print(f"Changed: {path}", file=sys.stderr)
        sys.exit("Replay differs from results.jsonl")
    print(f"{reference()} — verified {len(new)} records")


if __name__ == "__main__":
    main()
