# SPDX-License-Identifier: GPL-2.0-only
"""beringia setup run again after a failed image.warm: warm-golden.sh keeps its half-done system.warm.img.tmp "for a
look" and refuses while it exists, so setup clears it with the image before the next try (job g5c3-newmachine-6 left
one)."""
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "tools" / "beringia"))
import setup as bsetup  # noqa: E402


class WarmRetry(unittest.TestCase):
    def test_the_failed_tries_leftovers_go_before_warm_golden_runs(self):
        calls = []
        with tempfile.TemporaryDirectory() as d, \
                mock.patch.object(bsetup, "_run_subprocess", side_effect=lambda argv, *a, **k: calls.append(argv)), \
                mock.patch.object(bsetup.os, "geteuid", return_value=0), \
                mock.patch.object(bsetup, "_resolve_paths", return_value={
                    "assets": pathlib.Path(d), "kdk": pathlib.Path(d) / "kdk", "osk": None}):
            out = pathlib.Path(d) / "system.warm.img"
            for leftover in ("system.warm.img", "system.warm.img.tmp", "system.warm.img.provenance"):
                (pathlib.Path(d) / leftover).write_text("x")
            try:
                bsetup.default_execute_step("image.warm", {}, lambda *a, **k: None)
            except Exception:
                pass
            clear, warm = calls[0], calls[1]
            self.assertTrue(warm[0].endswith("tools/disk/warm-golden.sh"))
            subprocess.run(clear, check=True, env={"PATH": os.environ["PATH"]})
            self.assertEqual(sorted(p.name for p in pathlib.Path(d).iterdir()), [])


if __name__ == "__main__":
    unittest.main()
