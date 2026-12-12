#!/usr/bin/env python3
"""POSIX-pty driver for the rubash#4412 single-prompt regression.

An interactive shell emits its prompt exactly once per prompt cycle
(GNU bash 5.3.20, same wiring: one emission per cycle). Pre-fix
rubash emitted it twice — the REPL's stderr render plus the tty
editor's first repaint — and the duplicate stayed in a driver's
buffer and poisoned the next status probe (the bash-completion
suite's fixture failure mode, rubash#2905: 2272 of 2296 cases
errored at setup before any completion behavior was tested).

Leg: single-prompt — spawn with a marker PS1, run two echo cycles;
at every checkpoint the marker count must equal the number of
prompt cycles so far, and each command's output must be readable
before the following prompt arrives.

Exit code 0 = leg passed; 1 = leg failed; 2 = no POSIX pty
available (Windows hosts skip; the face is Unix-pty only).

Usage: python3 pty_prompt_probe.py <rubash-binary> [leg ...]
Prints one `leg=PASS` / `leg=FAIL detail` line per requested leg.
"""

import os
import pty
import select
import subprocess
import sys
import tempfile
import time

MARKER = "ZZPROMPTZZ"


class Shell:
    def __init__(self, binary):
        self.master, slave = pty.openpty()
        self.proc = subprocess.Popen(
            [binary, "--norc", "-i"],
            stdin=slave,
            stdout=slave,
            stderr=slave,
            start_new_session=True,
            close_fds=True,
            cwd=tempfile.gettempdir(),
            env={"PATH": "/usr/bin:/bin", "TERM": "xterm",
                 "HOME": tempfile.gettempdir(), "PS1": MARKER + " "},
        )
        os.close(slave)
        self.chunks = []

    def _pump(self, timeout):
        end = time.time() + timeout
        while time.time() < end:
            r, _, _ = select.select([self.master], [], [], 0.1)
            if self.master in r:
                try:
                    data = os.read(self.master, 4096)
                except OSError:
                    return False
                if not data:
                    return False
                self.chunks.append(data)
        return True

    def text(self):
        return b"".join(self.chunks).decode("utf-8", "backslashreplace")

    def write(self, keys):
        os.write(self.master, keys.encode())

    def prompt_count(self):
        return self.text().count(MARKER)

    def wait_prompt_count(self, want, timeout=15.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            self._pump(0.2)
            if self.prompt_count() >= want:
                return True
        return False

    def settle(self, seconds=0.6):
        self._pump(seconds)

    def output_line(self, needle, timeout=12.0):
        """Wait for an output line carrying `needle` that is not the
        echoed command line (the echo always contains 'echo')."""
        deadline = time.time() + timeout
        while time.time() < deadline:
            self._pump(0.2)
            for line in self.text().split("\n"):
                if needle in line and "echo" not in line:
                    return line.strip()
        return None

    def wait_exit(self, timeout=12.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            if self.proc.poll() is not None:
                return self.proc.returncode
            self._pump(0.2)
        return None


def leg_single_prompt(binary):
    s = Shell(binary)
    try:
        if not s.wait_prompt_count(1):
            return f"no startup prompt; tail={s.text()[-200:]!r}"
        s.settle()
        if s.prompt_count() != 1:
            return (f"startup prompt emitted {s.prompt_count()} times, "
                    f"want 1; tail={s.text()[-200:]!r}")
        for cycle, token in ((2, "token-one-4412"), (3, "token-two-4412")):
            s.write(f"echo {token}\n")
            if s.output_line(token) is None:
                return (f"cycle {cycle}: command output {token} not "
                        f"readable; tail={s.text()[-200:]!r}")
            if not s.wait_prompt_count(cycle):
                return (f"cycle {cycle}: next prompt never arrived; "
                        f"tail={s.text()[-200:]!r}")
            s.settle()
            if s.prompt_count() != cycle:
                return (f"cycle {cycle}: prompt emitted "
                        f"{s.prompt_count()} times total, want {cycle}; "
                        f"tail={s.text()[-200:]!r}")
        s.write("exit\n")
        rc = s.wait_exit()
        if rc != 0:
            return f"shell exit rc={rc}, want 0"
        return None
    finally:
        if s.proc.poll() is None:
            s.proc.kill()


LEGS = {"single-prompt": leg_single_prompt}


def main(argv):
    binary = argv[1]
    requested = argv[2:] or list(LEGS)
    failed = False
    for leg in requested:
        detail = LEGS[leg](binary)
        if detail is None:
            print(f"{leg}=PASS")
        else:
            failed = True
            print(f"{leg}=FAIL {detail}")
    return 1 if failed else 0


if __name__ == "__main__":
    try:
        import pty  # noqa: F401
    except ImportError:
        print("SKIP no POSIX pty module")
        sys.exit(2)
    sys.exit(main(sys.argv))
