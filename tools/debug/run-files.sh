#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Copy files out of a finished run's disk copy into its run directory (run as root, after stop.sh).
#
#   tools/debug/run-files.sh RUN_ID PATH...      e.g. run-files.sh 20261129-001500 /var/tmp/org.beringia.fbpaint.log
#
# The copy ($BERINGIA_WORK/runs/RUN_ID/system.img) is mounted read-only in a private mount namespace (a plain loop
# mount from WSL leaks into other namespaces and keeps the image busy). /var and /tmp are looked up under private/.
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
img=$BERINGIA_WORK/runs/$run_id/system.img
out=$BERINGIA_WIN_DIR/runs/$run_id/files
[ -f "$img" ] || die "no disk copy $img (pruned?)"
grep -q -E '^beringia_(xnu|host) ' /proc/modules && die "a run is active; stop it first"
grep -q '^apfs ' /proc/modules || { if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi; }
mkdir -p "$out"
unshare -m --propagation private bash -c 'set -e; img=$1 out=$2; shift 2
	m=$(mktemp -d); mount -t apfs -o ro,loop "$img" "$m"; trap "umount \"$m\"; rmdir \"$m\"" EXIT
	for p in "$@"; do
		src=$m$p
		case $p in /var/*|/tmp/*|/etc/*) [ -e "$src" ] || src=$m/private$p ;; esac
		name=$(echo "${p#/}" | tr / _)
		if [ -e "$src" ]; then cp -a "$src" "$out/$name" && echo "copied $p"; else echo "missing $p"; fi
	done' _ "$img" "$out" "$@"
