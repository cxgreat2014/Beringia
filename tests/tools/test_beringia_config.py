#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/beringia/config.py, `beringia config` CLI, and scripts/lib/env.sh integration."""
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

import config as bconfig  # noqa: E402


class TestConfigModule(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.cfg_path = pathlib.Path(self.tmp.name) / "config.toml"

    def tearDown(self):
        self.tmp.cleanup()

    def test_missing_file_returns_defaults(self):
        cfg = bconfig.load_config(self.cfg_path)
        self.assertEqual(cfg["cpus"], bconfig.default_cpus())
        self.assertEqual(cfg["memory"]["low_gib"], 3)
        self.assertEqual(cfg["memory"]["high_gib"], 4)
        self.assertEqual(cfg["display"]["path"], "gpu")
        self.assertEqual(cfg["display"]["width"], 1280)
        self.assertEqual(cfg["display"]["height"], 800)
        self.assertIs(cfg["network"]["enabled"], True)
        self.assertEqual(cfg["share"]["windows_dir"], "")
        self.assertIs(cfg["boot"]["verbose"], False)
        self.assertEqual(cfg["instance"], 0)
        self.assertIn("assets", cfg["paths"])
        self.assertIn("kdk", cfg["paths"])
        self.assertIn("osk_file", cfg["paths"])

    def test_boundary_values_valid(self):
        for key, val in [
            ("cpus", 1),
            ("cpus", 64),
            ("memory.low_gib", 1),
            ("memory.low_gib", 3),
            ("memory.high_gib", 0),
            ("memory.high_gib", 64),
            ("display.path", "gpu"),
            ("display.path", "software"),
            ("display.width", 640),
            ("display.width", 4096),
            ("display.height", 480),
            ("display.height", 4096),
            ("network.enabled", True),
            ("network.enabled", False),
            ("share.windows_dir", "/mnt/c/Users/test/Desktop"),
            ("share.windows_dir", ""),
            ("boot.verbose", True),
            ("boot.verbose", False),
            ("instance", 0),
            ("instance", 1),
            ("paths.assets", "/home/solar/beringia-work/assets/25A353"),
            ("paths.kdk", "/home/solar/beringia-work/kdk/25A353"),
            ("paths.osk_file", "/tmp/my-osk.key"),
        ]:
            bconfig.set_value(key, val, self.cfg_path)
            self.assertEqual(bconfig.get_value(key, self.cfg_path), val)

    def test_invalid_values_rejected(self):
        cases = [
            ("cpus", 0),
            ("cpus", 65),
            ("cpus", "four"),
            ("cpus", True),
            ("memory.low_gib", 0),
            ("memory.low_gib", 4),
            ("memory.high_gib", -1),
            ("memory.high_gib", 129),
            ("display.path", "metal"),
            ("display.width", 632),
            ("display.width", 1281),
            ("display.width", 4104),
            ("display.height", 479),
            ("display.height", 4097),
            ("network.enabled", "maybe"),
            ("boot.verbose", "yesplease"),
            ("instance", -1),
            ("instance", 2),
            ("unknown.key", "x"),
            ("cpus.sub", 2),
        ]
        for key, val in cases:
            with self.assertRaises(bconfig.ConfigError, msg=f"{key}={val!r}"):
                bconfig.set_value(key, val, self.cfg_path)

    def test_string_parsing_for_cli(self):
        bconfig.set_value("cpus", "8", self.cfg_path, from_str=True)
        self.assertEqual(bconfig.get_value("cpus", self.cfg_path), 8)
        bconfig.set_value("network.enabled", "false", self.cfg_path, from_str=True)
        self.assertIs(bconfig.get_value("network.enabled", self.cfg_path), False)
        bconfig.set_value("boot.verbose", "true", self.cfg_path, from_str=True)
        self.assertIs(bconfig.get_value("boot.verbose", self.cfg_path), True)
        bconfig.set_value("instance", "1", self.cfg_path, from_str=True)
        self.assertEqual(bconfig.get_value("instance", self.cfg_path), 1)

    def test_panel_keys(self):
        """beringia.exe's configuration page: its keys, their defaults, a round trip, and what is refused."""
        cfg = bconfig.load_config(self.cfg_path)
        self.assertEqual(cfg["display"]["scale"], "default")
        self.assertEqual(cfg["display"]["refresh"], 60)
        self.assertIs(cfg["sound"]["mic_on_demand"], True)
        self.assertIs(cfg["input"]["win_as_cmd"], True)
        self.assertEqual(cfg["input"]["scroll_speed"], "medium")
        self.assertIs(cfg["startup"]["autostart"], False)
        self.assertEqual(cfg["startup"]["on_close"], "keep")
        for key, text, val in [
            ("display.scale", "larger", "larger"),
            ("display.refresh", "144", 144),
            ("sound.output", "扬声器 (Realtek)", "扬声器 (Realtek)"),
            ("input.natural_scroll", "false", False),
            ("input.scroll_speed", "fast", "fast"),
            ("startup.autostart", "true", True),
            ("startup.on_close", "sleep", "sleep"),
            ("disk.auto_snapshots", "false", False),
        ]:
            bconfig.set_value(key, text, self.cfg_path, from_str=True)
            self.assertEqual(bconfig.get_value(key, self.cfg_path), val)
        for key, text in [("display.refresh", "75"), ("display.scale", "huge"), ("startup.on_close", "quit")]:
            with self.assertRaises(bconfig.ConfigError, msg=f"{key}={text!r}"):
                bconfig.set_value(key, text, self.cfg_path, from_str=True)

    def test_limits(self):
        """The memory macOS can have now: BERINGIA_CARVE's ranges that the kernel's command line reserves."""
        cmdline = "console=hvc0 memmap=3G$0x20000000 memmap=5G$0x200000000 nopti"
        env = {"BERINGIA_CARVE": "0x20000000:0xc0000000,0x200000000:0x140000000"}
        self.assertEqual(bconfig.limits(env, cmdline)["carve_gib"], 8)
        # a range the kernel does not reserve is not macOS's
        env = {"BERINGIA_CARVE": "0x20000000:0xc0000000,0x400000000:0x140000000"}
        self.assertEqual(bconfig.limits(env, cmdline)["carve_gib"], 3)
        self.assertEqual(bconfig.limits({}, cmdline)["carve_gib"], 0)

    def test_osk_file_contents_never_in_output(self):
        secret = "SUPERSECRETOSKKEY_0123456789ABCDEF_0123456789ABCDEF_0123456789AB"
        osk_file = pathlib.Path(self.tmp.name) / "osk.txt"
        osk_file.write_text(secret + chr(10), encoding="utf-8")
        bconfig.set_value("paths.osk_file", str(osk_file), self.cfg_path)

        env = dict(os.environ, BERINGIA_CONFIG=str(self.cfg_path))
        for argv in [
            [sys.executable, str(BERINGIA_CLI), "config", "show", "--json"],
            [sys.executable, str(BERINGIA_CLI), "config", "show"],
            [sys.executable, str(BERINGIA_CLI), "config", "get", "paths.osk_file"],
            [sys.executable, str(BERINGIA_CLI), "config", "env"],
        ]:
            r = subprocess.run(argv, env=env, capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, f"argv={argv} stderr={r.stderr}")
            self.assertNotIn(secret, r.stdout)
            self.assertNotIn(secret, r.stderr)

    def test_cli_exit_code_2_on_invalid(self):
        env = dict(os.environ, BERINGIA_CONFIG=str(self.cfg_path))
        for argv in [
            [sys.executable, str(BERINGIA_CLI), "config", "set", "cpus", "99"],
            [sys.executable, str(BERINGIA_CLI), "config", "set", "no.such.key", "1"],
            [sys.executable, str(BERINGIA_CLI), "config", "get", "no.such.key"],
            [sys.executable, str(BERINGIA_CLI), "config", "set", "display.width", "1281"],
        ]:
            r = subprocess.run(argv, env=env, capture_output=True, text=True)
            self.assertEqual(r.returncode, 2, f"argv={argv} rc={r.returncode} out={r.stdout} err={r.stderr}")
            self.assertTrue(r.stderr.strip(), f"expected stderr message for {argv}")

    def test_cli_show_json_and_set_get_roundtrip(self):
        env = dict(os.environ, BERINGIA_CONFIG=str(self.cfg_path))
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "config", "set", "cpus", "6"],
            env=env, capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "config", "get", "cpus"],
            env=env, capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.strip(), "6")

        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "config", "show", "--json"],
            env=env, capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertEqual(data["cpus"], 6)
        self.assertEqual(data["display"]["width"], 1280)

    def test_env_sh_reads_config_toml_without_overriding_explicit_env(self):
        bconfig.set_value("cpus", 6, self.cfg_path)
        bconfig.set_value("display.width", 1920, self.cfg_path)
        bconfig.set_value("display.height", 1080, self.cfg_path)
        bconfig.set_value("display.path", "software", self.cfg_path)
        bconfig.set_value("network.enabled", False, self.cfg_path)
        bconfig.set_value("boot.verbose", True, self.cfg_path)
        bconfig.set_value("paths.assets", "/tmp/custom-assets", self.cfg_path)
        bconfig.set_value("paths.kdk", "/tmp/custom-kdk", self.cfg_path)
        bconfig.set_value("paths.osk_file", "/tmp/custom-osk", self.cfg_path)

        script = (
            f"BERINGIA_LOCAL_ENV= BERINGIA_CONFIG={self.cfg_path!s} . {REPO}/scripts/lib/env.sh; "
            'echo "$BERINGIA_NCPUS|$BERINGIA_FB|$BERINGIA_DISPLAY_PATH|'
            '$BERINGIA_NETWORK_ENABLED|$BERINGIA_BOOT_VERBOSE|'
            '$BERINGIA_ASSETS|$BERINGIA_KDK|$BERINGIA_OSK_FILE"'
        )
        clean = {"PATH": os.environ["PATH"], "HOME": os.environ.get("HOME", "/")}
        r = subprocess.run(["bash", "-c", script], capture_output=True, text=True, env=clean)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(
            r.stdout.strip(),
            "6|1920x1080|software|0|1|/tmp/custom-assets|/tmp/custom-kdk|/tmp/custom-osk",
        )

        # Caller-set env var takes precedence over config.toml
        script2 = (
            f"BERINGIA_NCPUS=2; BERINGIA_LOCAL_ENV=; BERINGIA_CONFIG={self.cfg_path!s}; . {REPO}/scripts/lib/env.sh; "
            'echo "$BERINGIA_NCPUS"'
        )
        r2 = subprocess.run(["bash", "-c", script2], capture_output=True, text=True, env=clean)
        self.assertEqual(r2.returncode, 0, r2.stderr)
        self.assertEqual(r2.stdout.strip(), "2")



class TestSystemDisk(unittest.TestCase):
    def test_system_disk_keys(self):
        import config as bconfig
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / "c.toml"
            bconfig.set_value("disk.ptuuid", "6F1C2A7E-0000-4B1D-9C1E-2A3B4C5D6E7F", p, from_str=True)
            bconfig.set_value("disk.vhdx", "D:\\Beringia\\macOS.vhdx", p, from_str=True)
            cfg = bconfig.load_config(p)
            self.assertEqual(cfg["disk"]["ptuuid"], "6f1c2a7e-0000-4b1d-9c1e-2a3b4c5d6e7f")
            self.assertIn("BERINGIA_SYSTEM_PTUUID=6f1c2a7e-0000-4b1d-9c1e-2a3b4c5d6e7f", bconfig.format_env_exports(cfg))
            with self.assertRaises(bconfig.ConfigError):
                bconfig.set_value("disk.ptuuid", "nope", p, from_str=True)
        self.assertNotIn("BERINGIA_SYSTEM_PTUUID", bconfig.format_env_exports(bconfig.default_config()))

if __name__ == "__main__":
    unittest.main()
