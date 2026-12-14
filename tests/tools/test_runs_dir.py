# SPDX-License-Identifier: GPL-2.0-only
"""Where a run's evidence goes on a machine without local.env (a user's): BERINGIA_RUNS_DIR, else the Windows-side
WIN_DIR/runs of a development machine, else BERINGIA_WORK/runs — never nowhere. boot.sh, desktop.sh and
warm-golden.sh take it from there; only the watchdog's marker needs BERINGIA_WIN_DIR."""
import os
import pathlib
import re
import subprocess
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
ENV_SH = (REPO / "scripts" / "lib" / "env.sh").read_text(encoding="utf-8")


def runs_dir(**env):
    line = next(l for l in ENV_SH.splitlines() if l.startswith("BERINGIA_RUNS_DIR="))
    e = {"PATH": os.environ["PATH"], **env}
    return subprocess.run(["bash", "-c", line + '\nprintf %s "$BERINGIA_RUNS_DIR"'], env=e, capture_output=True,
                          text=True, check=True).stdout


class RunsDir(unittest.TestCase):
    def test_a_users_machine_keeps_runs_in_its_work_directory(self):
        self.assertEqual(runs_dir(BERINGIA_WORK="/home/u/beringia-work"), "/home/u/beringia-work/runs")

    def test_a_development_machine_as_before(self):
        self.assertEqual(runs_dir(BERINGIA_WORK="/w", BERINGIA_WIN_DIR="/mnt/c/x"), "/mnt/c/x/runs")
        self.assertEqual(runs_dir(BERINGIA_WORK="/w", BERINGIA_WIN_DIR="/mnt/c/x", BERINGIA_RUNS_DIR="/r"), "/r")

    def test_no_script_needs_the_windows_directory_for_its_runs(self):
        for rel in ("scripts/run/boot.sh", "scripts/run/desktop.sh", "scripts/run/experiment.sh",
                    "tools/disk/warm-golden.sh"):
            s = (REPO / rel).read_text(encoding="utf-8")
            self.assertNotIn("BERINGIA_WIN_DIR:?", s, rel)
            self.assertNotRegex(s, re.escape("${BERINGIA_RUNS_DIR:-$BERINGIA_WIN_DIR/runs}"), rel)


if __name__ == "__main__":
    unittest.main()
