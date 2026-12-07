#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Copy macOS's own logs out of a system image after a run: launchd's log, system.log, crash reports (.ips, the system's
# and each user's) and the unified log (tracev3 + uuidtext), and decode the unified log to JSON lines if a decoder is
# available.
#
#   sudo tools/debug/harvest.sh [--clear] [IMAGE] [OUTDIR]
#
# OUTDIR defaults to "macos-logs" in the newest run directory under $BERINGIA_WIN_DIR/runs of instance
# $BERINGIA_INSTANCE (default 0), IMAGE to the disk that run booted (its meta.txt: with BERINGIA_GOLDEN, the run's own
# snapshot or copy; a snapshot gone with a restart of the WSL VM is put together again), else $BERINGIA_DISK. --clear then empties the
# image's unified log, launchd log and crash reports, for an image that is booted again (a per-run copy needs none).
#
# The image is mounted with the linux-apfs-rw driver ($BERINGIA_APFS_KO, or an apfs module already loaded/installed)
# in a private mount namespace, so the mount does not leak into other namespaces (WSL services hold copies of shared
# mounts, which keeps the loop device and the module busy). Refuses to run while a loaded loader (beringia_xnu, or
# another instance's beringia_xnuN) has the image open: XNU writes it. A run's snapshot (scripts/run/disk-copy.sh) is a
# block device and is mounted as it is; a copy is a file, mounted through a loop device. Both go through
# tools/disk/container-mount.sh: a container is read as macOS sees it (its System volume with the Data volume over the
# firmlinks), and --clear writes its Data volume alone, where all of these logs are.
#
# Unified log decoding uses Mandiant's macos-UnifiedLogs (Apache-2.0) "unifiedlog_iterator" from $BERINGIA_UNIFIEDLOG
# (path to the binary). It runs on a Linux scratch copy (much faster than on /mnt/c) and leaves unifiedlog.jsonl.gz
# in OUTDIR, one JSON object per log entry. For example:
#   zcat OUTDIR/unifiedlog.jsonl.gz | jq -c 'select(.process|test("WindowServer")) | [.timestamp,.pid,.message]'
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"

clear=0
if [ "${1:-}" = --clear ]; then
	clear=1
	shift
fi
[ "$(id -u)" = 0 ] || die "run as root (mount)"
# the newest run of this instance (run ids are timestamps; instance 1's end in -i1)
runs=$(beringia_runs)
last=${runs##*$'\n'}
img=${1:-}
if [ -z "$img" ] && [ -n "$last" ] && [ -f "$last/meta.txt" ]; then
	img=$(sed -n 's/^disk=//p' "$last/meta.txt")
fi
[ -n "$img" ] && [ "$img" != "<none>" ] || img=${BERINGIA_DISK:-}
# a run's snapshot is gone after a restart of the WSL VM; its files are not
case $img in
/dev/mapper/beringia-*) [ -e "$img" ] || img=$("$BERINGIA_ROOT/scripts/run/disk-copy.sh" --attach "${img#/dev/mapper/beringia-}") ;;
esac
[ -n "$img" ] && { [ -f "$img" ] || [ -b "$img" ]; } ||
	die "no image ${img:-given, none in the meta.txt of the newest run, no BERINGIA_DISK}"
