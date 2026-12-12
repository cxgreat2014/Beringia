#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# World-switch self-test (ROADMAP M1): run beringia_host.ko's foreign test kernel; no XNU needed. Run as root.
#   scripts/run/selftest.sh [seconds] [cpus] [spin]
# BERINGIA_NO_BUILD=1      do not build (build as your normal user; root/user builds must not be mixed)
# BERINGIA_SELFTEST_ARGS   extra beringia_host.ko parameters, e.g. 'selftest_sleep=16 selftest_tamper=1'
# BERINGIA_SELFTEST_USER=1 a user process on each of the test's Linux CPUs keeps returning to user mode there all
#                          through the run (tests/host/user_return_check.py): its CPU number must always be right,
#                          and the test's count of returns to user mode that put Linux's MSRs back must be above 0
# BERINGIA_INSTANCE=N      test instance N's host module (beringia_hostN.ko) on its CPUs (from Linux CPU 1 + 4N), e.g.
#                          while the other instance runs
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
secs=${1:-10} ncpu=${2:-2} spin=${3:-50}
[ "${BERINGIA_NO_BUILD:-0}" = 1 ] || make -s -C "$BERINGIA_ROOT/native/linux/host" KDIR="$LINUX_KDIR"
beringia_active && die "instance $bi has a run loaded: end it first, or test another instance (BERINGIA_INSTANCE)"
# As boot.sh does: under the machine's boot lock, refuse CPUs another instance runs on (the test runs on Linux CPUs
# BERINGIA_RUN_LINUX_CPU.., from BERINGIA_LINUX_CPU or the instance's own, not 1.. always as before).
mkdir -p "$BERINGIA_MACHINE_STATE"
exec 6>"$BERINGIA_MACHINE_STATE/boot.lock"
flock -w "${BERINGIA_LOCK_WAIT:-600}" 6 || die "another boot.sh holds $BERINGIA_MACHINE_STATE/boot.lock"
beringia_check_others "$BERINGIA_RUN_LINUX_CPU" "$ncpu"
sysctl -qw kernel.panic_on_oops=0
dmesg -n 7
# the kernel log is the machine's: kept while another instance runs, and this test's lines are read from a marker
mark="$BERINGIA_LOG_PREFIX selftest $$ begins"
beringia_others_active || dmesg -C
echo "$mark" > /dev/kmsg
rc=0
udir=''
if [ "${BERINGIA_SELFTEST_USER:-0}" = 1 ]; then
	udir=$(mktemp -d)
	for c in $(seq "$BERINGIA_RUN_LINUX_CPU" $((BERINGIA_RUN_LINUX_CPU + ncpu - 1))); do
		python3 -I "$BERINGIA_ROOT/tests/host/user_return_check.py" "$c" $((secs + 2)) > "$udir/$c" 2>&1 &
	done
fi
# shellcheck disable=SC2086
insmod "$BERINGIA_ROOT/native/linux/host/$BERINGIA_HOST_MOD.ko" selftest="$secs" selftest_cpus="$ncpu" selftest_spin="$spin" \
	selftest_cpu="$BERINGIA_RUN_LINUX_CPU" \
	${BERINGIA_SELFTEST_ARGS:-} ${BERINGIA_TRACE:+trace=$BERINGIA_TRACE} || rc=$?
flock -u 6	# the test ran during the insmod
since() { dmesg | awk -v m="$mark" 'index($0, m) { on = 1 } on'; }
since | grep -F "$BERINGIA_LOG_PREFIX "
warn=$(since | grep -cE "WARNING|BUG|Oops|lockup|stall|bad value" || true)
rmmod "$BERINGIA_HOST_MOD" 2>/dev/null || true
user=0
if [ -n "$udir" ]; then
	wait
	cat "$udir"/*
	grep -L ' 0 wrong CPU numbers' "$udir"/* | grep -q . && user=1
	grep -q ' 0 wakeups' "$udir"/* && user=1
	put=$(since | grep -cE "put Linux's MSRs back: [1-9]" || true)	# counted, not -q: grep must read all of it (pipefail)
	[ "$put" -gt 0 ] || { echo "user check: no return to user mode put Linux's MSRs back"; user=1; }
	rm -rf "$udir"
fi
echo "insmod rc=$rc, kernel warnings: $warn${udir:+, user check failures: $user}"
[ "$rc" = 0 ] && [ "$warn" = 0 ] && [ "$user" = 0 ]
