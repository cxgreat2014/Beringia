#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The standard display measurements on the Chrome window scripts/run/chrome-demo.sh opens, into the run directory
# (tools/perf/fbperf.sh), each labelled PREFIX-NAME. Run as root while the run goes, or as an experiment action:
#
#   sudo tools/perf/chrome-set.sh [PREFIX]                 PREFIX defaults to "run"; BERINGIA_INSTANCE=N: instance N's
#   sudo scripts/run/chrome-demo.sh URL --do "250:tools/perf/chrome-set.sh before"
#
#   idle            10 s of frames with nothing driven (the menu bar clock is all that should change)
#   cursor          pointer moves between two points on the desktop: input to the cursor's pixels (40 trials)
#   drag            10 s dragging Chrome's window by its tab strip, there and back every 2 s, the pointer moved at 120 Hz
#   scroll          10 s of Page Down, 8 a second, on a long page (Chrome is sent to file:///etc/services first)
#   scroll-latency  Page Down and Page Up in turn: input to the first change of the page (30 trials)
#   menu-latency    a click on Chrome's File menu, then Escape: input to the menu's pixels (20 trials)
#   drag-viewer     the drag again while tools/viewer/beringia-viewer (view-only) presents on WSLg for 12 s: frames
#                   macOS makes and frames the viewer presents (its own count, in perf/viewer-PREFIX.txt), side by
#                   side; skipped without the viewer or WSLg (BERINGIA_PERF_VIEWER=0 skips it too)
#
# Positions are pixels from the top left, where macOS puts its menu bar and chrome-demo.sh's window at any screen size
# (tests/e2e); the desktop points for the cursor are right of the window at 1920x1080. A measurement that fails (every
# latency trial timed out, say) is reported and the set goes on, so Chrome is left where the set leaves it.
#
# BERINGIA_PERF_NO_FLUSH=1: fbperf and the viewer read the framebuffer without flushing its cache lines first. Use it
# when XNU maps the framebuffer write-back for WindowServer (hosted patch 0061 with beringia_fbcache=1): the two views
# are then coherent without the flush, and flushing the whole screen 240 times a second evicts the lines WindowServer
# is working on, which slows what is being measured. With XNU's uncached mappings keep the flush (native/linux/host/fb.c).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
# local.env (BERINGIA_WIN_DIR: the armed run, so its directory) is read here too, not only by fbperf.sh
# shellcheck source=../../scripts/lib/env.sh
. "$root/scripts/lib/env.sh"
p=${1:-run}
nf=()
[ "${BERINGIA_PERF_NO_FLUSH:-0}" = 0 ] || nf=(--no-flush)
perf() {
	local mode=$1
	shift
	"$here/fbperf.sh" "$mode" "${nf[@]}" "$@" || echo "chrome-set: fbperf $mode $* failed; going on" >&2
}
inj() { python3 -I "$root/tools/input/inject.py" "$@"; }
# instance N's devices and run (docs/adr/0009-two-instances.md); fbperf.sh and inject.py take BERINGIA_INSTANCE too
sfx=${BERINGIA_INSTANCE:-0}; sfx=${sfx#0}
read -r W H _ _ < "/sys/class/misc/beringia-fb$sfx/geometry"
at() { awk -v x="$1" -v y="$2" -v w="$W" -v h="$H" 'BEGIN { printf "%.5f %.5f", x / w, y / h }'; }
# two desktop points right of the window (x 22..1222), below the notifications and above the Dock
ax=$((W * 5 / 6)) ay=$((H / 2)) bx=$((W * 5 / 6 + 60)) by=$((H / 2 + 80))

# shellcheck disable=SC2046	# at prints two words
inj move $(at "$ax" "$ay"); sleep 1
perf rate --seconds 10 --label "$p-idle"
# the pointer is at A: the first trial goes to B (a move to where it is changes nothing)
perf latency --count 40 --gap 250 --label "$p-cursor" "move:$bx,$by" "move:$ax,$ay"
perf drag 800,72 1100,250 --seconds 10 --label "$p-drag"
sleep 1

# a long page, the keyboard's focus on it
inj key cmd down; inj key l; inj key cmd up; sleep 1
inj text "file:///etc/services"; inj key return; sleep 5
# shellcheck disable=SC2046
inj move $(at 620 600); inj click; sleep 1
perf keys pagedown --key-hz 8 --seconds 10 --label "$p-scroll"
sleep 1
perf latency --count 30 --gap 400 --region 22,140,1200,840 --label "$p-scroll-latency" key:pagedown key:pageup
inj key home; sleep 1

perf latency --count 20 --gap 600 --timeout 3000 --region 110,30,235,310 --label "$p-menu-latency" \
	click:135,14 key:escape
inj key escape
# shellcheck disable=SC2046
inj move $(at "$ax" "$ay")

viewer=$root/tools/viewer/beringia-viewer
arm=${BERINGIA_WIN_DIR:+$BERINGIA_WIN_DIR/run$sfx/armed}
rd=
if [ -n "$arm" ] && [ -f "$arm" ]; then rd=$(sed -n 's/^run_dir_wsl=//p' "$arm"); fi
out=${BERINGIA_PERF_OUT:-${rd:+$rd/perf}}
if [ "${BERINGIA_PERF_VIEWER:-1}" = 0 ] || [ ! -x "$viewer" ] || [ ! -S /mnt/wslg/runtime-dir/wayland-0 ]; then
	echo "chrome-set: no viewer or no WSLg: drag-viewer skipped" >&2
elif [ -z "$out" ]; then
	echo "chrome-set: no armed run and no BERINGIA_PERF_OUT for the viewer's count: drag-viewer skipped" >&2
else
	# the viewer on a Linux CPU that runs no hosted CPU (meta.txt) and is not fbperf's (the last online one); counted
	# with getconf, which, unlike nproc, does not depend on this shell's CPU affinity
	n=$(getconf _NPROCESSORS_ONLN) first=-1 count=0
	if [ -n "$rd" ] && [ -f "$rd/meta.txt" ]; then
		first=$(sed -n 's/^linux_cpu=//p' "$rd/meta.txt") count=$(sed -n 's/^ncpus=//p' "$rd/meta.txt")
		first=${first:--1} count=${count:-0}
	fi
	cpu=-1
	for ((c = n - 2; c >= 0; c--)); do
		if [ "$c" -lt "$first" ] || [ "$c" -ge $((first + count)) ]; then cpu=$c; break; fi
	done
	[ "$cpu" -ge 0 ] || cpu=$((n - 1))
	mkdir -p "$out"
	sleep 1
	env DISPLAY=:0 WAYLAND_DISPLAY=wayland-0 XDG_RUNTIME_DIR=/mnt/wslg/runtime-dir \
		taskset -c "$cpu" "$viewer" --view-only "${nf[@]}" --seconds 12 --title "fbperf $p" > "$out/viewer-$p.txt" 2>&1 &
	vpid=$!
	sleep 1
	perf drag 800,72 1100,250 --seconds 10 --label "$p-drag-viewer"
	wait "$vpid" || true
	cat "$out/viewer-$p.txt"
fi
