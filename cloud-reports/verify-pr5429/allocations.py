"""Count glibc allocation calls in separate Rubash processes, without timing."""
import csv
from pathlib import Path
import subprocess
import sys
import tempfile

from bench import LOOPS, binaries, environment, loop, run


def measure(work, shells):
    so = work / "calls.so"
    subprocess.run(["cc", "-O2", "-shared", "-fPIC", Path(__file__).with_name("calls.c"),
                    "-o", so], check=True)
    output = csv.writer(sys.stdout, lineterminator="\n")
    output.writerow(["shape", "revision", "calls_1000", "calls_11000", "calls_per_iter"])
    for name in LOOPS:
        for label, shell in shells.items():
            totals = []
            for n in (1000, 11000):
                (work / "loop.sh").write_text(loop(name, n))
                count_file = work / "calls"
                env = dict(environment(work), LD_PRELOAD=str(so), CALLS_FILE=str(count_file))
                run([shell, "loop.sh"], work, env)
                totals.append(int(count_file.read_text()))
                count_file.unlink()
            output.writerow([name, label, *totals, (totals[1] - totals[0]) / 10000])


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        measure(Path(tmp), binaries(sys.argv[1:]))
