#!/usr/bin/env python3
"""Check every listing against explicit named queries after each individual write."""
import argparse
import csv
from hashlib import sha256
from pathlib import Path
import re
import subprocess
import tempfile


def run(binary, cwd, script):
    (cwd / "case.sh").write_text(script)
    proc = subprocess.run(
        [binary, "--noprofile", "--norc", "case.sh"], cwd=cwd,
        env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(cwd), "TERM": "dumb"},
        stdin=subprocess.DEVNULL, capture_output=True, timeout=10,
    )
    if proc.returncode or proc.stderr:
        raise RuntimeError((binary, script, proc.returncode, proc.stderr))
    return proc.stdout


def verify(output, names):
    # A named query uses option_enabled() on both revisions. Some options are
    # off, so its status may be 1. Its bytes provide an independent row oracle.
    lines = output.splitlines(keepends=True)
    named = lines[:len(names)]
    on, off = [], []
    plain, enabled, disabled = [], [], []
    for name, row in zip(names, named, strict=True):
        if row == f"shopt -s {name}\n".encode():
            on.append(row)
            human = f"{name:<20}\ton\n".encode()
            enabled.append(human)
        elif row == f"shopt -u {name}\n".encode():
            off.append(row)
            human = f"{name:<20}\toff\n".encode()
            disabled.append(human)
        else:
            raise ValueError(row)
        plain.append(human)
    expected = b"".join(named + plain + named + enabled + disabled + on + on + off + off)
    if output != expected:
        raise ValueError("A listing differs from the named rows")
    return len(on), len(off)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("binaries", nargs="+", metavar="label=/path/to/rubash")
    args = parser.parse_args()
    bins = {label: Path(path).resolve(strict=True)
            for label, path in (item.split("=", 1) for item in args.binaries)}
    with tempfile.TemporaryDirectory(dir=args.output.parent) as tmp, args.output.open(
            "x", newline="") as stream:
        cwd = Path(tmp).resolve()
        reference = run(next(iter(bins.values())), cwd, "shopt -p\n")
        names = re.findall(r"^shopt -[su] ([a-z0-9_]+)$", reference.decode(), re.M)
        if not names or names != sorted(set(names)) or len(names) != len(reference.splitlines()):
            raise ValueError("Unexpected reference listing")
        forms = ["shopt", "shopt -p", "shopt -s", "shopt -u", "shopt -sp",
                 "shopt -ps", "shopt -up", "shopt -pu"]
        check = "shopt -p -- " + " ".join(names) + " || test $? = 1 || exit 91\n"
        check += "".join(f"{form} || exit 92\n" for form in forms)
        states = [":"] + [f"shopt -{flag} {name}" for flag in "su" for name in names]
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["setup", "enabled", "disabled", *bins])
        for setup in states:
            script = setup + " || exit 90\n" + check
            outputs = [run(binary, cwd, script) for binary in bins.values()]
            for output in outputs:
                on, off = verify(output, names)
            writer.writerow([setup, on, off, *(sha256(o).hexdigest() for o in outputs)])
            if len(set(outputs)) != 1:
                raise ValueError(f"Differential mismatch after {setup}")
        print(len(names), "options,", len(states), "setups,", len(forms),
              "forms per setup,", len(bins), "binaries, all matched")


if __name__ == "__main__":
    main()
