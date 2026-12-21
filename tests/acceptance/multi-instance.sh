#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Dynamic multi-instance acceptance test (docs/adr/0019-dynamic-multi-instance.md). Run as root with no active runs:
#
#   sudo tests/acceptance/multi-instance.sh [--instances N] [--no-xnu]
#
# Verifies:
# 1. Multi-instance world-switch selftest (with selftest_msr=1 selftest_tr=1) across N concurrent instances.
# 2. Resident beringia_host.ko + beringia_xnu.ko lifecycle (`beringia host load`, `beringia ps --json`,
#    dynamic `/dev/beringia-ctl` ioctl selftest, `beringia host unload`).
# 3. Unless `--no-xnu` or no XNU kernel image is available: boots N concurrent XNU instances on the single resident
#    module pair, verifies all `/dev/beringia/<id>/{fb,input,chan,gpu,fs,audio}` char devices, `beringia<id>` netdevs,
#    framebuffer geometry, independent stop + slot reuse of instance 1 while other instances continue running, zero
#    CPU/RAM pool leaks after full teardown, and zero Linux kernel BUG/Oops/WARNING lines.
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"

[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
[ -z "$(beringia_loaded)" ] || die "active instance(s) present: end them before running multi-instance acceptance"

N=3
LOW_RAM=256M
WITH_XNU=1
while [ $# -gt 0 ]; do
	case $1 in
	--instances) N=${2:?want count}; shift 2 ;;
	--low-ram) LOW_RAM=${2:?want size}; shift 2 ;;
	--no-xnu) WITH_XNU=0; shift ;;
	-h|--help) sed -n '2,15p' "$0"; exit 0 ;;
	*) die "unknown option: $1" ;;
	esac
done

kernel=$(beringia_kernel)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/beringia-multi-inst.XXXXXX")
cleanup() {
	set +e
	local i
	for ((i = 0; i < N; i++)); do
		if [ -d "/sys/class/beringia/inst$i" ]; then
			BERINGIA_LOCAL_ENV="" BERINGIA_WIN_DIR="" BERINGIA_SHUTDOWN=0 "$BERINGIA_CLI" -i "$i" stop --run >/dev/null 2>&1 || true
		fi
	done
	"$BERINGIA_CLI" host unload >/dev/null 2>&1 || true
	rm -rf "$tmp"
}
trap cleanup EXIT

dmesg -C

log "1. multi-instance world-switch selftest ($N instances x 2 CPUs x 2 s, MSR + TR checks)"
BERINGIA_SELFTEST_ARGS="selftest_msr=1 selftest_tr=1" "$BERINGIA_CLI" selftest --instances "$N" 2 2

log "2. resident host load + dynamic /dev/beringia-ctl ioctl selftest"
"$BERINGIA_CLI" host load
[ -c /dev/beringia-ctl ] || die "missing /dev/beringia-ctl"
before_json=$("$BERINGIA_CLI" ps --json)
"$BERINGIA_CLI" selftest --instances "$N" 2 2
after_st_json=$("$BERINGIA_CLI" ps --json)
[ "$before_json" = "$after_st_json" ] || die "pool state changed after dynamic selftest"

if [ "$WITH_XNU" = 1 ] && [ -f "$kernel" ]; then
	log "3. $N concurrent XNU instances on single resident host+loader ($kernel)"
	export BERINGIA_LOCAL_ENV=""
	export BERINGIA_CONFIG=/nonexistent
	export BERINGIA_NO_BUILD=1
	export BERINGIA_KERNEL="$kernel"
	export BERINGIA_GOLDEN=""
	export BERINGIA_WIN_DIR=""
	export BERINGIA_RUNS_DIR="$tmp/runs"
	export BERINGIA_SHUTDOWN=0
	mkdir -p "$tmp/runs"

	for ((i = 0; i < N; i++)); do
		"$BERINGIA_CLI" -i "$i" boot 1 --cpus 2 --ram 1G --low-ram "$LOW_RAM" >/dev/null
	done
	"$BERINGIA_CLI" ps

	for ((i = 0; i < N; i++)); do
		for dev in fb input chan gpu fs audio; do
			[ -c "/dev/beringia/$i/$dev" ] || die "missing /dev/beringia/$i/$dev"
		done
		ip link show "beringia$i" >/dev/null || die "missing netdev beringia$i"
		[ -r "/sys/class/beringia/beringia${i}-fb/geometry" ] || die "missing fb geometry for instance $i"
	done

	if [ "$N" -ge 2 ]; then
		log "4. independent stop & slot reuse of instance 1"
		"$BERINGIA_CLI" -i 1 stop --run >/dev/null
		[ ! -d /sys/class/beringia/inst1 ] || die "inst1 still exists after stop"
		[ -d /sys/class/beringia/inst0 ] || die "inst0 vanished when stopping inst1"
		"$BERINGIA_CLI" -i 1 boot 1 --cpus 2 --ram 1G --low-ram "$LOW_RAM" >/dev/null
		[ -d /sys/class/beringia/inst1 ] || die "inst1 failed to re-create"
	fi

	for ((i = 0; i < N; i++)); do
		"$BERINGIA_CLI" -i "$i" stop --run >/dev/null
	done

	after_xnu_json=$("$BERINGIA_CLI" ps --json)
	[ "$before_json" = "$after_xnu_json" ] || die "pool leak detected after XNU teardown:\nbefore: $before_json\nafter: $after_xnu_json"
else
	log "3. skipping concurrent XNU boot (--no-xnu or no kernel at $kernel)"
fi

log "5. resident host unload & kernel log check"
"$BERINGIA_CLI" host unload
grep -q '^beringia_' /proc/modules && die "beringia module still loaded after host unload"
warns=$(dmesg | grep -cE "BUG:|Oops:|WARNING:|Call Trace:|sleeping function called from invalid context" || true)
[ "$warns" -eq 0 ] || die "kernel log had $warns warning/bug/oops line(s)"
log "PASS multi-instance acceptance ($N instances, 0 leaks, 0 kernel warnings)"
