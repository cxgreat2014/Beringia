# SPDX-License-Identifier: GPL-2.0-only
"""A boot's preparation step by step (scripts/lib/env.sh's prep_mark, tools/perf/prep-times.py): before cutting the
33 s before the hosted kernel starts, each step's share."""
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


class PrepTimes(unittest.TestCase):
    def test_each_step_is_the_time_since_the_mark_before_longest_first(self):
        with tempfile.NamedTemporaryFile("w", suffix=".log", delete=False) as f:
            f.write("100.0 start\n101.5 checks\n104.0 preflight\n119.5 image patch\n")
        self.addCleanup(os.unlink, f.name)
        out = subprocess.run([sys.executable, "-I", os.path.join(ROOT, "tools/perf/prep-times.py"), f.name],
                             capture_output=True, text=True, check=True).stdout.splitlines()
        self.assertEqual([l.split(" s  ", 1)[1].strip() for l in out[:3]], ["image patch", "preflight", "checks"])
        self.assertIn("15.50 s", out[0])
        self.assertIn("19.50 s", out[-1])

    def test_the_entry_and_its_scripts_mark_every_step_up_to_the_loader(self):
        self.assertIn("prep_mark() {", read("scripts/lib/env.sh"))
        self.assertIn('std::env::set_var("BERINGIA_PREP_LOG", &prep_log);', read("crates/cli/src/desktop/desktop.rs"))
        exp = read("crates/cli/src/run/experiment.rs")
        for step in ("preflight", "disk (snapshot of the golden image)", "image patch (mount, write, unmount)",
                     "sync and drop caches"):
            self.assertIn('prep_mark("%s")' % step, exp)
        self.assertIn('prep_mark("loader module (insmod): XNU starts")', read("crates/cli/src/run/boot.rs"))


if __name__ == "__main__":
    unittest.main()
