#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build (unless BERINGIA_NO_BUILD=1), load and boot the hosted XNU. Run as root (wsl -u root).
#   scripts/run/boot.sh [seconds-to-watch]
# XNU keeps running after this script returns; scripts/run/stop.sh unloads it and disarms the watchdog.
#
# Required in local.env or the environment:
#   BERINGIA_CARVE='0x20000000:0xc0000000,0x400000000:0x100000000'   the memmap= reservations
# Optional:
#   BERINGIA_BOOT_ARGS='-v debug=0x8 ...'  XNU boot-args (default: the loader's built-in set)
#   BERINGIA_WIN_DIR=/mnt/c/Users/<you>/xnu-work
#                                  per-run directory runs/<id>/ (meta, trace, dmesg; survives a VM crash) and the
#                                  watchdog's arming marker run/armed (docs/debugging.md, "The watchdog")
#   BERINGIA_WATCH_MINUTES=60      how long the watchdog stays armed for this run
#   BERINGIA_FAILFAST=1            turn RCU stalls / soft lockups into a panic (BERINGIA_STALL_SECS, default 20), so a
#                                  wedged CPU leaves a backtrace in the host-side console log instead of a silent hang
#   BERINGIA_TRACE=PATH            the host module's trace file (default: the run directory's trace.txt)
#   BERINGIA_OSK_FILE=PATH         the DSMOS key from your own Mac, for BeringiaSMC (docs/setup/macos-assets.md)
#   BERINGIA_FB=WIDTHxHEIGHT       the boot framebuffer (default: the loader's, 1280x800; empty for none), shown by
#                                  tools/debug/fbshot.py through /dev/beringia-fb
#   BERINGIA_GOLDEN=PATH           with no BERINGIA_DISK: boot a fresh copy of this image (scripts/run/disk-copy.sh)
#   BERINGIA_RUN_ID=ID             use this run id (scripts/run/experiment.sh sets it); default: the date and time
#
# One run at a time: boot.sh and stop.sh serialize on /run/beringia/run.lock, and boot.sh refuses to start while the
# modules of an earlier run are still loaded (end that run with stop.sh first; it keeps its own evidence).
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
: "${BERINGIA_CARVE:?set BERINGIA_CARVE to the memmap= reservations (docs/setup/wsl2.md)}"
secs=${1:-10}

mkdir -p /run/beringia
exec 9>/run/beringia/run.lock
flock -w "${BERINGIA_LOCK_WAIT:-600}" 9 || die "another boot.sh or stop.sh holds /run/beringia/run.lock"
if grep -q -E '^beringia_(xnu|host) ' /proc/modules; then
	die "a run is still active (the Beringia modules are loaded; ${BERINGIA_WIN_DIR:+see $BERINGIA_WIN_DIR/run/armed, }end it with scripts/run/stop.sh)"
fi
run_id=${BERINGIA_RUN_ID:-$(date +%Y%m%d-%H%M%S)}

if [ "${BERINGIA_NO_BUILD:-0}" != 1 ]; then
	# Build as the owner of the tree, never as root: root-owned objects break the next build as the normal user.
	owner=$(stat -c %U "$BERINGIA_ROOT")
	as_owner() { if [ "$owner" != root ]; then runuser -u "$owner" -- "$@"; else "$@"; fi; }
	as_owner make -s -C "$BERINGIA_ROOT/host" KDIR="$LINUX_KDIR"
	as_owner make -s -C "$BERINGIA_ROOT/loader" KDIR="$LINUX_KDIR"
fi
img=${BERINGIA_KERNEL:-$BERINGIA_BUILD/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped}
[ -f "$img" ] || die "no $img (scripts/xnu/build.sh)"
mkdir -p /lib/firmware/beringia
install -m 0644 "$img" /lib/firmware/beringia/kernel
ramdisk_param=
if [ -n "${BERINGIA_RAMDISK:-}" ]; then
	[ -f "$BERINGIA_RAMDISK" ] || die "no ramdisk image at $BERINGIA_RAMDISK"
	install -m 0644 "$BERINGIA_RAMDISK" /lib/firmware/beringia/ramdisk
	ramdisk_param="ramdisk=/lib/firmware/beringia/ramdisk"
