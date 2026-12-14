#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Boot the hosted macOS to its desktop and show it: the entry for using it, not a test (as root).
#
#   sudo scripts/run/desktop.sh            boot, open the desktop's window on Windows; runs until that window is closed
#                                          (or Ctrl-C), then shuts macOS down and stops everything it started
#   sudo scripts/run/desktop.sh --stop     end a desktop run from another terminal, the same orderly way
#
# What it boots: a snapshot of the golden image (scripts/lib/env.sh; a warm image, docs/adr/0013-warm-golden.md: the
# account exists and has logged in before), on the GPU display path (scripts/lib/display.sh: the remote Metal device,
# presents through beringia-gpud), with the network up. Three things are written into the snapshot, all parts of
# Beringia that macOS runs: this tree's CPU Metal bundle, its sound card (tools/audio/hal, BeringiaAudio.driver; the
# sound is played on this machine by beringia-audiod, crates/audiod, scripts/lib/display.sh), and beringia-chand, macOS's
# end of the console channel
# (tools/disk/chan-daemon.py: a root LaunchDaemon that runs what this machine's `beringia exec` and `beringia console`
# ask for, reachable only through the channel's device here, which is the tree owner's; the boot's phases are asked
# through it). Nothing of the tests goes in: no probe, no test window, no permission grant, no sshd
# (tests/tools/test_desktop_entry.py). The window (beringia-windows.exe, crates/windows) is an ordinary Windows window:
# the desktop scaled to fit, its rate in the title; it takes the keyboard and the pointer (the Windows key is Command
# while it has the focus, Alt is Option) and plays the sound. The account is beringia, password beringia.
#
# The acceptance test of this path is tests/acceptance/display-acceptance.sh (it adds its probes); the application test is
# tests/e2e/chrome-desktop.sh. Before the first run: the golden image (tools/disk/warm-golden.sh), the modules
# (make -C host, -C loader), the GPU artifacts and the Windows side (scripts/build/artifacts.sh --gate display-acceptance:
# gpud, cargo xtask windows), the channel's daemon (tools/beringia/build.sh), the sound card (tools/audio/hal/build.sh)
# and its Linux end (beringia-audiod: cargo xtask build --release; without it the desktop has no sound).
# DESKTOP_SECONDS=N ends the run by itself N seconds after the desktop is reached (for a check of this entry; no window
# need be closed).
#
# "macOS is up" is said when macOS shows it: tools/beringia/phases.py watches the boot (the modules loaded, then what
# macOS's end of the console channel answers: a command runs, WindowServer exists, a user owns the console, the Dock
# and Finder run) and writes each phase to the run's phases.log as it is reached. A boot that has not reached the
# desktop after DESKTOP_BOOT_TIMEOUT seconds (default 600) is ended as failed, with the phase it stopped before.
# BERINGIA_EMIT_PHASES=1 (tools/beringia/runner.py, `beringia start`) also prints the phase lines and the run's id
# ("BERINGIA_RUN <id>") on stdout.
# Evidence of the run, as of any: $BERINGIA_RUNS_DIR/<id>/ (scripts/lib/env.sh), with the macOS logs harvested at the end.
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (sudo, or wsl -u root)"
root=$BERINGIA_ROOT
# shellcheck source=scripts/lib/display.sh
. "$root/scripts/lib/display.sh"
state=$BERINGIA_STATE/desktop.pid

if [ "${1:-}" = --stop ]; then
	[ -f "$state" ] && kill -TERM "$(cat "$state")" 2> /dev/null && { echo "asked the desktop run (pid $(cat "$state")) to end"; exit 0; }
	die "no desktop run of this instance is going"
