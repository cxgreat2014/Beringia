#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# End a hosted XNU run: save dmesg into the run directory, unload the modules, put back the host settings boot.sh
# changed, and disarm the watchdog. Run as root. The watchdog also runs it when an armed period expires.
#   scripts/run/stop.sh
# BERINGIA_INSTANCE=N ends instance N's run (docs/adr/0009-two-instances.md); the other instance's goes on.
# It first asks XNU to shut down orderly (module parameter shutdown; BERINGIA_SHUTDOWN=0 skips that and
# BERINGIA_SHUTDOWN_WAIT / BERINGIA_ESTOP_WAIT set the two waits, 60 s and 30 s), then unloads the modules.
# Once rmmod has asked a hosted CPU to stop, its next host call ends its run; one that stays in XNU without a host
# call for recall_secs (beringia_host.ko, default 5) is sent NMIs, which bring it back unless XNU is past its own NMI
# handler's help (docs/debugging.md, "Stopping a run"). If that fails, rmmod waits for its CPU thread forever;
# recover by restarting WSL from Windows: scripts/run/wsl-restart.ps1 -Force (docs/debugging.md).
set -uo pipefail
. "$(dirname "$0")/../lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"

# serialized with boot.sh (which holds the lock only while it loads the modules)
mkdir -p "$BERINGIA_STATE"
exec 9>"$BERINGIA_STATE/run.lock"
flock -w "${BERINGIA_LOCK_WAIT:-600}" 9 || die "another boot.sh or stop.sh holds $BERINGIA_STATE/run.lock"

xnu=$BERINGIA_XNU_MOD host=$BERINGIA_HOST_MOD
loaded() { beringia_active; }
was_loaded=0
loaded && was_loaded=1

arm=${BERINGIA_WIN_RUN:+$BERINGIA_WIN_RUN/armed}
run_dir=
[ -n "$arm" ] && [ -f "$arm" ] && run_dir=$(sed -n 's/^run_dir_wsl=//p' "$arm")
# An expired run is no longer armed but may still be loaded: its directory is in run/last.
if [ -z "$run_dir" ] && [ -n "${BERINGIA_WIN_RUN:-}" ] && [ -f "$BERINGIA_WIN_RUN/last" ] && loaded; then
	run_dir=$(cat "$BERINGIA_WIN_RUN/last")
fi

[ -z "$run_dir" ] || [ ! -d "$run_dir" ] || dmesg > "$run_dir/dmesg-stop.txt"

# An orderly end first: XNU shuts itself down (launchd gets SIGTERM, logd flushes, the disks are unmounted), then it
# halts and the host calls abort. If it does not answer, the kernel's own shutdown path runs; then the VM is freed
# from outside, as before. BERINGIA_SHUTDOWN=0 skips both waits (a known-wedged run).
halted() { [ "$(cat "/sys/module/$xnu/parameters/state" 2>/dev/null)" = halted ]; }
wait_halted() {	# seconds
	local i=0
	while [ "$i" -lt "$1" ]; do
		halted && return 0
		sleep 2
		i=$((i + 2))
	done
	halted
}
# the watchdog's stop timeout is 180 s (scripts/run/wsl-watchdog.ps1): keep both waits inside it
wait1=${BERINGIA_SHUTDOWN_WAIT:-60}
wait2=${BERINGIA_ESTOP_WAIT:-30}
[ "$wait1" -le 120 ] || wait1=120
[ "$wait2" -le 60 ] || wait2=60
# "Shut down and halted" is said only of a halt that followed the request without a panic: a panic also leaves the
# loader's state "halted", and a run that had halted before the request did not shut down on it (run 20261207-124923
# panicked at boot and was reported halted by launchd's path).
if loaded && [ "${BERINGIA_SHUTDOWN:-1}" != 0 ] && [ -w "/sys/module/$xnu/parameters/shutdown" ]; then
	path=
	if halted; then
		path=before
	else
		echo 1 > "/sys/module/$xnu/parameters/shutdown" ||
			echo "could not ask XNU to shut down (ABI mismatch?); unloading as it is" >&2
		if wait_halted "$wait1"; then
			path="launchd's path"
		elif echo escalate > "/sys/module/$xnu/parameters/shutdown" && wait_halted "$wait2"; then
			path="the kernel's path"
		fi
	fi
	if beringia_panicked; then
		echo "XNU panicked: no orderly shutdown (XNU PANIC in this run's kernel log)"
	elif [ "$path" = before ]; then
		echo "XNU had halted before the shutdown request: the run ended itself"
	elif [ -n "$path" ]; then
		echo "XNU shut down and halted ($path)"
	else
		echo "XNU did not halt in time: unloading it as it is" >&2
	fi
