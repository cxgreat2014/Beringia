#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/beringia/doctor.py and `beringia doctor --json`."""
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

import doctor as bdoctor  # noqa: E402


EXPECTED_IDS = [
    "wsl2",
    "kernel_modules",
    "memory_reservation",
    "gpu_dxg",
    "wslg",
    "disk_space",
    "macos_assets",
    "kdk",
    "osk_key",
    "golden_image",
]


def make_healthy_env(root: pathlib.Path):
    """Build a fake filesystem & probe dict where every single doctor check is ok."""
    assets = root / "assets"
    assets.mkdir(parents=True, exist_ok=True)
    (assets / "ota" / "AssetData" / "payloadv2").mkdir(parents=True)
    golden = assets / "system.warm.img"
    golden.write_bytes(b"IMG")
    (assets / "system.warm.img.provenance").write_text("warm_check=PASS" + chr(10), encoding="utf-8")

    kdk = root / "kdk"
    ext = kdk / "System" / "Library" / "Extensions"
    ext.mkdir(parents=True)
    (kdk / "Info.plist").write_text(f"<plist><dict><key>CFBundleVersion</key><string>{bdoctor.REQUIRED_MACOS_BUILD}</string></dict></plist>", encoding="utf-8")

    osk = root / "osk.key"
    secret = "A" * 64
    osk.write_text(secret + chr(10), encoding="utf-8")

    dxg = root / "dev_dxg"
    dxg.write_bytes(b"")

    wayland = root / "wayland-0"
    wayland.write_bytes(b"")

    host_ko = root / "beringia_host.ko"
    host_ko.write_bytes(b"KO")

    cfg = {
        "cpus": 4,
        "instance": 0,
        "memory": {"low_gib": 3, "high_gib": 4},
        "display": {"path": "gpu", "width": 1280, "height": 800},
        "network": {"enabled": True},
        "share": {"windows_dir": ""},
        "boot": {"verbose": False},
        "paths": {
            "assets": str(assets),
            "kdk": str(kdk),
            "osk_file": str(osk),
        },
    }
    probes = bdoctor.DoctorProbes(
        proc_version="Linux version 6.18.58.1-microsoft-standard-WSL2 (gcc 13.2.0)",
        uname_release="6.18.58.1-microsoft-standard-WSL2",
        proc_cmdline="initrd=/initrd.img memmap=3G$0x20000000 memmap=4G$0x400000000 ibt=off",
        proc_iomem="20000000-dfffffff : Reserved" + chr(10) + "400000000-4ffffffff : Reserved" + chr(10),
        module_path=str(host_ko),
        module_vermagic="6.18.58.1-microsoft-standard-WSL2 SMP preempt mod_unload modversions",
        module_versions={"module_layout": 0x1111, "printk": 0x2222, "bh_from_another_module": 0x3333},
        kernel_crcs_fn=lambda: ({"module_layout": 0x1111, "printk": 0x2222, "kfree": 0x4444}, "probe"),
        env={
            "BERINGIA_WORK": str(root),
            "BERINGIA_ASSETS": str(assets),
            "BERINGIA_KDK": str(kdk),
            "BERINGIA_KDK_EXTENSIONS": str(ext),
            "BERINGIA_OSK_FILE": str(osk),
            "BERINGIA_GOLDEN": str(golden),
            "BERINGIA_APFS_KO": "",
            "LINUX_KDIR": "",
            "BERINGIA_CARVE": "0x20000000:0xc0000000,0x400000000:0x100000000",
        },
        dxg_path=str(dxg),
        wayland_socket=str(wayland),
        free_bytes=120 * (1024 ** 3),
        warm_check_fn=lambda img: (True, "warm image verified"),
    )
    return cfg, probes, secret


