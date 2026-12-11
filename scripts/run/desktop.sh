#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Boot the hosted macOS to its desktop and show it: the entry for using it, not a test (as root).
#
#   sudo scripts/run/desktop.sh            boot, open the viewer; runs until the viewer's window is closed (or Ctrl-C),
#                                          then shuts macOS down and stops everything it started
#   sudo scripts/run/desktop.sh --stop     end a desktop run from another terminal, the same orderly way
#
# What it boots: a snapshot of the golden image (scripts/lib/env.sh; a warm image, docs/adr/0013-warm-golden.md: the
# account exists and has logged in before), on the GPU display path (scripts/lib/display.sh: the remote Metal device,
# presents through beringia-gpud), with the network up. The only thing written into the snapshot is this tree's CPU
# Metal bundle. Nothing of the tests goes in: no probe, no test window, no permission grant, no sshd
# (tests/tools/test_desktop_entry.py), and the viewer draws nothing of its own on the picture (its frame-rate badge is
# --fps, which this entry does not pass). The viewer takes the keyboard and the pointer: the Windows key is Command,
# Alt is Option. The account is beringia, password beringia.
#
# The acceptance test of this path is scripts/run/p1/run-p1.sh (it adds its probes); the application test is
# tests/e2e/chrome-desktop.sh. Before the first run: the golden image (tools/disk/warm-golden.sh), the modules and the
# viewer (make -C host, -C loader, -C tools/viewer) and the GPU artifacts (scripts/build/artifacts.sh --gate p1-gpu).
# DESKTOP_SECONDS=N ends the run by itself after N seconds (for a check of this entry; no window need be closed).
# Evidence of the run, as of any: $BERINGIA_WIN_DIR/runs/<id>/, with the macOS logs harvested at the end.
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
beringia_active && die "a run is going: end it first (scripts/run/desktop.sh --stop, or scripts/run/stop.sh)"
why=$(display_prereq) || die "$why"
owner=$(stat -c %U "$root")
runuser -u "$owner" -- python3 -I "$root/tools/build/check_artifacts.py" --gate p1-gpu > /dev/null ||
	die "the GPU artifacts are stale (as $owner: scripts/build/artifacts.sh --gate p1-gpu)"
bundle=$BERINGIA_WORK/gpu/dzn/remote-client/XnuCpuMetal.bundle
[ -d "$bundle" ] || die "no $bundle (scripts/build/artifacts.sh --gate p1-gpu)"

log_dir=$BERINGIA_WORK/desktop/$(date +%Y%m%d-%H%M%S)
mkdir -p "$log_dir" "$BERINGIA_STATE"
echo $$ > "$state"
ended=0
finish() {	# the one way out: the network, an orderly shutdown, gpud and the viewer, the run's macOS logs
	[ "$ended" = 0 ] || return 0
	ended=1
	trap '' INT TERM
	log "ending the desktop run"
	"$root/tools/net/beringia-net.sh" down > "$log_dir/net-down.log" 2>&1 || true
	if beringia_active; then "$root/scripts/run/stop.sh" 2>&1 | tee "$log_dir/stop.log" | sed 's/^/  /'; fi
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
export BERINGIA_GATE=p1-gpu BERINGIA_BOOT_ARGS=$_desktop_boot_args
_desktop_do=()
[ "${BERINGIA_NETWORK_ENABLED:-1}" = 0 ] || _desktop_do=(--do "3:tools/net/beringia-net.sh up")
_emit_phase() { [ "${BERINGIA_EMIT_PHASES:-0}" = 1 ] && echo "BERINGIA_PHASE $1 $2" || true; }
log "booting the desktop (golden $BERINGIA_GOLDEN); logs in $log_dir"
_emit_phase modules running
display_side_start "$log_dir" desktop
"$root/scripts/run/experiment.sh" --note "desktop" --keep-running --shots 60 "${_desktop_do[@]}" \
	--image-patch "python3 -I tools/disk/copy-into.py \"$bundle\" /Library/GPUBundles/XnuCpuMetal.bundle" \
	> "$log_dir/experiment.log" 2>&1 || { tail -5 "$log_dir/experiment.log" >&2; die "the boot failed ($log_dir/experiment.log)"; }
run_id=$(sed -n 's/.*experiment \([0-9]\{8\}-[0-9]\{6\}[^ :]*\).*/\1/p' "$log_dir/experiment.log" | head -1)
run_dir=${BERINGIA_RUNS_DIR:-$BERINGIA_WIN_DIR/runs}/$run_id
_emit_phase modules done
_emit_phase kernel done
_emit_phase windowserver done
_emit_phase login done
_emit_phase desktop done
log "macOS is up (run $run_id). Close the viewer's window, press Ctrl-C here or run $0 --stop to end it."

t0=$(date +%s)
while :; do
	kill -0 "$display_viewer_pid" 2> /dev/null || { log "the viewer's window was closed"; break; }
	beringia_active || { log "the run ended by itself"; break; }
	beringia_panicked && { log "XNU panicked"; break; }
	if [ -n "${DESKTOP_SECONDS:-}" ] && [ $(( $(date +%s) - t0 )) -ge "$DESKTOP_SECONDS" ]; then
		log "DESKTOP_SECONDS=$DESKTOP_SECONDS reached"; break
	fi
	sleep 2
done
