#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build (unless BERINGIA_NO_BUILD=1), load and boot the hosted XNU. Run as root (wsl -u root).
#   scripts/run/boot.sh [seconds-to-watch]
# XNU keeps running after this script returns; scripts/run/stop.sh unloads it and disarms the watchdog.
#
# Required in local.env or the environment:
#   BERINGIA_CARVE='0x20000000:0xc0000000,0x400000000:0x100000000'   the memmap= reservations
# Optional:
#   BERINGIA_RAM=4G                more RAM for XNU, taken from Linux when the modules load and given back when they
#                                  unload: the CMA area (cma= on the Linux command line), else alloc_contig_pages
#                                  (beringia_host.ko ram=, native/linux/host/mem.c; docs/setup/wsl2.md)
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
#   BERINGIA_GOLDEN=PATH           with no BERINGIA_DISK: boot a fresh copy of this image (scripts/run/disk-copy.sh);
#                                  default scripts/lib/env.sh's; empty: no copy
#   BERINGIA_RUN_ID=ID             use this run id (scripts/run/experiment.sh sets it); default: the date and time
#                                  (with -iN for instance N >= 1)
#   BERINGIA_INSTANCE=0|1          one of two instances that share the machine (docs/adr/0009-two-instances.md): its own
#                                  modules, devices, network, locks and watchdog marker, and its share of the memory
#                                  (BERINGIA_CARVE_N, by default half of BERINGIA_CARVE) and of the CPUs (half of
#                                  BERINGIA_NCPUS, from Linux CPU 1 and after instance 0's: BERINGIA_NCPUS_N and
#                                  BERINGIA_LINUX_CPU_N say otherwise). Unset: one run with all of it
#
# One run per instance at a time: boot.sh and stop.sh serialize on the instance's run.lock (/run/beringia/ for instance
# 0, /run/beringia1/ for instance 1), and boot.sh refuses to start while the modules of an earlier run of the instance
# are still loaded (end that run with stop.sh first; it keeps its own evidence), or while another instance uses some of
# the same memory or CPUs. Every distribution of the WSL VM shares one kernel and its carve-outs but has its own
# /run, so with BERINGIA_WIN_DIR a run also holds the directory $BERINGIA_WIN_DIR/run.lock (instance 1: run1.lock),
# taken atomically with mkdir, from here until stop.sh.
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
[ -n "${BERINGIA_CARVE:-}${BERINGIA_RUN_CARVE:-}" ] || die "set BERINGIA_CARVE to the memmap= reservations (docs/setup/wsl2.md)"
[ -n "$BERINGIA_RUN_CARVE" ] || die "BERINGIA_CARVE=$BERINGIA_CARVE cannot be shared by $BERINGIA_INSTANCES instances:" \
	"set BERINGIA_CARVE_0 and BERINGIA_CARVE_1 (docs/adr/0009-two-instances.md)"
secs=${1:-10}

mkdir -p "$BERINGIA_STATE"
exec 9>"$BERINGIA_STATE/run.lock"
flock -w "${BERINGIA_LOCK_WAIT:-600}" 9 || die "another boot.sh or stop.sh holds $BERINGIA_STATE/run.lock"
if beringia_active; then
	die "a run of instance $bi is still active (${BERINGIA_HOST_MOD} or ${BERINGIA_XNU_MOD} is loaded; ${BERINGIA_WIN_RUN:+see $BERINGIA_WIN_RUN/armed, }end it with${BERINGIA_INSTANCE:+ BERINGIA_INSTANCE=$bi} scripts/run/stop.sh)"
fi
run_id=${BERINGIA_RUN_ID:-$(date +%Y%m%d-%H%M%S)${BERINGIA_SFX:+-i$BERINGIA_SFX}}

