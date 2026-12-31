"""Run each numbered file in a clean process and print lossless byte literals."""
import argparse
import subprocess
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shell", type=Path, help="path to the shell binary")
    args = parser.parse_args()
    shell = args.shell.resolve(strict=True)
    here = Path(__file__).resolve().parent
    for script in sorted(here.glob("[0-9][0-9]-*.sh")):
        result = subprocess.run(
            [shell, script.name],
            cwd=here,
            env={"LC_ALL": "C", "PATH": "/usr/bin:/bin"},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=10,
        )
        print(script.name, repr(result.stdout), repr(result.stderr),
              result.returncode, sep="\t")


if __name__ == "__main__":
    main()
