"""Run with python3 scripts/test_niu_relay.py."""
from pathlib import Path
import os
import signal
import subprocess
import sys
import runpy
import unittest

NiuFrames = runpy.run_path(str(Path(__file__).with_name(
    "ecosuite-bash-completion-relay.py")))["NiuFrames"]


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
