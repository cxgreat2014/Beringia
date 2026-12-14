#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The macOS build the tools expect comes from one place: the configuration's pinned MACOS_BUILD
(crates/core/src/rules.rs, PINS), or the environment."""
import os
import pathlib
import re
import sys
import unittest
from unittest import mock

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "tools" / "beringia"))

import config as bconfig  # noqa: E402


def env_sh_default():
    text = (REPO / "crates" / "core" / "src" / "rules.rs").read_text()
    return re.search(r'\("MACOS_BUILD", "([0-9A-Z]+)"\)', text).group(1)


class TestMacosBuild(unittest.TestCase):
    def test_default_is_env_sh(self):
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("MACOS_BUILD", None)
            self.assertEqual(bconfig.macos_build(), env_sh_default())

    def test_environment_wins(self):
        with mock.patch.dict(os.environ, {"MACOS_BUILD": "99Z999"}):
            self.assertEqual(bconfig.macos_build(), "99Z999")

    def test_setup_and_doctor_use_it(self):
        os.environ.pop("MACOS_BUILD", None)
        import doctor
        import setup
        self.assertEqual(setup.REQUIRED_MACOS_BUILD, env_sh_default())
        self.assertEqual(doctor.REQUIRED_MACOS_BUILD, env_sh_default())
        for name in ("setup.py", "doctor.py"):
            self.assertNotIn("25A353", (REPO / "tools" / "beringia" / name).read_text(), name)


if __name__ == "__main__":
    unittest.main()
