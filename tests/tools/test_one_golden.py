#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""One golden image: scripts/lib/env.sh defines BERINGIA_GOLDEN, and no entry point chooses its own.

    python3 tests/tools/test_one_golden.py -v
"""
import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]

# An entry point that chooses its own golden image: a golden variable of its own (the plan's two names, or any
# BERINGIA_<ENTRY>_GOLDEN), a golden default under $BERINGIA_ASSETS, or one of the single-volume images by name.
# Reading the variable, as in ${BERINGIA_GOLDEN:-}, does not match: the default must follow directly.
OWN_GOLDEN = (r"(CHROME|REMOTE)_GOLDEN|BERINGIA_[A-Z0-9]+_GOLDEN|GOLDEN[:=-]+[$]BERINGIA_ASSETS"
              r"|system[.](cryptex|golden)[.]img")
# The code the entry points and tests are made of. tools/ is not in it: tools/disk builds the golden image from the
# single-volume one (its input, named in usage text and comments), which is not choosing a golden.
SCOPE = [f"{d}/*.{e}" for d in ("scripts", "gpu", "tests") for e in ("sh", "py")]
DEFINED_IN = "scripts/lib/env.sh"


def source_env(script, local_env=None, golden=None):
    """Run SCRIPT after sourcing a copy of scripts/lib in an empty environment (env -i), so that neither this machine's
    local.env nor the caller's variables count. LOCAL_ENV is the copy's local.env (none if None); GOLDEN, if not
    None, is BERINGIA_GOLDEN as the caller's environment would give it."""
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        shutil.copytree(REPO / "scripts/lib", root / "scripts/lib")
        if local_env is not None:
            (root / "local.env").write_text(local_env)
        env = [f"HOME={os.environ.get('HOME', tmp)}", f"BERINGIA_ROOT={root}"]
        if golden is not None:
            env.append(f"BERINGIA_GOLDEN={golden}")
        r = subprocess.run(["env", "-i", *env, shutil.which("bash") or "/bin/bash", "-c",
                            f'. "$BERINGIA_ROOT/{DEFINED_IN}"; {script}'],
                           capture_output=True, text=True, timeout=60)
    if r.returncode != 0:
        raise AssertionError(f"bash rc={r.returncode}: {r.stderr}")
    return r.stdout.splitlines()


class OneGoldenTest(unittest.TestCase):
    def test_env_default_is_container(self):
        golden, assets, child = source_env(
            'echo "$BERINGIA_GOLDEN"; echo "$BERINGIA_ASSETS"; bash -c \'echo "$BERINGIA_GOLDEN"\'')
        self.assertTrue(golden.endswith("/system.container.img"), f"BERINGIA_GOLDEN={golden!r}")
        self.assertEqual(golden, f"{assets}/system.container.img")
        # exported: the processes an entry point starts (experiment.sh, boot.sh) boot the image it logged
        self.assertEqual(child, golden)

    def test_local_env_and_the_caller_override_the_default(self):
        other = "/elsewhere/other.img"
        self.assertEqual(source_env('echo "$BERINGIA_GOLDEN"', local_env=f': "${{BERINGIA_GOLDEN:={other}}}"\n'),
                         [other])
        self.assertEqual(source_env('echo "$BERINGIA_GOLDEN"', golden=other), [other])
        # set and empty: no golden image (boot.sh then boots no copy; experiment.sh refuses), not the default
        self.assertEqual(source_env('echo "[$BERINGIA_GOLDEN]"', golden=""), ["[]"])

    def test_no_entry_picks_its_own_golden(self):
        r = subprocess.run(["git", "-c", "safe.directory=*", "-C", str(REPO), "grep", "-n", "-I", "-E", OWN_GOLDEN,
                            "--", *SCOPE, f":(exclude){DEFINED_IN}"],
                           capture_output=True, text=True, timeout=60)
        self.assertIn(r.returncode, (0, 1), f"git grep failed: {r.stderr}")   # 1: no match
        if r.stdout:
            self.fail(f"these lines choose a golden image of their own; read BERINGIA_GOLDEN ({DEFINED_IN}) "
                      f"instead:\n{r.stdout}")


if __name__ == "__main__":
    unittest.main()