# Never while XNU may write it: the disk of any loaded loader, compared as a device or a file (not as a path), and the
# disk of a run whose instance is still loaded with that run armed.
beringia_disk_in_use "$img" && die "$img is the disk of a loaded run: end the run first (scripts/run/stop.sh)"
out=${2:-}
rd=$last
[ -z "$out" ] || [ ! -f "$(dirname "$out")/meta.txt" ] || rd=$(cd "$(dirname "$out")" && pwd)
if [ -n "$rd" ] && [ -f "$rd/meta.txt" ]; then
	ri=$(sed -n 's/^instance=\([0-9]*\).*/\1/p' "$rd/meta.txt"); ri=${ri:-0}
	armed=${BERINGIA_WIN_DIR:+$BERINGIA_WIN_DIR/run${ri#0}/armed}
	l=$(beringia_loaded)
	if grep -q "^$ri " <<< "$l" && [ -n "$armed" ] && [ -f "$armed" ] &&
		[ "$(sed -n 's/^run_dir_wsl=//p' "$armed")" = "$rd" ]; then
		die "run $(basename "$rd") of instance $ri is still loaded: end it first (BERINGIA_INSTANCE=$ri scripts/run/stop.sh)"
	fi
fi
if [ -z "$out" ]; then
	[ -n "$last" ] || die "no OUTDIR and no run directory under \$BERINGIA_WIN_DIR/runs"
	out=$last/macos-logs
fi
mkdir -p "$out"
out=$(cd "$out" && pwd)
owner=$(stat -c %U "$(dirname "$out")")

if ! grep -q '^apfs ' /proc/modules; then
	if [ -n "${BERINGIA_APFS_KO:-}" ]; then
		insmod "$BERINGIA_APFS_KO" || grep -q '^apfs ' /proc/modules	# or another instance's harvest loaded it
	else
		modprobe apfs || die "no apfs module: set BERINGIA_APFS_KO to linux-apfs-rw's apfs.ko"
	fi
fi

mkdir -p "$BERINGIA_WORK/tmp"
scratch=$(mktemp -d "$BERINGIA_WORK/tmp/harvest.XXXXXX")
trap 'rm -rf "$scratch" "${decoded:-}"' EXIT
log "copying logs from $img"
unshare -m --propagation private bash -s "$img" "$scratch" "$clear" <<'EOF'
set -euo pipefail
img=$1 dst=$2 clear=$3
mnt=$(mktemp -d) cm=$BERINGIA_ROOT/tools/disk/container-mount.sh
# a file or a snapshot device; a container with its Data volume over the firmlinks, as macOS sees it
if [ "$clear" = 1 ]; then
	"$cm" -o readwrite "$img" "$mnt"
else
	"$cm" -o ro "$img" "$mnt"
fi
trap 'sync; "$cm" -u "$mnt"; rmdir "$mnt"' EXIT
copy() {	# source relative to the volume root, destination
	if [ -e "$mnt/$1" ]; then
		mkdir -p "$2"
		cp -a "$mnt/$1/." "$2/"
	fi
}
copy private/var/log/com.apple.xpc.launchd "$dst/launchd"
for f in system.log install.log; do
	if [ -f "$mnt/private/var/log/$f" ]; then
		cp -a "$mnt/private/var/log/$f" "$dst/"
	fi
done
copy Library/Logs/DiagnosticReports "$dst/DiagnosticReports"
# the user's own crash reports (Finder's and Safari's go to ~/Library/Logs/DiagnosticReports, not /Library's)
for d in "$mnt"/Users/*/Library/Logs/DiagnosticReports; do
	[ -d "$d" ] || continue
	mkdir -p "$dst/DiagnosticReports"
	for f in "$d"/*.ips; do [ -e "$f" ] && cp -a "$f" "$dst/DiagnosticReports/"; done
done
# the unified log reader wants uuidtext and diagnostics merged into one log-archive directory
copy private/var/db/uuidtext "$dst/logarchive"
copy private/var/db/diagnostics "$dst/logarchive"
if [ "$clear" = 1 ]; then
	# the logs, not the structure: logd recreates its files; uuidtext stays (it describes the binaries, not a boot).
	# A missing directory is not an error: the logs were copied above, and aborting here would lose them with $scratch.
	clear_dir() { dir=$1
		shift
		if [ -d "$dir" ]; then
			find "$dir" "$@" || echo "warning: could not empty $dir" >&2
		fi
	}
	clear_dir "$mnt/private/var/db/diagnostics" -type f \( -name '*.tracev3' -o -name '*.timesync' \) -delete
	clear_dir "$mnt/private/var/log/com.apple.xpc.launchd" -type f -name 'launchd.log*' -delete
	clear_dir "$mnt/Library/Logs/DiagnosticReports" -maxdepth 1 -type f -name '*.ips' -delete
	clear_dir "$mnt/Users" -path '*/Library/Logs/DiagnosticReports/*.ips' -delete
	echo "cleared the image's unified log, launchd log and crash reports"
fi
EOF

chown -R "$owner:" "$scratch"
runs=$(dirname "$(dirname "$out")")
store=$(dirname "$runs")/shared/uuidtext
keep_scratch() {
	mkdir -p "$out"
	cp -r --preserve=timestamps "$scratch/." "$out/"
	chown -R "$owner:" "$out" 2>/dev/null || true
}
if ! runuser -u "$owner" -- python3 -I "$BERINGIA_ROOT/tools/archive/logarchive_cas.py" \
	store "$scratch/logarchive" --store "$store" --apply >"$scratch/harvest-cas.txt" 2>&1; then
	log "log archive store failed; keeping the original logarchive in $out"
	keep_scratch
	exit 1
fi

if [ -n "${BERINGIA_UNIFIEDLOG:-}" ] && [ -x "$BERINGIA_UNIFIEDLOG" ]; then
	log "decoding the unified log"
	decoded=$(mktemp -d "$BERINGIA_WORK/tmp/harvest-decoded.XXXXXX")
	chown "$owner:" "$decoded"
	if ! runuser -u "$owner" -- python3 -I "$BERINGIA_ROOT/tools/archive/logarchive_cas.py" \
		assemble "$scratch/logarchive" "$decoded" --store "$store" >>"$scratch/harvest-cas.txt" 2>&1; then
		log "log archive assemble failed; keeping the refs in $out"
		keep_scratch
		exit 1
	fi
	# in the scratch directory: the decoder also writes an issues.jsonl into the current directory
	if (cd "$scratch" && runuser -u "$owner" -- "$BERINGIA_UNIFIEDLOG" -m log-archive -i "$decoded" \
		-o "$scratch/unifiedlog.jsonl" >"$scratch/unifiedlog.stderr" 2>&1); then
		gzip -1 "$scratch/unifiedlog.jsonl"
	else
		log "unifiedlog_iterator failed (see unifiedlog.stderr)"
	fi
	rm -rf "$decoded"
	decoded=
fi
# timestamps only: OUTDIR is often on drvfs (/mnt/c), where owners and modes cannot be kept
cp -r --preserve=timestamps "$scratch/." "$out/"
chown -R "$owner:" "$out" 2>/dev/null || true
ls -la "$out"
