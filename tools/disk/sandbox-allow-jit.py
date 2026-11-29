#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Let named system processes generate code at run time, in a mounted system image (run as root; bring-up stopgap).

    sandbox-allow-jit.py PROFILE... MOUNTPOINT        e.g. sandbox-allow-jit.py com.apple.WindowServer /mnt

The CPU Metal device (gpu/cpu-metal) runs Mesa's llvmpipe in the process that uses Metal, and llvmpipe compiles shaders
to machine code at run time. WindowServer's sandbox profile (System/Library/Sandbox/Profiles/com.apple.WindowServer.sb)
says (deny dynamic-code-generation), so Mesa's MAP_JIT probe fails there ("llvmpipe: JIT is not permitted in this
process") and lavapipe offers no device (the plugin reports OutOfMemory(Host)). This turns that rule into
(allow dynamic-code-generation) in each named profile, which weakens those sandboxes: like amfi_get_out_of_my_way=1, a
bring-up measure until a hardware Vulkan driver (no JIT) or another approach replaces it.
"""
import os
import sys

DENY = "(deny dynamic-code-generation)"
ALLOW = "(allow dynamic-code-generation)    ; Beringia: CPU Metal (llvmpipe) compiles shaders at run time"


def main():
    if len(sys.argv) < 3:
        sys.exit("usage: sandbox-allow-jit.py PROFILE... MOUNTPOINT")
    mount, names = sys.argv[-1], sys.argv[1:-1]
    for name in names:
        if "/" in name or not name:
            sys.exit("bad profile name %r" % name)
        path = os.path.join(mount, "System/Library/Sandbox/Profiles", name + ".sb")
        text = open(path, encoding="utf-8").read()
        if ALLOW in text:
            print("sandbox-allow-jit: %s already allows it" % name)
            continue
        if DENY not in text:
            sys.exit("%s: no %s rule to change" % (path, DENY))
        with open(path, "w", encoding="utf-8") as f:
            f.write(text.replace(DENY, ALLOW))
        print("sandbox-allow-jit: %s allows dynamic-code-generation" % name)


if __name__ == "__main__":
    main()