# Another instance that runs must keep its memory and its CPUs: say so now rather than with a failed claim or a CPU
# shared by two hosted kernels. Checked again under the machine's boot lock below, where it counts.
first=$BERINGIA_RUN_LINUX_CPU count=$BERINGIA_RUN_NCPUS
beringia_check_others "$first" "$count" "$BERINGIA_RUN_CARVE"

# The lock across distributions. It is on the Windows side and survives a reset of the VM, so a lock recorded under
# another boot_id (an earlier boot of the VM, when no module can still be loaded) is stale and taken over.
xlock=
release_xlock() { [ -z "$xlock" ] || rm -rf "$xlock"; }
trap release_xlock EXIT	# until the modules are loaded; from then on the run holds it until stop.sh
if [ -n "${BERINGIA_WIN_DIR:-}" ]; then
	# It must really be the Windows side: an unmounted mount point is an empty local directory, where the evidence
	# would not survive a reset of the VM and the watchdog would never see run/armed. (BERINGIA_WIN_DIR_ANY=1: tests.)
	d=$BERINGIA_WIN_DIR	# it may not exist yet (made below): ask about its nearest existing ancestor
	while [ ! -e "$d" ] && [ "$d" != / ]; do d=$(dirname "$d"); done
	fstype=$(findmnt -n -o FSTYPE -T "$d" 2>/dev/null || true)
	case "$fstype" in
	9p|drvfs|virtiofs) ;;
	*) [ "${BERINGIA_WIN_DIR_ANY:-0}" = 1 ] ||
		die "BERINGIA_WIN_DIR=$BERINGIA_WIN_DIR is on ${fstype:-no} file system, not a Windows (drvfs) mount: is it mounted?" ;;
	esac
	mkdir -p "$BERINGIA_WIN_DIR"
	lockdir=$BERINGIA_WIN_LOCK lockowner=$BERINGIA_WIN_LOCK/owner
	boot_id=$(cat /proc/sys/kernel/random/boot_id)
	if ! mkdir "$lockdir" 2>/dev/null; then
		held=$(tr '\n' ' ' 2>/dev/null < "$lockowner" || true)
		# Stale only when its owner recorded another boot of the VM. No owner file, or one without a boot_id, may be
		# one that another boot.sh is writing right now (it writes a temporary file and renames it): the lock is held.
		if grep -q '^boot_id=' "$lockowner" 2>/dev/null && ! grep -qx "boot_id=$boot_id" "$lockowner"; then
			log "taking over a stale run lock from an earlier boot of the VM ($held)"
			rm -rf "$lockdir"
			mkdir "$lockdir" || die "cannot take $lockdir"
		else
			die "another run holds $lockdir (${held:-no owner recorded}); end it with scripts/run/stop.sh in that distribution, or remove the directory if no distribution runs Beringia"
		fi
	fi
	xlock=$lockdir
	printf 'distro=%s\nrun_id=%s\ninstance=%s\nboot_id=%s\nstarted=%s\n' "$(wsl_distro)" "$run_id" "$bi" "$boot_id" "$(date -Is)" \
		> "$lockowner.tmp"
	mv -f "$lockowner.tmp" "$lockowner"
fi

if [ "${BERINGIA_NO_BUILD:-0}" != 1 ]; then
	# Build as the owner of the tree, never as root: root-owned objects break the next build as the normal user.
	owner=$(stat -c %U "$BERINGIA_ROOT")
	as_owner() { if [ "$owner" != root ]; then runuser -u "$owner" -- "$@"; else "$@"; fi; }
	as_owner make -s -C "$BERINGIA_ROOT/native/linux/host" KDIR="$LINUX_KDIR" || die "building native/linux/host failed"
	as_owner make -s -C "$BERINGIA_ROOT/native/linux/loader" KDIR="$LINUX_KDIR" || die "building native/linux/loader failed"
