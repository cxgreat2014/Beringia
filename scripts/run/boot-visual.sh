#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# One boot's viewer capture: once a second, the live viewer window's client area (tools/debug/boot-visual.ps1,
# via Windows PowerShell) and /dev/beringia-fb (tools/debug/fbshot.py, every second), while a run script
# boots the guest. Output: $BERINGIA_WIN_DIR/boot-visual/<timestamp>/ (cap-*.bmp, captures.log, fb/, run.log,
# and boot-visual.ps1 as executed). The boot UI continuity oracle reads the frames:
# tests/gpu/boot_ui_check.py DIR.
#
#   scripts/run/boot-visual.sh RUNNER [SECONDS]     e.g. ... /home/solar/beringia-work/p1/run-p1.sh 330
#
# RUNNER runs as root from this shell; it must start the viewer (run-p1.sh does). The capture keeps the
# viewer window topmost for its duration (the frames must show the viewer, whatever else is in front).
set -uo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/scripts/lib/env.sh"
runner=${1:?usage: boot-visual.sh RUNNER [SECONDS]}
seconds=${2:-330}
ts=$(date +%Y%m%d-%H%M%S)
out=$BERINGIA_WIN_DIR/boot-visual/$ts
mkdir -p "$out" || exit 1
mkdir -p "$out/viewer" || exit 1
export BERINGIA_VIEWER_DUMP="$out/viewer"
# 4 frames a second pin the display-surface handoff; override with BERINGIA_VIEWER_DUMP_MS.
export BERINGIA_VIEWER_DUMP_MS="${BERINGIA_VIEWER_DUMP_MS:-250}"
win_out=$(wslpath -w "$out")
cp "$root/tools/debug/boot-visual.ps1" "$out/boot-visual.ps1"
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

echo "==> capture $out (viewer 1 s, fb 1 s), runner $runner"
bash "$runner" > "$out/run.log" 2>&1
rc=$?
wait "$cappid"
kill "$fbpid" 2>/dev/null
echo "run rc=$rc; out=$out"
echo "frames: $(ls "$out"/cap-*.bmp 2>/dev/null | wc -l) viewer, $(ls "$out/fb"/*.png 2>/dev/null | wc -l) fb"
exit "$rc"
