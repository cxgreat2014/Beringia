#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Copy a file or a directory tree into a mounted system image, owned by root:wheel (bring-up experiments).

    copy-into.py SRC DEST MOUNTPOINT      e.g. copy-into.py .../XnuCpuMetal.bundle /Library/GPUBundles/XnuCpuMetal.bundle /mnt

DEST is an absolute path inside the image; an existing DEST is replaced. File modes are kept, group/other write bits
are cleared. Meant for `experiment.sh --image-patch` (which appends the mount point) on a per-run disk copy.
"""
import os
import shutil
import sys


def own(path):
    os.lchown(path, 0, 0)
    if not os.path.islink(path):
        os.chmod(path, os.stat(path).st_mode & ~0o022)


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__.strip().splitlines()[2].strip())
    src, dest, mount = sys.argv[1:]
    if not dest.startswith("/") or "/../" in dest + "/":
        sys.exit("DEST must be an absolute path without ..")
    if not os.path.isdir(os.path.join(mount, "System/Library")):
        sys.exit("%s does not look like a mounted system volume" % mount)
    target = os.path.join(mount, dest.lstrip("/"))
    if os.path.isdir(target) and not os.path.islink(target):
        shutil.rmtree(target)
    elif os.path.lexists(target):
        os.remove(target)
    os.makedirs(os.path.dirname(target), exist_ok=True)
    if os.path.isdir(src):
        shutil.copytree(src, target, symlinks=True)
        for root, dirs, files in os.walk(target):
            own(root)
            for name in dirs + files:
                own(os.path.join(root, name))
    else:
        shutil.copy2(src, target)
        own(target)
    print("copied %s -> %s" % (src, dest))


if __name__ == "__main__":
    main()
