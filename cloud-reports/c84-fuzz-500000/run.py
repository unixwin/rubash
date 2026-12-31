"""Run the C84 files on Linux, recording the complete, unmodified streams."""
import argparse
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
import ctypes
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import signal
import subprocess
import tempfile

from generate import CORPUS, HERE, SEEDS, derive

ROOT = HERE.parents[1]
WORK = ROOT / "target/issue-suites/results/c84-fuzz-500000"
SHELLS = {"rubash": ROOT / "target/debug/rubash", "bash": Path("/usr/bin/bash")}
FIXTURES = [
    "d/a1.txt", "d/a2.txt", "d/a b.txt", "d/b1.txt", "d/b2.dat", "d/ab.txt",
    "d/.a.txt", "d/A1.txt", "d/x", "d/sub/a2.txt", "d/sub/b1.txt",
    "d/sub/.hidden", "d/sub/deep/a1.txt",
]
FIELDS = ("stdout", "stderr", "status")
TIMEOUT = 5


def init_worker():
    WORK.mkdir(parents=True, exist_ok=True)
    # Linux PR_SET_CHILD_SUBREAPER. Reap orphaned process substitutions here.
    if ctypes.CDLL(None).prctl(36, 1, 0, 0, 0):
        raise OSError("prctl(PR_SET_CHILD_SUBREAPER)")


def fixture(folder):
    for name in FIXTURES:
        path = folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.touch()


def execute(argv, folder):
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(folder)}
    with subprocess.Popen(argv, cwd=folder, env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          start_new_session=True) as proc:
        try:
            out, err = proc.communicate(timeout=TIMEOUT)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.communicate()
            raise  # No artificial verdict or exit status for a timeout.
        finally:
            try:
                while os.waitpid(-proc.pid, 0):
                    pass
            except ChildProcessError:
                pass
    return {"stdout": out, "stderr": err, "status": proc.returncode}


def compare(script, check_syntax=False):
    # The grammar only reads d/. case.sh has the same path for both shells.
    with tempfile.TemporaryDirectory(dir=WORK) as name:
        folder = Path(name)
        fixture(folder)
        (folder / "case.sh").write_bytes(script)
        if check_syntax:
            check = execute([SHELLS["bash"], "-n", "case.sh"], folder)
            if check["status"]:
                raise ValueError((script, check))
        pair = {key: execute([exe, "case.sh"], folder) for key, exe in SHELLS.items()}
    diff = [k for k in FIELDS if pair["rubash"][k] != pair["bash"][k]]
    for observations in pair.values():
        for field in ("stdout", "stderr"):
            # Reversible byte-to-codepoint mapping, only after comparison.
            observations[field] = observations[field].decode("latin1")
    return {"verdict": "DIVERGENCE" if diff else "MATCH", "diff": diff, **pair}


def metadata():
    data = {"python": platform.python_version(), "timeout": TIMEOUT, "fixtures": FIXTURES}
    for name, exe in SHELLS.items():
        version = subprocess.check_output([exe, "--version"], env={"LC_ALL": "C"}).decode()
        data[name] = {"version": version, "sha256": sha256(exe.read_bytes()).hexdigest()}
    data["comparison"] = "UNCALIBRATED " + data["bash"]["version"].splitlines()[0]
    return data


def run_seed(seed):
    src = (CORPUS / f"{seed}.sh").read_bytes()
    generated, features = derive(seed)
    if src != generated:
        raise ValueError(f"corpus differs at seed {seed}")
    return {"seed": seed, "sha256": sha256(src).hexdigest(), "features": features,
            **compare(src, check_syntax=True)}


def record(path, data, rows):
    with path.open("w", encoding="ascii") as handle:
        handle.write('{\n  "environment": ' + json.dumps(data, indent=2))
        handle.write(',\n  "cases": [\n    ')
        handle.write(',\n    '.join(json.dumps(r) for r in rows))
        handle.write('\n  ]\n}\n')


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="results JSON file")
    parser.add_argument("--jobs", type=int, default=4)
    args = parser.parse_args()
    data = metadata()
    print(data["comparison"], flush=True)
    with ProcessPoolExecutor(args.jobs, initializer=init_worker) as pool:
        rows = list(pool.map(run_seed, SEEDS, chunksize=5))
    if len({r["sha256"] for r in rows}) != len(SEEDS):
        raise ValueError("duplicate script")
    record(args.output, data, rows)
    print(Counter(r["verdict"] for r in rows))
    print(Counter(tuple(r["diff"]) for r in rows))
