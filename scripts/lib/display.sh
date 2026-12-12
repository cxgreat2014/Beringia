# shellcheck shell=bash
# SPDX-License-Identifier: GPL-2.0-only
# Sourced (after scripts/lib/env.sh, as root) by the entries that boot the hosted macOS on the GPU display path and must
# show it: beringia-gpud serves the display ring and a live viewer shows the frames (the boot must never be headless).
#
#   display_prereq                 0 when gpud, the dzn ICD and the viewer are there to start; else prints why, returns 1
#   display_side_start DIR TAG [VIEWER-OPTION...]    (--view-only for a run nobody is to touch; never --fps here:
#                                  the frame-rate badge is an acceptance test's, tests/acceptance/display-acceptance.sh)
#                                  in the background: the viewer (as soon as /dev/beringia-fb is there) and gpud (as soon
#                                  as the loader's /dev/beringia-gpu is there), logs DIR/viewer-TAG.log and
#                                  DIR/gpud-TAG.log; and the sound (tools/audio/beringia-audiod, as soon as
#                                  /dev/beringia-audio is there), log DIR/audiod-TAG.log: to the Windows player
#                                  (beringia-sound.exe, tools/audio/build-windows.sh; log DIR/sound-TAG.log) when it
#                                  is built and WSL can start Windows programs, else on WSLg's PulseAudio, which
#                                  crackles (its RDP sink: docs/superpowers/plans/2026-12-12-sound.md); with neither,
#                                  or audiod not built, the boot goes on without sound. Call it before
#                                  scripts/run/boot.sh loads the modules.
#   display_side_stop              ends them (after scripts/run/stop.sh)
#
# BERINGIA_DESKTOP_BOOT_ARGS is the boot-args of the GPU display path (the remote Metal device first, presents through
# the display ring), the ones tests/acceptance/display-acceptance.sh has run with since 2026-12-05.
: "${BERINGIA_DESKTOP_BOOT_ARGS:=-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_no_coredump=1 beringia_pci=1 beringia_accel=1 amfi_get_out_of_my_way=1 beringia_probe=1 beringia_metal=2 beringia_present=2}"
display_gpud=$BERINGIA_GPUD_OUT/beringia-gpud
display_dzn=$BERINGIA_WORK/gpu/dzn
display_audiod=$BERINGIA_ROOT/tools/audio/beringia-audiod
display_sound_exe=$BERINGIA_BUILD/tools/audio/beringia-sound.exe
display_viewer_pid=''
display_gpud_pid=''
display_audiod_pid=''

display_prereq() {
	local f why
	for f in "$display_gpud" "$display_dzn/dzn_icd.json"; do
		[ -e "$f" ] || { echo "missing GPU prerequisite: $f (scripts/build/artifacts.sh --gate display-acceptance)"; return 1; }
	done
	# shellcheck source=scripts/lib/viewer.sh
	. "$BERINGIA_ROOT/scripts/lib/viewer.sh"
	why=$(viewer_check "$BERINGIA_ROOT") || { echo "viewer: $why"; return 1; }
	return 0
}

