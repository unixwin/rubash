"""Capture a fresh shell process per LF script. Use a built executable as argv[1]."""

import argparse
from pathlib import Path
import subprocess
import tempfile


HERE = Path(__file__).resolve().parent
EXTRA_ENV = {
    "n5-invalid-env": {"ZENV-bad": "x", "ZENV.good": "y", "ZENV_ok": "z"},
    "n6-import": {"SECONDS": "17", "GROUPS": "23", "PIPESTATUS": "41"},
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shell", type=Path)
    shell = parser.parse_args().shell.resolve(strict=True)
    for script in sorted(HERE.glob("*.sh")):
        env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8", "HOME": "/"}
        env.update(EXTRA_ENV.get(script.stem, {}))
        with tempfile.TemporaryDirectory() as cwd:
            options = dict(cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                           capture_output=True, timeout=10, check=False)
            result = subprocess.run([shell, script], **options)
            # The PR's regression test passes the command via -c.
            if script.stem in {"24-first-command", "25-after-noop"}:
                command = script.read_bytes().removesuffix(b"\n")
                direct = subprocess.run([shell, "-c", command], **options)
                if (direct.stdout, direct.stderr, direct.returncode) != (
                    result.stdout, result.stderr, result.returncode
                ):
                    raise RuntimeError(f"{script.name}: -c differs from script: {direct!r}")
        # Bytes repr preserves empty output, trailing LF, and non-UTF-8 bytes.
        print(script.stem, repr(result.stdout), repr(result.stderr),
              result.returncode, sep="\t")


if __name__ == "__main__":
    main()
