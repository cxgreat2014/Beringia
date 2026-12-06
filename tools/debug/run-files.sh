#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Copy files out of a finished run's disk into its run directory (run as root, after stop.sh).
#
#   tools/debug/run-files.sh RUN_ID PATH...      e.g. run-files.sh 20261129-001500 /var/tmp/org.beringia.fbpaint.log
#
# The disk (scripts/run/disk-copy.sh --attach RUN_ID: the run's snapshot, put together again after a WSL restart, or
# its copy $BERINGIA_WORK/runs/RUN_ID/system.img) is mounted read-only in a private mount namespace (a plain loop mount
# from WSL leaks into other namespaces and keeps the image busy), through tools/disk/container-mount.sh: a container's
# System volume with its Data volume over the firmlinks, as macOS sees it. /var and /tmp are looked up under private/.
# Files land in $BERINGIA_WIN_DIR/runs/RUN_ID/files/ with their path flattened (/var/tmp/x.log -> var_tmp_x.log).
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
[ $# -ge 2 ] || die "usage: $0 RUN_ID PATH..."
run_id=$1; shift
for p in "$@"; do
	case $p in /*) ;; *) die "paths are absolute paths inside the image: $p" ;; esac
	case /$p/ in */../*) die "no .. in paths: $p" ;; esac
done
img=$("$BERINGIA_ROOT/scripts/run/disk-copy.sh" --attach "$run_id") || die "no disk of run $run_id"
out=$BERINGIA_WIN_DIR/runs/$run_id/files
beringia_disk_in_use "$img" && die "run $run_id is still loaded; stop it first"
grep -q '^apfs ' /proc/modules || { if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi; } ||
	grep -q '^apfs ' /proc/modules
mkdir -p "$out"
unshare -m --propagation private bash -c 'set -e; img=$1 out=$2; shift 2
	m=$(mktemp -d); cm=$BERINGIA_ROOT/tools/disk/container-mount.sh
	"$cm" -o ro "$img" "$m"; trap "\"$cm\" -u \"$m\"; rmdir \"$m\"" EXIT
	for p in "$@"; do
		src=$m$p
		case $p in /var/*|/tmp/*|/etc/*) [ -e "$src" ] || src=$m/private$p ;; esac
		name=$(echo "${p#/}" | tr / _)
		if [ -e "$src" ]; then cp -a "$src" "$out/$name" && echo "copied $p"; else echo "missing $p"; fi
	done' _ "$img" "$out" "$@"