class TestMemoryReservation(unittest.TestCase):
    """memory_reservation judges what a run reads: every BERINGIA_CARVE range inside a memmap=SIZE$BASE range of the
    kernel's command line (not the configuration's memory.low_gib/high_gib, which no run reads)."""

    def check(self, carve, cmdline):
        probes = bdoctor.DoctorProbes(proc_cmdline=cmdline, proc_iomem="")
        return bdoctor._check_memory_reservation({"BERINGIA_CARVE": carve}, probes)

    def test_this_machines_two_ranges(self):
        r = self.check("0x20000000:0xc0000000,0x200000000:0x140000000",
                       "initrd=/initrd.img memmap=3G$0x20000000 memmap=5G$0x200000000 ibt=off")
        self.assertEqual(r["state"], "ok", r)
        self.assertIn("8 GiB", r["detail"])

    def test_sizes_in_hex_and_lists(self):
        r = self.check("0x20000000:0xc0000000,0x200000000:0x140000000",
                       "memmap=0xc0000000$0x20000000,5G$0x200000000")
        self.assertEqual(r["state"], "ok", r)

    def test_a_range_not_reserved(self):
        r = self.check("0x20000000:0xc0000000,0x200000000:0x140000000", "memmap=3G$0x20000000")
        self.assertEqual(r["state"], "fail")
        self.assertIn("0x200000000", r["detail"])
        self.assertTrue(r["fix"])

    def test_a_range_reserved_in_part(self):
        r = self.check("0x20000000:0xc0000000", "memmap=2G$0x20000000")
        self.assertEqual(r["state"], "fail")

    def test_other_memmap_kinds_do_not_reserve(self):
        r = self.check("0x20000000:0xc0000000", "memmap=3G!0x20000000")
        self.assertEqual(r["state"], "fail")

    def test_no_carve(self):
        r = self.check("", "memmap=3G$0x20000000")
        self.assertEqual(r["state"], "fail")
        self.assertIn("BERINGIA_CARVE", r["detail"])


