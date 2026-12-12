#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The display acceptance entry's image patch fails when any of its steps fails, and runs no step after it.

    python3 tests/tools/test_display_acceptance_image_patch.py -v

experiment.sh stops a run whose --image-patch command fails ("the image patch failed"); a step whose failure the
command line hides (behind an || or before a last command that succeeds) boots a half-patched copy. This takes the
lines of tests/acceptance/display-acceptance.sh that build the command (from its "image patch" section to the boot), runs them with
the entry's switches, and runs the command as experiment.sh does, with a stand-in python3 that logs each step and
fails the one named.
"""
import os
import pathlib
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
ENTRY = REPO / "tests/acceptance/display-acceptance.sh"
FAKE_PYTHON = """#!/bin/sh
echo "$*" >> "$ACCEPT_TEST_LOG"
if [ -n "${ACCEPT_TEST_FAIL:-}" ]; then
	case "$*" in *"$ACCEPT_TEST_FAIL"*) exit 1 ;; esac
fi
exit 0
"""


def patch_lines():
    """The lines of display-acceptance.sh that build $patch: from '# ---- image patch' up to the boot ('say "booting')."""
    lines = ENTRY.read_text().splitlines()
    start = next(i for i, l in enumerate(lines) if l.startswith("# ---- image patch"))
    end = next(i for i, l in enumerate(lines) if i > start and l.startswith('say "booting'))
    return "\n".join(lines[start:end])


class DisplayAcceptanceImagePatchTest(unittest.TestCase):
    def setUp(self):
        # one directory for all of a test's runs, so that a step's arguments are the same in each
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        bin_dir = pathlib.Path(self.tmp.name, "bin")
        bin_dir.mkdir()
        (bin_dir / "python3").write_text(FAKE_PYTHON)
        (bin_dir / "python3").chmod(0o755)

    def run_patch(self, fail=None, boot_seconds=0, read_whole=0, coredisplay="default", display="default"):
        """Build the command with these switches and run it on a fresh mount point; returns (rc, steps, mnt)."""
        tmp = self.tmp.name
        bin_dir, mnt, log = f"{tmp}/bin", f"{tmp}/mnt", f"{tmp}/steps.log"
        subprocess.run(["rm", "-rf", mnt, log], check=True)
        os.makedirs(f"{mnt}/private/var/tmp")
        pathlib.Path(f"{mnt}/private/var/tmp/xm2v-read-whole").touch()  # left by the golden image, say
        pathlib.Path(log).touch()
        build = subprocess.run(
            ["bash", "-c", f'set -u\n{patch_lines()}\nprintf %s "$patch"'],
            env={"PATH": os.environ["PATH"], "BERINGIA_BUILD": f"{tmp}/build", "repo": str(REPO),
                 "bundle_dir": f"{tmp}/bundle", "boot_seconds": str(boot_seconds), "read_whole": str(read_whole),
                 "coredisplay": coredisplay, "display": display},
            capture_output=True, text=True, timeout=30)
        self.assertEqual(build.returncode, 0, build.stderr)
        # as scripts/run/experiment.sh runs it: the mount point appended, from the repository root
        env = {"PATH": f"{bin_dir}:{os.environ['PATH']}", "ACCEPT_TEST_LOG": log, "MNT": mnt}
        if fail:
            env["ACCEPT_TEST_FAIL"] = fail
        r = subprocess.run(["bash", "-c", build.stdout + ' "$MNT"'], cwd=REPO, env=env,
                           capture_output=True, text=True, timeout=30)
        return r.returncode, pathlib.Path(log).read_text().splitlines(), pathlib.Path(mnt)

    def test_all_steps_run(self):
        rc, steps, mnt = self.run_patch()
        self.assertEqual(rc, 0)
        # the bundle, the window list tool, three probes, two TCC grants, sshd
        self.assertEqual(len(steps), 8, steps)
        # the account, the hosted settings and the display preferences are the golden image's
        # (tools/disk/warm-golden.sh): no default step writes them into a run's disk
        for tool in ("gui-user.py", "hosted-settings.py", "core-display-prefs.py", "display-stable.py"):
            self.assertFalse(any(tool in s for s in steps), (tool, steps))
        self.assertFalse(any("org.beringia.windowlist" in s for s in steps), steps)
        self.assertTrue(steps[-1].startswith("-I tools/disk/remote-login.py"), steps[-1])
        self.assertFalse((mnt / "private/var/tmp/xm2v-read-whole").exists())

    def test_display_overrides(self):
        """ACCEPT_COREDISPLAY=iop and ACCEPT_DISPLAY=stable are a run's own change on top of the golden image's settings."""
        rc, steps, _ = self.run_patch(coredisplay="iop", display="stable")
        self.assertEqual(rc, 0)
        self.assertEqual(len(steps), 10, steps)
        self.assertTrue(any(s.startswith("-I tools/disk/core-display-prefs.py") and s.rstrip().endswith("1 1") for s in steps), steps)
        self.assertTrue(any(s.startswith("-I tools/disk/display-stable.py") and s.rstrip().endswith("stable") for s in steps), steps)
        for tool in ("gui-user.py", "hosted-settings.py"):
            self.assertFalse(any(tool in s for s in steps), (tool, steps))

    def test_switches(self):
        rc, steps, mnt = self.run_patch(boot_seconds=30, read_whole=1)
        self.assertEqual(rc, 0)
        self.assertTrue(any("org.beringia.windowlist" in s for s in steps), steps)
        self.assertTrue((mnt / "private/var/tmp/xm2v-read-whole").exists())

    def test_a_failing_step_fails_the_patch(self):
        _, every, _ = self.run_patch(boot_seconds=30)
        for i, step in enumerate(every):
            with self.subTest(step=step):
                rc, steps, _ = self.run_patch(fail=step, boot_seconds=30)
                self.assertNotEqual(rc, 0, f"the patch succeeded although step {i + 1} failed")
                self.assertEqual(steps, every[:i + 1], "steps ran after the one that failed")


if __name__ == "__main__":
    unittest.main()
