#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The paths an OTA's firmlinks_payload makes firmlinks, one a line, each with a leading /.

    tools/disk/firmlinks-payload.py PAYLOAD     e.g. $BERINGIA_ASSETS/installer/ota-25A353-full/patch-metadata/firmlinks_payload

The payload is an Apple Archive (YAA1 headers): each entry's PAT field is a 4-byte key "PATP", a little-endian 16-bit
length and the path. A Mac's System volume has exactly these firmlink directories (17 in 25A353); the system tree's
/usr/share/firmlinks lists one more, /AppleInternal, which the update does not make
(docs/research/2026-12-12-image-audit.md, section 3, row 4). tools/disk/build-container.sh makes only these.
"""
import struct
import sys


def paths(data: bytes) -> list[str]:
    out, i = [], 0
    while True:
        i = data.find(b"PATP", i)
        if i < 0 or i + 6 > len(data):
            return out
        (n,) = struct.unpack_from("<H", data, i + 4)
        name = data[i + 6:i + 6 + n]
        if len(name) == n and n and b"\0" not in name:
            out.append("/" + name.decode("utf-8"))
        i += 6 + n


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: firmlinks-payload.py PAYLOAD", file=sys.stderr)
        return 2
    with open(argv[1], "rb") as f:
        found = paths(f.read())
    if not found:
        print(f"firmlinks-payload.py: no path in {argv[1]}", file=sys.stderr)
        return 1
    print("\n".join(found))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
