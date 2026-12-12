# SPDX-License-Identifier: GPL-2.0-only
"""How many hosted CPUs a run has: one default (eight, or half of the machine's where that is fewer), shared out
between the instances when two run at once."""
import os
import re
import subprocess
import sys
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "tools" / "beringia"))
import config as bconfig  # noqa: E402


def env(assign):
    """What scripts/lib/env.sh makes of the caller's variables: 'NCPUS RUN_NCPUS RUN_LINUX_CPU'."""
    script = (
        f"{assign} BERINGIA_LOCAL_ENV= BERINGIA_CONFIG=/nonexistent/config.toml; . {REPO}/scripts/lib/env.sh; "
        'echo "$BERINGIA_NCPUS $BERINGIA_RUN_NCPUS $BERINGIA_RUN_LINUX_CPU"'
    )
    clean = {"PATH": os.environ["PATH"], "HOME": "/nonexistent"}
    r = subprocess.run(["bash", "-c", script], capture_output=True, text=True, env=clean)
    assert r.returncode == 0, r.stderr
    return r.stdout.strip()


class TheDefault(unittest.TestCase):
    def test_eight_or_half_of_the_machines_cpus(self):
        want = max(1, min(8, (os.cpu_count() or 1) // 2))
        self.assertEqual(bconfig.default_cpus(), want)
        self.assertEqual(bconfig.default_config()["cpus"], want)
        self.assertEqual(env(""), f"{want} {want} 1")

    def test_no_script_has_a_default_of_its_own(self):
        bad = []
        for d in ("scripts", "tests", "tools", "gpu"):
            for p in (REPO / d).rglob("*.sh"):
                for n, line in enumerate(p.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                    if re.search(r"BERINGIA_NCPUS:[-=]", line) and p.name != "env.sh":
                        bad.append(f"{p.relative_to(REPO)}:{n}")
        self.assertEqual(bad, [])


class TheInstancesShare(unittest.TestCase):
    def test_a_single_run_has_all_of_them(self):
        self.assertEqual(env("BERINGIA_NCPUS=8;"), "8 8 1")
        self.assertEqual(env("BERINGIA_NCPUS=6; BERINGIA_LINUX_CPU=3;"), "6 6 3")

    def test_each_instance_has_an_equal_part_one_after_the_other(self):
        self.assertEqual(env("BERINGIA_NCPUS=8; BERINGIA_INSTANCE=0;"), "8 4 1")
        self.assertEqual(env("BERINGIA_NCPUS=8; BERINGIA_INSTANCE=1;"), "8 4 5")
        self.assertEqual(env("BERINGIA_NCPUS=6; BERINGIA_INSTANCE=1;"), "6 3 4")
        self.assertEqual(env("BERINGIA_NCPUS=1; BERINGIA_INSTANCE=1;"), "1 1 2")

    def test_an_instance_can_be_told_otherwise(self):
        self.assertEqual(env("BERINGIA_NCPUS=8; BERINGIA_INSTANCE=1; BERINGIA_NCPUS_1=2;"), "8 2 5")
        self.assertEqual(env("BERINGIA_NCPUS=8; BERINGIA_INSTANCE=1; BERINGIA_LINUX_CPU_1=12;"), "8 4 12")

    def test_boot_uses_the_runs_count_and_the_instances_parts(self):
        boot = (REPO / "scripts/run/boot.sh").read_text(encoding="utf-8")
        self.assertIn("count=$BERINGIA_RUN_NCPUS", boot)
        self.assertIn('hosted+=("$(beringia_instance_cpus "$i")")', boot)
        self.assertNotIn("1 + 4 * i", boot)


if __name__ == "__main__":
    unittest.main()
