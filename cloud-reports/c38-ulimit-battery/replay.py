"""Run the C38 files, emitting one metadata record then one JSON line per case.

Redirect output somewhere under target/issue-suites/results/. Decode each
stream by encoding the parsed JSON string as Latin-1 to recover the bytes.
"""
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
WORK = ROOT / "target/issue-suites/results/c38"
RUBASH = ROOT / "target/debug/rubash"
BASH = Path("/usr/bin/bash")
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": "."}


def run(shell, source):
    # Keep the script argument stable even for line-numbered diagnostics.
    with tempfile.TemporaryDirectory(dir=WORK) as tmp:
        (Path(tmp) / "probe.sh").write_bytes(source)
        with subprocess.Popen(
            [shell, "probe.sh"], cwd=tmp, env=ENV, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True,
        ) as proc:
            try:
                out, err = proc.communicate(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(proc.pid, signal.SIGKILL)
                proc.communicate()
                raise  # A timeout is not a verdict.
            return out, err, proc.returncode


def describe(result):
    out, err, status = result
    return {"stdout": out.decode("latin1"), "stderr": err.decode("latin1"), "status": status}


def compare(path):
    source = path.read_bytes()
    rubash = run(RUBASH, source)
    system = run(BASH, source)
    return {
        "file": path.relative_to(HERE).as_posix(),
        "verdict": "MATCH" if rubash == system else "DIFFERENCE",
        "rubash": describe(rubash), "system": describe(system),
    }


def version(binary):
    return subprocess.check_output([binary, "--version"], env=ENV, timeout=5).decode().splitlines()


if __name__ == "__main__":
    WORK.mkdir(parents=True, exist_ok=True)
    print(json.dumps({
        "comparison": "UNCALIBRATED " + version(BASH)[0],
        "rubash": version(RUBASH),
        "prlimit": version("prlimit")[0],
        "kernel": os.uname().release,
        "euid": os.geteuid(),
        "limits": Path("/proc/self/limits").read_text(),
    }))
    for folder in ("probes", "minimized"):
        for path in sorted((HERE / folder).glob("*.sh")):
            print(json.dumps(compare(path)), flush=True)
