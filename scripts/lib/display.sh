# shellcheck shell=bash
# SPDX-License-Identifier: GPL-2.0-only
# Sourced (after scripts/lib/env.sh, as root) by the entries that boot the hosted macOS on the GPU display path and must
# show it: beringia-gpud serves the display ring and a Windows window shows the frames (the boot is never headless).
#
#   display_prereq                 0 when gpud, the dzn ICD and the Windows side (beringia-windows.exe, beringia-relay:
#                                  cargo xtask windows) are there and WSL can start Windows programs; else prints why,
#                                  returns 1
#   display_side_start DIR TAG [WINDOW-OPTION...]    (--view-only for a run nobody is to touch, --fps for a test that
#                                  logs the window's rate each second; crates/windows/README.md)
#                                  in the background: the window (beringia-windows.exe, copied to $BERINGIA_WIN_DIR:
#                                  Windows programs run from a Windows disk), which waits for macOS's first frame and
#                                  plays the sound; gpud (as soon as the loader's /dev/beringia-gpu is there), which
#                                  publishes the frames on viewer link v2 and writes the window's input to the input
#                                  device; beringia-relay in WSLg's system distribution (as soon as gpud's socket is
#                                  there), which copies them into the section the window maps; and the sound's Linux
#                                  end (tools/audio/beringia-audiod, as soon as /dev/beringia-audio is there), which the
#                                  window connects to. Logs DIR/windows-TAG.log, DIR/gpud-TAG.log, DIR/relay-TAG.log,
#                                  DIR/audiod-TAG.log. Call it before scripts/run/boot.sh loads the modules.
#   display_window_start DIR TAG [WINDOW-OPTION...]  the window and the relay alone, for an entry that runs gpud
#   display_window_pid             the window's process here (its WSL interop end): it ends when the window is closed
#   display_side_stop              ends them (after scripts/run/stop.sh): the window is asked to close, so that it
#                                  writes its last line (its frame count, tools/debug/rates.py)
#
# BERINGIA_DESKTOP_BOOT_ARGS is the boot-args of the GPU display path (the remote Metal device first, presents through
# the display ring), the ones tests/acceptance/display-acceptance.sh has run with since 2026-12-05.
: "${BERINGIA_DESKTOP_BOOT_ARGS:=-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_no_coredump=1 beringia_pci=1 beringia_accel=1 amfi_get_out_of_my_way=1 beringia_probe=1 beringia_metal=2 beringia_present=2}"
display_gpud=$BERINGIA_GPUD_OUT/beringia-gpud
display_dzn=$BERINGIA_WORK/gpu/dzn
display_audiod=$BERINGIA_ROOT/tools/audio/beringia-audiod
display_windows=$BERINGIA_BUILD/windows/beringia-windows.exe
display_relay=$BERINGIA_BUILD/windows/beringia-relay
# The Windows directory the window's program is copied to and runs from: BERINGIA_WIN_DIR (a development machine's
# local.env), else the control panel's own %LOCALAPPDATA%\Beringia (docs/control-panel.md), asked of Windows by
# display_find_win_dir (a user's machine has no local.env). One copy per instance: an instance's run never replaces
# the program another instance's window is running.
display_win_dir=${BERINGIA_WIN_DIR:-}
display_windows_win=${display_win_dir:+$display_win_dir/beringia-windows$BERINGIA_SFX.exe}
display_find_win_dir() {
	local d
	if [ -z "$display_win_dir" ]; then
		# from a Windows directory: cmd.exe refuses a WSL one as its current directory
		d=$(cd /mnt/c 2> /dev/null || exit; cmd.exe /d /c 'echo %LOCALAPPDATA%' 2> /dev/null | tr -d '\r')
		case $d in '' | %*) return 1 ;; esac
		d=$(wslpath -u "$d") && [ -n "$d" ] || return 1
		display_win_dir=$d/Beringia
	fi
	mkdir -p "$display_win_dir" || return 1
	display_windows_win=$display_win_dir/beringia-windows$BERINGIA_SFX.exe
}
display_window_pid=''
display_relay_pid=''
display_gpud_pid=''
display_audiod_pid=''