fi
img=${BERINGIA_KERNEL:-$BERINGIA_BUILD/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped}
[ -f "$img" ] || die "no $img (scripts/xnu/build.sh)"
# per instance: another instance's boot.sh may be installing its own kernel at the same time
fw=/lib/firmware/beringia$BERINGIA_SFX
mkdir -p "$fw"
install -m 0644 "$img" "$fw/kernel"
prep_mark "kernel into /lib/firmware"
ramdisk_param=
if [ -n "${BERINGIA_RAMDISK:-}" ]; then
	[ -f "$BERINGIA_RAMDISK" ] || die "no ramdisk image at $BERINGIA_RAMDISK"
	install -m 0644 "$BERINGIA_RAMDISK" "$fw/ramdisk"
	ramdisk_param="ramdisk=$fw/ramdisk"
fi
disk_param=
if [ -z "${BERINGIA_DISK:-}" ] && [ -n "${BERINGIA_GOLDEN:-}" ]; then
	log "copying the golden image for run $run_id"
	BERINGIA_DISK=$("$BERINGIA_ROOT/scripts/run/disk-copy.sh" "$run_id")
fi
if [ -n "${BERINGIA_DISK:-}" ]; then
	[ -f "$BERINGIA_DISK" ] || [ -b "$BERINGIA_DISK" ] || die "no disk image at $BERINGIA_DISK"
	disk_param="disk=$BERINGIA_DISK"
fi
osk_param=
if [ -n "${BERINGIA_OSK_FILE:-}" ]; then
	[ -f "$BERINGIA_OSK_FILE" ] || die "no DSMOS key file at $BERINGIA_OSK_FILE"
	osk_param="osk=$BERINGIA_OSK_FILE"
fi
fb_param=
[ -z "${BERINGIA_FB+set}" ] || fb_param="fb=$BERINGIA_FB"
# The booter of a Mac names the system's APFS volume group in /chosen, and XNU takes the root volume by it
# (native/linux/loader/boot.c; docs/research/2026-12-12-image-builder-phase0.md, S3). Ours reads it from the disk itself. A disk
# without one system volume in a volume group has none, and neither has a boot from a ramdisk: XNU then takes the root
# device from rd= in the boot arguments.
uuid_param=
boot_uuid=
if [ -n "${BERINGIA_DISK:-}" ] && [ -z "$ramdisk_param" ]; then
	if boot_uuid=$(python3 -I "$BERINGIA_ROOT/tools/disk/apfs-volumes.py" --boot-group "$BERINGIA_DISK" 2>&1); then
		uuid_param="boot_uuid=$boot_uuid"
	else
		log "no boot volume group (${boot_uuid##*: }): the root device is the boot arguments' rd="
		boot_uuid=
	fi
	prep_mark "boot volume group (apfs-volumes.py)"
fi

# The per-run directory on the Windows side: never reused, so one run's evidence is not overwritten by the next.
run_dir=
if [ -n "${BERINGIA_WIN_DIR:-}" ]; then
	run_dir=${BERINGIA_RUNS_DIR:-$BERINGIA_WIN_DIR/runs}/$run_id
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
		echo "instance=$bi${BERINGIA_INSTANCE:+ (of $BERINGIA_INSTANCES)}"
		echo "carve=$BERINGIA_RUN_CARVE"
		echo "ram=${BERINGIA_RUN_RAM:-<none>}"
		echo "boot_args=${BERINGIA_BOOT_ARGS:-<loader default>}"
		echo "ramdisk=${BERINGIA_RAMDISK:-<none>}"
		echo "disk=${BERINGIA_DISK:-<none>}"
		echo "boot_uuid=${boot_uuid:-<none>}"
		echo "golden=${BERINGIA_GOLDEN:-<none>}"
		[ -z "${BERINGIA_NOTE:-}" ] || echo "note=$BERINGIA_NOTE"
		echo "dsmos_key=$([ -n "$osk_param" ] && echo supplied || echo none)"
		echo "fb=${BERINGIA_FB-<loader default>}"
		echo "linux_cpu=$BERINGIA_RUN_LINUX_CPU"
		echo "ncpus=$count"
	} > "$run_dir/meta.txt"
	prep_mark "run directory and meta.txt"
