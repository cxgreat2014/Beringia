#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Tests for tools/beringia/kcrc.py: the CRCs a kernel image exports, the versions a module asks for."""
import gzip
import pathlib
import struct
import sys
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "tools" / "beringia"))

import kcrc  # noqa: E402


def elf(sections):
    """A little-endian ELF64 with these sections: [(name, address, bytes)]."""
    names = bytes(1)
    offs = []
    for name, _, _ in sections:
        offs.append(len(names))
        names += name.encode() + bytes(1)
    shstr = len(names)
    names += b".shstrtab" + bytes(1)
    body = b""
    placed = []
    base = 64
    for (_, addr, data) in sections:
        placed.append((addr, base + len(body), len(data)))
        body += data
    str_off = base + len(body)
    body += names
    shoff = base + len(body)
    hdr = bytearray(64)
    hdr[:6] = bytes([0x7F]) + b"ELF" + bytes([2, 1])
    struct.pack_into("<Q", hdr, 0x28, shoff)
    struct.pack_into("<HHH", hdr, 0x3A, 64, len(sections) + 2, len(sections) + 1)
    sh = bytes(64)
    for n, (addr, off, size) in zip(offs, placed):
        sh += struct.pack("<IIQQQQIIQQ", n, 1, 0, addr, off, size, 0, 0, 1, 0)
    sh += struct.pack("<IIQQQQIIQQ", shstr, 3, 0, 0, str_off, len(names), 0, 0, 1, 0)
    return bytes(hdr) + body + sh


def kernel(exports, gpl, banner="Linux version 6.18.58.1-test (a@b) #1"):
    """A vmlinux-like ELF exporting {name: crc} (plain and GPL), the tables laid out as x86_64's are."""
    strings = b""
    where = {}
    for name in list(exports) + list(gpl):
        where[name] = len(strings)
        strings += name.encode() + bytes(1)
    str_addr = 0x9000
    secs = [(".rodata", 0x1000, banner.encode() + bytes([10, 0]))]
    addr = 0x2000
    for tab, ctab, syms in (("__ksymtab", "__kcrctab", exports), ("__ksymtab_gpl", "__kcrctab_gpl", gpl)):
        t = b""
        c = b""
        for i, (name, crc) in enumerate(syms.items()):
            field = addr + 12 * i + 4                        # the name reference is relative to its own place
            t += struct.pack("<iii", 0, str_addr + where[name] - field, 0)
            c += struct.pack("<I", crc)
        secs += [(tab, addr, t), (ctab, addr + 0x800, c)]
        addr += 0x1000
    secs.append(("__ksymtab_strings", str_addr, strings))
    return elf(secs)


def module(vermagic, versions):
    modinfo = b"license=GPL" + bytes(1) + b"vermagic=" + vermagic.encode() + bytes(1)
    recs = b"".join(struct.pack("<Q56s", crc, name.encode()) for name, crc in versions.items())
    return elf([(".modinfo", 0, modinfo), ("__versions", 0, recs)])


class TestKcrc(unittest.TestCase):
    def test_kernel_crcs_reads_both_export_tables(self):
        k = kernel({"printk": 0x11111111, "kfree": 0x22222222}, {"module_layout": 0xDEADBEEF})
        self.assertEqual(kcrc.kernel_crcs(k), {"printk": 0x11111111, "kfree": 0x22222222, "module_layout": 0xDEADBEEF})

    def test_kernel_without_modversions_is_an_error_not_an_empty_table(self):
        with self.assertRaises(ValueError):
            kcrc.kernel_crcs(elf([(".rodata", 0x1000, b"x")]))

    def test_module_info(self):
        m = module("6.18.58.1-test SMP preempt mod_unload modversions", {"printk": 0x11111111, "bh_alloc": 0x5})
        self.assertEqual(kcrc.module_info(m), ("6.18.58.1-test SMP preempt mod_unload modversions", {"printk": 0x11111111, "bh_alloc": 0x5}))
        self.assertEqual(kcrc.module_info(elf([(".text", 0, b"x")])), ("", {}))
        with self.assertRaises(ValueError):
            kcrc.module_info(b"KO")

    def test_extract_vmlinux_finds_the_gzip_stream_inside_an_image(self):
        k = kernel({"printk": 1}, {})
        junk = b"MZ" + bytes(range(256)) * 3 + bytes([0x1F, 0x8B, 0x08, 0xFF])     # a false gzip magic before the real one
        self.assertEqual(kcrc.extract_vmlinux(junk + gzip.compress(k) + b"trailer"), k)
        self.assertEqual(kcrc.extract_vmlinux(k), k)
        self.assertIsNone(kcrc.extract_vmlinux(junk))

    def test_drive_mounts_and_windows_paths(self):
        mounts = "none /usr/lib/wsl/lib overlay ro 0 0" + chr(10) + "C:" + chr(92) + "134 /mnt/c 9p rw 0 0" + chr(10) + "E:" + chr(92) + "134 /mnt/e 9p rw 0 0" + chr(10)
        drives = kcrc.drive_mounts(mounts)
        self.assertEqual(drives, {"c": "/mnt/c", "e": "/mnt/e"})
        bs = chr(92)
        self.assertEqual(kcrc.windows_path("C:" + bs + "Users" + bs + "me" + bs + "k" + bs + "bzImage", drives), "/mnt/c/Users/me/k/bzImage")
        self.assertIsNone(kcrc.windows_path("D:" + bs + "k", drives))
        self.assertIsNone(kcrc.windows_path("relative" + bs + "k", drives))

    def test_running_kernel_is_the_image_that_holds_proc_version(self):
        import tempfile
        with tempfile.TemporaryDirectory() as d:
            root = pathlib.Path(d)
            (root / "Users" / "me").mkdir(parents=True)
            (root / "Program Files" / "WSL" / "tools").mkdir(parents=True)
            other = kernel({"printk": 0xAAAA}, {}, banner="Linux version 6.18.58.1-test (x@custom) #2")
            stock = kernel({"printk": 0xBBBB}, {}, banner="Linux version 6.18.58.1-test (root@ms) #1")
            (root / "Users" / "me" / "bzImage").write_bytes(b"MZ" + gzip.compress(other))
            (root / "Program Files" / "WSL" / "tools" / "kernel").write_bytes(b"MZ" + gzip.compress(stock))
            bs = chr(92)
            (root / "Users" / "me" / ".wslconfig").write_text(
                "[wsl2]" + chr(10) + "kernel=C:" + bs * 2 + "Users" + bs * 2 + "me" + bs * 2 + "bzImage" + chr(10), encoding="utf-8")
            mounts = "C:" + bs + "134 " + str(root) + " 9p rw 0 0" + chr(10)
            crcs, where = kcrc.running_kernel_crcs("Linux version 6.18.58.1-test (root@ms) #1" + chr(10), mounts)
            self.assertEqual(crcs, {"printk": 0xBBBB})
            self.assertTrue(where.endswith("/Program Files/WSL/tools/kernel"))
            crcs, where = kcrc.running_kernel_crcs("Linux version 6.18.58.1-test (x@custom) #2" + chr(10), mounts)
            self.assertEqual(crcs, {"printk": 0xAAAA})
            crcs, where = kcrc.running_kernel_crcs("Linux version 6.99 (someone@else) #9" + chr(10), mounts)
            self.assertIsNone(crcs)
            self.assertIn("no image of the running kernel", where)


if __name__ == "__main__":
    unittest.main()
