#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The entries that start the live viewer refuse to boot when it cannot start (scripts/lib/viewer.sh).

    python3 tests/tools/test_viewer_check.py -v

display-acceptance.sh and ws-metal-trial.sh start tools/viewer/beringia-viewer in the background once the boot has published the
framebuffer. A missing binary, or one built before the option they pass (--fps), exits at once and the run boots
headless. viewer_check refuses such a binary before the boot. This runs it on stand-in trees (a missing binary, one
older than its source, one without --fps, a good one), on a copy of the real viewer built by its Makefile, and runs
each entry's check lines as the entry runs them.
"""
import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
LIB = REPO / "scripts/lib/viewer.sh"
ACCEPTANCE = REPO / "tests/acceptance/display-acceptance.sh"
TRIAL = REPO / "gpu/dxg/scripts/ws-metal-trial.sh"
MAKEFILE = "beringia-viewer: viewer.c\n\t@true\n"
USAGE = "#!/bin/sh\necho 'usage: beringia-viewer [--view-only] %s[--seconds N]' >&2\nexit 2\n"


def check(root):
    # as the entries run it: display-acceptance.sh with set -uo pipefail, ws-metal-trial.sh with set -euo pipefail
    r = subprocess.run(["bash", "-c", 'set -uo pipefail; . "$1"; viewer_check "$2"', "-", LIB, root],
                       capture_output=True, text=True, timeout=60)
    return r.returncode, r.stdout + r.stderr


def check_lines(entry):
    """The entry's lines that source scripts/lib/viewer.sh and run viewer_check, in order."""
    lines = entry.read_text().splitlines()
    return [l for l in lines if ("lib/viewer.sh" in l and l.lstrip().startswith(".")) or "viewer_check \"$" in l]


class ViewerCheck(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="viewer-check-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)

    def tree(self, usage=None, stale=False):
        """A stand-in tree: tools/viewer with a Makefile, viewer.c and, with usage, a beringia-viewer that prints it."""
        d = self.tmp / "tree/tools/viewer"
        d.mkdir(parents=True)
        (d / "Makefile").write_text(MAKEFILE)
        (d / "viewer.c").write_text("/* stand-in */\n")
        if usage is not None:
            (d / "beringia-viewer").write_text(USAGE % usage)
            (d / "beringia-viewer").chmod(0o755)
            t = os.stat(d / "viewer.c").st_mtime
            os.utime(d / "beringia-viewer", (t + 10, t + 10) if not stale else (t - 10, t - 10))
        return self.tmp / "tree"

    def test_no_binary(self):
        rc, out = check(self.tree())
        self.assertEqual(rc, 1, out)
        self.assertIn("no ", out)
        self.assertIn("make -C ", out)

    def test_older_than_its_source(self):
        rc, out = check(self.tree("[--fps] ", stale=True))
        self.assertEqual(rc, 1, out)
        self.assertIn("older than its sources", out)
        self.assertIn("make -C ", out)

    def test_no_fps(self):
        rc, out = check(self.tree(""))
        self.assertEqual(rc, 1, out)
        self.assertIn("takes no --fps", out)
        self.assertIn("make -C ", out)

    def test_good(self):
        rc, out = check(self.tree("[--fps] "))
        self.assertEqual((rc, out), (0, ""))

    @unittest.skipUnless(shutil.which("make") and shutil.which("pkg-config") and shutil.which("cc"),
                         "no make, pkg-config or cc to build the viewer")
    def test_the_real_viewer_built_by_its_makefile_passes(self):
        root = self.tmp / "real"
        skip = shutil.ignore_patterns("beringia-viewer", "fbgen", "xdg-shell.c", "xdg-shell-client.h", "*.o")
        shutil.copytree(REPO / "tools/viewer", root / "tools/viewer", ignore=skip)
        shutil.copytree(REPO / "gpu/remote", root / "gpu/remote", ignore=shutil.ignore_patterns("*.o", "build", "test"))
        shutil.copytree(REPO / "native/include", root / "native/include")
        rc, out = check(root)
        self.assertEqual(rc, 1, out)                       # not built yet
        r = subprocess.run(["make", "-s", "-C", root / "tools/viewer"], capture_output=True, text=True, timeout=300)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(check(root), (0, ""))
        os.utime(root / "tools/viewer/viewer.c")           # a source changed after the build (a pull, an edit)
        rc, out = check(root)
        self.assertEqual(rc, 1, out)
        self.assertIn("older than its sources", out)

    def run_entry_check(self, entry, root, env=None):
        """The entry's check lines as the entry runs them, with ROOT as its tree; returns (rc, output)."""
        lines = check_lines(entry)
        self.assertEqual(len(lines), 2, lines)
        script = "\n".join([
            "set -uo pipefail",
            'say() { printf "%s\\n" "$*"; }',
            'die() { printf "die: %s\\n" "$*"; exit 1; }',
            'repo=$ROOT root=$ROOT',
            'cd "$REPO"',
        ] + ['. "$REPO/scripts/lib/viewer.sh"' if l.lstrip().startswith(".") else l for l in lines] +
            ['echo "went on"'])
        r = subprocess.run(["bash", "-c", script], env=dict(os.environ, ROOT=str(root), REPO=str(REPO), **(env or {})),
                           capture_output=True, text=True, timeout=60)
        return r.returncode, r.stdout + r.stderr

    def test_acceptance_refuses_before_the_boot(self):
        rc, out = self.run_entry_check(ACCEPTANCE, self.tree(""))
        self.assertEqual(rc, 1, out)
        self.assertIn("viewer: ", out)
        self.assertIn("make -C ", out)
        self.assertNotIn("went on", out)
        lines = ACCEPTANCE.read_text().splitlines()
        at = next(i for i, l in enumerate(lines) if "viewer_check \"$" in l)
        start = next(i for i, l in enumerate(lines) if "tools/viewer/beringia-viewer\" --instance" in l)
        boot = next(i for i, l in enumerate(lines) if l.startswith('say "booting'))
        self.assertLess(at, start)
        self.assertLess(at, boot)

    def test_acceptance_goes_on_with_a_good_viewer(self):
        rc, out = self.run_entry_check(ACCEPTANCE, self.tree("[--fps] "))
        self.assertEqual(rc, 0, out)
        self.assertIn("went on", out)

    def test_trial_refuses_before_the_boots_unless_it_runs_without_a_viewer(self):
        root = self.tree("")
        rc, out = self.run_entry_check(TRIAL, root)
        self.assertEqual(rc, 1, out)
        self.assertIn("die: viewer: ", out)
        self.assertIn("make -C ", out)
        rc, out = self.run_entry_check(TRIAL, root, {"BERINGIA_TRIAL_VIEW": "0"})
        self.assertEqual(rc, 0, out)
        self.assertIn("went on", out)
        lines = TRIAL.read_text().splitlines()
        at = next(i for i, l in enumerate(lines) if "viewer_check \"$" in l)
        loop = next(i for i, l in enumerate(lines) if l.startswith('for v in "$@"'))
        self.assertLess(at, loop)


if __name__ == "__main__":
    unittest.main()
