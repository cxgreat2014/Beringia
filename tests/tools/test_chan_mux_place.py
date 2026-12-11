# SPDX-License-Identifier: GPL-2.0-only
"""The console channel's multiplexer needs a private directory for its socket. Without XDG_RUNTIME_DIR that is
/run/beringiaN/mux-UID, which only root can make: scripts/run/boot.sh makes it for the tree's owner, to whom it gives
the channel's device. Run 20261212-041041: `runuser -u OWNER -- beringia exec` had no place for the socket, and the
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
        env = (REPO / "scripts/lib/env.sh").read_text()
        self.assertIn("BERINGIA_STATE=/run/beringia$BERINGIA_SFX", env)

    def test_the_command_falls_back_to_that_directory(self):
        mod = cli()
        seen = []
        with mock.patch.dict(os.environ, {}, clear=False), \
                mock.patch.object(mod, "unchangeable", return_value=True), \
                mock.patch.object(mod, "private_dir", side_effect=lambda p: seen.append(p) or p), \
                mock.patch.object(mod.os, "geteuid", return_value=1234):
            os.environ.pop("XDG_RUNTIME_DIR", None)
            sock, _ = mod.mux_paths(0, "unix:/x")
            sock1, _ = mod.mux_paths(1, "unix:/x")
        self.assertEqual(seen, ["/run/beringia/mux-1234", "/run/beringia1/mux-1234"])
        self.assertTrue(sock.startswith("/run/beringia/mux-1234/mux-"))
        self.assertTrue(sock1.startswith("/run/beringia1/mux-1234/mux1-"))


if __name__ == "__main__":
    unittest.main()
