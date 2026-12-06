#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Mount a system image for the tools written for one root (the image patches, tools/debug/harvest.sh, run-files.sh),
# so that they find /private, /Library, /Users and the rest where they always were (as root): the one volume of the
# old single-volume image; for a container (docs/adr/0011-apfs-container-image.md), read-only, its System volume with
# the Data volume over the firmlinked directories and Preboot at /System/Volumes/Preboot, as macOS sees it, or, with
# -o readwrite, its Data volume alone (below).
#
#   tools/disk/container-mount.sh [-o ro|readwrite] IMAGE MOUNTPOINT
#   tools/disk/container-mount.sh -u MOUNTPOINT
#
# IMAGE is a file (mounted through a loop device) or a block device (a run's snapshot). The firmlinks are the System
# volume's /usr/share/firmlinks ("PATH<TAB>TARGET", TARGET relative to the Data volume). -u unmounts everything below
# MOUNTPOINT and MOUNTPOINT itself. Use it in a private mount namespace (unshare -m), as the callers do.
set -euo pipefail
die() { echo "container-mount: $*" >&2; exit 1; }
# Every mount and umount with a limit: a wedged linux-apfs-rw hangs them for good (2026-12-02), and nothing after
# that should touch APFS until WSL has restarted.
wedged=
t() {
	timeout 300 "$@" && return 0
	local rc=$?
	[ "$rc" = 124 ] || return "$rc"
	wedged=1
	die "$1 timed out: linux-apfs-rw may be wedged; WSL needs a restart (no more APFS work before)"
}
[ "$(id -u)" = 0 ] || die "run as root"
if [ "${1:-}" = -u ]; then
	[ $# = 2 ] || die "usage: $0 -u MOUNTPOINT"
	t umount -R "$2"
	exit 0
fi
opt=ro
if [ "${1:-}" = -o ]; then opt=$2; shift 2; fi
[ $# = 2 ] || die "usage: $0 [-o ro|readwrite] IMAGE MOUNTPOINT"
img=$1 m=$2
case $opt in ro | readwrite) ;; *) die "-o ro or -o readwrite" ;; esac
grep -q '^apfs ' /proc/modules || { if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi; }
nvol=$(python3 -I "$(dirname "$0")/apfs-volumes.py" --json "$img" | python3 -I -c 'import json,sys; print(len(json.load(sys.stdin)["volumes"]))')
# One block device for every volume: linux-apfs-rw shares a container between the mounts of one device, and two loop
# devices on one file would be two containers writing the same blocks.
dev=$img
ro=
[ "$opt" = readwrite ] || ro=-r        # a read-only device for a read-only mount: the golden image is chattr +i
[ -b "$img" ] || dev=$(losetup $ro -f --show "$img")
# detaching a loop device that is in use only marks it to go with its last mount, as mount -o loop does
lazy() { [ "$dev" = "$img" ] || losetup -d "$dev"; }
# A failure from here on (set -e, die) is undone: what this call mounted at and below MOUNTPOINT is unmounted, and the
# loop device goes as on success. Without this a failure after the first mount left the loop device attached, and
# nothing else detaches it. Not after a timeout (t): then nothing may touch APFS until WSL has restarted.
mounted=
undo() {
	local rc=$?
	[ "$rc" != 0 ] && [ -z "$wedged" ] || return 0
	set +e
	[ -z "$mounted" ] || timeout 300 umount -R "$m"
	lazy
}
trap undo EXIT
if [ "$nvol" = 1 ]; then
	t mount -t apfs -o "$opt" "$dev" "$m"
	mounted=1
	lazy
	exit 0
fi
# A container: volume 0 is the System volume, 1 the Data volume, 2 Preboot (tools/disk/build-container.sh's order).
# linux-apfs-rw 0.3.22 must never write a container that has another mount open (two oopses and a machine-wide wedge,
# 2026-12-02): with -o readwrite only the Data volume is mounted, at MOUNTPOINT. Its root has the firmlinks' targets
# (private, Library, Users, Applications, usr/local, ...), so a run's image patch finds everything it writes where it
# would on one volume; what it reads from the System volume it takes from BERINGIA_SYSTEM_ROOT (scripts/run/
# experiment.sh mounts the golden image's System volume read-only there: another device, another container).
if [ "$opt" = readwrite ]; then
	t mount -t apfs -o readwrite,vol=1 "$dev" "$m"
	mounted=1
	lazy
	exit 0
fi
t mount -t apfs -o ro "$dev" "$m"
mounted=1
data=$m/System/Volumes/Data
[ -d "$data" ] || die "$img: no /System/Volumes/Data in volume 0 (not from build-container.sh?)"
t mount -t apfs -o ro,vol=1 "$dev" "$data"
[ ! -d "$m/System/Volumes/Preboot" ] || t mount -t apfs -o ro,vol=2 "$dev" "$m/System/Volumes/Preboot"
while IFS=$'\t' read -r path target; do
	case $path in /*) ;; *) continue ;; esac
	[ -d "$data/$target" ] && [ -d "$m$path" ] || continue
	t mount --bind "$data/$target" "$m$path"
done < "$m/usr/share/firmlinks"
lazy
