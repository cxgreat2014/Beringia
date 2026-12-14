# SPDX-License-Identifier: GPL-2.0-only
"""The sound card goes into the image wherever the desktop is booted, and the end-to-end test hears it
(docs/superpowers/plans/2026-12-12-sound.md, Task 5)."""
import os
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
HAL = "/Library/Audio/Plug-Ins/HAL/BeringiaAudio.driver"


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


class TheImage(unittest.TestCase):
    def test_every_desktop_entry_installs_the_plugin(self):
        for rel in ("crates/cli/src/desktop/desktop.rs", "crates/cli/src/run/demo.rs", "tests/acceptance/display-acceptance.sh"):
            text = read(rel)
            self.assertIn("tools/audio/BeringiaAudio.driver", text, rel)
            self.assertIn(HAL, text, rel)

    def test_the_customer_entry_refuses_to_start_without_it(self):
        text = read("crates/cli/src/desktop/desktop.rs")
        self.assertIn('return Err(format!("no {sound} (as {owner}: tools/audio/hal/build.sh)"));', text)

    def test_the_kernel_collection_has_the_driver(self):
        self.assertIn('"BeringiaAudio",\n];', read("crates/cli/src/install/kc.rs"))


class TheEndToEndTest(unittest.TestCase):
    def test_it_plays_a_tone_and_checks_what_comes_out(self):
        text = read("tests/e2e/chrome-desktop.sh")
        self.assertIn("res sound-plays PASS", text)
        self.assertIn("afplay /tmp/beringia-tone.wav", text)
        self.assertIn("--null --tee", text)
        self.assertIn("Default Output Device: Yes", text)


if __name__ == "__main__":
    unittest.main()
