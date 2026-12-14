# SPDX-License-Identifier: GPL-2.0-only
"""scripts/lib/display.sh display_find_win_dir: the Windows directory the window's program runs from —
BERINGIA_WIN_DIR on a development machine, else the control panel's %LOCALAPPDATA%\\Beringia (docs/control-panel.md):
a user's machine has no local.env, and beringia setup's image.warm refused there ("BERINGIA_WIN_DIR (local.env) is not
a directory")."""
import os
import pathlib
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
DISPLAY_SH = REPO / "scripts" / "lib" / "display.sh"


def find(tmp, win_dir=""):
    fake = pathlib.Path(tmp) / "bin"
    fake.mkdir()
    (fake / "cmd.exe").write_text(f'#!/bin/sh\necho asked >> {tmp}/asked\nprintf "C:\\\\Users\\\\u\\\\AppData\\\\Local\\r\\n"\n')
    (fake / "wslpath").write_text(f'#!/bin/sh\n[ "$1" = -u ] && [ "$2" = "C:\\\\Users\\\\u\\\\AppData\\\\Local" ] && echo {tmp}/c/Local\n')
    for f in fake.iterdir():
        f.chmod(0o755)
    env = {"PATH": f"{fake}:{os.environ['PATH']}", "BERINGIA_WIN_DIR": win_dir, "BERINGIA_SFX": ""}
    r = subprocess.run(["bash", "-c", f'. "{DISPLAY_SH}"; display_find_win_dir || exit 9; '
                        'printf "%s|%s" "$display_win_dir" "$display_windows_win"'],
                       env=env, capture_output=True, text=True)
    return r, (pathlib.Path(tmp) / "asked").exists()


class WinDir(unittest.TestCase):
    def test_a_users_machine_runs_the_window_from_the_panels_directory(self):
        with tempfile.TemporaryDirectory() as d:
            r, asked = find(d)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout, f"{d}/c/Local/Beringia|{d}/c/Local/Beringia/beringia-windows.exe")
            self.assertTrue(pathlib.Path(f"{d}/c/Local/Beringia").is_dir())
            self.assertTrue(asked)

    def test_a_development_machine_keeps_its_own(self):
        with tempfile.TemporaryDirectory() as d:
            r, asked = find(d, f"{d}/w")
            self.assertEqual((r.returncode, r.stdout), (0, f"{d}/w|{d}/w/beringia-windows.exe"))
            self.assertFalse(asked)

    def test_nothing_requires_local_env_for_the_window(self):
        self.assertNotIn("BERINGIA_WIN_DIR (local.env) is not a directory", DISPLAY_SH.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
