#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The Kernel Debug Kit into BERINGIA_KDK (`beringia setup`, step kdk.import): from the KDK's .dmg as the control panel
downloads it (dortania/KdkSupportPkg's mirror of Apple's, checked there by its SHA-256), its KernelDebugKit.pkg's
signature checked (the TOC's checksum against the heap, Apple's RSA signature over it, the certificate chain ending at
Apple Root CA), then both members expanded into one root (KDK.pkg and KDK_SDK.pkg: the tree XNU's MakeInc.def reads
as KDKROOT, System/Library/Extensions for the kernel collection).
"""
import base64
import hashlib
import os
import pathlib
import shutil
import struct
import subprocess
import tempfile
import xml.etree.ElementTree as ET
import zlib

# Apple Root CA's certificate, SHA-256 of its DER (https://www.apple.com/certificateauthority/)
APPLE_ROOT_SHA256 = "b0b1730ecbc7ff4505142c49f1295e6eda6bcaed7e2c68c5be91b5a11001f024"
MEMBERS = ("KDK.pkg", "KDK_SDK.pkg")
DSIG = "{http://www.w3.org/2000/09/xmldsig#}"


class KdkError(Exception):
    pass


def _openssl(*args, data_in=None):
    return subprocess.run(["openssl", *args], capture_output=True, text=True, input=data_in)


def verify_pkg(path) -> list:
    """What is wrong with a .pkg's signature (empty: Apple signed it and the table of contents is the signed one)."""
    try:
        with open(path, "rb") as f:
            head = f.read(28)
            if len(head) < 28 or head[:4] != b"xar!":
                return ["not a xar archive"]
            _, hsize, _, tcl, _, _ = struct.unpack(">4sHHQQI", head)
            f.seek(hsize)
            toc_c = f.read(tcl)
            heap = hsize + tcl
            toc = ET.fromstring(zlib.decompress(toc_c)).find("toc")
            cs = toc.find("checksum")
            alg = cs.get("style")
            off, size = int(cs.findtext("offset")), int(cs.findtext("size"))
            f.seek(heap + off)
            stored = f.read(size)
            sig = toc.find("signature")
            if sig is None:
                return ["not signed"]
            soff, ssize = int(sig.findtext("offset")), int(sig.findtext("size"))
            f.seek(heap + soff)
            sigbytes = f.read(ssize)
    except (OSError, ValueError, zlib.error, ET.ParseError, AttributeError, TypeError) as e:
        return [f"unreadable: {e}"]
    problems = []
    if alg not in ("sha1", "sha256", "sha512") or hashlib.new(alg, toc_c).digest() != stored:
        problems.append("the table of contents is not the one its checksum names")
    certs = [base64.b64decode("".join(c.text.split())) for c in sig.iter(DSIG + "X509Certificate")]
    if not certs:
        return problems + ["no certificates"]
    if hashlib.sha256(certs[-1]).hexdigest() != APPLE_ROOT_SHA256:
        problems.append("the certificate chain does not end at Apple Root CA")
    with tempfile.TemporaryDirectory() as d:
        pems = []
        for i, c in enumerate(certs):
            der = os.path.join(d, f"c{i}.der")
            pathlib.Path(der).write_bytes(c)
            pem = der + ".pem"
            if _openssl("x509", "-inform", "DER", "-in", der, "-out", pem).returncode != 0:
                return problems + [f"certificate {i} unreadable"]
            pems.append(pem)
        pub = os.path.join(d, "pub.pem")
        _openssl("x509", "-in", pems[0], "-pubkey", "-noout", "-out", pub)
        sp, dg = os.path.join(d, "sig"), os.path.join(d, "dg")
        pathlib.Path(sp).write_bytes(sigbytes)
        pathlib.Path(dg).write_bytes(stored)
        r = _openssl("pkeyutl", "-verify", "-pubin", "-inkey", pub, "-sigfile", sp, "-in", dg, "-pkeyopt", f"digest:{alg}")
        if "Signature Verified Successfully" not in r.stdout:
            problems.append("the signature does not verify")
        chain = os.path.join(d, "chain.pem")
        pathlib.Path(chain).write_text("".join(pathlib.Path(p).read_text() for p in pems[1:-1]))
        args = ["verify", "-partial_chain", "-CAfile", pems[-1]]
        if len(pems) > 2:
            args += ["-untrusted", chain]
        r = _openssl(*args, pems[0])
        if r.returncode != 0:
            problems.append("the certificate chain does not verify: " + (r.stdout + r.stderr).strip()[-200:])
    return problems


def find_pkg(root: pathlib.Path) -> pathlib.Path:
    found = sorted(root.rglob("KernelDebugKit.pkg"))
    if not found:
        raise KdkError(f"no KernelDebugKit.pkg in {root}")
    return found[0]


def import_kdk(src: pathlib.Path, dest: pathlib.Path, cli: str, emit) -> pathlib.Path:
    """The KDK (its .dmg, or KernelDebugKit.pkg) into dest; returns dest. dest must not exist yet."""
    if dest.exists():
        raise KdkError(f"{dest} exists")
    tmp = dest.with_name(dest.name + ".import")
    shutil.rmtree(tmp, ignore_errors=True)
    tmp.mkdir(parents=True)
    try:
        if src.suffix.lower() == ".dmg":
            emit("the disk image")
            r = subprocess.run(["7z", "x", "-y", f"-o{tmp / 'dmg'}", str(src)], capture_output=True, text=True)
            pkg = find_pkg(tmp / "dmg") if (tmp / "dmg").exists() else None
            if pkg is None:
                raise KdkError(f"7z could not open {src}: {(r.stdout + r.stderr).strip()[-300:]}")
        else:
            pkg = src
        emit("Apple's signature")
        bad = verify_pkg(pkg)
        if bad:
            raise KdkError(f"{pkg.name}: " + "; ".join(bad))
        for m in MEMBERS:
            emit(f"expanding {m}")
            r = subprocess.run([cli, "image", "pkg-expand", str(pkg), m, str(tmp / "kdk")], capture_output=True,
                               text=True)
            if r.returncode != 0:
                raise KdkError(f"{m}: {(r.stdout + r.stderr).strip()[-300:]}")
        if not (tmp / "kdk/System/Library/Extensions/System.kext/PlugIns").is_dir():
            raise KdkError("the expanded KDK has no System/Library/Extensions/System.kext/PlugIns")
        dest.parent.mkdir(parents=True, exist_ok=True)
        os.rename(tmp / "kdk", dest)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return dest