fi
[ $# = 0 ] || die "usage: $0 [--stop]"
prep_t0=$(date +%s.%N)
beringia_active && die "a run is going: end it first (scripts/run/desktop.sh --stop, or scripts/run/stop.sh)"
why=$(display_prereq) || die "$why"
owner=$(stat -c %U "$root")
runuser -u "$owner" -- python3 -I "$root/tools/build/check_artifacts.py" --gate display-acceptance > /dev/null ||
	die "the GPU artifacts are stale (as $owner: scripts/build/artifacts.sh --gate display-acceptance)"
bundle=$BERINGIA_WORK/gpu/dzn/remote-client/XnuCpuMetal.bundle
[ -d "$bundle" ] || die "no $bundle (scripts/build/artifacts.sh --gate display-acceptance)"
chand=$BERINGIA_BUILD/tools/beringia/beringia-chand
[ -x "$chand" ] || die "no $chand (as $owner: tools/beringia/build.sh)"
sound=$BERINGIA_BUILD/tools/audio/BeringiaAudio.driver
[ -d "$sound" ] || die "no $sound (as $owner: tools/audio/hal/build.sh)"
prep_t1=$(date +%s.%N)

log_dir=$BERINGIA_WORK/desktop/$(date +%Y%m%d-%H%M%S)
mkdir -p "$log_dir" "$BERINGIA_STATE"
# each step of the preparation, until the modules are loaded (prep_mark, scripts/lib/env.sh)
export BERINGIA_PREP_LOG=$log_dir/prep.log
printf '%s start\n%s checks and artifacts\n' "$prep_t0" "$prep_t1" > "$BERINGIA_PREP_LOG"
echo $$ > "$state"
ended=0
finish() {	# the one way out: the network, an orderly shutdown, gpud, the relay and the window, the run's macOS logs
	[ "$ended" = 0 ] || return 0
	ended=1
	trap '' INT TERM
	[ -z "${phases_pid:-}" ] || kill "$phases_pid" 2> /dev/null || true
	log "ending the desktop run"
	# macOS shuts down first, the network after: at the shutdown the Windows shares' daemon unmounts them
	# (tools/net/share-mount.sh), and smbfs waits on a server it can no longer reach (a shutdown stall: umount in smbfs,
	# run 20261213-040812's report). The e2e test has always stopped in this order.
	local t0=$SECONDS
	if beringia_active; then "$root/scripts/run/stop.sh" 2>&1 | tee "$log_dir/stop.log" | sed 's/^/  /'; fi
	echo "stopped in $((SECONDS - t0)) s" >> "$log_dir/stop.log"
	"$root/tools/net/beringia-net.sh" down > "$log_dir/net-down.log" 2>&1 || true
	display_side_stop
	[ -z "${run_dir:-}" ] || "$root/tools/debug/harvest.sh" > "$log_dir/harvest.log" 2>&1 || true
	rm -f "$state"
	[ -z "${run_dir:-}" ] || log "the run's evidence: $run_dir"
}
trap finish EXIT
trap 'exit 130' INT TERM

_desktop_boot_args=$BERINGIA_DESKTOP_BOOT_ARGS
if [ "${BERINGIA_DISPLAY_PATH:-gpu}" = software ]; then
	_desktop_boot_args=${_desktop_boot_args//beringia_metal=2/beringia_metal=0}
	_desktop_boot_args=${_desktop_boot_args//beringia_present=2/beringia_present=0}
fi
if [ "${BERINGIA_BOOT_VERBOSE:-1}" = 0 ]; then
	_desktop_boot_args=$(printf '%s' "$_desktop_boot_args" | sed -E 's/(^| )(-v|debug=0x8|serial=3|startup_debug=1)( |$)/ /g; s/^ +| +$//g; s/  +/ /g')
fi
export BERINGIA_GATE=display-acceptance BERINGIA_BOOT_ARGS=$_desktop_boot_args
# The user's own system disk, when the config names one (tools/beringia/disk.py): booted as it is, not a snapshot.
[ -z "${BERINGIA_SYSTEM_UUID:-}" ] || export BERINGIA_DISK_MODE=device
_desktop_do=()
[ "${BERINGIA_NETWORK_ENABLED:-1}" = 0 ] || _desktop_do=(--do "3:tools/net/beringia-net.sh up")
log "booting the desktop (golden $BERINGIA_GOLDEN); logs in $log_dir"
display_side_start "$log_dir" desktop
prep_mark "display side started"
# The watcher of the boot's phases: as the tree's owner, whose the console channel's device is (scripts/run/boot.sh).
if [ "${BERINGIA_EMIT_PHASES:-0}" = 1 ]; then
	runuser -u "$owner" -- python3 -I "$root/tools/beringia/phases.py" --timeout "${DESKTOP_BOOT_TIMEOUT:-600}" \
		> >(tee "$log_dir/phases.log") 2>&1 &
else
	runuser -u "$owner" -- python3 -I "$root/tools/beringia/phases.py" --timeout "${DESKTOP_BOOT_TIMEOUT:-600}" \
		> "$log_dir/phases.log" 2>&1 &
fi
phases_pid=$!
# No screenshot on a timer (--shots ""): experiment.sh returns once macOS runs and the network is up, and this entry
# takes one when the desktop is reached.
"$root/scripts/run/experiment.sh" --note "desktop" --keep-running --shots "" "${_desktop_do[@]}" \
	--image-patch "python3 -I tools/disk/copy-into.py \"$bundle\" /Library/GPUBundles/XnuCpuMetal.bundle \"\$MNT\" && python3 -I tools/disk/copy-into.py \"$sound\" /Library/Audio/Plug-Ins/HAL/BeringiaAudio.driver \"\$MNT\" && python3 -I tools/disk/chan-daemon.py \"$chand\"" \
	> "$log_dir/experiment.log" 2>&1 || { tail -5 "$log_dir/experiment.log" >&2; die "the boot failed ($log_dir/experiment.log)"; }
run_id=$(sed -n 's/.*experiment \([0-9]\{8\}-[0-9]\{6\}[^ :]*\).*/\1/p' "$log_dir/experiment.log" | head -1)
run_dir=$BERINGIA_RUNS_DIR/$run_id
[ "${BERINGIA_EMIT_PHASES:-0}" != 1 ] || echo "BERINGIA_RUN $run_id"
python3 -I "$root/tools/perf/prep-times.py" "$BERINGIA_PREP_LOG" > "$log_dir/prep-times.txt" 2>&1 || true
cp "$BERINGIA_PREP_LOG" "$log_dir/prep-times.txt" "$run_dir/" 2> /dev/null || true
log "macOS is booting (run $run_id)"

up=0
while :; do
	if [ "$up" = 0 ] && ! kill -0 "$phases_pid" 2> /dev/null; then
		wait "$phases_pid" ||
			die "macOS did not reach the desktop: $(tail -1 "$log_dir/phases.log" | cut -d' ' -f2-) ($log_dir/phases.log)"
		up=1 t0=$(date +%s)
		cp "$log_dir/phases.log" "$run_dir/phases.log" 2> /dev/null || true
		python3 -I "$root/tools/debug/fbshot.py" --series "$run_dir" fb-desktop.png > /dev/null ||
			log "the screenshot of the desktop failed"
		log "macOS is up (run $run_id). Close its window, press Ctrl-C here or run $0 --stop to end it."
		# the user's disk grew (or is larger than the image): macOS's container takes the space (disk.grow_pending)
		[ -z "${BERINGIA_SYSTEM_UUID:-}" ] ||
			runuser -u "$owner" -- python3 -I "$root/tools/beringia/beringia" disk grow > "$log_dir/grow.log" 2>&1 &
	fi
	kill -0 "$display_window_pid" 2> /dev/null || { log "the window was closed"; break; }
	beringia_active || { log "the run ended by itself"; break; }
	beringia_panicked && { log "XNU panicked"; break; }
	if [ "$up" = 1 ] && [ -n "${DESKTOP_SECONDS:-}" ] && [ $(( $(date +%s) - t0 )) -ge "$DESKTOP_SECONDS" ]; then
		log "DESKTOP_SECONDS=$DESKTOP_SECONDS reached"; break
	fi
	sleep 1
done
