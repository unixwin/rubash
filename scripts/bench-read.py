"""Compare Bash 5.3.20 and two Rubash builds using the same script files."""

import argparse
import os
from pathlib import Path
from statistics import median
import subprocess
import tempfile
import time


def workloads(root):
    # Opened by the parent, so fd 0 uses the inherited stdin decoder.
    data = b"x" * (256 * 1024 - 1) + b"\0"
    (root / "input").write_bytes(data)
    script = """IFS= read -r -d '' x
echo $? ${#x}
"""
    yield "stdin", script, "0 262143", None
    yield "pipe", script, "0 262143", data

    # Opened by the shell, once per loop.
    for name, count, size, delim in [
        ("big", 1, 4194304, b"\0"),
        ("blocks", 1024, 4096, b"\0"),
        ("nul", 10000, 16, b"\0"),
        ("line", 10000, 16, b"\n"),
    ]:
        (root / name).write_bytes((b"x" * (size - 1) + delim) * count)
        opts = " -d ''" if delim == b"\0" else ""
        script = f"i=0; while IFS= read -r{opts} x; do ((++i)); done < {name}\necho $i\n"
        yield name, script, str(count), None

    # Repeated setup, with the same loop as a control.
    for name, command in [
        ("plain", ":"),
        ("in", ": < line"),
        ("out", ": > /dev/null"),
        ("read", "read -r x < line"),
        ("readnul", "IFS= read -r -d '' x < nul"),
    ]:
        yield name, f"for ((i=0;i<5000;i++)); do {command}; done\necho $i\n", "5000", None


def compare(root, shells, locale):
    env = dict(os.environ, LC_ALL=locale)
    for name, script, expected, data in workloads(root):
        path = root / (name + ".sh")
        path.write_text(script)
        samples = [[] for _ in shells]
        for run in range(8):
            for offset in range(len(shells)):
                index = (run + offset) % len(shells)
                with (root / "input").open("rb") as src:
                    start = time.perf_counter_ns()
                    result = subprocess.run(
                        [shells[index], path.name], cwd=root, env=env, timeout=15,
                        stdin=src if data is None else None, input=data,
                        capture_output=True, check=True,
                    )
                    elapsed = (time.perf_counter_ns() - start) / 1e6
                if result.stdout != (expected + "\n").encode() or result.stderr:
                    raise RuntimeError(result)
                if run:
                    samples[index].append(elapsed)
        print(locale, name, *(f"{median(s):.2f}" for s in samples), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shells", nargs=3, type=Path, help="GNU Bash, before, after")
    args = parser.parse_args()
    print("locale case GNU_ms before_ms after_ms")
    with tempfile.TemporaryDirectory() as tmp:
        for locale in ("C.UTF-8", "C"):
            compare(Path(tmp), [s.resolve(strict=True) for s in args.shells], locale)
