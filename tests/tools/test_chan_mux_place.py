# SPDX-License-Identifier: GPL-2.0-only
"""The console channel's multiplexer needs a private directory for its socket: /run/beringiaN/mux-UID, which only
root can make: scripts/run/boot.sh makes it for the tree's owner, to whom it gives the channel's device. Run 20261212-041041: `runuser -u OWNER -- beringia exec` had no place for the socket, and the
desktop entry's watcher of the boot saw no phase of macOS though the desktop was up."""
import importlib.machinery
import importlib.util
import os
import pathlib
import re
import unittest
from unittest import mock

REPO = pathlib.Path(__file__).resolve().parents[2]


def cli():
    loader = importlib.machinery.SourceFileLoader("beringia_cli", str(REPO / "tools/beringia/beringia"))
    spec = importlib.util.spec_from_loader("beringia_cli", loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


class MuxPlace(unittest.TestCase):
    def test_boot_makes_the_directory_the_command_falls_back_to(self):
        boot = (REPO / "scripts/run/boot.sh").read_text()
        m = re.search(r'install -d -m 0700 -o "\$owner_uid" .* "\$BERINGIA_STATE/mux-\$owner_uid"', boot)
        self.assertTrue(m, "boot.sh does not make the owner's multiplexer directory")
        self.assertIn('owner_uid=$(stat -c %u "$BERINGIA_ROOT")', boot)
        rules = (REPO / "crates/core/src/rules.rs").read_text()
        self.assertIn('r.set("BERINGIA_STATE", format!("/run/beringia{sfx}"));', rules)

    def test_root_scripts_use_the_owners_multiplexer(self):
        # one multiplexer per user holds the device: a root script that runs the command as root starts a second one,
        # which finds the device busy while the owner's (the control panel's) holds it (run 20261214-155412: e2e's
        # beringia-exec, beringia-fs and sound-plays failed so). The run's own scripts ask as the tree's owner.
        for rel in ("tests/e2e/chrome-desktop.sh", "tools/disk/restore-cryptexes.sh", "tools/perf/boot-record.sh"):
            for n, line in enumerate((REPO / rel).read_text().splitlines(), 1):
                code = line.split("#", 1)[0]
                if re.search(r'tools/beringia/beringia["\s]', code):  # the command, not beringia-chand
                    self.assertIn('runuser -u "$owner" --', code, f"{rel}:{n}")

    def test_the_command_falls_back_to_that_directory(self):
        mod = cli()
        seen = []
        with mock.patch.dict(os.environ, {}, clear=False), \
                mock.patch.object(mod, "unchangeable", return_value=True), \
                mock.patch.object(mod, "private_dir", side_effect=lambda p: seen.append(p) or p), \
                mock.patch.object(mod.os, "geteuid", return_value=1234):
            os.environ.pop("XDG_RUNTIME_DIR", None)
            os.environ.pop("BERINGIA_MUX_DIR", None)
            sock, _ = mod.mux_paths(0, "unix:/x")
            sock1, _ = mod.mux_paths(1, "unix:/x")
        self.assertEqual(seen, ["/run/beringia/mux-1234", "/run/beringia1/mux-1234"])
        self.assertTrue(sock.startswith("/run/beringia/mux-1234/mux-"))
        self.assertTrue(sock1.startswith("/run/beringia1/mux-1234/mux1-"))

    def test_a_login_session_does_not_get_a_multiplexer_of_its_own(self):
        """Run 20261214-075607: beringia.exe's `beringia stats` (a `wsl -u solar` session, XDG_RUNTIME_DIR set) held the
        channel through a multiplexer in /run/user/UID; the boot's watcher (runuser, no XDG_RUNTIME_DIR) looked in
        /run/beringia/mux-UID, found none, and got "Device or resource busy": one user, one channel, one place."""
        mod = cli()
        seen = []
        with mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": "/run/user/1234"}, clear=False), \
                mock.patch.object(mod, "unchangeable", return_value=True), \
                mock.patch.object(mod, "private_dir", side_effect=lambda p: seen.append(p) or p), \
                mock.patch.object(mod.os, "lstat", return_value=os.stat_result((0o40700, 0, 0, 0, 1234, 0, 0, 0, 0, 0))), \
                mock.patch.object(mod.os, "geteuid", return_value=1234):
            os.environ.pop("BERINGIA_MUX_DIR", None)
            mod.mux_paths(0, "unix:/x")
        self.assertEqual(seen, ["/run/beringia/mux-1234"])


if __name__ == "__main__":
    unittest.main()