fi
disk_param=
if [ -z "${BERINGIA_DISK:-}" ] && [ -n "${BERINGIA_GOLDEN:-}" ]; then
	log "copying the golden image for run $run_id"
	BERINGIA_DISK=$("$BERINGIA_ROOT/scripts/run/disk-copy.sh" "$run_id")
fi
if [ -n "${BERINGIA_DISK:-}" ]; then
	[ -f "$BERINGIA_DISK" ] || die "no disk image at $BERINGIA_DISK"
	disk_param="disk=$BERINGIA_DISK"
fi
osk_param=
if [ -n "${BERINGIA_OSK_FILE:-}" ]; then
	[ -f "$BERINGIA_OSK_FILE" ] || die "no DSMOS key file at $BERINGIA_OSK_FILE"
	osk_param="osk=$BERINGIA_OSK_FILE"
fi
fb_param=
[ -z "${BERINGIA_FB+set}" ] || fb_param="fb=$BERINGIA_FB"

# The per-run directory on the Windows side: never reused, so one run's evidence is not overwritten by the next.
run_dir=
if [ -n "${BERINGIA_WIN_DIR:-}" ]; then
	run_dir=$BERINGIA_WIN_DIR/runs/$run_id
	mkdir -p "$run_dir" "$BERINGIA_WIN_DIR/run"
	: "${BERINGIA_TRACE:=$run_dir/trace.txt}"
	rev() { git -c safe.directory='*' -C "$1" describe --always --dirty 2>/dev/null || echo unknown; }
	{
		echo "run_id=$run_id"
		echo "date=$(date -Is)"
		echo "host_kernel=$(uname -r)"
		echo "host_cmdline=$(cat /proc/cmdline)"
		echo "beringia_rev=$(rev "$BERINGIA_ROOT")"
		echo "xnu_src=$BERINGIA_XNU_SRC"
		echo "xnu_rev=$(rev "$BERINGIA_XNU_SRC")"
		echo "kernel_sha256=$(sha256sum "$img" | cut -d' ' -f1)"
		echo "carve=$BERINGIA_CARVE"
		echo "boot_args=${BERINGIA_BOOT_ARGS:-<loader default>}"
		echo "ramdisk=${BERINGIA_RAMDISK:-<none>}"
		echo "disk=${BERINGIA_DISK:-<none>}"
		echo "golden=${BERINGIA_GOLDEN:-<none>}"
		[ -z "${BERINGIA_NOTE:-}" ] || echo "note=$BERINGIA_NOTE"
		echo "dsmos_key=$([ -n "$osk_param" ] && echo supplied || echo none)"
		echo "fb=${BERINGIA_FB-<loader default>}"
		echo "linux_cpu=${BERINGIA_LINUX_CPU:-1}"
		echo "ncpus=${BERINGIA_NCPUS:-1}"
	} > "$run_dir/meta.txt"
else
	echo "warning: BERINGIA_WIN_DIR is not set: no run directory, and the watchdog is not armed" >&2
fi

# The host settings changed below are saved once (not again by a second boot without stop.sh) and put back by stop.sh.
state=/run/beringia
mkdir -p "$state"
if [ ! -f "$state/host-settings" ]; then
	{
		for k in kernel.panic_on_oops kernel.softlockup_panic kernel.softlockup_all_cpu_backtrace kernel.panic_on_rcu_stall; do
			echo "sysctl $k $(sysctl -n "$k")"
		done
		echo "rcu_cpu_stall_timeout $(cat /sys/module/rcupdate/parameters/rcu_cpu_stall_timeout)"
		echo "console_loglevel $(cut -f1 /proc/sys/kernel/printk)"
	} > "$state/host-settings.tmp"
	mv -f "$state/host-settings.tmp" "$state/host-settings"
