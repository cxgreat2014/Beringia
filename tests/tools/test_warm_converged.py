# SPDX-License-Identifier: GPL-2.0-only
"""tools/disk/warm-converged.py: first-time work in a warm-up boot's unified log; and warm-golden.sh's use of it."""
import gzip
import json
import pathlib
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]
TOOL = ROOT / "tools" / "disk" / "warm-converged.py"
LW = "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow"
WP = "/System/Library/ExtensionKit/Extensions/WallpaperAerialsExtension.appex/Contents/MacOS/WallpaperAerialsExtension"
LOGIN = (LW, "-[SessionStateMonitor setLoginState:] | ************* login state: FinderEtcLaunched")
MISS = (WP, "6855DCB1: END - Image cache lookup - url: file:///x/a.mov, index: 0, maxPixelSize: 1280.0x800.0 - due to "
        "'Failed to create image source'")
HIT = (WP, "6855DCB1: END - Image cache lookup - url: file:///x/a.mov, index: 0, maxPixelSize: 1280.0x800.0")
FETCH = (WP, "Attempting to download full length default aerial in the background")
KEYCHAIN = (LW, "-[LWKeychainSupport x] | Creating login keychain")


class WarmConvergedTest(unittest.TestCase):
    def run_tool(self, entries, zipped=True, header=True):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / "unifiedlog.jsonl.gz"
            text = ("timestamp,process,message\n" if header else "") + "".join(
                json.dumps({"process": proc, "message": msg, "time": "1.0"}) + "\n" for proc, msg in entries)
            if zipped:
                with gzip.open(p, "wt") as f:
                    f.write(text)
            else:
                p.write_text(text)
            return subprocess.run([sys.executable, "-I", str(TOOL), str(p)], capture_output=True, text=True)

    def test_a_boot_without_first_time_work_is_converged(self):
        r = self.run_tool([LOGIN, HIT])
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("converged", r.stdout)

    def test_a_missed_wallpaper_frame_is_first_time_work(self):
        r = self.run_tool([LOGIN, MISS, MISS])
        self.assertEqual(r.returncode, 1)
        self.assertIn("first-time work: wallpaper-frame: 2", r.stdout)

    def test_the_first_boot_names_all_three(self):
        r = self.run_tool([KEYCHAIN, LOGIN, FETCH, MISS])
        self.assertEqual(r.returncode, 1)
        self.assertEqual([l.split(":")[1].strip() for l in r.stdout.splitlines()],
                         ["first-login", "wallpaper-download", "wallpaper-frame"])

    def test_the_same_words_from_another_process_do_not_count(self):
        r = self.run_tool([LOGIN, ("/usr/libexec/other", MISS[1]), ("/usr/libexec/other", FETCH[1])])
        self.assertEqual(r.returncode, 0, r.stdout)

    def test_a_log_without_a_login_proves_nothing(self):
        r = self.run_tool([HIT])
        self.assertEqual(r.returncode, 2)
        self.assertIn("no login", r.stderr)
        r = self.run_tool([])
        self.assertEqual(r.returncode, 2)

    def test_a_plain_log_and_lines_that_are_not_json(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / "log.jsonl"
            p.write_text("header\nnot json\n[1, 2]\n" + json.dumps({"process": LOGIN[0], "message": LOGIN[1]}) + "\n" +
                         json.dumps({"process": MISS[0], "message": None}) + "\n")
            r = subprocess.run([sys.executable, "-I", str(TOOL), str(p)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_a_missing_file_is_an_error_not_a_verdict(self):
        r = subprocess.run([sys.executable, "-I", str(TOOL), "/nonexistent/log.gz"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)


class WarmGoldenBootsToAFixedPointTest(unittest.TestCase):
    """warm-golden.sh boots again while a boot's log shows first-time work, and seals nothing that has not converged."""

    def setUp(self):
        self.text = (ROOT / "tools" / "disk" / "warm-golden.sh").read_text()

    def test_each_boot_is_harvested_then_judged_and_the_loop_is_bounded(self):
        t = self.text
        loop = t.index("while :; do\n\tn=$((n + 1))")
        boot = t.index('"$BERINGIA_CLI" boot', loop)
        stop = t.index('"$BERINGIA_CLI" stop --run', boot)
        harvest = t.index("tools/debug/harvest.sh\" --clear", stop)
        judge = t.index("tools/disk/warm-converged.py", harvest)
        done = t.index("\ndone\n", judge)
        seal = t.index('mv "$tmp" "$out"')
        self.assertLess(done, seal)
        body = t[judge:done]
        self.assertIn('[ "$rc" = 0 ] && break', body)
        self.assertIn('[ "$n" -lt "$max_boots" ] || fail', body)
        self.assertIn('[ "$rc" = 1 ] || fail', body)

    def test_the_provenance_names_every_boot(self):
        self.assertIn('echo "warm_runs=${runs[*]}"', self.text)
        self.assertNotIn('echo "warm_run=', self.text)


if __name__ == "__main__":
    unittest.main()
