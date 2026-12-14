# SPDX-License-Identifier: GPL-2.0-only
"""tools/build/artifacts.py paths_from_env: the tree is the one the tool belongs to, wherever it is called from. It was
`git rev-parse --show-toplevel` of the current directory: the panel's `wsl.exe -- beringia start` runs from a Windows
directory ("artifacts: not in a git repository") and a runq job from the Windows checkout (another repository: "STALE
cpu-bundle: new source"), so desktop.sh refused the start as "the GPU artifacts are stale" (job g2-real-panel)."""
import os
import pathlib
import sys
import tempfile
import unittest
from unittest import mock

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO))
from tools.build import artifacts  # noqa: E402


class TreeOfTheTool(unittest.TestCase):
    def test_the_tree_does_not_follow_the_current_directory(self):
        here = os.getcwd()
        with tempfile.TemporaryDirectory() as d, mock.patch.dict(os.environ, {"BERINGIA_WORK": "/w", "BERINGIA_BUILD": "/b"}):
            try:
                os.chdir(d)
                repo, work, build = artifacts.paths_from_env()
            finally:
                os.chdir(here)
        self.assertEqual((repo, work, build), (REPO, pathlib.Path("/w"), pathlib.Path("/b")))


if __name__ == "__main__":
    unittest.main()
