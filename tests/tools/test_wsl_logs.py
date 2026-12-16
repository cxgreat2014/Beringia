#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for scripts/host/wsl-logs.sh on a temporary root (--root): the files it writes, --check, and a second run."""
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "host" / "wsl-logs.sh"

# Ubuntu 24.04's /etc/logrotate.d/rsyslog (rsyslog 8.2312.0-3ubuntu9)
UBUNTU_LOGROTATE = """/var/log/syslog
/var/log/mail.log
/var/log/kern.log
/var/log/auth.log
/var/log/user.log
/var/log/cron.log
{
\trotate 4
\tweekly
\tmissingok
\tnotifempty
\tcompress
\tdelaycompress
\tsharedscripts
\tpostrotate
\t\t/usr/lib/rsyslog/rsyslog-rotate
\tendscript
}
"""
MAXSIZE = "\tmaxsize 50M\n"

JOURNALD = "etc/systemd/journald.conf.d/beringia.conf"
RSYSLOG = "etc/rsyslog.d/10-beringia-kmsg.conf"
LOGROTATE = "etc/logrotate.d/rsyslog"
TIMER = "etc/systemd/system/logrotate.timer.d/beringia.conf"
BACKUP = "var/backups/beringia-wsl-logs/logrotate.d-rsyslog"


def snapshot(root):
    """{relative path: (bytes, mtime_ns)} of every file under root"""
    out = {}
    for dirpath, _, files in os.walk(root):
        for f in files:
            p = Path(dirpath) / f
            out[str(p.relative_to(root))] = (p.read_bytes(), p.stat().st_mtime_ns)
    return out


class WslLogsTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = Path(self._tmp.name) / "root"
        (self.root / "etc/logrotate.d").mkdir(parents=True)
        (self.root / LOGROTATE).write_text(UBUNTU_LOGROTATE)
        # services must not be touched with --root: a systemctl (and friends) that leave a trace
        self.bin = Path(self._tmp.name) / "bin"
        self.bin.mkdir()
        self.trace = Path(self._tmp.name) / "trace"
        for tool in ("systemctl", "rsyslogd", "logrotate", "journalctl"):
            t = self.bin / tool
            t.write_text(f'#!/bin/sh\necho "{tool} $*" >> "{self.trace}"\n')
            t.chmod(0o755)

    def run_script(self, *args):
        env = dict(os.environ, PATH=f"{self.bin}:{os.environ['PATH']}")
        return subprocess.run(["bash", str(SCRIPT), "--root", str(self.root), *args], env=env,
                              capture_output=True, text=True)

    def read(self, rel):
        return (self.root / rel).read_text()

    def test_check_reports_and_changes_nothing(self):
        before = snapshot(self.root)
        r = self.run_script("--check")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        for rel in (JOURNALD, RSYSLOG, LOGROTATE, TIMER):
            self.assertIn(f"differs  /{rel}", r.stdout)
        self.assertIn("+\tmaxsize 50M", r.stdout)  # the diff for the existing file
        self.assertEqual(snapshot(self.root), before)
        self.assertFalse(self.trace.exists())

    def test_install_writes_the_files(self):
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        journald = self.read(JOURNALD)
        self.assertIn("[Journal]\n", journald)
        for line in ("SystemMaxUse=6G", "SystemMaxFileSize=128M", "SystemMaxFiles=500", "RuntimeMaxUse=64M"):
            self.assertIn(f"\n{line}\n", journald)
        self.assertTrue(self.read(RSYSLOG).endswith('\nif $inputname == "imklog" then stop\n'))
        timer = self.read(TIMER)
        self.assertIn("[Timer]\nOnCalendar=\nOnCalendar=hourly\n", timer)
        # the package's file: one line added after "weekly", the rest as it was
        self.assertEqual(self.read(LOGROTATE), UBUNTU_LOGROTATE.replace("\tweekly\n", "\tweekly\n" + MAXSIZE))
        self.assertEqual(self.read(BACKUP), UBUNTU_LOGROTATE)
        for rel in (JOURNALD, RSYSLOG, LOGROTATE, TIMER):
            self.assertEqual((self.root / rel).stat().st_mode & 0o777, 0o644, rel)
        self.assertEqual(sorted(p.name for p in (self.root / "etc").iterdir()),
                         ["logrotate.d", "rsyslog.d", "systemd"])  # no temporary file left
        self.assertFalse(self.trace.exists(), "a service was touched under --root")

    def test_second_run_changes_nothing(self):
        self.assertEqual(self.run_script().returncode, 0)
        after_first = snapshot(self.root)
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertNotIn("wrote", r.stdout)
        self.assertEqual(snapshot(self.root), after_first)  # same bytes, not even rewritten
        r = self.run_script("--check")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(r.stdout.count("ok       /"), 4)

    def test_existing_maxsize_is_replaced_once_and_backup_kept(self):
        older = UBUNTU_LOGROTATE.replace("\tweekly\n", "\tweekly\n\tmaxsize 1G\n\tmaxsize 2G\n")
        (self.root / LOGROTATE).write_text(older)
        self.assertEqual(self.run_script().returncode, 0)
        self.assertEqual(self.read(LOGROTATE), UBUNTU_LOGROTATE.replace("\tweekly\n", "\tweekly\n" + MAXSIZE))
        self.assertEqual(self.read(BACKUP), older)
        # a later change does not overwrite the first saved original
        (self.root / LOGROTATE).write_text(older.replace("1G", "3G"))
        self.assertEqual(self.run_script().returncode, 0)
        self.assertEqual(self.read(BACKUP), older)

    def test_stanza_without_period_gets_maxsize_after_brace(self):
        (self.root / LOGROTATE).write_text("/var/log/syslog\n{\n\trotate 4\n}\n")
        self.assertEqual(self.run_script().returncode, 0)
        self.assertEqual(self.read(LOGROTATE), "/var/log/syslog\n{\n" + MAXSIZE + "\trotate 4\n}\n")

    def test_without_rsyslog_logrotate_file(self):
        (self.root / LOGROTATE).unlink()
        r = self.run_script()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("missing  /etc/logrotate.d/rsyslog", r.stdout)
        self.assertFalse((self.root / LOGROTATE).exists())
        self.assertTrue((self.root / JOURNALD).exists())

    @unittest.skipUnless(shutil.which("logrotate"), "no logrotate")
    def test_logrotate_accepts_the_file(self):
        self.assertEqual(self.run_script().returncode, 0)
        state = Path(self._tmp.name) / "logrotate.state"
        r = subprocess.run(["logrotate", "-d", "-s", str(state), str(self.root / LOGROTATE)],
                           capture_output=True, text=True)
        self.assertNotIn("unknown option", r.stderr)
        self.assertNotIn("error: " + str(self.root / LOGROTATE), r.stderr)
        self.assertIn("log files >= 52428800 are rotated earlier", r.stderr)  # 50M, as logrotate read it

    def test_unknown_argument(self):
        r = self.run_script("--bogus")
        self.assertEqual(r.returncode, 1)
        self.assertIn("unknown argument", r.stderr)


if __name__ == "__main__":
    unittest.main()
