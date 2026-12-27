#!/usr/bin/env python3
"""Measure a CLI user's complete function inventory, with and without attributes.

Cold is process launch through the first complete 'declare -F' response.
Warm is time from releasing the same shell's stdin barrier through the next
16 complete listings, divided by 16. Both include writing/reading the output.
Use a Linux parent on an idle pinned CPU. Neither command execution nor timing
depends on the system shell. All three shells consume the same script file.
"""
import argparse
import hashlib
import json
import math
import os
import signal
import statistics
import subprocess
import tempfile
import time
from pathlib import Path


COUNT, REPEATS = 512, 16


def fixture(marked):
    names = [f"task_{i:04d}" for i in range(COUNT)]
    lines = [f"{name}() {{ :; }}" for name in reversed(names)]
    if marked:
        lines += ["declare -fr " + " ".join(names[::2]) + ' || exit "$?"',
                  "declare -fx " + " ".join(names[1::4] + names[::4]) + ' || exit "$?"']
    lines += ['declare -F || exit "$?"', 'read -r start || exit "$?"',
              "for pass in " + " ".join(map(str, range(REPEATS))) + "; do",
              '    declare -F || exit "$?"', 'done']
    flags = ("frx", "fx", "fr", "f") if marked else ("f",) * 4
    expected = "".join(f"declare -{flags[i % 4]} {name}\n" for i, name in enumerate(names))
    return ("\n".join(lines) + "\n").encode(), expected.encode()


def deadline(*_):
    raise TimeoutError("shell did not finish in 30 s")


def measure(shell, script, env, listing):
    # The untimed preflight below first validates the exact response sizes.
    with tempfile.TemporaryFile() as err:
        start = time.perf_counter_ns()
        with subprocess.Popen([shell, script], cwd=script.parent, env=env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err) as child:
            signal.alarm(30)
            try:
                first = child.stdout.read(len(listing))
                cold = time.perf_counter_ns() - start
                start = time.perf_counter_ns()
                child.stdin.write(b"\n")
                child.stdin.flush()
                rest = child.stdout.read(len(listing) * REPEATS)
                warm = (time.perf_counter_ns() - start) / REPEATS
                extra = child.stdout.read()
                rc = child.wait()
            finally:
                signal.alarm(0)
                if child.poll() is None:
                    child.kill()
        err.seek(0)
        if rc or err.read() or first != listing or rest != listing * REPEATS or extra:
            raise RuntimeError(f"{shell}: measured stdout, stderr or exit status changed")
        return cold, warm


def summary(ns):
    return {"p50_ms": statistics.median(ns) / 1e6,
            "p95_ms": sorted(ns)[math.ceil(.95 * len(ns)) - 1] / 1e6,
            "samples_ns": ns}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path, nargs="?")
    parser.add_argument("--runs", type=int, default=21)
    args = parser.parse_args()
    if args.runs < 20:
        parser.error("use at least 20 runs for p95")
    shells = {key: path.resolve(strict=True) for key, path in vars(args).items()
              if isinstance(path, Path)}
    signal.signal(signal.SIGALRM, deadline)
    report = {"functions": COUNT, "warm_listings": REPEATS,
              "affinity": sorted(os.sched_getaffinity(0)), "binaries": {}}
    with tempfile.TemporaryDirectory() as work:
        env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": work, "TERM": "dumb"}
        for key, shell in shells.items():
            version = subprocess.check_output([shell, "--version"], env=env, timeout=10)
            if key == "reference" and not version.startswith(b"GNU bash, version 5.3.20("):
                parser.error("reference must be GNU Bash 5.3.20")
            report["binaries"][key] = {"sha256": hashlib.sha256(shell.read_bytes()).hexdigest(),
                                        "version": version.decode().splitlines()[0]}
        for case in ("plain", "marked"):
            source, listing = fixture(case == "marked")
            script = Path(work) / (case + ".sh")
            script.write_bytes(source)
            expected = listing * (1 + REPEATS)
            for key, shell in shells.items():
                run = subprocess.run([shell, script], cwd=work, env=env, input=b"\n",
                                     timeout=30, capture_output=True)
                if (run.returncode, run.stdout, run.stderr) != (0, expected, b""):
                    raise RuntimeError(f"{key}/{case}: rc={run.returncode}, "
                                       f"stdout bytes={len(run.stdout)}, stderr={run.stderr[:160]!r}")
            samples = {key: [] for key in shells}
            order = list(shells)
            for _ in range(args.runs):
                for key in order:
                    samples[key].append(measure(shells[key], script, env, listing))
                order = order[1:] + order[:1]
            report[case] = {"script_sha256": hashlib.sha256(source).hexdigest(),
                            "stdout_sha256": hashlib.sha256(expected).hexdigest(),
                            "stdout_bytes": len(expected), "stderr_bytes": 0, "exit": 0}
            for key, times in samples.items():
                cold, warm = zip(*times)
                report[case][key] = {"cold": summary(cold), "warm": summary(warm)}
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
