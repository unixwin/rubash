"""Run the C41 scripts on Linux. Emit one JSON document on stdout."""

import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import resource
import shutil
import signal
import subprocess
import sys
import tempfile
import time


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SHELLS = {"rubash": ROOT / "target/debug/rubash", "system": Path("/usr/bin/bash")}
LIMIT = 5


def sha(data):
    return hashlib.sha256(data).hexdigest()


def identify(binary):
    output = subprocess.check_output([binary, "--version"], env={"LC_ALL": "C"})
    return {"path": str(binary), "sha256": sha(binary.read_bytes()),
            "version": output.decode().splitlines()}


def reap(deadline):
    # These shells can exit before a substitution finishes. Collect any
    # grandchildren adopted by our single-threaded Linux subreaper.
    while True:
        try:
            pid, _ = os.waitpid(-1, os.WNOHANG)
        except ChildProcessError:
            return
        if not pid:
            if time.monotonic() > deadline:
                raise TimeoutError("descendant still running")
            time.sleep(0.002)


def run(binary, work):
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(work), "TMPDIR": str(work)}
    with subprocess.Popen([binary, "case.sh"], cwd=work, env=env,
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, start_new_session=True) as child:
        deadline = time.monotonic() + LIMIT
        try:
            out, err = child.communicate(timeout=LIMIT)
            reap(deadline)
        except (subprocess.TimeoutExpired, TimeoutError):
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.communicate(timeout=LIMIT)
            reap(time.monotonic() + LIMIT)
            raise  # Don't turn a timeout into a verdict.
        return child.returncode, out, err


def measure(path, scratch):
    script = path.read_bytes()
    with tempfile.TemporaryDirectory(dir=scratch) as parent:
        pair = {}
        for name, binary in SHELLS.items():
            # Recreate the same directory and basename on each side.
            work = Path(parent) / "run"
            work.mkdir()
            (work / "case.sh").write_bytes(script)
            pair[name] = run(binary, work)
            # Definition-site redirections may create a literal filename.
            shutil.rmtree(work)
    result = {"script": str(path.relative_to(HERE)), "sha256": sha(script),
              "verdict": "MATCH" if pair["rubash"] == pair["system"] else "DIFFERENCE"}
    for name, (status, out, err) in pair.items():
        result[name] = {"status": status, "stdout_hex": out.hex(), "stderr_hex": err.hex()}
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=4)
    parser.add_argument("ids", nargs="*", type=int, help="optional probe numbers")
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("need at least one round")
    # PR_SET_CHILD_SUBREAPER
    if ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) != 0:
        raise OSError("cannot enable subreaper")
    os.umask(0o022)
    scratch = ROOT / "target/issue-suites/results/c41"
    scratch.mkdir(parents=True, exist_ok=True)
    paths = sorted(p for folder in ("probes", "minimized")
                   for p in (HERE / folder).glob("*.sh")
                   if not args.ids or int(p.name[:3]) in args.ids)
    if not paths:
        parser.error("no scripts selected")
    report = {name: identify(binary) for name, binary in SHELLS.items()}
    report["comparison"] = "UNCALIBRATED — " + report["system"]["version"][0]
    report["nofile"] = resource.getrlimit(resource.RLIMIT_NOFILE)[0]
    report["rounds"] = args.rounds
    records = {}
    for iteration in range(args.rounds):
        for path in paths:
            try:
                row = measure(path, scratch)
            except Exception as error:
                error.add_note(f"{path.name}, round {iteration + 1}")
                raise
            if records.setdefault(path, row) != row:
                raise RuntimeError(f"Unstable capture in round {iteration + 1}: "
                                   f"{records[path]} vs {row}")
        print(f"Round {iteration + 1} complete ({len(paths)} pairs)", file=sys.stderr)
    report["records"] = list(records.values())
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
