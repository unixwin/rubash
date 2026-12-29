#!/usr/bin/env python3
"""rubash#2905 pexpect bridge relay: rubash TTY line-editor byte normalizer.

Problem (measured in the eco-2905 lane, see issue #2905):
  rubash's interactive line editor prints every prompt twice in the byte
  stream -- the expanded prompt, then an empty-buffer repaint frame
  ``\\r<prompt><buf>ESC[K\\rESC[<col>C`` (console_readline::redraw_line),
  and repaints after every keystroke. The bash-completion pytest suite
  (conftest.py) syncs on GNU readline bytes -- prompt once, plain tty echo,
  ``echo $?`` status probe anchored at line start -- so unmodified it
  errors every test at fixture setup (status "unknown") and TAB never
  reaches a completion listing the suite can read.

What this relay does (transport only, no completion semantics):
  * Spawns the real shell on its own pty (24x240, like conftest) and
    forwards the harness's input bytes to it unchanged.
  * Passes the shell's output through verbatim EXCEPT for repaint frames,
    which it converts to plain incremental echo: for a frame carrying buffer
    ``B`` it emits only ``B`` past what was already emitted for this line.
    The prompt itself is emitted once (the shell's own print); the frame's
    duplicate prompt and its ESC[K / cursor-position bytes are dropped.
  * Anything that is not a repaint frame (command output, completion
    listings, errors, prompts) passes through byte-for-byte.

What it never does: it does not invent, suppress, or reorder completion
results; it does not touch the suite, its assertions, or expected values;
it does not modify the shell. If the shell completes nothing, the suite
sees nothing -- exactly as the shell behaved.

Usage (conftest spawns ``$BASH_COMPLETION_TEST_BASH --norc``):
    BASH_COMPLETION_TEST_BASH="/path/ecosuite-bash-completion-relay.py /path/to/rubash"
    -> argv: relay.py /path/to/rubash --norc
Prompt tail is taken from env RELAY_PROMPT_TAIL (default "/@", the
suite's PS1). Only frames whose prompt tail matches are normalized.
"""

import fcntl
import os
import re
import signal
import struct
import sys
import termios
import threading

PROMPT_TAIL = os.environ.get("RELAY_PROMPT_TAIL", "/@")
# Frame: CR prompt-tail buffer ESC[K CR ESC[<col>C
FRAME_RE = re.compile(
    rb"\r" + re.escape(PROMPT_TAIL.encode()) + rb"([^\r\n]*?)\x1b\[K\r\x1b\[(\d{1,8})C",
    re.DOTALL,
)


def set_winsize(fd, rows=24, cols=240):
    try:
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
    except OSError:
        pass


class NiuFrames:
    """Translate niu 1.5's fixed 24-row repaint protocol to relay frames."""

    prompt = PROMPT_TAIL.encode()
    redraw = b"\x1b[0m\x1b[?25l\x1b[24;1H\x1b[24;1H\x1b[J" + prompt
    show = b"\x1b[?25h"
    controls = {
        b"\x1b[?2004h\x1b[?25l": b"",
        b"\x1b[?2004l": b"",
        b"\x1b[J\r\n": b"\r\n",
    }

    def __init__(self):
        self.pending = b""

    def feed(self, chunk):
        data = self.pending + chunk
        output = bytearray()
        while data:
            if data.startswith(self.redraw):
                end = data.find(self.show, len(self.redraw))
                if end < 0 and len(data) < 65536:
                    break
                if end >= 0:
                    buf = data[len(self.redraw):end]
                    if not buf:
                        output.extend(self.prompt)
                    width = str(len(self.prompt) + len(buf)).encode()
                    output.extend(b"\r" + self.prompt + buf + b"\x1b[K\r\x1b[" + width + b"C")
                    data = data[end + len(self.show):]
                    continue
            if any(key.startswith(data) and key != data
                   for key in (*self.controls, self.redraw)):
                break
            for key, replacement in self.controls.items():
                if data.startswith(key):
                    output.extend(replacement)
                    data = data[len(key):]
                    break
            else:
                pos = data.find(b"\x1b", 1)
                if pos < 0:
                    pos = len(data)
                output.extend(data[:pos])
                data = data[pos:]
        self.pending = data
        return bytes(output)


class Repaints:
    """Reduce complete repaint frames, retaining incomplete ones across reads."""

    prefix = b"\r" + PROMPT_TAIL.encode()

    def __init__(self, incremental=False):
        self.incremental = incremental
        self.line = b""
        self.pending = b""
        self.emitted = b""

    def feed(self, chunk):
        data = self.pending + chunk
        out = bytearray()
        pos = 0
        while pos < len(data):
            start = data.find(b"\r", pos)
            if start < 0:
                start = len(data)
            plain = data[pos:start]
            out.extend(plain)
            if b"\n" in plain:
                self.emitted = b""
            # Current Unix rubash appends ordinary keys directly and
            # falls back to a full frame for replacement edits. Remember
            # the visible prompt line even when split across PTY reads.
            if self.incremental and plain:
                self.line = (self.line + plain).rsplit(b"\n", 1)[-1][-65536:]
                if self.line.startswith(self.prefix[1:]):
                    self.emitted = self.line[len(self.prefix) - 1:]
            pos = start
            if pos == len(data):
                break
            match = FRAME_RE.match(data, pos)
            if match and int(match[2]) == len(self.prefix) - 1 + len(match[1]):
                buf = match[1]
                if buf:
                    common = len(os.path.commonprefix([self.emitted, buf]))
                    out.extend(b"\b" * (len(self.emitted) - common))
                    out.extend(buf[common:])
                self.emitted = buf
                self.line = self.prefix[1:] + buf
                pos = match.end()
            elif not match and (
                self.prefix.startswith(data[pos:])
                or (data.startswith(self.prefix, pos)
                    and len(data) - pos < 65536 and b"\n" not in data[pos:])
            ):
                # The second CR belongs to ESC[K CR ESC[nC. Searching
                # backwards for the last CR would leak half a frame.
                break
            else:
                out.append(13)
                pos += 1
        self.pending = data[pos:]
        return bytes(out)


