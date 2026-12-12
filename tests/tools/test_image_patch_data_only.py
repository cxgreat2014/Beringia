#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The display acceptance entry's and the T12 trial's image patches write the Data volume only.

    python3 tests/tools/test_image_patch_data_only.py -v

On the golden container a run's image patch gets one volume of the run's copy, read-write: its Data volume
(scripts/run/experiment.sh, tools/disk/container-mount.sh -o readwrite). What the operating system needs is built into
the image (tools/disk/build-container.sh); a step that writes the System volume fails there before the boot (job
20261207-122129-wedge-3bf-win-b4-195199: sandbox-allow-jit.py found no System/Library/Sandbox/Profiles under the
mount). This builds each entry's command as the entry does, with every switch that adds a step, and checks it:
every tools/disk tool it names is one that writes the Data volume only (DATA_TOOLS), and, run as experiment.sh runs
it with a stand-in python3 that logs each step, no copy goes to /System and nothing appears under the mount's System.
"""
import os
import pathlib
import re
import subprocess
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
ACCEPTANCE = REPO / "tests/acceptance/display-acceptance.sh"
TRIAL = REPO / "gpu/dxg/scripts/ws-metal-trial.sh"
# The tools that write only paths the Data volume holds (the firmlinks' targets: Library, Users, private, usr/local,
# Applications), each with where it writes.
DATA_TOOLS = {
    "copy-into.py": "DEST under the mount (copy-into.py:29); a DEST under /System is refused below",
    "probe-daemon.py": "usr/local/libexec/beringia, Library/LaunchAgents|LaunchDaemons, private/var/tmp "
                       "(probe-daemon.py:37,138-153)",
    "core-display-prefs.py": "Library/Preferences (core-display-prefs.py:33-34)",
    "display-stable.py": "private/var/db/com.apple.xpc.launchd (display-stable.py:24-25,55)",
    "hosted-settings.py": "private/etc/sysctl.conf, Library/Preferences, Library/LaunchDaemons|LaunchAgents, launchd's "
                          "overrides (hosted-settings.py:69-97)",
    "gui-user.py": "private/var/db/dslocal, private/etc, Library/Preferences, Users; reads the System volume's user "
                   "template from BERINGIA_SYSTEM_ROOT (gui-user.py:24-117)",
    "tcc-grant.py": "Library/Application Support/com.apple.TCC, Users/beringia/Library/... (tcc-grant.py:21-22)",
    "remote-login.py": "launchd's overrides, private/etc/ssh, private/var/db/dslocal, the account's home "
                       "(remote-login.py:30,83-129)",
}
# The image tools that wrote the System volume from these image patches (WindowServer's sandbox profile and launchd
# job, the dyld shared cache), removed with them: none can run on a run's copy of the container. The names stay here
# so that none comes back into an entry. The framework links' tool, a build step of tools/disk/build-container.sh, is
# guarded by tests/tools/test_one_golden.py.
SYSTEM_TOOLS = r"sandbox-allow-jit[.]py|windowserver-env[.]py|core-display-online-patch[.]py"
FAKE_PYTHON = """#!/bin/sh
printf '%s\\t' "$@" >> "$PATCH_TEST_LOG"
echo >> "$PATCH_TEST_LOG"
"""


def section(path, start, end):
    """The lines of PATH from the first that matches START to the first after it that matches END, both included."""
    lines = path.read_text().splitlines()
    i = next(n for n, line in enumerate(lines) if re.search(start, line))
    j = next(n for n, line in enumerate(lines) if n > i and re.search(end, line))
    return "\n".join(lines[i:j + 1])


def acceptance_command(tmp):
    """display-acceptance.sh's image patch with every switch that adds a step (the short boot's window list, the read-whole file,
    the iop CoreDisplay prefs, the stable display and a built sound card)."""
    os.makedirs(f"{tmp}/build/tools/audio/BeringiaAudio.driver", exist_ok=True)
    code = section(ACCEPTANCE, r"^# ---- image patch", r"; patch\"$")
    env = {"PATH": os.environ["PATH"], "BERINGIA_BUILD": f"{tmp}/build", "repo": str(REPO),
           "bundle_dir": f"{tmp}/bundle", "boot_seconds": "30", "read_whole": "1", "coredisplay": "iop",
           "display": "stable"}
    return build(code, env)


def trial_command(tmp):
    """ws-metal-trial.sh's image patch with every switch that adds a step (the read-whole probe, the proxy probe)."""
    code = section(TRIAL, r"^q\(\) \{", r"^patch\+=\" && true\"")
    env = {"PATH": os.environ["PATH"], "rc": f"{tmp}/remote-client", "app": f"{tmp}/apps/Google Chrome.app",
           "flags": "--no-first-run --disable-gpu", "proxy": "socks5://192.168.77.1:1080", "probeproxy": "",
           "BERINGIA_TRIAL_READ_WHOLE": "1", "BERINGIA_TRIAL_GPUWRANGLER": "0", "BERINGIA_TRIAL_IOPRESENTMENT": "1",
           "BERINGIA_COREDISPLAY_ONLINE_PATCH": "1"}
    return build(code, env)