else
	echo "warning: BERINGIA_WIN_DIR is not set: no run directory, and the watchdog is not armed" >&2
fi

# From here to the insmods, one boot.sh at a time on the whole machine, whatever the instance or the distribution (the
# lock is in $BERINGIA_MACHINE_STATE, /mnt/wsl/beringia on WSL2): the check that no other instance has this run's
# CPUs or memory, which then never finds another instance between its two insmods; the saved host settings; the
# kernel log; the VMBus channel moves. Two writes for the same VMBus channel at once can leave one writer waiting for
# good (Linux matches Hyper-V's answers to ModifyChannel by channel, and two answers can complete the same request;
# the other waits uninterruptibly): that held instance 0's boot.sh when both instances booted at once (run
# 20261201-221042).
mkdir -p "$BERINGIA_MACHINE_STATE"
exec 6>"$BERINGIA_MACHINE_STATE/boot.lock"
flock -w "${BERINGIA_LOCK_WAIT:-600}" 6 || die "another boot.sh holds $BERINGIA_MACHINE_STATE/boot.lock"
export BERINGIA_BOOTING=1	# restore_host_settings: this boot.sh holds the boot lock itself
beringia_check_others "$first" "$count" "$BERINGIA_RUN_CARVE"
others_cpus=(${BERINGIA_OTHER_CPUS[@]+"${BERINGIA_OTHER_CPUS[@]}"})

# The host settings changed below are saved once (not again by a second boot without stop.sh, nor by a second instance)
# and put back by the stop.sh of the last instance to stop, both under host-settings.lock.
state=$BERINGIA_MACHINE_STATE
exec 7>"$state/host-settings.lock"
flock -w 60 7 || die "cannot lock $state/host-settings.lock"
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
flock -u 7

