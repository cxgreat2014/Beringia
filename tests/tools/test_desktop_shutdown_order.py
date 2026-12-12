# SPDX-License-Identifier: GPL-2.0-only
"""The customer entry ends a run with macOS's shutdown first and the network after it (scripts/run/desktop.sh, finish):
at the shutdown the Windows shares' daemon unmounts them, and smbfs waits on a server it can no longer reach when the
network went first (a shutdown stall: umount in smbfs, run 20261213-040812's report)."""
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]


class ShutdownOrder(unittest.TestCase):
    def test_stop_before_the_network_goes_down(self):
        s = (ROOT / "scripts/run/desktop.sh").read_text(encoding="utf-8")
        body = s[s.index("finish() {"):]
        body = body[:body.index("\n}\n")]
        self.assertLess(body.index("scripts/run/stop.sh"), body.index("beringia-net.sh\" down"))


if __name__ == "__main__":
    unittest.main()
