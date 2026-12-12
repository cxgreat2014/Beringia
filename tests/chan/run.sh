#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The console channel through the real host code, without macOS (run as root, with no run active):
#
#   tests/chan/run.sh
#
# Loads beringia_chantest.ko (native/linux/host/chan.c under the name beringia-chan-test, and a stand-in for native/macos/kexts/BeringiaChannel
# as /dev/beringia-chan-guest; tests/chan/kmod), runs tests/chan/loopback.py with beringia-chand on the guest device
# and the CLI on the host device, prints the device's counters, checks Linux's log, and unloads the module.
# Before, as the tree's owner: make -C tests/chan/kmod KDIR=$LINUX_KDIR, and tools/beringia/build.sh --linux.
set -uo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root"
root=$BERINGIA_ROOT
ko=$root/tests/chan/kmod/beringia_chantest.ko
daemon=${BERINGIA_CHAND_OUT:-$BERINGIA_BUILD/tools/beringia}/beringia-chand-linux
[ -f "$ko" ] || die "no $ko (make -C tests/chan/kmod KDIR=\$LINUX_KDIR)"
[ -x "$daemon" ] || die "no $daemon (tools/beringia/build.sh --linux)"
# beringia_host exports the same functions once it has the channel
grep -q -E '^beringia_(xnu|host) ' /proc/modules && die "a run is active: the test needs the machine to itself"
grep -q '^beringia_chantest ' /proc/modules && rmmod beringia_chantest

dmesg -C
insmod "$ko" || die "insmod $ko failed"
trap 'rmmod beringia_chantest 2>/dev/null' EXIT
for _ in $(seq 50); do [ -c /dev/beringia-chan-test ] && [ -c /dev/beringia-chan-guest ] && break; sleep 0.1; done
timeout 900 python3 -I "$root/tests/chan/loopback.py" --daemon "$daemon" \
	--device /dev/beringia-chan-test /dev/beringia-chan-guest
rc=$?
echo "stats: $(cat /sys/class/misc/beringia-chan-test/stats 2>/dev/null)"
sleep 1
rmmod beringia_chantest || { echo "FAIL rmmod"; rc=1; }
trap - EXIT
n=$(dmesg | grep -c -E 'BUG:|Oops:|WARNING:|sleeping function|scheduling while atomic|general protection')
if [ "$n" = 0 ]; then echo "PASS linux-log-clean"; else echo "FAIL linux-log-clean: $n lines"; dmesg | tail -40; rc=1; fi
exit "$rc"