# The kernel log is the machine's: cleared only when no other instance is loaded (any distribution: the kernel is
# shared) and none is booting or stopping in this one (its run.lock is held). An instance booting elsewhere has
# written nothing yet: its marker comes under the boot lock this boot.sh holds.
clear_log=1
beringia_others_active && clear_log=0
for ((i = 0; i < BERINGIA_INSTANCES; i++)); do
	[ "$i" != "$bi" ] || continue
	l=/run/beringia${i#0}/run.lock
	[ ! -e "$l" ] || flock -n "$l" true || clear_log=0
done
[ "$clear_log" = 0 ] || dmesg -C
# A marker in the kernel log: the host-side console log holds the whole VM's history (the watchdog copies only this
# run's part into runs/<id>/console.log), and experiment.sh cuts this run's part out of it from here (console-run.log).
echo "$BERINGIA_LOG_PREFIX run $run_id begins" > /dev/kmsg
[ -z "${BERINGIA_TRACE:-}" ] || : > "$BERINGIA_TRACE"

# Arm the watchdog just before the risky part (scripts/run/wsl-watchdog.ps1 reads this; stop.sh removes it). At the
# end of the armed period the watchdog runs stop_script itself: once it stops probing, WSL idles the VM out and would
# kill a still-running XNU (with its disk image mounted read-write) instead of stopping it.
arm=
if [ -n "$run_dir" ]; then
	mkdir -p "$BERINGIA_WIN_RUN"
	arm=$BERINGIA_WIN_RUN/armed
	{
		echo "run_id=$run_id"
		echo "instance=$bi"	# the watchdog runs stop_script with BERINGIA_INSTANCE set to it
		echo "run_dir=$(wslpath -w "$run_dir")"
		echo "run_dir_wsl=$run_dir"
		echo "distro=$(wsl_distro)"	# the watchdog runs stop_script there
		echo "expires=$(( $(date +%s) + ${BERINGIA_WATCH_MINUTES:-60} * 60 ))"
		echo "stop_script=$BERINGIA_ROOT/scripts/run/stop.sh"
	} > "$arm.tmp"
	mv -f "$arm.tmp" "$arm"
	echo "$run_dir" > "$BERINGIA_WIN_RUN/last"
fi
# If loading fails, do not leave a dead run armed for the watchdog to act on later, nor the fail-fast settings on.
# Unload only what this script loaded: a module of that name may be another distribution's run.
loaded_host=0 loaded_xnu=0
load_failed() {
	set +e	# an EXIT trap stops at its first failing command under set -e: the lock must still be released
	[ "$loaded_xnu" = 0 ] || rmmod "$BERINGIA_XNU_MOD" 2>/dev/null || true
	[ "$loaded_host" = 0 ] || rmmod "$BERINGIA_HOST_MOD" 2>/dev/null || true
	[ -z "$arm" ] || [ ! -f "$arm" ] || mv -f "$arm" "$run_dir/armed.load-failed"
	restore_host_settings
	release_xlock
	echo "error: loading the modules failed; watchdog disarmed" >&2
}
trap load_failed EXIT

# Keep Hyper-V's VMBus channels off the CPUs XNU will run on. With 4 hosted CPUs on Linux CPUs 1-4, where Hyper-V had
# bound four of netvsc's channels, eth0 received nothing for the whole run (2026-12-01); moving the channels while XNU
# ran did not revive it, and it recovered once the run ended. The likely cause: a hosted CPU runs the softirqs (NAPI)
# that its channels' interrupts raise only between its stretches in XNU. A channel that cannot be moved is left alone.
# Off the CPUs of every instance that runs, and with BERINGIA_INSTANCE off both instances' CPUs, so
# that the second run's moves do not put channels on the first run's CPUs.
hosted=("$first:$count" "${others_cpus[@]}")
[ -z "${BERINGIA_INSTANCE-}" ] || for ((i = 0; i < BERINGIA_INSTANCES; i++)); do
	hosted+=("$(beringia_instance_cpus "$i")")
done
is_hosted() {
	local h
	for h in "${hosted[@]}"; do [ "$1" -ge "${h%:*}" ] && [ "$1" -lt $((${h%:*} + ${h#*:})) ] && return 0; done
	return 1
}
spares=()
for ((c = 0; c < $(nproc --all); c++)); do
	is_hosted "$c" || spares+=("$c")
done
# Each channel's CPU is read under the boot lock, so a second boot.sh finds the first one's moves done.
moved=0 moves=
for f in /sys/bus/vmbus/devices/*/channels/*/cpu; do
	[ ${#spares[@]} -gt 0 ] && [ -w "$f" ] || continue
	cpu=$(cat "$f")
	is_hosted "$cpu" || continue
	to=${spares[$((moved % ${#spares[@]}))]}
	if echo "$to" > "$f" 2> /dev/null; then
		moved=$((moved + 1))
		dev=${f%/channels/*}
		log "VMBus channel $(basename "$(dirname "$f")") of $(basename "$dev"): CPU $cpu -> $to"
		moves="$moves $(basename "$(dirname "$f")"):$cpu->$to"
	fi
done
[ -z "$run_dir" ] || echo "vmbus_moved=${moves# }" >> "$run_dir/meta.txt"
prep_mark "lock, host settings, watchdog, VMBus channels"

# A regular file left at a device path (an injector's "wb" open while the module was not loaded) shadows the misc
# device devtmpfs would create: every write goes to the file and the run looks deaf (2026-12-04: /dev/beringia-input
# was a 32-byte file, Input stall). Remove anything that is not a character device before the modules register theirs.
for dev in beringia-gpu beringia-fb beringia-input beringia-chan beringia-fs beringia-audio; do
	if [ -e "/dev/$dev$BERINGIA_SFX" ] && [ ! -c "/dev/$dev$BERINGIA_SFX" ]; then
		echo "removing stale non-device /dev/$dev$BERINGIA_SFX"
		rm -f "/dev/$dev$BERINGIA_SFX"
	fi
done

# linux_cpu=/ncpus=: the same placement the loader gets below, so beringia_host can create every AP thread at load
# instead of inside the guest's CPU_START (whose 10 s poll a busy host can miss: native/linux/host/cpu.c, bh_cpu_prepare).
insmod "$BERINGIA_ROOT/native/linux/host/$BERINGIA_HOST_MOD.ko" carve="$BERINGIA_RUN_CARVE" linux_cpu="$first" ncpus="$count" ${BERINGIA_RUN_RAM:+ram="$BERINGIA_RUN_RAM"} \
	${BERINGIA_TRACE:+trace="$BERINGIA_TRACE"}
loaded_host=1
prep_mark "host module (insmod)"
# The devices of the console channel (native/linux/host/chan.c), the remote Metal rings (native/linux/host/gpu.c) and BeringiaFS's server end
# (native/linux/host/fs.c) and the sound (native/linux/host/audio.c), all 0600, and the input (native/linux/host/input.c, 0660) are the
# tree owner's too: tools/beringia/beringia, beringia-gpud (crates/gpud: the rings, and the keyboard and pointer the Windows window
# sends up viewer link v2), beringia-fsd (tools/fs, which opens its device again after a broken stream) and beringia-audiod
# (tools/audio) run as that user, without sudo.
for cdev in "$BERINGIA_CHAN_DEV" "$BERINGIA_GPU_DEV" "$BERINGIA_FS_DEV" "$BERINGIA_AUDIO_DEV" "$BERINGIA_INPUT_DEV"; do
	[ ! -c "$cdev" ] || chown "$(stat -c %u "$BERINGIA_ROOT")" "$cdev"
done
# That user's `beringia` keeps its multiplexer's socket in $XDG_RUNTIME_DIR, else in a directory of the user's in this
# instance's state directory (tools/beringia/beringia, mux_paths), which only root can make: without it a session that
# has no XDG_RUNTIME_DIR (runuser, `wsl -u USER`, a service) has no place for the socket and cannot use the channel.
owner_uid=$(stat -c %u "$BERINGIA_ROOT")
[ "$owner_uid" = 0 ] || install -d -m 0700 -o "$owner_uid" -g "$(stat -c %g "$BERINGIA_ROOT")" "$BERINGIA_STATE/mux-$owner_uid"
# Module parameters are split at spaces unless the value is in double quotes, which must reach the kernel literally.
insmod "$BERINGIA_ROOT/native/linux/loader/$BERINGIA_XNU_MOD.ko" kernel="$fw/kernel" linux_cpu="$first" ncpus="$count" ${ramdisk_param:+"$ramdisk_param"} ${disk_param:+"$disk_param"} ${osk_param:+"$osk_param"} \
	${fb_param:+"$fb_param"} ${uuid_param:+"$uuid_param"} ${BERINGIA_BOOT_ARGS:+"boot_args=\"$BERINGIA_BOOT_ARGS\""}
loaded_xnu=1
prep_mark "loader module (insmod): XNU starts"
trap - EXIT
flock -u 9	# the loaded modules now mark the run as active; stop.sh may take the lock
flock -u 6	# and another instance's boot.sh may go on: both modules are in, with their parameters
unset BERINGIA_BOOTING
sleep "$secs"
dmesg | grep -E "$BERINGIA_LOG_PREFIX|BUG:|Oops:|RIP:|WARNING:|rcu:|watchdog:" | tail -200
[ -z "$run_dir" ] || { dmesg > "$run_dir/dmesg.txt"; echo "run $run_id: $run_dir (watchdog armed;${BERINGIA_INSTANCE:+ BERINGIA_INSTANCE=$bi} scripts/run/stop.sh to end)"; }
