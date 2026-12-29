"""Run with python3 scripts/test_niu_relay.py."""
from pathlib import Path
import os
import signal
import subprocess
import sys
import runpy
import unittest

relay_module = runpy.run_path(str(Path(__file__).with_name(
    "ecosuite-bash-completion-relay.py")))
NiuFrames = relay_module["NiuFrames"]
Repaints = relay_module["Repaints"]


class RelayTests(unittest.TestCase):
    def test_split_repaints(self):
        stream = (b"\x1b[?2004h\x1b[?25l" + NiuFrames.redraw + NiuFrames.show
                  + NiuFrames.redraw + b"echo $?" + NiuFrames.show
                  + b"\x1b[J\r\n\x1b[?2004l0\r\n")
        expected = b"/@\r/@\x1b[K\r\x1b[2C\r/@echo $?\x1b[K\r\x1b[9C\r\n0\r\n"
        for cut in range(len(stream) + 1):
            decoder = NiuFrames()
            self.assertEqual(decoder.feed(stream[:cut]) + decoder.feed(stream[cut:]),
                             expected, cut)
            self.assertFalse(decoder.pending)

    def test_repaint_split_at_every_byte(self):
        stream = (b"/@\r/@\x1b[K\r\x1b[2C\r/@a\x1b[K\r\x1b[3C"
                  b"\r/@ab\x1b[K\r\x1b[4C\r\nfoo/\r\nbar bar.d/\r\n/@ab")
        expected = b"/@ab\r\nfoo/\r\nbar bar.d/\r\n/@ab"
        for cut in range(len(stream) + 1):
            frames = Repaints()
            self.assertEqual(frames.feed(stream[:cut]) + frames.feed(stream[cut:]),
                             expected, cut)
            self.assertFalse(frames.pending)

    def test_incremental_echo_then_replacement(self):
        before = b'/@f "a\\b/'
        after = b'f "ab/e"'
        frame = b"\r/@" + after + b"\x1b[K\r\x1b[10C"
        decoder = Repaints(incremental=True)
        output = b"".join(decoder.feed(bytes([c])) for c in before + frame)
        self.assertEqual(output, before + b'\b\b\bb/e"')

    def test_prompt_like_output_is_not_a_frame(self):
        data = b"\r/@literal\r\n\r/@bad\x1b[K\r\x1b[9C\r\n"
        frames = Repaints()
        self.assertEqual(b"".join(frames.feed(bytes([c])) for c in data), data)

    def test_niu_command_is_painted_before_tab(self):
        relay = Path(__file__).with_name("ecosuite-bash-completion-relay.py")
        child = """
import os, tty
tty.setraw(0)
os.write(1, b'ready')
data = os.read(0, 100)
os.write(1, data + b'!')
os.write(1, os.read(0, 100))
"""
        with subprocess.Popen(
            [sys.executable, str(relay), sys.executable, "-c", child],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            env=dict(os.environ, RELAY_EDITOR="niu"),
        ) as proc:
            self.assertEqual(proc.stdout.read(5), b"ready")
            proc.stdin.write(b"cmd \t")
            proc.stdin.flush()
            self.assertEqual(proc.wait(timeout=5), 0)
            self.assertEqual(proc.stdout.read(), b"cmd !\t")

    def test_child_starts_with_suite_dimensions(self):
        relay = Path(__file__).with_name("ecosuite-bash-completion-relay.py")
        with subprocess.Popen(
            [sys.executable, str(relay), "stty", "size"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        ) as proc:
            self.assertEqual(proc.wait(timeout=5), 0)
            self.assertEqual(proc.stdout.read(), b"24 240\r\n")

    def test_hangup_reaps_inner_shell(self):
        relay = Path(__file__).with_name("ecosuite-bash-completion-relay.py")
        with subprocess.Popen(
            [sys.executable, str(relay), "/bin/sh", "-c", "echo $$; exec sleep 10"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        ) as proc:
            child = int(proc.stdout.readline())
            proc.send_signal(signal.SIGHUP)
            self.assertEqual(proc.wait(timeout=3), 128 + signal.SIGHUP)
            with self.assertRaises(ProcessLookupError):
                os.kill(child, 0)

    def test_candidate_bytes_are_preserved(self):
        listing = b"\r\nfoo/  bar bar.d/  \x1b[32mother\x1b[0m\r\n"
        self.assertEqual(NiuFrames().feed(listing), listing)


if __name__ == "__main__":
    unittest.main()