class TestDoctorChecks(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_all_ok(self):
        cfg, probes, secret = make_healthy_env(self.root)
        items = bdoctor.run_doctor(cfg, probes)
        self.assertEqual([i["id"] for i in items], EXPECTED_IDS)
        for item in items:
            self.assertEqual(item["state"], "ok", f"expected ok for {item}")
            self.assertIn("detail", item)
            self.assertIn("fix", item)
        text = json.dumps(items)
        self.assertNotIn(secret, text)

    def test_each_check_can_fail_independently(self):
        # 1. wsl2 fail
        cfg, probes, _ = make_healthy_env(self.root / "c1")
        probes.proc_version = "Linux version 6.8.0-generic (ubuntu)"
        res = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}
        self.assertEqual(res["wsl2"]["state"], "fail")
        self.assertTrue(res["wsl2"]["fix"])

        # 2. kernel_modules mismatch fail
        cfg, probes, _ = make_healthy_env(self.root / "c2")
        probes.module_vermagic = "6.15.0.1-microsoft-standard-WSL2 SMP"
        res = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}
        self.assertEqual(res["kernel_modules"]["state"], "fail")
        self.assertTrue(res["kernel_modules"]["fix"])

        # 3. memory_reservation missing fail
        cfg, probes, _ = make_healthy_env(self.root / "c3")
        probes.proc_cmdline = "initrd=/initrd.img"
        probes.proc_iomem = "00100000-1fffffff : System RAM" + chr(10)
        res = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}
        self.assertEqual(res["memory_reservation"]["state"], "fail")
        self.assertTrue(res["memory_reservation"]["fix"])

        # 4. gpu_dxg missing fail (when display.path=gpu)
        cfg, probes, _ = make_healthy_env(self.root / "c4")
        probes.dxg_path = str(self.root / "missing-dxg")
        res = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}
        self.assertEqual(res["gpu_dxg"]["state"], "fail")
        self.assertTrue(res["gpu_dxg"]["fix"])

        # 5. wslg missing fail
        cfg, probes, _ = make_healthy_env(self.root / "c5")
        probes.wayland_socket = str(self.root / "missing-wayland")
        res = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}
        self.assertEqual(res["wslg"]["state"], "fail")
        self.assertTrue(res["wslg"]["fix"])

        # 6. disk_space low fail
        cfg, probes, _ = make_healthy_env(self.root / "c6")
        probes.free_bytes = 5 * (1024 ** 3)
        res = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}
        self.assertEqual(res["disk_space"]["state"], "fail")
        self.assertTrue(res["disk_space"]["fix"])

        # 7. macos_assets missing fail
        cfg, probes, _ = make_healthy_env(self.root / "c7")
        probes.env["BERINGIA_ASSETS"] = str(self.root / "no-assets")
        res = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}
        self.assertEqual(res["macos_assets"]["state"], "fail")
        self.assertTrue(res["macos_assets"]["fix"])

        # 8. kdk wrong build fail
        cfg, probes, _ = make_healthy_env(self.root / "c8")
        (pathlib.Path(cfg["paths"]["kdk"]) / "Info.plist").write_text(
            "<plist><dict><key>CFBundleVersion</key><string>24A999</string></dict></plist>", encoding="utf-8"
        )
        res = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}
        self.assertEqual(res["kdk"]["state"], "fail")
        self.assertTrue(res["kdk"]["fix"])

        # 9. osk_key bad length fail (and never leaks content)
        cfg, probes, _ = make_healthy_env(self.root / "c9")
        bad_secret = "TOO_SHORT_SECRET_12345"
        pathlib.Path(cfg["paths"]["osk_file"]).write_text(bad_secret + chr(10), encoding="utf-8")
        res = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}
        self.assertEqual(res["osk_key"]["state"], "fail")
        self.assertNotIn(bad_secret, json.dumps(res["osk_key"]))
        self.assertTrue(res["osk_key"]["fix"])

        # 10. golden_image fails warm-check
        cfg, probes, _ = make_healthy_env(self.root / "c10")
        probes.warm_check_fn = lambda img: (False, "missing login keychain")
        res = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}
        self.assertEqual(res["golden_image"]["state"], "fail")
        self.assertTrue(res["golden_image"]["fix"])

    def test_kernel_modules_compares_symbol_versions_not_only_the_release(self):
        # the same release, another configuration: one imported symbol has another CRC in the running kernel
        cfg, probes, _ = make_healthy_env(self.root / "k1")
        probes.kernel_crcs_fn = lambda: ({"module_layout": 0x9999, "printk": 0x2222}, "probe")
        item = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}["kernel_modules"]
        self.assertEqual(item["state"], "fail")
        self.assertIn("1 of the 2", item["detail"])
        self.assertIn("module_layout", item["detail"])
        self.assertEqual(item["fix"], "runtime.update_modules")

        # the running kernel's image cannot be found: not a pass, not a failure, and it says what was not compared
        cfg, probes, _ = make_healthy_env(self.root / "k2")
        probes.kernel_crcs_fn = lambda: (None, "no image of the running kernel among /nowhere")
        item = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}["kernel_modules"]
        self.assertEqual(item["state"], "warn")
        self.assertIn("not compared", item["detail"])

        # a symbol the kernel does not export comes from another module: it is no mismatch
        cfg, probes, _ = make_healthy_env(self.root / "k3")
        item = {i["id"]: i for i in bdoctor.run_doctor(cfg, probes)}["kernel_modules"]
        self.assertEqual(item["state"], "ok")
        self.assertIn("all 2 imported", item["detail"])

    def test_paths_come_from_env_sh_and_local_env_wins_over_the_configuration_file(self):
        local = self.root / "local.env"
        local.write_text("BERINGIA_KDK=/from/local/kdk" + chr(10) + "BERINGIA_KDK_EXTENSIONS=/from/local/kexts" + chr(10), encoding="utf-8")
        cfg_path = self.root / "cfg.toml"
        cfg_path.write_text("[paths]" + chr(10) + 'kdk = "/from/config/kdk"' + chr(10) + 'assets = "/from/config/assets"' + chr(10), encoding="utf-8")
        saved = dict(os.environ)
        try:
            for k in list(os.environ):
                if k.startswith("BERINGIA_") or k == "LINUX_KDIR":
                    del os.environ[k]
            os.environ["BERINGIA_LOCAL_ENV"] = str(local)
            env = bdoctor.effective_env(cfg_path)
        finally:
            os.environ.clear()
            os.environ.update(saved)
        self.assertIsNotNone(env)
        self.assertEqual(env["BERINGIA_KDK"], "/from/local/kdk")
        self.assertEqual(env["BERINGIA_KDK_EXTENSIONS"], "/from/local/kexts")
        self.assertEqual(env["BERINGIA_ASSETS"], "/from/config/assets")
        self.assertEqual(env["BERINGIA_GOLDEN"], "/from/config/assets/system.warm.img")

    def test_cli_json_returns_array_and_exit_code_1_on_fail(self):
        cfg_path = self.root / "cfg.toml"
        cfg_path.write_text('cpus = 4' + chr(10) + '[paths]' + chr(10) + 'assets = "/nonexistent/assets"' + chr(10) + 'kdk = "/nonexistent/kdk"' + chr(10) + 'osk_file = "/nonexistent/osk"' + chr(10), encoding="utf-8")
        env = dict(os.environ, BERINGIA_CONFIG=str(cfg_path), BERINGIA_LOCAL_ENV="")
        r = subprocess.run(
            [sys.executable, str(BERINGIA_CLI), "doctor", "--json"],
            env=env, capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 1, f"expected exit 1 on fail, got {r.returncode}: {r.stderr}")
        arr = json.loads(r.stdout)
        self.assertIsInstance(arr, list)
        self.assertEqual([i["id"] for i in arr], EXPECTED_IDS)
        for item in arr:
            self.assertIn(item["state"], ("ok", "warn", "fail"))
            self.assertIn("detail", item)
            self.assertIn("fix", item)


if __name__ == "__main__":
    unittest.main()
