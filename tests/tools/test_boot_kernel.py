# SPDX-License-Identifier: GPL-2.0-only
"""scripts/lib/env.sh beringia_kernel: what a boot loads where no local.env names it (a new machine) — the kernel
collection when beringia setup linked one; a bare kernel has no corecrypto, nothing installs the kernel's PRNG and XNU
panics in random_cpu_init (osfmk/prng/prng_random.c:364; register_and_init_prng, :333, is corecrypto's call)."""
import os
import pathlib
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
ENV_SH = REPO / "scripts" / "lib" / "env.sh"


def kernel(build, preset=None):
    fn = subprocess.run(["sed", "-n", "/^beringia_kernel()/,/^}/p", str(ENV_SH)], capture_output=True, text=True,
                        check=True).stdout
    env = {"PATH": os.environ["PATH"], "BERINGIA_BUILD": str(build)}
    if preset is not None:
        env["BERINGIA_KERNEL"] = preset
    r = subprocess.run(["bash", "-c", fn + "\nberingia_kernel"], env=env, capture_output=True, text=True)
    return r.returncode, r.stdout.strip()


class BootKernel(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.TemporaryDirectory()
        self.b = pathlib.Path(self.d.name)

    def tearDown(self):
        self.d.cleanup()

    def test_the_kernel_collection_when_there_is_one(self):
        (self.b / "kc").mkdir()
        (self.b / "kc" / "prelinkedkernel").write_bytes(b"kc")
        self.assertEqual(kernel(self.b), (0, f"{self.b}/kc/prelinkedkernel"))

    def test_the_bare_kernel_before_any_collection(self):
        self.assertEqual(kernel(self.b), (0, f"{self.b}/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped"))

    def test_a_named_kernel_wins(self):
        (self.b / "kc").mkdir()
        (self.b / "kc" / "prelinkedkernel").write_bytes(b"kc")
        self.assertEqual(kernel(self.b, "/x/kernel"), (0, "/x/kernel"))


if __name__ == "__main__":
    unittest.main()
