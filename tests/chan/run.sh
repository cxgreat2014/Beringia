#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The console channel through the real host code, without macOS (run as root, with no run active):
#
#   tests/chan/run.sh
#
# Loads beringia_chantest.ko (native/linux/host/chan.c under the name beringia-chan-test, and a stand-in for
# native/macos/kexts/BeringiaChannel as /dev/beringia-chan-guest; tests/chan/kmod), gives both devices to the tree's
# owner, and runs the CLI's channel tests (cargo test -p beringia --test chan, BERINGIA_TEST_CHAN_DEVICE) as that user,
# one at a time (one guest device): beringia-chand on the guest device, the CLI and its multiplexer on the host device.
# Then it prints the device's counters, checks Linux's log, and unloads the module. The check that a listener of
# another uid is refused needs root and the socket path, not the device: cargo test -p beringia --test chan as root
# covers it.
# Before, as the tree's owner: make -C tests/chan/kmod KDIR=$LINUX_KDIR,
# cargo xtask build --release -p beringia-guest-chand, and cargo test -p beringia --test chan --no-run.
set -uo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root"
root=$BERINGIA_ROOT
ko=$root/tests/chan/kmod/beringia_chantest.ko
daemon=${BERINGIA_CHAND_OUT:-$BERINGIA_BUILD/target/release}/beringia-chand
owner=$(stat -c %U "$root")
[ -f "$ko" ] || die "no $ko (make -C tests/chan/kmod KDIR=\$LINUX_KDIR)"
[ -x "$daemon" ] || die "no $daemon (cargo xtask build --release -p beringia-guest-chand)"
# beringia_host exports the same functions once it has the channel
grep -q -E '^beringia_(xnu|host)[0-9]* ' /proc/modules && die "a run is active: the test needs the machine to itself"
grep -q '^beringia_chantest ' /proc/modules && rmmod beringia_chantest

dmesg -C
insmod "$ko" || die "insmod $ko failed"
trap 'rmmod beringia_chantest 2>/dev/null' EXIT
for _ in $(seq 50); do [ -c /dev/beringia-chan-test ] && [ -c /dev/beringia-chan-guest ] && break; sleep 0.1; done
chown "$owner" /dev/beringia-chan-test /dev/beringia-chan-guest
home=$(getent passwd "$owner" | cut -d: -f6)
rc=0
runuser -u "$owner" -- env HOME="$home" PATH="$home/.cargo/bin:$PATH" BERINGIA_TEST_CHAND="$daemon" \
	BERINGIA_TEST_CHAN_DEVICE=/dev/beringia-chan-test,/dev/beringia-chan-guest \
	timeout 900 cargo test -q --manifest-path "$root/Cargo.toml" -p beringia --test chan -- --test-threads=1 --nocapture || rc=1
echo "stats: $(cat /sys/class/misc/beringia-chan-test/stats 2>/dev/null)"
sleep 1
rmmod beringia_chantest || { echo "FAIL rmmod"; rc=1; }
trap - EXIT
n=$(dmesg | grep -c -E 'BUG:|Oops:|WARNING:|sleeping function|scheduling while atomic|general protection')
if [ "$n" = 0 ]; then echo "PASS linux-log-clean"; else echo "FAIL linux-log-clean: $n lines"; dmesg | tail -40; rc=1; fi
exit "$rc"
