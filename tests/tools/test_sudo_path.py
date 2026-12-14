# SPDX-License-Identifier: GPL-2.0-only
"""What goes through sudo keeps the caller's PATH: sudo's secure_path drops WSL's Windows directories, and the desktop's
window is a Windows program (scripts/lib/display.sh asks for wsl.exe, cmd.exe, taskkill.exe): beringia setup's
image.warm failed on the runtime distribution with "WSL cannot start Windows programs here", and `beringia start` from
the control panel goes the same way (runner.root_argv)."""
import os
import pathlib
import sys
import unittest
from unittest import mock

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "tools" / "beringia"))
import runner as brunner  # noqa: E402
import setup as bsetup  # noqa: E402

WIN = "/usr/bin:/bin:/mnt/c/WINDOWS/system32"


class SudoKeepsPath(unittest.TestCase):
    def test_start_and_stop(self):
        with mock.patch.dict(os.environ, {"PATH": WIN}):
            argv = brunner.root_argv(["beringia", "start"], 1000, {})
        i = argv.index("env")
        self.assertEqual(argv[i + 1], f"PATH={WIN}")
        self.assertEqual(argv[-2:], ["beringia", "start"])

    def test_setup_steps(self):
        with mock.patch.dict(os.environ, {"PATH": WIN}), mock.patch.object(bsetup.os, "geteuid", return_value=1000):
            argv = bsetup._as_root(["/opt/beringia/tools/disk/warm-golden.sh", "a", "b"])
        self.assertEqual(argv[:2], ["sudo", "-n"])
        i = argv.index("env")
        self.assertEqual(argv[i + 1], f"PATH={WIN}")
        self.assertEqual(argv[-3:], ["/opt/beringia/tools/disk/warm-golden.sh", "a", "b"])


if __name__ == "__main__":
    unittest.main()
