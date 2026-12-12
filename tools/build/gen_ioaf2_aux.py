#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Generate BeringiaIOAF2Aux.h and BeringiaIOAF2AuxStubs.inc.

The IOAF2 classes BeringiaAccelerator must instantiate (IOAccelResource2,
IOAccelSysMemory, IOAccelVidMemory, IOAccelMemoryMap, IOAccelEventMachineFast2)
are abstract or have non-constructing metaclass allocs.  We reconstruct their
slot-accurate declarations from the KDK vtable symbol tables (same method as the
main IOGraphicsAccelerator2.h) and define concrete Beringia* subclasses.

Pure-slot signatures that appear with no implementation in IOAF2 itself are
taken from Apple's concrete subclasses in AppleParavirtGPU.kext (the reference
subclass), so callers pass the right arguments.

Read-only against the KDK binaries. Paths come from the environment (scripts/lib/env.sh: BERINGIA_KDK_EXTENSIONS,
BERINGIA_TOOLCHAIN); the output goes to native/macos/kexts/BeringiaFramebuffer/. Run from the repository root:
    (. scripts/lib/env.sh && export BERINGIA_KDK_EXTENSIONS BERINGIA_TOOLCHAIN && tools/build/gen_ioaf2_aux.py)
"""
import re
import struct
import subprocess
import sys

import os

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(ROOT, "tools", "kc"))
import macho

EXT = os.environ.get("BERINGIA_KDK_EXTENSIONS") or sys.exit("set BERINGIA_KDK_EXTENSIONS (. scripts/lib/env.sh)")
TOOLCHAIN = os.environ.get("BERINGIA_TOOLCHAIN") or sys.exit("set BERINGIA_TOOLCHAIN (. scripts/lib/env.sh)")
KDK = os.path.join(EXT, "IOAcceleratorFamily2.kext/Contents/MacOS/IOAcceleratorFamily2")
PV = os.path.join(EXT, "AppleParavirtGPU.kext/Contents/MacOS/AppleParavirtGPU")
NM = os.path.join(TOOLCHAIN, "toolchain/bin/x86_64-apple-darwin-nm")
CXXFILT = os.environ.get("BERINGIA_CXXFILT", "/usr/lib/llvm-21/bin/llvm-cxxfilt")
OUT = os.path.join(ROOT, "kexts", "BeringiaFramebuffer")
OUTH = os.path.join(OUT, "BeringiaIOAF2Aux.h")
OUTC = os.path.join(OUT, "BeringiaIOAF2AuxStubs.inc")

data = open(KDK, "rb").read()
data, _ = macho.thin_x86_64(data, KDK)
syms = list(macho.symbols(data))


def v2o(v):
    for _, (o, f) in macho.segments(data).items():
        vm, sz, fo, fs = f[3], f[4], f[5], f[6]
        if vm <= v < vm + sz and v - vm < fs:
            return fo + (v - vm)


def load_symbols(binary):
    addr_sym = {}
    for line in subprocess.check_output([NM, "-nm", binary], text=True).splitlines():
        parts = line.split()
        if len(parts) < 3:
            continue
        name = parts[-1]
        if not name.startswith("__Z"):
            continue
        try:
            av = int(parts[0], 16)
        except ValueError:
            continue
        addr_sym.setdefault(av, (name, parts[-2] == "external"))
    return addr_sym


addr_sym = load_symbols(KDK)
off, _ = macho.find_command(data, 0xB)
v = struct.unpack_from("<20I", data, off)
d = dict(zip("cmd cmdsize ilocalsym nlocalsym iextdefsym nextdefsym iundefsym "
             "nundefsym tocoff ntoc modtaboff nmodtab extrefsymoff nextrefsyms "
             "indirectsymoff nindirectsyms extreloff nextrel locreloff nlocrel".split(), v))
sn = {s[0]: s[1] for s in syms}
rel = {}
for i in range(d["nextrel"]):
    a, b = struct.unpack_from("<II", data, d["extreloff"] + 8 * i)
    rel[a] = sn.get(b & 0xffffff, "?")
vsym = {}
for s in syms:
    if s[1].startswith("__ZTV") and s[5]:
        vsym.setdefault(s[1], s[5])


def rows(vtname):
    addr = vsym[vtname]
    out = []
    k = 2
    while True:
        a = addr + k * 8
        oa = v2o(a)
        if oa is None:
            break
        val = struct.unpack_from("<Q", data, oa)[0]
        if val == 0 and a not in rel:
            break
        if val:
            sym, ext = addr_sym.get(val, (None, True))
            if sym is None:
                sym = "__addr_%x" % val
        else:
            sym, ext = rel[a], True
        out.append({"idx": k - 2, "sym": sym, "ext": ext,
                    "pure": sym == "___cxa_pure_virtual"})
        k += 1
    return out


def demangle(names):
    names = [n for n in names if n.startswith("__Z")]
    if not names:
        return {}
    p = subprocess.run([CXXFILT], input=chr(10).join(names), capture_output=True, text=True)
    dm = p.stdout.splitlines()
    return dict(zip(names, dm)) if len(dm) == len(names) else {}


SPEC = [
    ("IOAccelMemory", "__ZTV13IOAccelMemory", None),
    ("IOAccelResource2", "__ZTV16IOAccelResource2", None),
    ("IOAccelMemoryMap", "__ZTV16IOAccelMemoryMap", None),
    ("IOAccelSysMemory", "__ZTV16IOAccelSysMemory", "IOAccelMemory"),
    ("IOAccelVidMemory", "__ZTV16IOAccelVidMemory", "IOAccelMemory"),
    ("IOAccelEventMachine2", "__ZTV20IOAccelEventMachine2", None),
    ("IOAccelEventMachineFast2", "__ZTV24IOAccelEventMachineFast2", "IOAccelEventMachine2"),
]
SIZE = {"IOAccelMemory": 0xb0, "IOAccelResource2": 0x180, "IOAccelMemoryMap": 0x118,
        "IOAccelSysMemory": 0x198, "IOAccelVidMemory": 0x110,
        "IOAccelEventMachine2": 0xf0, "IOAccelEventMachineFast2": 0xd30}
# Pure-slot names/signatures from AppleParavirtGPU's concrete subclasses
# (slot: (signature, return type)).
PURE_SIGS = {
    ("IOAccelResource2", 58): ("rebuildPagingBuffer()", "bool"),
    ("IOAccelResource2", 60): ("getLevelOffset(unsigned char, unsigned char, int*)", "bool"),
    ("IOAccelResource2", 61): ("getBackingLevelOffset(unsigned char, unsigned char, int*)", "bool"),
    ("IOAccelResource2", 62): ("calculateIOSurfaceDeviceCacheVRAMBytes(unsigned long long*, unsigned long long*)", "bool"),
    ("IOAccelResource2", 63): ("addToAperture()", "bool"),
    ("IOAccelResource2", 64): ("removeFromAperture()", "bool"),
    ("IOAccelResource2", 65): ("getApertureMemoryDescriptor(unsigned long long*)", "bool"),
    ("IOAccelMemoryMap", 46): ("commitIntoGPUPageTable()", "bool"),
    ("IOAccelMemoryMap", 47): ("releaseFromGPUPageTable()", "bool"),
    ("IOAccelMemoryMap", 48): ("updateGPUPageTable()", "bool"),
    ("IOAccelVidMemory", 61): ("allocPhysical()", "bool"),
    ("IOAccelVidMemory", 62): ("deallocPhysical()", "bool"),
    ("IOAccelEventMachineFast2", 84): ("writeStamp(int, vendevtCommandRec*, unsigned int)", "bool"),
    ("IOAccelEventMachineFast2", 85): ("prepareBarrier(vendevtBarrierRec*)", "bool"),
    ("IOAccelEventMachineFast2", 86): ("completeBarrier(vendevtBarrierRec*)", "bool"),
    ("IOAccelEventMachineFast2", 87): ("writeBarrierElement(vendevtBarrierRec*, int, unsigned int)", "bool"),
}
R = {cls: rows(vt) for cls, vt, sup in SPEC}
D = demangle([r["sym"] for rr in R.values() for r in rr])

OSOBJ_RET = {"getRetainCount() const": "int", "retain() const": "void",
             "release() const": "void", "free()": "void", "init()": "bool",
             "serialize(OSSerialize*) const": "bool"}


def strip_prefix(cls, sym):
    t = D.get(sym, sym)
    pre = cls + "::"
    return t[len(pre):] if t.startswith(pre) else None


def owner_class(sym):
    t = D.get(sym, sym)
    m = re.match(r"([A-Za-z_][A-Za-z0-9_]*)::", t)
    return m.group(1) if m else None


def ret_for(sig, default="bool"):
    name = sig.split("(", 1)[0]
    if name == "getLength":
        return "unsigned long long"
    return default


decl = {}
SUP = dict((x[0], x[2]) for x in SPEC)
for cls, vt, sup in SPEC:
    base = R[sup] if sup else None
    own_start = 35 if base is None else len(base)
    dd = {}
    for r in R[cls]:
        i = r["idx"]
        if i >= 35:
            break
        if i in (0, 1, 7):
            continue
        sig = strip_prefix(cls, r["sym"])
        if not sig or sig not in OSOBJ_RET:
            continue
        dd[i] = {"sig": sig, "ret": OSOBJ_RET[sig], "pure": False,
                 "local": not r["ext"], "owner": cls, "osobj": True}
    for r in R[cls]:
        i = r["idx"]
        if i < 35:
            continue
        if base is not None and i < own_start:
            b = base[i]
            if b["sym"] == r["sym"]:
                continue
            be = decl[sup][i]
            if r["pure"]:
                if not be["pure"]:
                    dd[i] = {"sig": be["sig"], "ret": be["ret"], "pure": True,
                             "local": False, "owner": cls}
                continue
            dd[i] = {"sig": be["sig"], "ret": be["ret"], "pure": False,
                     "local": not r["ext"], "owner": cls, "override": True}
            continue
        if (cls, i) in PURE_SIGS:
            sig, ret = PURE_SIGS[(cls, i)]
            dd[i] = {"sig": sig, "ret": ret, "pure": True, "local": False, "owner": cls}
            continue
        if r["pure"]:
            sig = None
            for c2, vt2, sup2 in SPEC:
                if sup2 != cls:
                    continue
                rr = R[c2]
                if i < len(rr) and not rr[i]["pure"]:
                    sig = strip_prefix(c2, rr[i]["sym"])
                    if sig:
                        break
            if sig is None:
                sig = "_beringiaPure%s%02d()" % (cls, i)
            dd[i] = {"sig": sig, "ret": "bool", "pure": True, "local": False, "owner": cls}
        else:
            oc = owner_class(r["sym"])
            sig = strip_prefix(cls, r["sym"])
            if sig is None:
                sig = "_beringiaForeign%s%02d()" % (cls, i)
            dd[i] = {"sig": sig, "ret": ret_for(sig), "pure": False,
                     "local": (not r["ext"]) or oc != cls, "owner": cls}
    decl[cls] = dd


def base_entry(cls, i):
    c = cls
    while c:
        if i in decl.get(c, {}):
            return decl[c][i]
        c = SUP[c]
    return None


CONCRETE = {"IOAccelResource2": "BeringiaResource",
            "IOAccelMemoryMap": "BeringiaMemoryMap",
            "IOAccelSysMemory": "BeringiaSysMemory",
            "IOAccelVidMemory": "BeringiaVidMemory",
            "IOAccelEventMachineFast2": "BeringiaEventMachine"}
override = {}
for cls, name in CONCRETE.items():
    need = {}
    for r in R[cls]:
        i = r["idx"]
        if r["pure"] or not r["ext"]:
            e = base_entry(cls, i)
            if e is None:
                if i < 35:
                    continue
                print("WARNING: %s slot %d has no declaration" % (cls, i))
                continue
            need[i] = e
    override[cls] = need


def params_of(sig):
    i = sig.index("(")
    j = sig.rindex(")")
    inner = sig[i + 1:j].strip()
    if inner in ("", "void"):
        return []
    parts = []
    depth = 0
    cur = ""
    for ch in inner:
        if ch in "(<[":
            depth += 1
        elif ch in ")>]":
            depth -= 1
        if ch == "," and depth == 0:
            parts.append(cur.strip())
            cur = ""
        else:
            cur += ch
    parts.append(cur.strip())
    return parts


def sig_suffix(sig):
    j = sig.rindex(")")
    return sig[j + 1:]


def stub_body(cls, i, e):
    ret = e["ret"]
    name = e["sig"].split("(", 1)[0]
    if cls == "IOAccelResource2" and i == 3:
        return "return *(volatile const int *)((const UInt8 *)this + 0x2c);"
    if name == "getLength":
        if cls == "IOAccelMemoryMap":
            return "return 0;   /* IOAccelMemoryMap::getLength forwards to the mapped memory */"
        return "return *(volatile const unsigned long long *)((const UInt8 *)this + 0x40);"
    if ret == "bool":
        return "return false;"
    if ret == "int":
        return "return 0;"
    if ret == "void":
        return ""
    if ret == "unsigned long long":
        return "return 0;"
    return "return {};"


TYPES = ["IOAccelChannel2", "IOAccelNewResourceArgs", "IOAccelResourcePrivate",
         "IOAccelGetResourceInfoReturnData", "IOSurfaceDeviceCache",
         "IOAccelSurface", "IOAccelEvent", "IOAccelTask", "IOAccelMemoryMap",
         "IOAccelShared2", "IOAccelClientSharedRO", "IOAccelClientSharedRW",
         "IOAccelMemory", "IOAccelSysMemory", "IOAccelVidMemory",
         "IORangeAllocator", "IOGraphicsAccelerator2", "IOMemoryDescriptor",
         "IOAccelEventQueue",
         "IOSurface", "vendevtCommandRec", "vendevtBarrierRec"]
h = []
h.append("// SPDX-License-Identifier: APSL-2.0")
h.append("/* Generated by tools/build/gen_ioaf2_aux.py - do not edit.")
h.append(" * Slot-accurate declarations of the abstract IOAF2 classes (KDK 25A349")
h.append(" * x86_64) and concrete Beringia subclasses that fill their pure and")
h.append(" * local-symbol slots.  Pure signatures recovered from AppleParavirtGPU. */")
h.append("#ifndef _BERINGIA_IOAF2_AUX_H")
h.append("#define _BERINGIA_IOAF2_AUX_H")
h.append("#include <libkern/c++/OSObject.h>")
h.append("#include <IOKit/IOTypes.h>")
h.append('#include "IOGraphicsAccelerator2.h"')
h.append("")
for t in TYPES:
    h.append("class %s;" % t)
h.append("")
for cls, vt, sup in SPEC:
    h.append("class %s : public %s" % (cls, sup or "OSObject"))
    h.append("{")
    h.append("\tOSDeclareDefaultStructors(%s)" % cls)
    h.append("public:")
    for i, e in sorted(decl[cls].items()):
        kind = "pure" if e["pure"] else ("LOCAL" if e["local"] else "ext")
        if e["pure"]:
            h.append("\t/* %3d +0x%03x %s */ virtual %s %s = 0;" % (i, i * 8, kind, e["ret"], e["sig"]))
        else:
            h.append("\t/* %3d +0x%03x %s */ virtual %s %s;" % (i, i * 8, kind, e["ret"], e["sig"]))
    base_name = sup or "OSObject"
    h.append("	/* opaque tail padding: real instance size 0x%x, base sizeof(%s) */" % (SIZE[cls], base_name))
    h.append("	alignas(8) UInt8 _beringiaReserved[0x%x - sizeof(%s)];" % (SIZE[cls], base_name))
    h.append("};")
    h.append("static_assert(sizeof(%s) == 0x%x, \"%s size\");" % (cls, SIZE[cls], cls))
    h.append("")
for cls, name in CONCRETE.items():
    h.append("class %s : public %s" % (name, cls))
    h.append("{")
    h.append("\tOSDeclareDefaultStructors(%s)" % name)
    h.append("public:")
    for i, e in sorted(override[cls].items()):
        kind = "pure" if e["pure"] else "local"
        h.append("\t/* %3d +0x%03x %s */ virtual %s %s APPLE_KEXT_OVERRIDE;" % (i, i * 8, kind, e["ret"], e["sig"]))
    h.append("};")
    h.append("")
h.append("#endif /* _BERINGIA_IOAF2_AUX_H */")

c = []
c.append("// SPDX-License-Identifier: APSL-2.0")
c.append("/* Generated by tools/build/gen_ioaf2_aux.py - do not edit.  Inert stubs for slots that are pure or local in")
c.append(" * the KDK: some differ from Apple's code (IOAccelMemoryMap::matchOptionBits returns false and getLength 0;")
c.append(" * the IOAccelSysMemory/IOAccelVidMemory tag accessors do not store).  Harmless while nothing maps a resource")
c.append(" * into a task; revisit with the CPU Metal plugin work. */")
for cls, name in CONCRETE.items():
    for i, e in sorted(override[cls].items()):
        ps = params_of(e["sig"])
        plist = ", ".join("%s p%d" % (t, n) for n, t in enumerate(ps))
        suffix = sig_suffix(e["sig"])
        body = stub_body(cls, i, e)
        c.append("%s %s::%s(%s)%s\n{\n\t%s\n}" % (e["ret"], name, e["sig"].split("(", 1)[0],
                                                   plist, suffix, body))
        c.append("")

open(OUTH, "w").write(chr(10).join(h) + chr(10))
open(OUTC, "w").write(chr(10).join(c) + chr(10))

for cls, vt, sup in SPEC:
    pure = [i for i, x in decl[cls].items() if x["pure"]]
    loc = [i for i, x in decl[cls].items() if not x["pure"] and x.get("local")]
    print("%s: %d declared, pure=%s local=%s" % (cls, len(decl[cls]), pure, loc))
for cls, name in CONCRETE.items():
    print("%s overrides %d slots" % (name, len(override[cls])))
