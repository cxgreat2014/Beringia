#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Put the App cryptex (Safari) into a mounted system image, where macOS looks for it (run as root).
#
#   tools/disk/app-cryptex.sh CRYPTEX_IMAGE MOUNTPOINT
#
# Since macOS 13 Safari is not on the system volume: it ships in the App cryptex, an APFS image that cryptexd grafts at
# /System/Volumes/Preboot/Cryptexes/App, which /System/Cryptexes/App links to; /Applications/Safari.app is a symlink to
# /System/Cryptexes/App/System/Applications/Safari.app. Beringia's single-volume image has no Preboot volume (a plain,
# hidden directory, patch 0039) and nothing grafts the cryptex, so that link dangles. This copies the cryptex's tree
# (Safari.app, its helpers in usr/libexec and its LaunchAgents) to that directory instead, owned by root.
#
# CRYPTEX_IMAGE is the App cryptex of the same build, a raw APFS image (for 25A353 x86_64: 090-87766-656.dmg,
# "AppCryptex.apfs", 48 MB, whose trust cache is 090-87766-656.dmg.trustcache next to the OTA's x86 sidecars). It is
# mounted read-only with linux-apfs-rw (BERINGIA_APFS_KO or modprobe apfs), which also decompresses its compressed
# files. Meant for scripts/run/experiment.sh --image-patch (the mount point last; the patch runs in a private mount
# namespace); the golden image stays as it is.
set -euo pipefail
[ "$(id -u)" = 0 ] || { echo "app-cryptex: run as root" >&2; exit 1; }
[ $# -eq 2 ] || { echo "usage: $0 CRYPTEX_IMAGE MOUNTPOINT" >&2; exit 1; }
img=$1 root=$2
[ -f "$img" ] || { echo "app-cryptex: no $img" >&2; exit 1; }
[ -d "$root/System/Library" ] || { echo "app-cryptex: $root does not look like a mounted system volume" >&2; exit 1; }
grep -q '^apfs ' /proc/modules || { if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi; }
src=$(mktemp -d)
trap 'umount "$src" 2> /dev/null; rmdir "$src"' EXIT
mount -t apfs -o ro,loop "$img" "$src"
[ -d "$src/System/Applications/Safari.app" ] || { echo "app-cryptex: $img has no System/Applications/Safari.app" >&2; exit 1; }
dest=$root/System/Volumes/Preboot/Cryptexes/App
rm -rf "$dest"
mkdir -p "$dest"
# Modes, links and times, not the owners (the image's are root's anyway) or extended attributes (linux-apfs-rw shows a
# compressed file's decmpfs data as one, and the copy is already decompressed)
cp -R --preserve=mode,links,timestamps --no-preserve=xattr "$src/." "$dest/"
chown -R -h 0:0 "$dest"
n=$(find "$dest" -type f | wc -l)
echo "app-cryptex: $n files from $(basename "$img") in /System/Volumes/Preboot/Cryptexes/App ($(du -sh --apparent-size "$dest" | cut -f1))"
