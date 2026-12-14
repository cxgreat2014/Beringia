# SPDX-License-Identifier: GPL-2.0-only
"""The console channel's multiplexer needs a private directory for its socket: /run/beringiaN/mux-UID, which only
root can make: beringia boot makes it for the tree's owner, to whom it gives the channel's device. Run 20261212-041041: `runuser -u OWNER -- beringia exec` had no place for the socket, and the
desktop entry's watcher of the boot saw no phase of macOS though the desktop was up."""
import os
import pathlib
import re
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]


class MuxPlace(unittest.TestCase):
    def test_boot_makes_the_directory_the_command_falls_back_to(self):
        boot = (REPO / "crates/cli/src/run/boot.rs").read_text()
        self.assertIn('format!("{}/mux-{uid}", var(env, "BERINGIA_STATE"))', boot)
        rules = (REPO / "crates/core/src/rules.rs").read_text()
        self.assertIn('r.set("BERINGIA_STATE", format!("/run/beringia{sfx}"));', rules)

    def test_root_scripts_use_the_owners_multiplexer(self):
        # one multiplexer per user holds the device: a root script that runs the command as root starts a second one,
        # which finds the device busy while the owner's (the control panel's) holds it (run 20261214-155412: e2e's
        # beringia-exec, beringia-fs and sound-plays failed so). The run's own scripts ask as the tree's owner.
        for rel in ("tests/e2e/chrome-desktop.sh", "tools/disk/restore-cryptexes.sh", "tools/perf/boot-record.sh"):
            for n, line in enumerate((REPO / rel).read_text().splitlines(), 1):
                code = line.split("#", 1)[0]
                if re.search(r'"\$(BERINGIA_CLI|beringia)"\s.*\b(exec|--chan|--wait)\b', code):
                    self.assertIn('runuser -u "$owner" --', code, f"{rel}:{n}")


if __name__ == "__main__":
    unittest.main()
