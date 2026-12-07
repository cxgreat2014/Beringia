#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Give versioned frameworks that lost their symlinks the links a framework has (a build step of the system image).

    framework-links.py [--dry-run] MOUNTPOINT

A versioned framework keeps its content in Versions/A and reaches it through links: Versions/Current -> A, and at the
top Resources, XPCServices, Frameworks, ... -> Versions/Current/NAME. The OS cryptex's frameworks were merged into
the 25A353 image without any symlink (the image `system.cryptex.img`: 25 frameworks with Versions/A alone, WebKit,
JavaScriptCore, SafariServices, SafariFoundation, Safari, SafariShared and the rest of Safari's family, WebCore and
WebKitLegacy inside WebKit; the merge wrote no symlink at all). CFBundle then finds no resources in them:
remotemanagementd starts with [[NSBundle bundleForClass:SFSafariCredentialStore] URLForResource:@"XPCServices"
withExtension:nil], gets nil, inserts it into an array and aborts (NSInvalidArgumentException), about 15 times a run.
With the links it starts and stays up (run 20261201-130437), and Safari ran there with WebKit's XPC services from
these frameworks (Safari was not tried without the links).

For every framework in /System/Library/Frameworks and PrivateFrameworks (and nested in their Versions/A/Frameworks)
that has Versions/A but no Versions/Current, this adds Versions/Current -> A and, for each entry of Versions/A except
_CodeSignature, a top-level NAME -> Versions/Current/NAME where nothing of that name exists. The framework's binary is
in the dyld shared cache, not in Versions/A, so it gets no link. Existing entries are never changed.

tools/disk/build-container.sh runs it once, as root, on the new System volume, so every golden image has the links; no
run repairs its copy. --dry-run lists what it would make, e.g. on a read-only mount of an image.
"""
import os
import sys


def repair(fw, dry):
    versions = os.path.join(fw, "Versions")
    made = []
    if not os.path.lexists(os.path.join(versions, "Current")):
        made.append(("Versions/Current", "A"))
    for name in sorted(os.listdir(os.path.join(versions, "A"))):
        if name == "_CodeSignature" or os.path.lexists(os.path.join(fw, name)):
            continue
        made.append((name, "Versions/Current/" + name))
    if not dry:
        for link, target in made:
            path = os.path.join(fw, link)
            os.symlink(target, path)
            os.lchown(path, 0, 0)
    return made


def main(argv):
    dry = bool(argv) and argv[0] == "--dry-run"
    if dry:
        argv = argv[1:]
    if len(argv) != 1:
        sys.exit("usage: framework-links.py [--dry-run] MOUNTPOINT")
    root = argv[0]
    lib = os.path.join(root, "System/Library")
    if not os.path.isdir(lib):
        sys.exit("%s does not look like a mounted system volume" % root)
    fixed = links = 0
    # the frameworks of /System/Library/{Frameworks,PrivateFrameworks} and those nested in their Versions/A/Frameworks
    todo = [os.path.join(lib, "Frameworks"), os.path.join(lib, "PrivateFrameworks")]
    while todo:
        top = todo.pop()
        if not os.path.isdir(top):
            continue
        for d in sorted(os.listdir(top)):
            fw = os.path.join(top, d)
            if not d.endswith(".framework") or os.path.islink(fw) or not os.path.isdir(fw):
                continue
            todo.append(os.path.join(fw, "Versions/A/Frameworks"))
            if os.path.isdir(os.path.join(fw, "Versions/A")) and not os.path.lexists(os.path.join(fw, "Versions/Current")):
                made = repair(fw, dry)
                fixed += 1
                links += len(made)
                print("%s: %s" % (fw[len(root):], ", ".join("%s -> %s" % m for m in made)))
    print("framework-links: %d framework(s), %d link(s)%s" % (fixed, links, " (dry run)" if dry else ""))


if __name__ == "__main__":
    main(sys.argv[1:])