def build(code, env):
    r = subprocess.run(["bash", "-c", f'set -u\n{code}\nprintf %s "$patch"'], env=env, capture_output=True,
                       text=True, timeout=30)
    if r.returncode != 0:
        raise AssertionError(f"building the command failed: {r.stderr}")
    return r.stdout


class ImagePatchDataOnlyTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.dir = pathlib.Path(self.tmp.name)
        (self.dir / "bin").mkdir()
        (self.dir / "bin/python3").write_text(FAKE_PYTHON)
        (self.dir / "bin/python3").chmod(0o755)

    def run_command(self, command):
        """Run COMMAND as experiment.sh does (the mount point appended, from the repository root) on a mount point
        that stands in for a Data volume; returns each python3 step's arguments."""
        mnt, log = self.dir / "mnt", self.dir / "steps.log"
        (mnt / "private/var/tmp").mkdir(parents=True)
        log.touch()
        env = {"PATH": f"{self.dir}/bin:{os.environ['PATH']}", "PATCH_TEST_LOG": str(log), "MNT": str(mnt)}
        r = subprocess.run(["bash", "-c", command + ' "$MNT"'], cwd=REPO, env=env, capture_output=True, text=True,
                           timeout=30)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse((mnt / "System").exists(), "a step wrote under the mount's System")
        return [line.rstrip("\t").split("\t") for line in log.read_text().splitlines()]

    def check(self, command):
        tools = re.findall(r"tools/disk/([A-Za-z0-9_.-]+)", command)
        self.assertTrue(tools)
        others = sorted(set(t for t in tools if t not in DATA_TOOLS))
        self.assertEqual(others, [], "the image patch runs tools that are not known to write the Data volume only; a "
                                     "System-volume change belongs in tools/disk/build-container.sh")
        steps = self.run_command(command)
        self.assertEqual(len(steps), len(tools), steps)
        for argv in steps:
            self.assertEqual(argv[0], "-I", argv)
            if argv[1] == "tools/disk/copy-into.py":
                dest = argv[3]
                self.assertFalse(dest == "/System" or dest.startswith("/System/"),
                                 f"copy-into.py into {dest}: the System volume is not mounted")
        return steps

    def test_display_acceptance(self):
        steps = self.check(acceptance_command(self.tmp.name))
        self.assertTrue(steps[-1][1].endswith("remote-login.py"), steps[-1])

    def test_trial(self):
        steps = self.check(trial_command(self.tmp.name))
        # the account is the golden image's: the patch ends in a no-op that takes the mount point experiment.sh appends
        self.assertFalse(any(a[1].endswith(("gui-user.py", "hosted-settings.py")) for a in steps), steps)

    def test_no_entry_names_a_system_volume_tool(self):
        scope = [f"{d}/*.{e}" for d in ("scripts", "gpu", "tests") for e in ("sh", "py")]
        r = subprocess.run(["git", "-c", "safe.directory=*", "-C", str(REPO), "grep", "-n", "-I", "-E", SYSTEM_TOOLS,
                            "--", *scope, ":(exclude)tests/tools/*"],
                           capture_output=True, text=True, timeout=60)
        self.assertIn(r.returncode, (0, 1), f"git grep failed: {r.stderr}")   # 1: no match
        if r.stdout:
            self.fail("these lines run (or name) an image tool that writes the System volume; a run's image patch "
                      f"has the Data volume only:\n{r.stdout}")


if __name__ == "__main__":
    unittest.main()
