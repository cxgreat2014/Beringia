#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for `beringia start [--json]`, `beringia stop`, and `beringia status --json`."""
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
BERINGIA_CLI = REPO / "tools" / "beringia" / "beringia"
sys.path.insert(0, str(REPO / "tools" / "beringia"))

import runner as brunner  # noqa: E402


class TestBeringiaRun(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.state_dir = self.root / "state"
        self.state_dir.mkdir()
        self.fake_desktop = self.root / "fake-desktop.sh"

    def tearDown(self):
        self.tmp.cleanup()

    def _write_fake_desktop(self, body: str):
        self.fake_desktop.write_text("#!/usr/bin/env bash" + chr(10) + body + chr(10), encoding="utf-8")
        self.fake_desktop.chmod(0o755)

    def _env(self):
        return dict(
            os.environ,
            BERINGIA_STATE_DIR=str(self.state_dir),
            BERINGIA_DESKTOP_SCRIPT=str(self.fake_desktop),
            BERINGIA_PROC_MODULES=str(self.root / "proc_modules"),
        )

    def test_status_stopped_when_idle(self):
        (self.root / "proc_modules").write_text("ext4 1000 0 - Live 0x0" + chr(10), encoding="utf-8")
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "status", "--json"],
            env=self._env(), capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertEqual(data["state"], "stopped")
        self.assertEqual(data["run_id"], "")

    def test_stop_succeeds_when_already_stopped(self):
        (self.root / "proc_modules").write_text("", encoding="utf-8")
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "stop", "--json"],
            env=self._env(), capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertEqual(data["state"], "stopped")

    def test_start_emits_ordered_phase_events_and_records_status(self):
        (self.root / "proc_modules").write_text("", encoding="utf-8")
        self._write_fake_desktop("""
set -e
if [ "${1:-}" = "--stop" ]; then
  rm -f "$BERINGIA_STATE_DIR/desktop.pid"
  exit 0
fi
echo "BERINGIA_PHASE modules done 31.0"
echo "BERINGIA_RUN 20261211-120000"
echo "BERINGIA_PHASE kernel done 36.2"
echo "BERINGIA_PHASE windowserver done 38.9"
echo "BERINGIA_PHASE login done 47.5"
echo "BERINGIA_PHASE desktop done 49.1"
echo "==> macOS is up (run 20261211-120000). Close the viewer"
""")
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "start", "--json"],
            env=self._env(), capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, f"stderr={r.stderr} stdout={r.stdout}")
        events = [json.loads(line) for line in r.stdout.strip().splitlines() if line.strip()]
        phases = [e["phase"] for e in events]
        self.assertEqual(phases, ["modules", "kernel", "windowserver", "login", "desktop"])
        for e in events:
            self.assertEqual(e["state"], "done")
            self.assertIsInstance(e["t"], (int, float))
            self.assertGreaterEqual(e["t"], 0.0)
        self.assertEqual(events[-1]["state"], "done")
        self.assertEqual(events[-1].get("run_id"), "20261211-120000")

    def test_duplicate_start_rejected_when_already_running(self):
        (self.root / "proc_modules").write_text("beringia_host 1000 0 - Live 0x0" + chr(10), encoding="utf-8")
        (self.state_dir / "desktop.pid").write_text(str(os.getpid()) + chr(10), encoding="utf-8")
        (self.state_dir / "status.json").write_text(json.dumps({"state": "running", "run_id": "20261211-111111"}), encoding="utf-8")

        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "start", "--json"],
            env=self._env(), capture_output=True, text=True,
        )
        self.assertNotEqual(r.returncode, 0)
        events = [json.loads(line) for line in r.stdout.strip().splitlines() if line.strip()]
        self.assertTrue(events, "expected JSON error event")
        last = events[-1]
        self.assertEqual(last["state"], "failed")
        self.assertIn("error", last)
        self.assertIn("docs/debugging.md#", last["help"])

    def test_start_failure_emits_error_and_help_link(self):
        (self.root / "proc_modules").write_text("", encoding="utf-8")
        self._write_fake_desktop("""
echo "error: the GPU artifacts are stale" >&2
exit 1
""")
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "start", "--json"],
            env=self._env(), capture_output=True, text=True,
        )
        self.assertNotEqual(r.returncode, 0)
        events = [json.loads(line) for line in r.stdout.strip().splitlines() if line.strip()]
        self.assertTrue(events)
        last = events[-1]
        self.assertEqual(last["state"], "failed")
        self.assertIn("stale", last["error"])
        self.assertIn("docs/debugging.md#", last["help"])

    def test_a_phase_the_entry_did_not_report_is_not_reported(self):
        (self.root / "proc_modules").write_text("", encoding="utf-8")
        self._write_fake_desktop("""
echo "BERINGIA_PHASE modules done 30.0"
echo "BERINGIA_PHASE kernel done 35.0"
echo "==> the viewer's window was closed"
""")
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "start", "--json"],
            env=self._env(), capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, f"stderr={r.stderr} stdout={r.stdout}")
        events = [json.loads(line) for line in r.stdout.strip().splitlines() if line.strip()]
        self.assertEqual([(e["phase"], e["state"]) for e in events], [("modules", "done"), ("kernel", "done")])

    def test_a_boot_that_stops_names_the_phase_it_did_not_reach(self):
        (self.root / "proc_modules").write_text("", encoding="utf-8")
        self._write_fake_desktop("""
echo "BERINGIA_PHASE modules done 30.0"
echo "BERINGIA_PHASE kernel done 35.0"
echo "BERINGIA_PHASE windowserver done 37.0"
echo "BERINGIA_PHASE login failed 600.0 not reached within 600 s"
echo "error: macOS did not reach the desktop" >&2
exit 1
""")
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "start", "--json"],
            env=self._env(), capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 1)
        events = [json.loads(line) for line in r.stdout.strip().splitlines() if line.strip()]
        self.assertEqual([(e["phase"], e["state"]) for e in events],
                         [("modules", "done"), ("kernel", "done"), ("windowserver", "done"), ("login", "failed")])
        self.assertEqual(events[-1]["error"], "not reached within 600 s")
        self.assertIn("docs/debugging.md#", events[-1]["help"])

    def test_a_failure_before_any_phase_is_the_modules_phase(self):
        (self.root / "proc_modules").write_text("", encoding="utf-8")
        self._write_fake_desktop("""
echo "error: the GPU artifacts are stale" >&2
exit 1
""")
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "start", "--json"],
            env=self._env(), capture_output=True, text=True,
        )
        events = [json.loads(line) for line in r.stdout.strip().splitlines() if line.strip()]
        self.assertEqual([(e["phase"], e["state"]) for e in events], [("modules", "failed")])

    def test_a_run_ended_on_request_is_not_a_failure(self):
        (self.root / "proc_modules").write_text("", encoding="utf-8")
        self._write_fake_desktop("""
echo "BERINGIA_PHASE modules done 30.0"
echo "==> ending the desktop run"
exit 130
""")
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "start", "--json"],
            env=self._env(), capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, r.stdout)
        events = [json.loads(line) for line in r.stdout.strip().splitlines() if line.strip()]
        self.assertEqual([(e["phase"], e["state"]) for e in events], [("modules", "done")])

    def _start_records_instance(self, extra_env, argv=()):
        (self.root / "proc_modules").write_text("", encoding="utf-8")
        seen = self.root / "instance"
        self._write_fake_desktop(f"""
[ "${{1:-}}" = "--stop" ] && exit 0
echo "${{BERINGIA_INSTANCE-unset}}" > {seen}
echo "BERINGIA_PHASE modules done 1.0"
echo "BERINGIA_RUN 20261214-000000"
echo "BERINGIA_PHASE desktop done 2.0"
""")
        env = {k: v for k, v in self._env().items() if k != "BERINGIA_INSTANCE"}
        env.update(extra_env)
        r = subprocess.run([sys.executable, str(BERINGIA_CLI), *argv, "start", "--json"],
                           env=env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        return seen.read_text(encoding="utf-8").strip()

    def test_a_start_of_the_one_machine_leaves_the_instance_unset(self):
        # scripts/lib/env.sh: BERINGIA_INSTANCE unset is one run with all of the machine; 0 or 1 is one of two that
        # share it, half the CPUs and half the reservation each. The panel's start (no instance asked for) got the
        # half: 4 CPUs and 4 GiB of 8 (run 20261214-145947, meta.txt "instance=0 (of 2)", ncpus=4).
        self.assertEqual(self._start_records_instance({}), "unset")

    def test_an_instance_asked_for_is_passed_on(self):
        self.assertEqual(self._start_records_instance({"BERINGIA_INSTANCE": "1"}), "1")
        self.assertEqual(self._start_records_instance({"BERINGIA_INSTANCE": "0"}), "0")

    def test_status_reports_running_with_run_id(self):
        (self.root / "proc_modules").write_text("beringia_host 1000 0 - Live 0x0" + chr(10), encoding="utf-8")
        (self.state_dir / "desktop.pid").write_text(str(os.getpid()) + chr(10), encoding="utf-8")
        (self.state_dir / "status.json").write_text(json.dumps({"state": "running", "run_id": "20261211-123456"}), encoding="utf-8")

        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "status", "--json"],
            env=self._env(), capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertEqual(data["state"], "running")
        self.assertEqual(data["run_id"], "20261211-123456")



class TestAsRoot(unittest.TestCase):
    """start and stop run macOS's entry, which only root may (scripts/run/desktop.sh): the control panel calls them as
    the distribution's user, so they go through sudo, keeping the user's configuration."""
    CLI = ["/opt/beringia/tools/beringia/beringia", "start", "--json"]

    def test_a_user_goes_through_sudo_with_the_settings_kept(self):
        argv = brunner.root_argv(self.CLI, 1000, {})
        self.assertEqual(argv[:2], ["sudo", "-n"])
        self.assertIn("--preserve-env=BERINGIA_CONFIG,BERINGIA_INSTANCE,BERINGIA_EMIT_PHASES", argv)
        self.assertEqual(argv[-3:], self.CLI)

    def test_root_and_a_test_entry_run_as_they_are(self):
        self.assertIsNone(brunner.root_argv(self.CLI, 0, {}))
        self.assertIsNone(brunner.root_argv(self.CLI, 1000, {"BERINGIA_DESKTOP_SCRIPT": "/tmp/fake"}))


if __name__ == "__main__":
    unittest.main()