display_side_start() {
	local dir=$1 tag=$2 owner xnu=$BERINGIA_XNU_MOD inst=${BERINGIA_INSTANCE:-0}
	shift 2
	owner=$(stat -c %U "$BERINGIA_ROOT")
	( for _ in $(seq 300); do [ -c /dev/beringia-fb ] && break; sleep 1; done
	  [ -c /dev/beringia-fb ] || { echo "viewer: no /dev/beringia-fb appeared" >&2; exit 0; }
	  exec env XDG_RUNTIME_DIR=/mnt/wslg/runtime-dir WAYLAND_DISPLAY=wayland-0 \
		"$BERINGIA_ROOT/tools/viewer/beringia-viewer" --instance "$inst" "$@"
	) > "$dir/viewer-$tag.log" 2>&1 &
	display_viewer_pid=$!
	( for _ in $(seq 1200); do
		[ -c /dev/beringia-gpu ] && [ -d "/sys/module/$xnu" ] &&
			[ "$(stat -c %U /dev/beringia-gpu 2>/dev/null)" = "$owner" ] && break
		sleep 0.5
	  done
	  [ -d "/sys/module/$xnu" ] || { echo "gpud: no run to serve"; exit 1; }
	  first=$(cat "/sys/module/$xnu/parameters/linux_cpu")
	  count=$(cat "/sys/module/$xnu/parameters/ncpus")
	  # gpud on the Linux CPUs that no hosted CPU runs on
	  others=$(seq 0 $(($(nproc) - 1)) | awk -v a="$first" -v b="$((first + count - 1))" '$1 < a || $1 > b' | paste -sd,)
	  echo "$(date +%T) beringia-gpud -i $inst on Linux CPUs $others (hosted: $first-$((first + count - 1)))"
	  exec taskset -c "$others" setpriv --reuid="$owner" --regid="$(id -g "$owner")" --init-groups \
		env HOME="$(getent passwd "$owner" | cut -d: -f6)" USER="$owner" XM2V_STATS=1 \
		"$display_gpud" -i "$inst" /usr/lib/x86_64-linux-gnu/libvulkan.so.1 "$display_dzn/dzn_icd.json" "$display_dzn/cache/m2v"
	) >> "$dir/gpud-$tag.log" 2>&1 &
	display_gpud_pid=$!
	# the sound: the tree owner's player, on the Linux CPUs no hosted CPU runs on, to the Windows player (an AF_VSOCK
	# port of the instance's, 47851 + N) or on WSLg's PulseAudio
	( if [ ! -x "$display_audiod" ]; then echo "audiod: not built, no sound (make -C tools/audio)"; exit 0; fi
	  win=''
	  if [ -f "$display_sound_exe" ] && [ -d "${BERINGIA_WIN_DIR:-}" ] && command -v wslinfo > /dev/null &&
		  grep -qs '^enabled' /proc/sys/fs/binfmt_misc/WSLInterop*; then
		win=$BERINGIA_WIN_DIR/beringia-sound.exe
		# a Windows program runs from a Windows disk; a copy still running (it ends 10 s after its run) is the same file
		cmp -s "$display_sound_exe" "$win" || cp "$display_sound_exe" "$win" ||
			{ echo "audiod: cannot copy the Windows player to $win; WSLg's PulseAudio instead"; win=''; }
	  else
		echo "audiod: no Windows player ($display_sound_exe: tools/audio/build-windows.sh); WSLg's PulseAudio, which crackles"
	  fi
	  if [ -z "$win" ] && [ ! -S /mnt/wslg/PulseServer ]; then echo "audiod: WSLg has no PulseAudio (/mnt/wslg/PulseServer), no sound"; exit 0; fi
	  for _ in $(seq 1200); do
		[ -c "$BERINGIA_AUDIO_DEV" ] && [ -d "/sys/module/$xnu" ] &&
			[ "$(stat -c %U "$BERINGIA_AUDIO_DEV" 2>/dev/null)" = "$owner" ] && break
		sleep 0.5
	  done
	  [ -d "/sys/module/$xnu" ] || { echo "audiod: no run to play"; exit 0; }
	  first=$(cat "/sys/module/$xnu/parameters/linux_cpu")
	  count=$(cat "/sys/module/$xnu/parameters/ncpus")
	  others=$(seq 0 $(($(nproc) - 1)) | awk -v a="$first" -v b="$((first + count - 1))" '$1 < a || $1 > b' | paste -sd,)
	  run_audiod() {
		taskset -c "$others" setpriv --reuid="$owner" --regid="$(id -g "$owner")" --init-groups \
			env HOME="$(getent passwd "$owner" | cut -d: -f6)" USER="$owner" PULSE_SERVER=unix:/mnt/wslg/PulseServer \
			"$display_audiod" --instance "$inst" "$@"
	  }
	  [ -n "$win" ] || { run_audiod; exit; }
	  port=$((47851 + inst))
	  run_audiod --listen-vsock "$port" &
	  audiod=$!
	  # it connects, and again after a break, until audiod has been gone 10 s
	  "$win" --vm "$(wslinfo --vm-id -n)" --port "$port" < /dev/null > "$dir/sound-$tag.log" 2>&1 &
	  trap 'kill $audiod 2> /dev/null' TERM
	  wait $audiod
	) >> "$dir/audiod-$tag.log" 2>&1 &
	display_audiod_pid=$!
}

display_side_stop() {
	[ -z "$display_gpud_pid" ] || kill "$display_gpud_pid" 2>/dev/null || true
	pkill -f "^$display_gpud -i ${BERINGIA_INSTANCE:-0} " 2>/dev/null || true
	[ -z "$display_viewer_pid" ] || { kill "$display_viewer_pid" 2>/dev/null || true; wait "$display_viewer_pid" 2>/dev/null || true; }
	[ -z "$display_audiod_pid" ] || kill "$display_audiod_pid" 2>/dev/null || true
	pkill -f "^$display_audiod --instance ${BERINGIA_INSTANCE:-0}( |$)" 2>/dev/null || true
	display_gpud_pid='' display_viewer_pid='' display_audiod_pid=''
}
