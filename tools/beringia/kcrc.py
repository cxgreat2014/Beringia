#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The symbol versions (CONFIG_MODVERSIONS) a Linux kernel image exports, and the ones a module asks for.

A module loads only when every kernel symbol it imports has, in the running kernel, the CRC the module was built
with. vermagic's release string does not show that: two configurations of one release share it and differ in thousands
of CRCs (docs/research/2026-12-09-launcher-phase0.md, I1). The running kernel does not hand its CRCs to an unprivileged
reader; its image on the Windows side does, and the image that is the running kernel is the one that holds
/proc/version's text.
"""
import bz2
import glob
import lzma
import pathlib
import re
import struct
import subprocess
import zlib


def sections(elf: bytes) -> dict:
    """name -> (address, file offset, size) of a little-endian ELF64's sections."""
    if elf[:6] != b"\x7fELF\x02\x01":
        raise ValueError("not a little-endian ELF64")
    shoff, = struct.unpack_from("<Q", elf, 0x28)
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", elf, 0x3A)

    def header(i):
        name, _, _, addr, off, size = struct.unpack_from("<IIQQQQ", elf, shoff + i * shentsize)
        return name, addr, off, size

    if not shnum or shstrndx >= shnum:
        raise ValueError("no section headers")
    stroff = header(shstrndx)[2]
    out = {}
    for i in range(shnum):
        name, addr, off, size = header(i)
        end = elf.index(b"\0", stroff + name)
        out[elf[stroff + name:end].decode("ascii", "replace")] = (addr, off, size)
    return out


def extract_vmlinux(image: bytes):
    """The ELF inside a bzImage (as the kernel's scripts/extract-vmlinux finds it), the image itself when it is one,
    None when there is none."""
    if image[:4] == b"\x7fELF":
        return image

    def zstd(data):
        try:
            return subprocess.run(["zstd", "-dc"], input=data, capture_output=True, timeout=60).stdout
        except (OSError, subprocess.SubprocessError):
            return b""

    for magic, decode in (
        (b"\x1f\x8b\x08", lambda d: zlib.decompressobj(47).decompress(d)),
        (b"\xfd7zXZ\x00", lambda d: lzma.LZMADecompressor().decompress(d)),
        (b"BZh", lambda d: bz2.BZ2Decompressor().decompress(d)),
        (b"\x28\xb5\x2f\xfd", zstd),
    ):
        pos = image.find(magic)
        while pos >= 0:
            try:
                out = decode(image[pos:])
            except Exception:  # not a stream of that kind at this offset
                out = b""
            if out[:4] == b"\x7fELF":
                return out
            pos = image.find(magic, pos + 1)
    return None


def kernel_crcs(vmlinux: bytes) -> dict:
    """symbol -> CRC for everything the image exports. The export tables hold 32-bit place-relative references (x86_64:
    struct kernel_symbol's value, name and namespace offsets), the CRC tables one u32 an entry, in the same order."""
    secs = sections(vmlinux)
    try:
        str_addr, str_off, _ = secs["__ksymtab_strings"]
        tables = [(secs[t], secs[c]) for t, c in (("__ksymtab", "__kcrctab"), ("__ksymtab_gpl", "__kcrctab_gpl"))]
    except KeyError as e:
        raise ValueError(f"no {e.args[0]} section (a kernel without CONFIG_MODVERSIONS?)") from None
    out = {}
    for (addr, off, size), (_, crc_off, crc_size) in tables:
        if size // 12 != crc_size // 4:
            raise ValueError("the export table and the CRC table differ in length")
        for i in range(size // 12):
            name_rel, = struct.unpack_from("<i", vmlinux, off + 12 * i + 4)
            start = str_off + (addr + 12 * i + 4 + name_rel) - str_addr
            end = vmlinux.index(b"\0", start)
            out[vmlinux[start:end].decode("ascii", "replace")] = struct.unpack_from("<I", vmlinux, crc_off + 4 * i)[0]
    return out


def module_info(ko: bytes):
    """(vermagic, {symbol: CRC}) of a module: .modinfo's vermagic= and the __versions records (struct modversion_info:
    an unsigned long and a 56-byte name)."""
    secs = sections(ko)
    vermagic = ""
    if ".modinfo" in secs:
        _, off, size = secs[".modinfo"]
        for field in ko[off:off + size].split(b"\0"):
            if field.startswith(b"vermagic="):
                vermagic = field[9:].decode("ascii", "replace").strip()
    versions = {}
    if "__versions" in secs:
        _, off, size = secs["__versions"]
        for i in range(size // 64):
            crc, name = struct.unpack_from("<Q56s", ko, off + 64 * i)
            versions[name.split(b"\0", 1)[0].decode("ascii", "replace")] = crc & 0xFFFFFFFF
    return vermagic, versions


def drive_mounts(mounts: str) -> dict:
    """drive letter -> where WSL mounts it, from /proc/mounts ("C:\\134 /mnt/c 9p ...")."""
    out = {}
    for line in mounts.splitlines():
        f = line.split()
        if len(f) >= 2:
            m = re.fullmatch(r"([A-Za-z]):(\\134|\\|/)?", f[0])
            if m:
                out.setdefault(m.group(1).lower(), f[1].replace("\\040", " "))
    return out


def windows_path(path: str, drives: dict):
    """A Windows path as WSL sees it, None when its drive is not mounted."""
    m = re.match(r"^([A-Za-z]):[\\/]+(.*)$", path.strip())
    if not m or m.group(1).lower() not in drives:
        return None
    return drives[m.group(1).lower()].rstrip("/") + "/" + re.sub(r"[\\/]+", "/", m.group(2))


def candidate_images(mounts: str) -> list:
    """Where the running kernel's image can be: the kernel= of a .wslconfig (the value is written with doubled
    backslashes), then the kernel WSL installs, the store package's and the inbox one's."""
    drives = drive_mounts(mounts)
    out = []
    c = drives.get("c")
    if c:
        for cfg in sorted(glob.glob(c.rstrip("/") + "/Users/*/.wslconfig")):
            try:
                text = pathlib.Path(cfg).read_text(encoding="utf-8-sig", errors="replace")
            except OSError:
                continue
            for m in re.finditer(r"(?m)^\s*kernel\s*=\s*(.+?)\s*$", text):
                p = windows_path(m.group(1).replace("\\\\", "\\"), drives)
                if p and p not in out:
                    out.append(p)
        out += [c.rstrip("/") + "/Program Files/WSL/tools/kernel", c.rstrip("/") + "/Windows/System32/lxss/tools/kernel"]
    return out


def running_kernel_crcs(proc_version: str, mounts: str):
    """(CRCs, the image they came from), or (None, why not)."""
    banner = proc_version.strip().encode()
    if not banner:
        return None, "/proc/version is empty"
    tried = candidate_images(mounts)
    for path in tried:
        try:
            image = pathlib.Path(path).read_bytes()
        except OSError:
            continue
        vmlinux = extract_vmlinux(image)
        if vmlinux is None or banner not in vmlinux:
            continue
        try:
            return kernel_crcs(vmlinux), path
        except (ValueError, struct.error) as e:
            return None, f"{path}: {e}"
    return None, "no image of the running kernel among " + (", ".join(tried) if tried else "(no Windows drive C: mounted)")
