#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The artifact registry: names, outputs, sources, dependencies and gate sets."""
import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))

from tools.build.artifacts import ARTIFACTS, GATES, order
from tools.build.e2e_provenance import artifact_for


CROSS_INPUTS = {
    "remote-client": ("gpu/dxg/src", "tools/macos", "xnu/include",
                      "kexts/BeringiaFramebuffer"),
    "macos": ("gpu/remote", "xnu/include", "kexts/BeringiaFramebuffer"),
    "winview": ("gpu/remote",),
    "gpud": ("xnu/include", "host/include", "tests/gpu/kmod",
             "gpu/cpu-metal/src/m2v-bridge/include"),
    "m2v-bridge": ("gpu/cpu-metal/src/m2v-bridge",
                   "gpu/cpu-metal/patches/metal2vulkan"),
}


class ArtifactsTest(unittest.TestCase):
    def test_registry_and_order(self):
        self.assertEqual(set(ARTIFACTS),
                         {"cpu-bundle", "remote-client", "gpud", "macos", "winview",
                          "m2v-bridge"})
        self.assertEqual(order(["remote-client"]), ["cpu-bundle", "remote-client"])
        self.assertEqual(order(["gpud"]), ["m2v-bridge", "gpud"])
        a = ARTIFACTS["remote-client"]
        self.assertEqual(a.manifest_dir, "{work}/gpu/dzn/remote-client")
        self.assertIn("gpu/dxg/scripts/build-remote-client.sh", a.sources)
        self.assertEqual(ARTIFACTS["m2v-bridge"].manifest_dir, "{work}/gpu/dzn/m2v-bridge")
        self.assertEqual(ARTIFACTS["gpud"].deps, ("m2v-bridge",))

    def test_unknown_gate(self):
        with self.assertRaises(ValueError):
            order(["nope"])

    def test_compiled_inputs_are_sources(self):
        for name, roots in CROSS_INPUTS.items():
            for root in roots:
                self.assertIn(root, ARTIFACTS[name].sources,
                              f"{name} misses the compiled input {root}")

    def test_e2e_winview_sources_include_the_relays(self):
        self.assertIn("gpu/remote", artifact_for(pathlib.Path("/tmp/e2e")).sources)


if __name__ == "__main__":
    unittest.main()
