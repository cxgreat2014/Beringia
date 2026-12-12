# SPDX-License-Identifier: GPL-2.0-only
"""With the remote Metal device the plugin leaves the local Vulkan driver unloaded (boot-speed plan, Task 5.8): every
Metal process spent about 0.5 s of CPU loading lavapipe at its start, unused."""
import os
import re
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PATCH = "gpu/dxg/patches/xnulinux/0009-xnu-m2v-remote-tell-the-plugin-which-way.patch"


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


class TheSwitch(unittest.TestCase):
    def test_it_exports_which_way_it_goes(self):
        p = read(PATCH)
        self.assertIn('+__attribute__((visibility("default"))) int xm2v_switch_remote(void) { return xs_remote() == 1; }', p)
        self.assertIn("+++ b/gpu/xnu-m2v-remote/switch.c", p)


class ThePlugin(unittest.TestCase):
    def test_it_asks_before_it_loads_the_local_driver(self):
        src = read("gpu/cpu-metal/src/bundle/XnuCpuMetalPlugin.mm")
        ask = src.index('dlsym(RTLD_DEFAULT, "xm2v_switch_remote")')
        load = src.index("void *directPfn = (directDylib.empty() || remote) ? nullptr : xcmLoadDirectDriver(directDylib);")
        self.assertLess(ask, load)
        self.assertRegex(src, r"if \(!customDriver && !useVenus && !remote\) configureLavapipeEnv\(\);")


if __name__ == "__main__":
    unittest.main()