display_prereq() {
	local f
	for f in "$display_gpud" "$display_dzn/dzn_icd.json"; do
		[ -e "$f" ] || { echo "missing GPU prerequisite: $f (scripts/build/artifacts.sh --gate display-acceptance)"; return 1; }
	done
	for f in "$display_windows" "$display_relay"; do
		[ -e "$f" ] || { echo "missing: $f (as the tree's owner: cargo xtask windows)"; return 1; }
	done
	grep -qs '^enabled' /proc/sys/fs/binfmt_misc/WSLInterop* && command -v wslinfo > /dev/null && command -v wsl.exe > /dev/null ||
		{ echo "WSL cannot start Windows programs here (interop, wslinfo, wsl.exe): the desktop's window is one"; return 1; }
	display_find_win_dir || { echo "no Windows directory for the window's program (BERINGIA_WIN_DIR, else %LOCALAPPDATA%\\Beringia)"; return 1; }
	[ -d /mnt/wslg ] || { echo "no /mnt/wslg: the relay runs in WSLg's system distribution"; return 1; }
	return 0
}

# The window and the relay alone (an entry that runs gpud itself: gpu/dxg/scripts/ws-metal-trial.sh); the window's
# options as display_side_start's. BERINGIA_WINDOWS_DUMP (a directory here) and BERINGIA_WINDOWS_DUMP_MS go to the
# window (WSLENV: the directory as a Windows path).
display_window_start() {
	local dir=$1 tag=$2 inst=${BERINGIA_INSTANCE:-0} vm sock
	shift 2
	vm=$(wslinfo --vm-id -n)
	display_find_win_dir || { echo "no Windows directory for the window's program" >&2; return 1; }
	# the window first: it shows that macOS is starting, then its desktop
	cmp -s "$display_windows" "$display_windows_win" || cp "$display_windows" "$display_windows_win" ||
		{ echo "cannot copy the window's program to $display_windows_win" >&2; return 1; }
	( cd "$display_win_dir" || exit 1
	  [ -z "${BERINGIA_WINDOWS_DUMP:-}" ] || export WSLENV=${WSLENV:+$WSLENV:}BERINGIA_WINDOWS_DUMP/p:BERINGIA_WINDOWS_DUMP_MS
	  exec "$display_windows_win" --instance "$inst" --vm "$vm" "$@" < /dev/null
	) > "$dir/windows-$tag.log" 2>&1 &
	display_window_pid=$!
	# the relay, in the distribution that has the DAX mount Windows maps, once a gpud listens (its socket is in
	# /mnt/wslg, which both distributions see; crates/gpud/src/display/link2.rs). It ends when gpud does.
	if [ "$inst" -gt 0 ]; then sock=/mnt/wslg/beringia-vail2-$inst.sock; else sock=/mnt/wslg/beringia-vail2.sock; fi
	( for _ in $(seq 1200); do [ -S "$sock" ] && pgrep -f "beringia-gpud -i $inst " > /dev/null && break; sleep 0.5; done
	  [ -S "$sock" ] || { echo "relay: gpud never listened on $sock"; exit 1; }
	  echo "$(date +%T) beringia-relay --instance $inst"
	  exec wsl.exe -d "$(wsl_distro)" --system -u wslg -- "/mnt/wslg/distro$(readlink -f "$display_relay")" --instance "$inst" --vm "$vm" --connect-timeout 60 < /dev/null
	) >> "$dir/relay-$tag.log" 2>&1 &
	display_relay_pid=$!
}

