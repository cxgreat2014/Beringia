#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# BeringiaFS's Linux side through the real host code, without macOS (run as root, with no run active):
#
#   tests/fs/run.sh [DRVFS_SCRATCH]
#
# Loads beringia_fstest.ko (native/linux/host/fs.c as /dev/beringia-fs-test, and a stand-in for the kext's ring as
# /dev/beringia-fs-guest; tests/fs/kmod), gives both devices to the tree's owner, and runs crates/fsd's protocol tests
# (cargo test -p beringia-fsd --test protocol, BERINGIA_FS_TEST_DEVICE) as that user: once under an ext4 folder, once
# under DRVFS_SCRATCH (a folder on a Windows drive, e.g. /mnt/c/Users/NAME/Desktop/fs-test; made if missing, each test
# makes its own folder inside and removes it). Then it checks that the server, started as root, serves as the
# drives' owner; prints the device's counters; checks Linux's log; unloads the module.
# Before, as the tree's owner: make -C tests/fs/kmod KDIR=$LINUX_KDIR, cargo xtask build --release (the server) and
# cargo test -p beringia-fsd --test protocol --no-run (the tests; root only loads the module and starts them).
set -uo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root"
root=$BERINGIA_ROOT
ko=$root/tests/fs/kmod/beringia_fstest.ko
fsd=$BERINGIA_FSD
owner=$(stat -c %U "$root")
[ -f "$ko" ] || die "no $ko (make -C tests/fs/kmod KDIR=\$LINUX_KDIR)"
[ -x "$fsd" ] || die "no $fsd (cargo xtask build --release)"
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
home=$(getent passwd "$owner" | cut -d: -f6)
t() {	# t LABEL DIR: the protocol tests through the module, as the owner, one at a time (one guest device)
	echo "== $1: $2"
	mkdir -p "$2" && chown "$owner" "$2"
	runuser -u "$owner" -- env HOME="$home" PATH="$home/.cargo/bin:$PATH" BERINGIA_TEST_FSD="$fsd" \
		BERINGIA_FS_TEST_ROOT="$2" BERINGIA_FS_TEST_DEVICE=/dev/beringia-fs-test,/dev/beringia-fs-guest \
		timeout 1200 cargo test -q --manifest-path "$root/Cargo.toml" -p beringia-fsd --test protocol \
		-- --test-threads=1 --nocapture || rc=1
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
