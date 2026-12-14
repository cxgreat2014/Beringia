# SPDX-License-Identifier: GPL-2.0-only
"""The unified log's decoder where a user's machine has it: BERINGIA_UNIFIEDLOG defaults to the program
tools/debug/build-unifiedlog.sh builds and a release ships (work/deps/macos-UnifiedLogs); without it beringia debug harvest wrote
no unifiedlog.jsonl.gz and beringia image warm could not judge a warm-up boot (job g5c3-newmachine-8)."""
import os
import pathlib
import subprocess
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
RULES = (REPO / "crates" / "core" / "src" / "rules.rs").read_text(encoding="utf-8")


def resolve(**env):
    """BERINGIA_UNIFIEDLOG as scripts/lib/env.sh gives it, without this machine's local.env and configuration."""
    e = {"PATH": os.environ["PATH"], "HOME": "/nonexistent", "BERINGIA_LOCAL_ENV": "",
         "BERINGIA_CONFIG": "/nonexistent", **env}
    return subprocess.run(["bash", "-c", '. "$0/scripts/lib/env.sh" && printf %s "$BERINGIA_UNIFIEDLOG"', str(REPO)],
                          env=e, capture_output=True, text=True, check=True).stdout


class UnifiedLog(unittest.TestCase):
    def test_a_users_machine_finds_the_shipped_decoder(self):
        self.assertEqual(resolve(BERINGIA_WORK="/w"), "/w/deps/macos-UnifiedLogs/unifiedlog_iterator")

    def test_a_named_one_wins(self):
        self.assertEqual(resolve(BERINGIA_WORK="/w", BERINGIA_UNIFIEDLOG="/x/u"), "/x/u")

    def test_the_builder_pins_its_source(self):
        s = (REPO / "tools" / "debug" / "build-unifiedlog.sh").read_text(encoding="utf-8")
        self.assertIn("UNIFIEDLOGS_COMMIT", s)
        self.assertIn("--locked", s)
        self.assertRegex(RULES, r'\("UNIFIEDLOGS_COMMIT", "[0-9a-f]{40}"\)')


if __name__ == "__main__":
    unittest.main()
