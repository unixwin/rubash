"""Print each script's name, stdout bytes, stderr bytes and exit status as TSV."""
import argparse
import subprocess
from pathlib import Path


def observe(shell, script):
    result = subprocess.run(
        [shell, script.name],
        cwd=script.parent,
        env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"},
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=10,
    )
    return result.stdout, result.stderr, result.returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shell", type=Path, help="path to the shell binary")
    parser.add_argument("--repeat", type=int, default=1, help="require N identical runs per file")
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("--repeat must be positive")
    shell = args.shell.resolve(strict=True)
    here = Path(__file__).resolve().parent
    for script in sorted(here.glob("[0-9][0-9]-*.sh")):
        first = observe(shell, script)
        for run in range(2, args.repeat + 1):
            current = observe(shell, script)
            if first != current:
                raise SystemExit(f"{script.name} changed on run {run}: {first!r} != {current!r}")
        print(script.name, *map(repr, first), sep="\t")


if __name__ == "__main__":
    main()
