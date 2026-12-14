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


def runs_dir(**env):
    """BERINGIA_RUNS_DIR as scripts/lib/env.sh gives it, without this machine's local.env and configuration."""
    e = {"PATH": os.environ["PATH"], "HOME": "/nonexistent", "BERINGIA_LOCAL_ENV": "",
         "BERINGIA_CONFIG": "/nonexistent", **env}
    return subprocess.run(["bash", "-c", '. "$0/scripts/lib/env.sh" && printf %s "$BERINGIA_RUNS_DIR"', str(REPO)],
                          env=e, capture_output=True, text=True, check=True).stdout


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


    def test_the_watchdog_is_armed_only_where_there_is_one(self):
        # boot.sh's run directory is always there now; the watchdog's marker (BERINGIA_WIN_RUN) only with
        # BERINGIA_WIN_DIR: a user's first warm-up boot died at `mkdir -p ""` (job g5c3-newmachine-6)
        s = (REPO / "scripts" / "run" / "boot.sh").read_text(encoding="utf-8")
        i = s.index('mkdir -p "$BERINGIA_WIN_RUN"')
        guard = s.rfind("\nif ", 0, i)
        self.assertIn('[ -n "${BERINGIA_WIN_RUN:-}" ]', s[guard:i])


if __name__ == "__main__":
    unittest.main()