fi
# "halted" means XNU made its halt call, not that every hosted CPU has come back. If one has not, rmmod waits for it,
# and a kernel IPI to its Linux CPU (a TLB flush) may never complete, the CPU that sent it spinning with preemption
# off (run 20261201-061639: most likely a forwarded interrupt dropped at the halt left that Linux CPU unable to take
# any; the loader now forwards it, and the host re-delivers anything left in service and recalls a CPU that makes no
# host calls with NMIs). With the
# fail-fast settings on, the RCU stall that follows panics and resets the whole VM. Put them back before unloading:
# if the recall fails too, such a VM is wedged (grace periods stop, rmmod and umount hang) but still there to inspect,
# until the watchdog ends it.
halted && restore_host_settings	# not while another instance runs (env.sh)
rmmod "$xnu" 2>/dev/null
# beringia-gpud holds beringia_host while it has the instance's /dev/beringia-gpu open, and the loader's unload has sent
# it a CLOSE for every ring: end it (its serving processes die with it).
fuser -s -k -TERM "$BERINGIA_GPU_DEV" 2> /dev/null || true
# A program that still has /dev/beringia-fb mapped or /dev/beringia-input open (a viewer) holds beringia_host until
# it notices the framebuffer has gone (within a second): try for a few seconds.
for _ in 1 2 3 4 5 6; do
	rmmod "$host" 2>/dev/null && break
	grep -q "^$host " /proc/modules || break
	sleep 1
done
if loaded; then
	# Keep the run armed: XNU (or the host module) is still in the kernel, and the watchdog must keep watching it.
	die "the modules of instance $bi are still loaded ($(beringia_loaded | awk -v i="$bi" '$1 == i { printf "%s ", $2 }'))" \
		"- the run stays armed; if rmmod keeps failing, restart WSL from Windows (scripts/run/wsl-restart.ps1 -Force)"
fi

# The host settings boot.sh changed (fail-fast panics, RCU stall timeout, console log level).
restore_host_settings
# The run's Windows folders: smbd and this run's password end with the run (the network stays up for the harvest).
"$BERINGIA_ROOT/tools/net/beringia-share.sh" down > /dev/null 2>&1 || echo "tools/net/beringia-share.sh down failed" >&2

if [ -n "$arm" ] && [ -f "$arm" ]; then
	if [ -n "$run_dir" ] && [ -d "$run_dir" ]; then mv -f "$arm" "$run_dir/armed.stopped"; else rm -f "$arm"; fi
	echo "watchdog disarmed${run_dir:+ (run directory $run_dir)}"
fi
[ -z "${BERINGIA_WIN_RUN:-}" ] || rm -f "$BERINGIA_WIN_RUN/last"
# The lock across distributions (boot.sh). It is this run's to release when this script ended a loaded run, or when it
# was taken from this distribution (a boot.sh here cannot be between the lock and insmod: it holds the flock above
# until it has loaded the modules). Otherwise it may belong to a boot.sh in another distribution that has not loaded
# yet, and it stays.
if [ -n "${BERINGIA_WIN_LOCK:-}" ] && [ -d "$BERINGIA_WIN_LOCK" ]; then
	owner=$(sed -n 's/^distro=//p' "$BERINGIA_WIN_LOCK/owner" 2>/dev/null || true)
	me=$(wsl_distro)
	if [ "$was_loaded" = 1 ] || { [ -n "$owner" ] && [ "$owner" = "$me" ]; }; then
		rm -rf "$BERINGIA_WIN_LOCK"
	else
		echo "left $BERINGIA_WIN_LOCK: it belongs to distribution '${owner:-?}', and no run was loaded" >&2
	fi
fi
echo "stopped"
