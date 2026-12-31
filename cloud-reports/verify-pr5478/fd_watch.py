#!/usr/bin/env python3
"""Compare Rubash's /proc tests with the parent's view of the child's kernel fds."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time


COUNT = """count() {
    local f
    for f in /proc/$$/fd/*; do
        [ "$f" -ef in ] && echo "$f"
    done
    echo end
}
exec < in
"""
PAUSE = """count
echo "$$" > ready{stage}
while [[ ! -e resume{stage} ]]; do :; done
"""


def snapshot(child, root, stage):
    ready = root / f"ready{stage}"
    deadline = time.monotonic() + 8
    while not (ready.exists() and ready.read_bytes().endswith(b"\n")):
        if time.monotonic() >= deadline or child.poll() is not None:
            raise RuntimeError(f"stage {stage} did not become ready")
        time.sleep(0.002)
    if int(ready.read_text()) != child.pid:
        raise RuntimeError("shell PID differs from child")
    proc = Path(f"/proc/{child.pid}/fd")
    result = {"fd0_exists": (proc / "0").is_symlink()}
    for path in (root / "in", root / "data"):
        result[path.name] = sorted(int(fd.name) for fd in proc.iterdir()
                                   if fd.exists() and fd.samefile(path))
    (root / f"resume{stage}").touch()
    return result


def run(binary):
    with tempfile.TemporaryDirectory() as td:
        root = Path(td)
        (root / "in").write_bytes(b"a\nb\n")
        (root / "data").write_bytes(b"one\ntwo\n")
        script = COUNT + PAUSE.format(stage=0) + "read x < data\n" + PAUSE.format(stage=1)
        script += "read y < data\n" + PAUSE.format(stage=2) + 'read z\necho "$x $y $z"\n'
        (root / "watch.sh").write_text(script)
        child = subprocess.Popen([binary, "watch.sh"], cwd=td, stdin=subprocess.DEVNULL,
                                 env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": td},
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            kernel = [snapshot(child, root, i) for i in range(3)]
            out, err = child.communicate(timeout=8)
            # Normalize the PID only in this supplementary descriptor listing.
            prefix = f"/proc/{child.pid}/fd/".encode()
            return dict(kernel=kernel, stdout=repr(out.replace(prefix, b"/proc/PID/fd/")),
                        stderr=repr(err), status=child.returncode)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()


if __name__ == "__main__":
    print(json.dumps(run(Path(sys.argv[1]).resolve(strict=True))))
