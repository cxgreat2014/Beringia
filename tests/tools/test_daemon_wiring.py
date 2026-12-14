# SPDX-License-Identifier: GPL-2.0-only
"""How a run starts the Linux daemons that macOS's devices need (moved from tests/tools/test_audiod.py when the daemons
became crates/audiod and crates/fsd, migration step 4): the paths come from scripts/lib/env.sh, the sound goes to the
desktop's window, and the format is the ABI's."""
import os
import subprocess
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def body(text, head):
    start = text.index(head)
    return text[start:text.index("\n}\n", start)]


class TheDaemonsArePlaces(unittest.TestCase):
    def test_env_names_the_rust_daemons(self):
        e = {"PATH": os.environ["PATH"], "HOME": "/nonexistent", "BERINGIA_LOCAL_ENV": "",
             "BERINGIA_CONFIG": "/nonexistent", "BERINGIA_BUILD": "/b"}
        out = subprocess.run(["bash", "-c", '. "$0/scripts/lib/env.sh" && export -p', ROOT], env=e,
                             capture_output=True, text=True, check=True).stdout
        self.assertIn('declare -x BERINGIA_AUDIOD="/b/target/release/beringia-audiod"', out)
        self.assertIn('declare -x BERINGIA_FSD="/b/target/release/beringia-fsd"', out)

    def test_the_callers_use_the_variables(self):
        self.assertIn("fsd=$BERINGIA_FSD\n", read("tools/fs/beringia-fs.sh"))
        self.assertIn("fsd=$BERINGIA_FSD\n", read("tests/fs/run.sh"))
        self.assertIn('"$BERINGIA_AUDIOD" --device', read("tests/e2e/chrome-desktop.sh"))
        for rel in ("scripts/lib/display.sh", "tools/fs/beringia-fs.sh", "tests/fs/run.sh", "tests/e2e/chrome-desktop.sh"):
            text = read(rel)
            for old in ("tools/audio/beringia-audiod", "beringia-fsd-linux", "fstest.py"):
                self.assertNotIn(old, text, rel)


class TheRunStartsTheSound(unittest.TestCase):
    def test_the_display_side_starts_and_ends_the_player(self):
        text = read("scripts/lib/display.sh")
        self.assertIn("display_audiod=$BERINGIA_AUDIOD\n", text)
        start = body(text, "display_side_start() {")
        self.assertIn('"$display_audiod" --instance "$inst"', start)
        self.assertIn('"$BERINGIA_AUDIO_DEV"', start)
        self.assertIn("$display_audiod", body(text, "display_side_stop() {"))

    def test_the_sound_goes_to_the_desktops_window(self):
        # beringia-windows.exe plays it (crates/windows/src/sound): audiod listens on the instance's AF_VSOCK port
        text = read("scripts/lib/display.sh")
        start = body(text, "display_side_start() {")
        self.assertIn('--listen-vsock "$((47851 + inst))"', start)
        self.assertNotIn("PulseServer", text, "no WSLg PulseAudio: it crackles, and the window is always there")
        self.assertIn('"^$display_audiod --instance $inst( |$)"', body(text, "display_side_stop() {"))
        self.assertIn("port: 47851 + n", read("crates/windows/src/app.rs"))

    def test_the_format_comes_from_the_abi(self):
        self.assertIn("struct beringia_audio_hello", read("native/include/beringia/abi.h"))
        # the daemon's code, not its unit tests (which check the hello's bytes against the numbers)
        src = "".join(read(f"crates/audiod/src/{f}").split("#[cfg(test)]")[0] for f in ("socket.rs", "main.rs"))
        self.assertIn("beringia_audio_hello", src)
        self.assertNotRegex(src, r"\b48000\b")
        self.assertIn("beringia_abi::beringia_audio_hello", read("crates/windows/src/sound/wire.rs"))


if __name__ == "__main__":
    unittest.main()
