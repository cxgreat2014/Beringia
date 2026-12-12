#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""The golden image's sha256, computed once.

    python3 -I tools/build/golden_digest.py IMAGE        prints IMAGE's sha256 (computing it only if needed)

The golden image is 40 GiB (sparse) and sealed immutable (chattr +i) by tools/disk/warm-golden.sh: reading all of it
for its digest took 29 s, the whole of the 33 s before a boot (tests/gates/preflight.py did it at every boot; run
20261213-020338's prep.log, 2026-12-13). Its digest is kept beside it, IMAGE.sha256, with what identifies the file
(device, inode, size, the modification and change times, in ns): while those are the same, the file is the same one,
unchanged (a write changes the modification time; chattr, a rename onto it or a new file changes the change time or
the inode), and the kept digest is its. Otherwise it is computed again and kept. warm-golden.sh computes it when it
seals an image, so that no boot pays for it.
"""
from __future__ import annotations

import hashlib
import os
import sys
from pathlib import Path

CHUNK = 8 << 20


def identity(path: Path) -> str:
    st = os.stat(path)
    return f"{st.st_dev}:{st.st_ino}:{st.st_size}:{st.st_mtime_ns}:{st.st_ctime_ns}"


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(CHUNK), b""):
            digest.update(chunk)
    return digest.hexdigest()


def digest(path: Path) -> str:
    """path's sha256: the kept one while path is the same file, else computed and kept (when the directory lets)."""
    path = Path(path)
    kept = path.with_name(path.name + ".sha256")
    ident = identity(path)
    try:
        key, value = kept.read_text(encoding="utf-8").split()
        if key == ident and len(value) == 64:
            return value
    except (OSError, ValueError):
        pass
    value = sha256_of(path)
    if identity(path) == ident:          # not changed while it was read
        try:
            tmp = kept.with_name(kept.name + ".tmp")
            tmp.write_text(f"{ident} {value}\n", encoding="utf-8")
            os.replace(tmp, kept)
        except OSError:
            pass                         # a directory this user cannot write: computed every time, as before
    return value


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: golden_digest.py IMAGE", file=sys.stderr)
        return 2
    print(digest(Path(argv[1])))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
