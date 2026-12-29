import unittest

from measure import matches_shell


class ShellIdentity(unittest.TestCase):
    def test_linux_banners(self):
        banner = b"GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)\n"
        release = b"build: abc1234 (release)\n"
        debug = b"build: abc1234 (debug)\n"
        for version, gnu, rubash in [
            (banner, True, False),
            (banner + release, False, True),
            (banner + debug, False, False),
            (banner + debug + release, False, False),
            (banner + release + b"extra\n", False, False),
            (banner + b"build: (release)\n", False, False),
            (banner + b"build: abc extra (release)\n", False, False),
            (release, False, False),
            (banner.replace(b"5.3.20", b"5.3.2") + release, False, False),
            (b"", False, False),
        ]:
            with self.subTest(version=version):
                self.assertEqual(matches_shell(version, rubash=False), gnu)
                self.assertEqual(matches_shell(version, rubash=True), rubash)
