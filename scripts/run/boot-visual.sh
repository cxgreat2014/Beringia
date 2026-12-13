#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# One boot's window capture: once a second, the desktop's window's client area (tools/debug/boot-visual.ps1,
# via Windows PowerShell) and /dev/beringia-fb (tools/debug/fbshot.py, every second), while a run script
# boots the guest. Output: $BERINGIA_WIN_DIR/boot-visual/<timestamp>/: cap-*.png and frames.tsv (the window),
# window/cap-*.png and window/frames.tsv (the window's own dump, BERINGIA_WINDOWS_DUMP), captures.log,
# fb/fb-*.png and fb/frames.tsv (the framebuffer), run.log, and boot-visual.ps1 and shots.cs as executed. The PNGs
# are lossless; a frame with the pixels of the one before is only its frames.tsv line, "=prev"
# (tools/debug/shots.py has the format). The boot UI continuity oracle reads the frames:
# tests/gpu/boot_ui_check.py DIR (or DIR/window).
#
#   scripts/run/boot-visual.sh RUNNER [SECONDS]     e.g. ... tests/acceptance/display-acceptance.sh 330
#
# RUNNER runs as root from this shell; it must start the window (scripts/lib/display.sh; display-acceptance.sh does).
# The capture brings the window to the front once.
set -uo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/scripts/lib/env.sh"
runner=${1:?usage: boot-visual.sh RUNNER [SECONDS]}
seconds=${2:-330}
ts=$(date +%Y%m%d-%H%M%S)
out=$BERINGIA_WIN_DIR/boot-visual/$ts
mkdir -p "$out" || exit 1
mkdir -p "$out/window" || exit 1
# the window's own dump: display_window_start passes these to it (WSLENV, the directory as a Windows path)
export BERINGIA_WINDOWS_DUMP="$out/window"
# 4 frames a second pin the display-surface handoff; override with BERINGIA_WINDOWS_DUMP_MS.
export BERINGIA_WINDOWS_DUMP_MS="${BERINGIA_WINDOWS_DUMP_MS:-250}"
win_out=$(wslpath -w "$out")
cp "$root/tools/debug/boot-visual.ps1" "$root/tools/debug/shots.cs" "$out/"
win_ps1=$(wslpath -w "$out/boot-visual.ps1")
ps=/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe

"$ps" -NoProfile -ExecutionPolicy Bypass -File "$win_ps1" -OutDir "$win_out" \
	-Seconds "$seconds" -IntervalMs 1000 > "$out/capture.log" 2>&1 &
cappid=$!
( for _ in $(seq 600); do [ -c /dev/beringia-fb ] && break; sleep 0.5; done
  if [ -c /dev/beringia-fb ]; then
    timeout "$seconds" python3 -I "$root/tools/debug/fbshot.py" --every 1 "$out/fb" > "$out/fbshot.log" 2>&1
  else
    echo "no /dev/beringia-fb" > "$out/fbshot.log"
  fi ) &
fbpid=$!

echo "==> capture $out (window 1 s, fb 1 s), runner $runner"
bash "$runner" > "$out/run.log" 2>&1
rc=$?
wait "$cappid"
kill "$fbpid" 2>/dev/null
echo "run rc=$rc; out=$out"
frames() {	# frames DIR: frames.tsv's lines less the header, and the PNGs
	local n=0
	[ -f "$1/frames.tsv" ] && n=$(($(wc -l < "$1/frames.tsv") - 1))
	echo "$n ($(ls "$1"/*.png 2>/dev/null | wc -l) files)"
}
echo "frames: window $(frames "$out"), window dump $(frames "$out/window"), fb $(frames "$out/fb")"
exit "$rc"
