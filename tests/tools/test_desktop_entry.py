#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""scripts/run/desktop.sh, the entry for using the hosted macOS: nothing of the tests goes into its run. What does go
into the snapshot is Beringia's own: the CPU Metal bundle and the console channel's daemon (the user's decision,
2026-12-12: `beringia exec` and `console` are for whoever uses the desktop, and the boot's phases are asked through it).

    python3 tests/tools/test_desktop_entry.py -v

The display acceptance entry shows its probes on the screen (a red and green test window, a screen-capture permission prompt) and the
viewer's frame-rate badge; that is right for an acceptance test and wrong for someone who wants the desktop
(2026-12-07). This entry boots the same display path with none of it. Checked on the script's text, and on the image
patch as experiment.sh would run it, with a stand-in python3 that logs each step."""
import os
import pathlib
import re
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
ENTRY = REPO / "scripts/run/desktop.sh"
TEST_ONLY = ("probe-daemon.py", "tcc-grant.py", "remote-login.py", "gui-user.py", "hosted-settings.py",
             "core-display-prefs.py", "display-stable.py", "windows-share.py", "fs-mount.py",
             "redwindow", "capture-probe", "windowlist", "xm2v-read-whole", "org.beringia.")


def code():
    return "\n".join(l for l in ENTRY.read_text().split("\n") if not l.lstrip().startswith("#"))


class DesktopEntry(unittest.TestCase):
    def test_it_is_a_valid_script(self):
        self.assertEqual(subprocess.run(["bash", "-n", str(ENTRY)], capture_output=True, text=True).stderr, "")

    def test_nothing_of_the_tests_is_named(self):
        text = code()
        for word in TEST_ONLY:
            self.assertNotIn(word, text, f"{word} belongs to the tests, not to the desktop entry")

    def test_the_image_patch_is_the_bundle_the_sound_card_and_the_channel_daemon(self):
        m = re.search(r'--image-patch "((?:[^"\\]|\\.)*)"', code())
        self.assertTrue(m, "no --image-patch")
        with tempfile.TemporaryDirectory() as tmp:
            bin_dir = pathlib.Path(tmp, "bin"); bin_dir.mkdir()
            log = pathlib.Path(tmp, "steps.log")
            (bin_dir / "python3").write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "' + str(log) + '"\n')
            (bin_dir / "python3").chmod(0o755)
            # as scripts/run/experiment.sh runs it: the mount point appended to the last command
            patch = subprocess.run(["bash", "-c", 'bundle=/b/XnuCpuMetal.bundle; sound=/s/BeringiaAudio.driver; chand=/c/beringia-chand; printf %s "' + m.group(1) + '"'],
                                   capture_output=True, text=True).stdout
            r = subprocess.run(["bash", "-c", patch + ' "$MNT"'], env={"PATH": f"{bin_dir}:{os.environ['PATH']}", "MNT": "/mnt/x"},
                               capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr)
            steps = log.read_text().splitlines()
        self.assertEqual(steps, ["-I tools/disk/copy-into.py /b/XnuCpuMetal.bundle /Library/GPUBundles/XnuCpuMetal.bundle /mnt/x",
                                 "-I tools/disk/copy-into.py /s/BeringiaAudio.driver /Library/Audio/Plug-Ins/HAL/BeringiaAudio.driver /mnt/x",
                                 "-I tools/disk/chan-daemon.py /c/beringia-chand /mnt/x"])

    def test_the_window_shows_macos_and_takes_input(self):
        text = code()
        m = re.search(r"^display_side_start .*$", text, re.M)
        self.assertTrue(m)
        self.assertNotIn("--fps", m.group(0), "the rate log is a test's")
        self.assertNotIn("--view-only", m.group(0), "the desktop is for use: the window takes the keyboard and the pointer")
        lib = (REPO / "scripts/lib/display.sh").read_text()
        code_lines = "\n".join(l for l in lib.split("\n") if not l.lstrip().startswith("#"))
        self.assertNotRegex(code_lines, r"beringia-windows\S*\"? .*--fps", "no option of a test's in the library")
        # the run ends when its window is closed
        self.assertIn('kill -0 "$display_window_pid"', text)

    def test_it_is_gated_like_the_acceptance_test(self):
        text = code()
        self.assertIn("BERINGIA_GATE=display-acceptance", text)
        self.assertIn("check_artifacts.py", text)
        self.assertIn("display_prereq", text)

    def test_every_way_out_stops_what_it_started(self):
        text = code()
        self.assertRegex(text, r"trap finish EXIT")
        body = text[text.index("finish() {"):text.index("trap finish EXIT")]
        for must in ("beringia-net.sh\" down", "scripts/run/stop.sh", "display_side_stop", "harvest.sh"):
            self.assertIn(must, body)
        self.assertIn("--stop", text)

    def test_the_docs_name_it_as_the_way_to_run_the_desktop(self):
        usage = (REPO / "docs/usage.md").read_text()
        self.assertIn("scripts/run/desktop.sh", usage)
        self.assertIn("scripts/run/desktop.sh", (REPO / "README.md").read_text())
        entry = (REPO / "tests/acceptance/display-acceptance.sh").read_text()
        self.assertIn("scripts/run/desktop.sh", entry.split("set -", 1)[0],
                      "the display acceptance entry's header says where the desktop entry is")


if __name__ == "__main__":
    unittest.main()
