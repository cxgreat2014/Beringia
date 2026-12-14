# SPDX-License-Identifier: GPL-2.0-only
"""scripts/lib/display.sh on a runtime distribution (job g5c3-start, BeringiaTest): gpud's shader cache is the tree
owner's, whoever made it (a gpud that ran as root before 66dcbbe left it root's, and the owner's gpud then failed every
device open: "ShaderCache ... PermissionDenied", no login); and the relay, which WSLg's system distribution runs, is
named by its resolved path (BERINGIA_BUILD/windows is a link into /opt/beringia/prebuilt, which that distribution
does not have: "/mnt/wslg/distro/.../beringia-relay: No such file or directory")."""
import grp
import os
import pathlib
import pwd
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
DISPLAY_SH = REPO / "scripts" / "lib" / "display.sh"


class DisplayOwner(unittest.TestCase):
    def test_the_cache_is_made_the_owners(self):
        me = pwd.getpwuid(os.getuid()).pw_name
        with tempfile.TemporaryDirectory() as d:
            env = {"PATH": os.environ["PATH"], "BERINGIA_GPUD_OUT": d, "BERINGIA_WORK": d, "BERINGIA_BUILD": d}
            r = subprocess.run(["bash", "-c", f'. "{DISPLAY_SH}"; display_gpud_cache "{me}" && stat -c "%U %a" '
                                '"$display_dzn/cache"'], env=env, capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout.strip(), f"{me} 700")

    def test_gpud_starts_after_its_cache_is_its_owners(self):
        s = DISPLAY_SH.read_text(encoding="utf-8")
        start = s[s.index("display_side_start() {"):]
        self.assertLess(start.index("display_gpud_cache"), start.index('"$display_gpud" -i'))

    def test_the_relay_is_named_by_its_resolved_path(self):
        s = DISPLAY_SH.read_text(encoding="utf-8")
        line = next(l for l in s.splitlines() if "wsl.exe" in l and "--system" in l)
        self.assertIn('readlink -f "$display_relay"', line)

    def test_the_relay_runs_in_this_distributions_system_distribution(self):
        # `wsl.exe --system` alone is the default distribution's: its /mnt/wslg/distro is that distribution's root and
        # its /mnt/wslg not this one's (BeringiaTest beside the development distribution: "No such file or directory")
        s = DISPLAY_SH.read_text(encoding="utf-8")
        line = next(l for l in s.splitlines() if "wsl.exe" in l and "--system" in l)
        self.assertIn('-d "$(wsl_distro)" --system', line)


if __name__ == "__main__":
    unittest.main()
