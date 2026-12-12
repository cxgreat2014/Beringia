# SPDX-License-Identifier: GPL-2.0-only
"""The repository's layout (docs/adr/0015-rust-first-layout.md): one Cargo workspace at the root, and no current file
that still names a place things moved away from. Dated records (docs/research, the plans, the ADRs) keep the paths of
their time and are not checked."""
import pathlib
import re
import subprocess
import tomllib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]
RECORDS = re.compile(r"^(docs/research/|docs/superpowers/plans/|docs/adr/|tests/tools/test_layout\.py$)")


def current_matches(pattern):
    """Lines of tracked, current files that match the extended regex PATTERN, as 'path:line:text'."""
    r = subprocess.run(["git", "-c", "safe.directory=*", "grep", "-n", "-I", "-E", pattern],
                       cwd=ROOT, capture_output=True, text=True)
    return [l for l in r.stdout.splitlines() if not RECORDS.match(l)]


class Layout(unittest.TestCase):
    def test_workspace_at_the_root(self):
        ws = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]
        self.assertIn("crates/*", ws["members"])
        self.assertIn("xtask", ws["members"])
        self.assertFalse((ROOT / "app").exists())

    def test_scripts_find_the_new_binary(self):
        self.assertEqual(current_matches(r"BERINGIA_BUILD/app\b|app/build\.sh|(^|[^A-Za-z0-9_./-])app/(Cargo|beringia|README)"), [])


if __name__ == "__main__":
    unittest.main()
