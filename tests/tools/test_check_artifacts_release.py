# SPDX-License-Identifier: GPL-2.0-only
"""tools/build/check_artifacts.py on a release's runtime (/opt/beringia: RELEASE, no git): its prebuilt artifacts are
the release's own commit's (xtask release built them and --check checked them), so there is nothing to compare; it had
failed with "not in a git repository" and stopped desktop.sh and beringia image warm on every user's machine."""
import io
import pathlib
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from unittest import mock

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO))
from tools.build import check_artifacts  # noqa: E402


class ReleaseTree(unittest.TestCase):
    def test_a_release_tree(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d)
            self.assertFalse(check_artifacts.release_tree(p))
            (p / "RELEASE").write_text("version=0.1.0\ncommit=abc\n")
            self.assertTrue(check_artifacts.release_tree(p))
            (p / ".git").mkdir()
            self.assertFalse(check_artifacts.release_tree(p))

    def test_a_runtime_passes_the_gate_without_git(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d)
            (p / "RELEASE").write_text("version=0.1.0\ncommit=abc\n")
            out = io.StringIO()
            with mock.patch.object(check_artifacts, "REPO_ROOT", p), redirect_stdout(out):
                rc = check_artifacts.main(["--gate", "display-acceptance"])
            self.assertEqual(rc, 0)
            self.assertIn("abc", out.getvalue())


if __name__ == "__main__":
    unittest.main()