def main(argv):
    if len(argv) < 2:
        sys.stderr.write("usage: relay.py <shell> [args...]\n")
        return 2
    shell_argv = argv[1:]
    editor = os.environ.get("RELAY_EDITOR", os.path.basename(shell_argv[0]))
    niu = NiuFrames() if editor == "niu" else None
    frames = None if editor == "gnu" else Repaints(incremental=editor == "rubash")

    # The suite's pty is our stdio. Take it raw so the kernel neither
    # echoes the harness's bytes back nor turns ^C into SIGINT: both must
    # reach the shell as input bytes, exactly as with a real shell spawn.
    stdin_fd = sys.stdin.fileno()
    stdout_fd = sys.stdout.fileno()
    try:
        old_attr = termios.tcgetattr(stdin_fd)
        raw_attr = termios.tcgetattr(stdin_fd)
        # cfmakeraw equivalent
        raw_attr[0] &= ~(termios.BRKINT | termios.ICRNL | termios.INPCK
                         | termios.ISTRIP | termios.IXON)
        raw_attr[1] &= ~termios.OPOST
        raw_attr[2] |= termios.CS8
        raw_attr[3] &= ~(termios.ECHO | termios.ICANON | termios.IEXTEN
                         | termios.ISIG)
        raw_attr[6][termios.VMIN] = 1
        raw_attr[6][termios.VTIME] = 0
        termios.tcsetattr(stdin_fd, termios.TCSANOW, raw_attr)
    except (termios.error, OSError):
        old_attr = None

    import pty as pty_mod

    pid, master_fd = pty_mod.fork()
    if pid == 0:
        # Child: the shell, stdio on the pty slave.
        try:
            # Readline caches the width at startup. Setting it only on
            # the parent side races exec and can truncate the echoed
            # source command to the default 80 columns.
            set_winsize(0)
            os.execvp(shell_argv[0], shell_argv)
        except OSError as e:
            sys.stderr.write("relay: exec %s failed: %s\n" % (shell_argv[0], e))
            os._exit(127)
    # pexpect closes its outer PTY between fixtures. Keep this parent
    # alive through waitpid so the inner shell cannot become an orphan.
    def terminate_shell(signum, _frame):
        try:
            # Interactive niu ignores TERM. On outer PTY teardown the
            # fixture is already gone and pexpect will kill the relay
            # shortly, so end its private child before we lose waitpid.
            os.kill(pid, signal.SIGKILL if niu else signum)
        except ProcessLookupError:
            pass

    signal.signal(signal.SIGHUP, terminate_shell)
    signal.signal(signal.SIGTERM, terminate_shell)
    # Forward SIGWINCH-less: size is fixed by the suite (24x240).

    stop = threading.Event()
    painted = threading.Event()

    def pump_in():
        # Harness -> shell, byte-for-byte.
        try:
            while not stop.is_set():
                try:
                    data = os.read(stdin_fd, 4096)
                except OSError:
                    break
                if not data:
                    break
                try:
                    # niu coalesces a burst of keys into a single paint.
                    # Let it echo the command before a Tab can replace it:
                    # conftest waits for that literal echo before sending
                    # its marker. Forward every key once, even if no paint
                    # arrives (e.g. a non-editing input mode).
                    if niu:
                        prefix, tab, rest = data.partition(b"\t")
                        if prefix and tab:
                            painted.clear()
                            os.write(master_fd, prefix)
                            painted.wait(timeout=0.5)
                            data = tab + rest
                    os.write(master_fd, data)
                except OSError:
                    break
        finally:
            stop.set()
            try:
                os.close(master_fd)
            except OSError:
                pass

    def pump_out():
        # Shell -> harness, with repaint frames normalized to plain echo.
        out = os.fdopen(os.dup(stdout_fd), "wb", buffering=0)
        try:
            while not stop.is_set():
                try:
                    chunk = os.read(master_fd, 4096)
                except OSError:
                    break
                if not chunk:
                    break
                if niu:
                    chunk = niu.feed(chunk)
                out.write(frames.feed(chunk) if frames else chunk)
                if niu and chunk:
                    painted.set()
        finally:
            if frames:
                out.write(frames.pending)
            if niu:
                out.write(niu.pending)
            stop.set()
            try:
                out.close()
            except OSError:
                pass

    t_in = threading.Thread(target=pump_in, daemon=True)
    t_out = threading.Thread(target=pump_out, daemon=True)
    t_in.start()
    t_out.start()
    _, status = os.waitpid(pid, 0)
    t_out.join(timeout=1)  # drain the final PTY output before closing
    stop.set()
    try:
        os.close(master_fd)
    except OSError:
        pass
    if old_attr is not None:
        try:
            termios.tcsetattr(stdin_fd, termios.TCSANOW, old_attr)
        except (termios.error, OSError):
            pass
    if os.WIFEXITED(status):
        return os.WEXITSTATUS(status)
    return 128 + (os.WTERMSIG(status) if os.WIFSIGNALED(status) else 0)


if __name__ == "__main__":
    sys.exit(main(sys.argv))
