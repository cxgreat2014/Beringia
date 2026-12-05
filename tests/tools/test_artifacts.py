#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The artifact registry: names, outputs, sources, dependencies and gate sets."""
import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))

from tools.build.artifacts import ARTIFACTS, GATES, order


class ArtifactsTest(unittest.TestCase):
    def test_registry_and_order(self):
        self.assertEqual(set(ARTIFACTS), {"cpu-bundle", "remote-client", "gpud", "macos", "winview"})
        self.assertEqual(order(["remote-client"]), ["cpu-bundle", "remote-client"])
        a = ARTIFACTS["remote-client"]
        self.assertEqual(a.manifest_dir, "{work}/gpu/dzn/remote-client")
        self.assertIn("gpu/dxg/scripts/build-remote-client.sh", a.sources)

    def test_unknown_gate(self):
        with self.assertRaises(ValueError):
            order(["nope"])


if __name__ == "__main__":
    unittest.main()
