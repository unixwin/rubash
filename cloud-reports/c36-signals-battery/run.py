#!/usr/bin/env python3
"""Run C36 file probes in isolated sessions. Output a lossless JSON ledger."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import resource
import signal
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BASH = Path("/usr/bin/bash")
RUBASH = ROOT / "target/debug/rubash"
ENV = dict(PATH="/usr/bin:/bin", HOME=".", LC_ALL="C", TZ="UTC")
TIMEOUT = 5


def setup():
    # No inherited ignores, blocked signals, or core files from the driver.
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    signal.pthread_sigmask(signal.SIG_SETMASK, [])
    for sig in (signal.SIGINT, signal.SIGQUIT, signal.SIGCHLD, signal.SIGWINCH,
                signal.SIGURG, signal.SIGUSR1, signal.SIGUSR2, signal.SIGHUP,
                signal.SIGTERM, signal.SIGPIPE):
        signal.signal(sig, signal.SIG_DFL)


def measure(shell, source):
    with tempfile.TemporaryDirectory(prefix="c36-") as work:
        Path(work, "p.sh").write_bytes(source)
        with subprocess.Popen(
            [shell, "p.sh"], cwd=work, env=ENV, start_new_session=True,
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            preexec_fn=setup,
        ) as child:
            try:
                out, err = child.communicate(timeout=TIMEOUT)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                child.communicate()
                raise
            return dict(stdout=out, stderr=err, status=child.returncode)


def pair(source):
    return dict(rubash=measure(RUBASH, source), bash=measure(BASH, source))


def digest(data):
    return hashlib.sha256(data).hexdigest()


def identify(shell):
    version = subprocess.check_output([shell, "--version"], env=ENV, text=True)
    return dict(path=str(shell.relative_to(ROOT) if shell == RUBASH else shell),
                version=version.splitlines()[0], build=version.splitlines()[-1]
                if shell == RUBASH else None, sha256=digest(shell.read_bytes()))


def capture(path, repeat):
    source = path.read_bytes()
    first = pair(source)
    for _ in range(1, repeat):
        again = pair(source)
        if again != first:
            raise ValueError(f"unstable {path.name}: {first!r} vs {again!r}")
    verdict = "MATCH" if first["rubash"] == first["bash"] else "DIFFERENCE"
    encoded = {k: dict(stdout=v["stdout"].hex(), stderr=v["stderr"].hex(),
                       status=v["status"]) for k, v in first.items()}
    return dict(sha256=digest(source), verdict=verdict, **encoded)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("--pattern", default="*.sh")
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("repeat must be positive")
    ledger = dict(comparison="UNCALIBRATED", bash=identify(BASH), rubash=identify(RUBASH),
                  kernel=platform.release(), machine=platform.machine(),
                  repeats=args.repeat, streams="hex", status="subprocess.returncode",
                  probes={}, minimized={})
    for path in sorted((HERE / "probes").glob(args.pattern)):
        record = capture(path, args.repeat)
        ledger["probes"][path.name] = record
        small = HERE / "minimized" / path.name
        if small.is_file():
            reduced = capture(small, args.repeat)
            if record["verdict"] != "DIFFERENCE" or reduced["verdict"] != "DIFFERENCE":
                raise ValueError(f"divergence changed for {path.name}")
            ledger["minimized"][path.name] = reduced
    if not ledger["probes"]:
        parser.error("no probes selected")
    print(json.dumps(ledger, indent=2))


if __name__ == "__main__":
    main()