fi
sysctl -qw kernel.panic_on_oops=0
if [ "${BERINGIA_FAILFAST:-1}" = 1 ]; then
	sysctl -qw kernel.softlockup_panic=1 kernel.softlockup_all_cpu_backtrace=1 kernel.panic_on_rcu_stall=1
	echo "${BERINGIA_STALL_SECS:-20}" > /sys/module/rcupdate/parameters/rcu_cpu_stall_timeout
fi
# Console log level 7: Beringia's pr_info lines also reach the console, which the host records
# (.wslconfig wsl2.debugConsoleLogFile) even when the guest is wedged.
dmesg -n 7

dmesg -C
# A marker in the kernel log: the host-side console log the watchdog mirrors into runs/<id>/console.log holds the
# whole VM's history, and experiment.sh cuts this run's part out of it from here (console-run.log).
echo "beringia: run $run_id begins" > /dev/kmsg
[ -z "${BERINGIA_TRACE:-}" ] || : > "$BERINGIA_TRACE"

# Arm the watchdog just before the risky part (scripts/run/wsl-watchdog.ps1 reads this; stop.sh removes it). At the
# end of the armed period the watchdog runs stop_script itself: once it stops probing, WSL idles the VM out and would
# kill a still-running XNU (with its disk image mounted read-write) instead of stopping it.
arm=
if [ -n "$run_dir" ]; then
	arm=$BERINGIA_WIN_DIR/run/armed
	{
		echo "run_id=$run_id"
		echo "run_dir=$(wslpath -w "$run_dir")"
		echo "run_dir_wsl=$run_dir"
		echo "distro=${WSL_DISTRO_NAME:-}"
		echo "expires=$(( $(date +%s) + ${BERINGIA_WATCH_MINUTES:-60} * 60 ))"
		echo "stop_script=$BERINGIA_ROOT/scripts/run/stop.sh"
	} > "$arm.tmp"
	mv -f "$arm.tmp" "$arm"
	echo "$run_dir" > "$BERINGIA_WIN_DIR/run/last"
fi
# If loading fails, do not leave a dead run armed for the watchdog to act on later.
load_failed() {
	rmmod beringia_xnu 2>/dev/null || true
	rmmod beringia_host 2>/dev/null || true
	[ -z "$arm" ] || [ ! -f "$arm" ] || mv -f "$arm" "$run_dir/armed.load-failed"
	echo "error: loading the modules failed; watchdog disarmed" >&2
}
trap load_failed EXIT

insmod "$BERINGIA_ROOT/host/beringia_host.ko" carve="$BERINGIA_CARVE" ${BERINGIA_TRACE:+trace="$BERINGIA_TRACE"}
# Module parameters are split at spaces unless the value is in double quotes, which must reach the kernel literally.
insmod "$BERINGIA_ROOT/loader/beringia_xnu.ko" linux_cpu="${BERINGIA_LINUX_CPU:-1}" ncpus="${BERINGIA_NCPUS:-1}" ${ramdisk_param:+"$ramdisk_param"} ${disk_param:+"$disk_param"} ${osk_param:+"$osk_param"} \
	${fb_param:+"$fb_param"} ${BERINGIA_BOOT_ARGS:+"boot_args=\"$BERINGIA_BOOT_ARGS\""}
trap - EXIT
flock -u 9	# the loaded modules now mark the run as active; stop.sh may take the lock
sleep "$secs"
dmesg | grep -E "beringia|BUG:|Oops:|RIP:|WARNING:|rcu:|watchdog:" | tail -200
[ -z "$run_dir" ] || { dmesg > "$run_dir/dmesg.txt"; echo "run $run_id: $run_dir (watchdog armed; scripts/run/stop.sh to end)"; }