# gpud's shader cache (display_dzn/cache), the tree owner's, as gpud runs: a gpud that ran as root (a runtime whose
# /opt/beringia was root's, before 66dcbbe) left it root's, and the owner's gpud then failed every device open on it.
display_gpud_cache() {
	local owner=$1 c=$display_dzn/cache
	install -d -o "$owner" -g "$(id -g "$owner")" -m 0700 "$c" || return 1
	[ -z "$(find "$c" ! -user "$owner" -print -quit 2> /dev/null)" ] || chown -R "$owner:$(id -g "$owner")" "$c"
}

display_side_start() {
	local dir=$1 tag=$2 owner xnu=$BERINGIA_XNU_MOD inst=${BERINGIA_INSTANCE:-0}
	shift 2
	owner=$(stat -c %U "$BERINGIA_ROOT")
	display_window_start "$dir" "$tag" "$@" || return 1
	display_gpud_cache "$owner" || echo "warning: gpud's cache $display_dzn/cache is not $owner's" >&2
	( for _ in $(seq 1200); do
		[ -c "$BERINGIA_GPU_DEV" ] && [ -d "/sys/module/$xnu" ] &&
			[ "$(stat -c %U "$BERINGIA_GPU_DEV" 2>/dev/null)" = "$owner" ] && break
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
	# the sound's Linux end: the tree owner's beringia-audiod, on the Linux CPUs no hosted CPU runs on, listening on an
	# AF_VSOCK port of the instance's (47851 + N), which the window connects to
	( if [ ! -x "$display_audiod" ]; then echo "audiod: not built, no sound (make -C tools/audio)"; exit 0; fi
	  for _ in $(seq 1200); do
		[ -c "$BERINGIA_AUDIO_DEV" ] && [ -d "/sys/module/$xnu" ] &&
			[ "$(stat -c %U "$BERINGIA_AUDIO_DEV" 2>/dev/null)" = "$owner" ] && break
		sleep 0.5
	  done
	  [ -d "/sys/module/$xnu" ] || { echo "audiod: no run to play"; exit 0; }
	  first=$(cat "/sys/module/$xnu/parameters/linux_cpu")
	  count=$(cat "/sys/module/$xnu/parameters/ncpus")
	  others=$(seq 0 $(($(nproc) - 1)) | awk -v a="$first" -v b="$((first + count - 1))" '$1 < a || $1 > b' | paste -sd,)
	  exec taskset -c "$others" setpriv --reuid="$owner" --regid="$(id -g "$owner")" --init-groups \
		env HOME="$(getent passwd "$owner" | cut -d: -f6)" USER="$owner" \
		"$display_audiod" --instance "$inst" --listen-vsock "$((47851 + inst))"
	) >> "$dir/audiod-$tag.log" 2>&1 &
	display_audiod_pid=$!
}

display_side_stop() {
	local inst=${BERINGIA_INSTANCE:-0} exe
	[ -z "$display_gpud_pid" ] || kill "$display_gpud_pid" 2>/dev/null || true
	pkill -f "^$display_gpud -i $inst " 2>/dev/null || true
	[ -z "$display_audiod_pid" ] || kill "$display_audiod_pid" 2>/dev/null || true
	pkill -f "^$display_audiod --instance $inst( |$)" 2>/dev/null || true
	# the relay ends when gpud goes (its link closes); its waiter may still be waiting
	[ -z "$display_relay_pid" ] || kill "$display_relay_pid" 2>/dev/null || true
	if [ -n "$display_window_pid" ] && kill -0 "$display_window_pid" 2>/dev/null; then
		# asked to close (WM_CLOSE): it writes its last line; forced after 5 s
		exe=$(basename "$display_windows_win")
		taskkill.exe /IM "$exe" > /dev/null 2>&1 || true
		for _ in $(seq 50); do kill -0 "$display_window_pid" 2>/dev/null || break; sleep 0.1; done
		kill -0 "$display_window_pid" 2>/dev/null && { taskkill.exe /F /IM "$exe" > /dev/null 2>&1 || true; }
		wait "$display_window_pid" 2>/dev/null || true
	fi
	display_gpud_pid='' display_window_pid='' display_relay_pid='' display_audiod_pid=''
}
