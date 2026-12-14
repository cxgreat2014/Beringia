#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""One golden image: scripts/lib/env.sh defines BERINGIA_GOLDEN, no entry point chooses its own, and none repairs the
operating system on its run's copy (the image carries what macOS needs).

    python3 tests/tools/test_one_golden.py -v
"""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from scripts_lib_copy import copy_scripts_lib  # noqa: E402

# An entry point that chooses its own golden image: a golden variable of its own (the plan's two names, or any
# BERINGIA_<ENTRY>_GOLDEN), a golden default under $BERINGIA_ASSETS, one of the single-volume images by name, or any
# assignment to BERINGIA_GOLDEN itself, wherever it is on the line (NAME=, export NAME=, env NAME=, a ; or && before
# it, ${NAME=}, ${NAME:=}), whatever image it names, unless a # comes first: a header that documents the variable
# (BERINGIA_GOLDEN=PATH) assigns nothing. Reading the variable, as in ${BERINGIA_GOLDEN:-} or "$BERINGIA_GOLDEN", does
# not match: the default must follow directly. In Python, a dict entry ("BERINGIA_GOLDEN": ...) and an item assignment
# (env["BERINGIA_GOLDEN"] = ...) choose one too; a lookup (env["BERINGIA_GOLDEN"], .get("BERINGIA_GOLDEN")) or a
# comparison (== ...) does not.
OWN_GOLDEN = (r"(CHROME|REMOTE)_GOLDEN|BERINGIA_[A-Z0-9]+_GOLDEN|GOLDEN[:=-]+[$]BERINGIA_ASSETS"
              r"|system[.](cryptex|golden)[.]img"
              r"|^([^#]*[^A-Za-z0-9_$#])?BERINGIA_GOLDEN:?="
              "|[\"']BERINGIA_GOLDEN[\"'][[:space:]]*:"
              "|[[][\"']BERINGIA_GOLDEN[\"']][[:space:]]*=([^=]|$)")
# The code the entry points and tests are made of. tools/ is not in it: tools/disk builds the golden image from the
# single-volume one (its input, named in usage text and comments), which is not choosing a golden.
SCOPE = [f"{d}/*.{e}" for d in ("scripts", "gpu", "tests") for e in ("sh", "py")]
DEFINED_IN = "scripts/lib/env.sh"
# A run that repairs the operating system: XNU's Preboot hide (the boot argument of a removed hosted patch) or
# a per-run step that makes the framework links or copies Safari's App cryptex in. tools/disk/build-container.sh puts
# all of it into the image (its framework-links.py call is a build step, outside SCOPE). Comments count: they would
# describe a repair that no longer happens.
OS_REPAIR = r"beringia_hide_preboot|framework-links[.]py|app-cryptex[.]sh|safari-app[.]sh"
# ... and XNU's side of the hide (beringia_preboot_hidden() and cryptexd's exemption from it, hosted 0039 and 0049
# until the series was re-exported without them) must not come back into the patch series, e.g. through
# scripts/xnu/export.sh from a source tree that still has those commits.
XNU_HIDE = r"beringia_hide_preboot|preboot_hidden"
XNU_SCOPE = ["patches/xnu/series", "patches/xnu"]
# This file: its patterns would match themselves.
THIS = str(pathlib.Path(__file__).resolve().relative_to(REPO))
# Unit tests that give a script a fake golden image on purpose, to see it refused.
FAKE_GOLDEN = ["tests/tools/test_golden_check.py",
               "tests/tools/test_beringia_doctor.py",   # a made-up image, for the doctor's checks
]


def source_env(script, local_env=None, golden=None):
    """Run SCRIPT after sourcing a copy of scripts/lib in an empty environment (env -i), so that neither this machine's
    local.env nor the caller's variables count. LOCAL_ENV is the copy's local.env (none if None); GOLDEN, if not
    None, is BERINGIA_GOLDEN as the caller's environment would give it."""
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        copy_scripts_lib(root)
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
    def test_env_default_is_the_warm_golden(self):
        golden, assets, child = source_env(
            'echo "$BERINGIA_GOLDEN"; echo "$BERINGIA_ASSETS"; bash -c \'echo "$BERINGIA_GOLDEN"\'')
        self.assertTrue(golden.endswith("/system.warm.img"), f"BERINGIA_GOLDEN={golden!r}")
        self.assertEqual(golden, f"{assets}/system.warm.img")
        # exported: the processes an entry point starts (experiment.sh, boot.sh) boot the image it logged
        self.assertEqual(child, golden)

    def test_local_env_and_the_caller_override_the_default(self):
        other = "/elsewhere/other.img"
        self.assertEqual(source_env('echo "$BERINGIA_GOLDEN"', local_env=f': "${{BERINGIA_GOLDEN:={other}}}"\n'),
                         [other])
        self.assertEqual(source_env('echo "$BERINGIA_GOLDEN"', golden=other), [other])
        # set and empty: no golden image (boot.sh then boots no copy; experiment.sh refuses), not the default
        self.assertEqual(source_env('echo "[$BERINGIA_GOLDEN]"', golden=""), ["[]"])

    def test_the_pattern_tells_a_choice_from_a_read(self):
        chooses = ['export BERINGIA_GOLDEN=/x/other.img', '\tBERINGIA_GOLDEN="$img" boot.sh',
                   ': "${BERINGIA_GOLDEN:=/x/other.img}"', ': "${BERINGIA_GOLDEN=$BERINGIA_WORK/other.img}"',
                   'golden=${BERINGIA_JOINT_GOLDEN:-x}', 'cp "$BERINGIA_ASSETS/system.cryptex.img" .',
                   'env BERINGIA_RUN_ID=x BERINGIA_GOLDEN=/x/other.img "$BERINGIA_CLI" boot',
                   'cd "$root" && BERINGIA_GOLDEN=/x/other.img "$BERINGIA_CLI" experiment', 'x=1;BERINGIA_GOLDEN=/x',
                   'env = {"PATH": p, "BERINGIA_GOLDEN": str(img)}', "os.environ['BERINGIA_GOLDEN'] = img",
                   'env["BERINGIA_GOLDEN"]=img']
        reads = ['log "golden: $BERINGIA_GOLDEN"', ': "${BERINGIA_GOLDEN:?no golden}"',
                 'g=${BERINGIA_GOLDEN:-}', 'env BERINGIA_DISK="$copy" "$BERINGIA_CLI" boot',
                 'echo "golden=$BERINGIA_GOLDEN"', '[ "$BERINGIA_GOLDEN" = "$g" ]',
                 '#   BERINGIA_GOLDEN=PATH           with no BERINGIA_DISK: boot a fresh copy of this image',
                 'g = os.environ["BERINGIA_GOLDEN"]', 'g = env.get("BERINGIA_GOLDEN", "")',
                 'if env["BERINGIA_GOLDEN"] == img:']
        for line, want in [(c, True) for c in chooses] + [(r, False) for r in reads]:
            r = subprocess.run(["grep", "-q", "-E", OWN_GOLDEN], input=line + "\n", text=True, timeout=10)
            self.assertEqual(r.returncode == 0, want, f"{line!r}: matched={r.returncode == 0}")

    def test_no_entry_picks_its_own_golden(self):
        r = subprocess.run(["git", "-c", "safe.directory=*", "-C", str(REPO), "grep", "-n", "-I", "-E", OWN_GOLDEN,
                            "--", *SCOPE, *(f":(exclude){f}" for f in [DEFINED_IN, THIS, *FAKE_GOLDEN])],
                           capture_output=True, text=True, timeout=60)
        self.assertIn(r.returncode, (0, 1), f"git grep failed: {r.stderr}")   # 1: no match
        if r.stdout:
            self.fail(f"these lines choose a golden image of their own; read BERINGIA_GOLDEN ({DEFINED_IN}) "
                      f"instead:\n{r.stdout}")

    def test_no_entry_repairs_the_os(self):
        r = subprocess.run(["git", "-c", "safe.directory=*", "-C", str(REPO), "grep", "-n", "-I", "-E", OS_REPAIR,
                            "--", *SCOPE, f":(exclude){THIS}"],
                           capture_output=True, text=True, timeout=60)
        self.assertIn(r.returncode, (0, 1), f"git grep failed: {r.stderr}")   # 1: no match
        if r.stdout:
            self.fail("these lines repair the operating system on a run's copy (or say so); the image carries it "
                      f"(tools/disk/build-container.sh):\n{r.stdout}")

    def test_the_preboot_hide_stays_out_of_xnu(self):
        r = subprocess.run(["git", "-c", "safe.directory=*", "-C", str(REPO), "grep", "-n", "-I", "-E", XNU_HIDE,
                            "--", *XNU_SCOPE],
                           capture_output=True, text=True, timeout=60)
        self.assertIn(r.returncode, (0, 1), f"git grep failed: {r.stderr}")   # 1: no match
        if r.stdout:
            self.fail("XNU's Preboot hide (the old hosted 0039/0049) is back in the patch series; the golden image "
                      f"has a real Preboot volume:\n{r.stdout}")


if __name__ == "__main__":
    unittest.main()
