# SPDX-License-Identifier: GPL-2.0-only
"""tools/disk/hosted-settings.py: which of the user's launchd agents the image disables."""
import importlib.util
import os
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def load():
    spec = importlib.util.spec_from_file_location("hosted_settings", os.path.join(ROOT, "tools/disk/hosted-settings.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class DisabledAgents(unittest.TestCase):
    def test_only_the_two_that_retry_the_missing_bluetooth_service(self):
        # A disabled agent's Mach services are gone with it. siriactionsd was on this list until 2026-12-12, and
        # Control Center's control extensions, which look up com.apple.siri.VoiceShortcuts.xpc, ended with a fatal
        # error in every boot (runs 20261212-124954, 20261212-063731).
        self.assertEqual(load().SPIN_AGENTS, ["com.apple.ContextStoreAgent", "com.apple.tipsd"])


if __name__ == "__main__":
    unittest.main()
