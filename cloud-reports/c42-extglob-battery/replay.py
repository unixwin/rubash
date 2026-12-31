"""Run the C42 script files in isolation and verify both the corpus and reductions."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
BASH = Path("/usr/bin/bash")
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": ".", "TZ": "UTC"}


def version(exe):
    return subprocess.check_output([exe, "--version"], env=ENV, timeout=5).decode().splitlines()


def run(exe, source):
    # Keep the script out of reach of unqualified globs. The relative name
    # passed to the shell is also part of the observed diagnostic bytes.
    with tempfile.TemporaryDirectory() as dirname:
        root = Path(dirname)
        (root / "p.sh").write_bytes(source)
        (root / "work").mkdir()
        proc = subprocess.run([exe, "../p.sh"], stdin=subprocess.DEVNULL,
                              cwd=root / "work", env=ENV, capture_output=True, timeout=5)
    if proc.returncode < 0:
        raise RuntimeError(f"{exe} terminated by signal {-proc.returncode}")
    return proc.stdout, proc.stderr, proc.returncode


def streams(triple):
    out, err, status = triple
    # Latin-1 is a reversible byte mapping for JSON, including NUL and non-UTF-8.
    return dict(stdout=out.decode("latin1"), stderr=err.decode("latin1"), status=status)


def compare(rubash, source):
    left = run(rubash, source)
    right = run(BASH, source)
    return dict(verdict="MATCH" if left == right else "DIFFERENCE",
                rubash=streams(left), bash=streams(right))


def collect(rubash, reductions):
    label = "UNCALIBRATED " + version(BASH)[0]
    results = {}
    for path in sorted(HERE.glob("*.sh")):
        source = path.read_bytes()
        row = compare(rubash, source)
        row["sha256"] = hashlib.sha256(source).hexdigest()
        for stage, script in reductions.get(path.stem, {}).items():
            reduced = compare(rubash, script.encode("ascii"))
            row[stage] = dict(script=script, **reduced)
        results[path.stem] = row
    return dict(reference=label, rubash_version=version(rubash), probes=results)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rubash", type=Path, help="path to the rubash executable")
    args = parser.parse_args()
    original = json.loads((HERE / "results.json").read_text())
    rows = original["probes"]
    reductions = {}
    for key, row in rows.items():
        if row["verdict"] == "DIFFERENCE":
            stages = {"minimum": row["minimum"]["script"]}
            if "focused" in row:
                stages["focused"] = row["focused"]["script"]
            reductions[key] = stages
    current = collect(args.rubash.resolve(), reductions)
    print(current["reference"])
    print(*current["rubash_version"], sep="\n")
    if current["reference"] != original["reference"]:
        raise SystemExit("System Bash version changed")
    changed = [k for k in sorted(rows.keys() | current["probes"].keys())
               if rows.get(k) != current["probes"].get(k)]
    if changed:
        raise SystemExit("Changed records: " + ", ".join(changed))
    print(f"Reproduced {len(rows)} probes and all reductions for {len(reductions)} differences.")


if __name__ == "__main__":
    main()
