#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The Linux end of BeringiaFS for a run (docs/adr/0010-host-filesystem.md): beringia-fsd on the instance's
# /dev/beringia-fs, serving BERINGIA_FS_DRIVES. Run as root, after the host module is loaded (chrome-demo.sh does it
# three seconds after the modules load, as for the network).
#
#   tools/fs/beringia-fs.sh up | down | status
#
# BERINGIA_FS_DRIVES   NAME=PATH entries separated by ";" (PATH a Linux path or a Windows one, C:/x, as wslpath takes
#                      it; ":ro" after it for read-only), e.g. "C=/mnt/c/Users/me/Desktop/scratch"; unset: every
#                      drvfs mount, by its letter (/mnt/c is C). The server serves as the owner of the first drive's
#                      folder, never as root.
# The server ends by itself when the run does (the loader's hangup); down stops it before that. Its log and pid are
# in $BERINGIA_STATE (/run/beringia/ for instance 0).
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root"
fsd=${BERINGIA_FSD_OUT:-$BERINGIA_BUILD/fs}/beringia-fsd-linux
pidf=$BERINGIA_STATE/fsd.pid
logf=$BERINGIA_STATE/fsd.log
mkdir -p "$BERINGIA_STATE"

running() { [ -f "$pidf" ] && kill -0 "$(cat "$pidf")" 2>/dev/null; }

case ${1:-} in
up)
	[ -x "$fsd" ] || die "no $fsd (tools/fs/build.sh)"
	[ -c "$BERINGIA_FS_DEV" ] || die "no $BERINGIA_FS_DEV: is the run's host module loaded?"
	running && die "beringia-fsd already runs (pid $(cat "$pidf"))"
	args=()
	if [ -n "${BERINGIA_FS_DRIVES:-}" ]; then
		IFS=';' read -r -a entries <<< "$BERINGIA_FS_DRIVES"
		for e in "${entries[@]}"; do
			[ -n "$e" ] || continue
			name=${e%%=*} path=${e#*=} ro=
			case $path in *:ro) path=${path%:ro} ro=:ro ;; esac
			case $path in [A-Za-z]:[/\\]*) path=$(wslpath -u "$path") ;; esac
			[ -d "$path" ] || die "drive $name: no folder $path"
			args+=(-d "$name=$path$ro")
		done
	fi
	setsid "$fsd" "${args[@]}" "$BERINGIA_FS_DEV" >> "$logf" 2>&1 < /dev/null &
	echo $! > "$pidf"
	sleep 0.5
	running || die "beringia-fsd did not start: $(tail -3 "$logf")"
	log "beringia-fsd (pid $(cat "$pidf")) on $BERINGIA_FS_DEV: $(grep -c 'drive ' "$logf") drive line(s) in $logf"
	;;
down)
	if running; then
		kill "$(cat "$pidf")"
		log "beringia-fsd stopped"
	fi
	rm -f "$pidf"
	;;
status)
	if running; then echo "beringia-fsd runs (pid $(cat "$pidf"))"; else echo "beringia-fsd does not run"; fi
	cat "/sys/class/misc/$(basename "$BERINGIA_FS_DEV")/stats" 2>/dev/null || true
	tail -5 "$logf" 2>/dev/null || true
	;;
*)
	die "usage: tools/fs/beringia-fs.sh up | down | status"
	;;
esac
