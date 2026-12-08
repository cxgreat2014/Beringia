#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""tools/macos/open-app.sh opens an application by its bundle path, and the entries give it one.

An application an image patch copies into /Applications is not in LaunchServices' database: on the warm golden image
that database was built before the copy, and `open -a NAME` answers "Unable to find application named 'Google
Chrome'" (run 20261209-080428). A path needs no database. Here the script runs with a stand-in for /usr/bin/open."""
import os
import pathlib
import re
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
SCRIPT = REPO / "tools/macos/open-app.sh"


class OpenApp(unittest.TestCase):
    def run_script(self, *args):
        with tempfile.TemporaryDirectory() as tmp:
            fake = pathlib.Path(tmp, "open")
            fake.write_text('#!/bin/sh\nfor a in "$@"; do printf "%s\\n" "$a"; done > "' + tmp + '/argv"\n')
            fake.chmod(0o755)
            text = SCRIPT.read_text().replace("/usr/bin/open", str(fake))
            self.assertIn(str(fake), text)
            copy = pathlib.Path(tmp, "open-app.sh")
            copy.write_text(text)
            r = subprocess.run(["sh", str(copy), *args], env={"PATH": os.environ["PATH"], "BERINGIA_OPEN_ROUNDS": "0"},
                               capture_output=True, text=True, timeout=30)
            argv = pathlib.Path(tmp, "argv").read_text().split("\n")[:-1]
            return r, argv

    def test_a_bundle_path_is_opened_as_a_path(self):
        r, argv = self.run_script("/Applications/Google Chrome.app", "--no-first-run", "https://example.org")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(argv[:3], ["-n", "-a", "/Applications/Google Chrome.app"])
        # its output files are named after the application, as the readers of /var/tmp/open-app.Google_Chrome.err expect
        self.assertIn("/var/tmp/open-app.Google_Chrome.out", argv)
        self.assertIn("/var/tmp/open-app.Google_Chrome.err", argv)
        self.assertEqual(argv[-3:], ["--args", "--no-first-run", "https://example.org"])
        self.assertIn("== done", r.stdout)

    def test_a_name_still_works_for_an_application_of_the_system(self):
        r, argv = self.run_script("Safari")
        self.assertEqual(argv[:3], ["-n", "-a", "Safari"])
        self.assertIn("/var/tmp/open-app.Safari.out", argv)

    def test_the_entries_give_a_bundle_path_for_what_they_copy_in(self):
        for rel in ("scripts/run/chrome-demo.sh", "gpu/dxg/scripts/ws-metal-trial.sh"):
            text = (REPO / rel).read_text()
            i = text.index("tools/macos/open-app.sh")
            after = text[i:i + 400]
            self.assertRegex(after, r'/Applications/Google Chrome\.app', rel)
            self.assertNotRegex(after, r'q "Google Chrome"\)', rel)


if __name__ == "__main__":
    unittest.main()
