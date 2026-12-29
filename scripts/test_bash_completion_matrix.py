import contextlib
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import bash_completion_matrix as matrix


class MatrixTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        own = patch.object(matrix, "OWN", self.root)
        own.start()
        self.addCleanup(own.stop)
        header = "file\ttest\tverdict\tfailbody\n"
        self.a = "a.py\tA::test[1]\tok\t-\n"
        self.b = "b.py\tB::test\tskipped\tmissing\n"
        (self.root / "gnu-verdicts.tsv").write_text(header + self.a + self.b)
        for editor in matrix.EDITORS:
            (self.root / editor).mkdir()
            self.path(editor).write_text(header + self.b + self.a)

    def path(self, editor):
        return self.root / editor / "bash-completion-verdicts.tsv"

    def join(self):
        with contextlib.redirect_stdout(io.StringIO()):
            matrix.join(self.root)

    def test_joins_fresh_verdicts_by_identity(self):
        path = self.path("gnu")
        path.write_text(path.read_text().replace(self.b, "b.py\tB::test\tnot-ok\tEOF\n"))
        path = self.path("niu")
        path.write_text(path.read_text().replace("skipped", "xfail"))
        self.join()
        _, a, b = (self.root / "matrix.tsv").read_text().splitlines()
        self.assertEqual(a.split("\t")[2:5], ["pass"] * 3)
        self.assertEqual(b.split("\t")[2:5], ["fail", "skip", "xfail"])
        self.assertIn("m:exec-timeout EOF", b)

    def test_incomplete_or_duplicate(self):
        path = self.path("rubash")
        original = path.read_text()
        for data in [original.replace(self.b, ""), original + self.b]:
            path.write_text(data)
            with self.assertRaises(ValueError):
                self.join()

    def test_rejects_wrong_oracle(self):
        for banner in ["GNU bash, version 5.2.37(1)", "GNU bash, version 5.3.20(1)\nbuild: abc"]:
            with patch.object(matrix.subprocess, "check_output", return_value=banner):
                with self.assertRaises(ValueError):
                    matrix.run("gnu", Path("bash"), self.root, 1)


if __name__ == "__main__":
    unittest.main()
