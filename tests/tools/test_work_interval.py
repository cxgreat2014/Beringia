# SPDX-License-Identifier: GPL-2.0-only
"""The hosted XNU creates work intervals as macOS 26.0's shipping kernel does: a CA_CLIENT work interval needs no
privilege (the published xnu-12377.1.9 asked PRIV_WORK_INTERVAL for every type, Sandbox refused it, and AppKit aborted
Spotlight's Apps window on a live scroll; docs/current-issues.md, 2026-12-12)."""
import os
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PATCH = "hosted/0071-ca-client-and-unrestricted-work-intervals-need-n.patch"


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


class TheKernel(unittest.TestCase):
    def test_the_patch_is_in_the_series(self):
        series = [l.strip() for l in read("patches/xnu/series").splitlines() if l.strip() and not l.startswith("#")]
        self.assertIn(PATCH, series)

    def test_ca_client_skips_the_privilege_and_unrestricted_is_checked_as_the_shipping_kernel_does(self):
        p = read("patches/xnu/" + PATCH)
        self.assertIn("+\t\t\t} else if (wi_type != WORK_INTERVAL_TYPE_CA_CLIENT &&", p)
        self.assertIn("+\t\t\tif (wi_flags & WORK_INTERVAL_FLAG_UNRESTRICTED) {", p)
        self.assertIn("+\t\t\t\tif (!(wi_flags & WORK_INTERVAL_FLAG_GROUP)) {", p)
        self.assertIn("bsd/kern/sys_work_interval.c", p)


class TheEndToEndTest(unittest.TestCase):
    def test_it_scrolls_the_apps_window_and_watches_spotlight(self):
        text = read("tests/e2e/chrome-desktop.sh")
        self.assertIn("res launchpad-scrolls PASS", text)
        self.assertIn("open -a Apps", text)


if __name__ == "__main__":
    unittest.main()
