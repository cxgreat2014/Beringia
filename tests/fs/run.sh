#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# BeringiaFS's Linux side through the real host code, without macOS (run as root, with no run active):
#
#   tests/fs/run.sh [DRVFS_SCRATCH]
#
# Loads beringia_fstest.ko (native/linux/host/fs.c as /dev/beringia-fs-test, and a stand-in for the kext's ring as
# /dev/beringia-fs-guest; tests/fs/kmod), gives both devices to the tree's owner, and runs tests/fs/fstest.py as that
# user: once on an ext4 folder, once on DRVFS_SCRATCH (a new folder on a Windows drive, e.g. under
# /mnt/c/Users/NAME/Desktop; it must not exist: the test makes it and removes it). Then it checks that the server,
# started as root, serves as the drives' owner; prints the device's counters; checks Linux's log; unloads the module.
# Before, as the tree's owner: make -C tests/fs/kmod KDIR=$LINUX_KDIR, and tools/fs/build.sh --linux.
set -uo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root"
root=$BERINGIA_ROOT
ko=$root/tests/fs/kmod/beringia_fstest.ko
fsd=${BERINGIA_FSD_OUT:-$BERINGIA_BUILD/fs}/beringia-fsd-linux
owner=$(stat -c %U "$root")
[ -f "$ko" ] || die "no $ko (make -C tests/fs/kmod KDIR=\$LINUX_KDIR)"
[ -x "$fsd" ] || die "no $fsd (tools/fs/build.sh --linux)"
grep -q -E '^beringia_(xnu|host)[0-9]* ' /proc/modules && die "a run is active: the test needs the machine to itself"
grep -q '^beringia_fstest ' /proc/modules && rmmod beringia_fstest
work=$BERINGIA_WORK/wt/fs-tests
mkdir -p "$work"
chown "$owner" "$work"

dmesg -C
insmod "$ko" || die "insmod $ko failed"
trap 'rmmod beringia_fstest 2>/dev/null' EXIT
for _ in $(seq 50); do [ -c /dev/beringia-fs-test ] && [ -c /dev/beringia-fs-guest ] && break; sleep 0.1; done
chown "$owner" /dev/beringia-fs-test /dev/beringia-fs-guest
rc=0
t() {	# t LABEL DIR: fstest.py through the module, as the owner
	echo "== $1: $2"
	runuser -u "$owner" -- timeout 1200 python3 -I "$root/tests/fs/fstest.py" --daemon "$fsd" --root "$2" \
		--device /dev/beringia-fs-test /dev/beringia-fs-guest || rc=1
	echo "stats: $(cat /sys/class/misc/beringia-fs-test/stats 2>/dev/null)"
}
t ext4 "$work/ext4-$$"
[ -z "${1:-}" ] || t drvfs "$1"

# started as root, the server opens the device and the drive, then serves as the drive's owner
echo "== the server started as root"
d=$work/root-start-$$
mkdir -p "$d"
chown "$owner" "$d"
"$fsd" -d "X=$d" /dev/beringia-fs-test > "$work/root-start.log" 2>&1 &
pid=$!
sleep 1
u=$(awk '/^Uid:/ { print $2 }' "/proc/$pid/status" 2>/dev/null)
kill "$pid" 2>/dev/null
wait "$pid" 2>/dev/null
if [ "$u" = "$(id -u "$owner")" ]; then echo "PASS drop-privileges       uid $u ($(grep -o 'serving as uid [0-9]*' "$work/root-start.log"))"
else echo "FAIL drop-privileges       uid ${u:-?}: $(tail -2 "$work/root-start.log")"; rc=1; fi
rmdir "$d"

sleep 1
rmmod beringia_fstest || { echo "FAIL rmmod"; rc=1; }
trap - EXIT
n=$(dmesg | grep -c -E 'BUG:|Oops:|WARNING:|sleeping function|scheduling while atomic|general protection')
if [ "$n" = 0 ]; then echo "PASS linux-log-clean"; else echo "FAIL linux-log-clean: $n lines"; dmesg | tail -40; rc=1; fi
exit "$rc"
