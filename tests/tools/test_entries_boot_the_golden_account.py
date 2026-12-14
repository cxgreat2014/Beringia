#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""No entry makes the account or writes the hosted settings into a run's disk: the golden image has them.

    python3 tests/tools/test_entries_boot_the_golden_account.py -v

The golden image is a warm one (beringia image warm): its account was made, and logged in to once, when the image
was built. An entry that runs beringia image patch gui-user or hosted-settings on a run's snapshot makes the account anew
on a system that has already logged it in, and before the golden image was warm that step made every run a first
login: about 27 s of black screen behind UserAccountUpdater (docs/research/2026-12-08-first-login-black-screen.md).
Checked statically, over every shell script that can assemble an image patch."""
import pathlib
import re
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
DIRS = ("scripts", "gpu/dxg/scripts", "tests/acceptance", "tests/gpu", "tests/e2e", "tests/stress", "tests/run")
BUILD_TIME: set = set()	# the warm-up writes them, once: beringia image warm (Rust, not a script)
NEVER = ("image patch gui-user", "image patch hosted-settings")


def scripts():
    for d in DIRS:
        for p in sorted((REPO / d).rglob("*.sh")):
            if str(p.relative_to(REPO)) not in BUILD_TIME:
                yield p


def code_lines(path):
    for n, line in enumerate(path.read_text(errors="replace").split("\n"), 1):
        code = line.split("\t#")[0] if line.lstrip().startswith("#") is False else ""
        if code.strip() and not code.lstrip().startswith("#"):
            yield n, code


class Entries(unittest.TestCase):
    def test_no_entry_makes_the_account_or_writes_the_hosted_settings(self):
        found = []
        for p in scripts():
            for n, code in code_lines(p):
                for tool in NEVER:
                    if tool in code:
                        found.append("%s:%d: %s" % (p.relative_to(REPO), n, tool))
        self.assertEqual(found, [], "the golden image has the account and the settings (beringia image warm)")

    def test_the_build_writes_them(self):
        text = (REPO / "crates/cli/src/install/warm.rs").read_text()
        for call in ("settings::hosted_settings(", "account::gui_user("):
            self.assertIn(call, text)

    def test_the_scan_sees_the_entries(self):
        names = {str(p.relative_to(REPO)) for p in scripts()}
        for must in ("tests/acceptance/display-acceptance.sh",
                     "gpu/dxg/scripts/ws-metal-trial.sh",
                     "gpu/dxg/scripts/remote-run.sh", "gpu/dxg/scripts/ring-run.sh", "tests/gpu/joint.sh",
                     "tests/e2e/chrome-desktop.sh"):
            self.assertIn(must, names)


if __name__ == "__main__":
    unittest.main()
