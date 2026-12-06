#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# iconservicesagent's caches, harvested from a finished run and put into later runs' disk copies. Experimental: it does
# not help yet (Status, below); scripts/run/chrome-demo.sh installs them only with BERINGIA_ICON_CACHES=1.
#
# Every run boots a fresh copy of the golden image, so iconservicesagent renders the icons of every application and
# document type again, on the CPU Metal device: 1.2-1.9 CPUs for minutes after each boot (docs/current-issues.md,
# Performance). What it builds, as found in a finished run's copy (run 20261201-121334: 1335 files, 1.4 GB, still
# growing eight minutes after the boot):
#
#   /Library/Caches/com.apple.iconservices.store              the rendered icons (.isdata files, owned by _iconservices)
#   /private/var/folders/XX/YY/C/com.apple.iconservices       the test account's index of that store (store.index)
#   /private/var/folders/XX/YY/C/com.apple.iconservicesagent  the CPU Metal plugin's shader caches (xnu-cpu-metal-m2v)
#
# XX/YY is named after the account's uid and GeneratedUID, and tools/disk/gui-user.py derives the GeneratedUID from the
# account's name, so the directory is the same in every run.
#
#   sudo tools/disk/icon-caches.sh harvest RUN_ID     after the run: from $BERINGIA_WORK/runs/RUN_ID/system.img
#   tools/disk/icon-caches.sh install MOUNTPOINT      an image patch (as root), e.g. for scripts/run/chrome-demo.sh:
#       BERINGIA_CHROME_EXTRA_PATCH='tools/disk/icon-caches.sh install "$MNT"'
#
# They are kept in $BERINGIA_ICON_CACHES (default $BERINGIA_WORK/icon-caches/$MACOS_BUILD), never in the repository:
# they are what Apple's software made of Apple's icons. A harvest replaces what is kept, so harvest a run that was
# booted with the caches installed (it only adds to them) or one that ran long enough for iconservicesagent to finish.
# install leaves the image alone, and says so, when nothing has been harvested yet.
#
# A harvest mounts the disk through tools/disk/container-mount.sh, so a container image works too: the store and the
# account directories are on its Data volume (where /Library and /private are), and that volume is what install gets as
# the image patch's mount point.
#
# Status (2026-12-02): installing them does not stop the rebuild. With 1727 harvested store files installed and the
# account directory whole, iconservicesagent still used 1.6 CPUs on average (run 20261202-000410), and afterwards the
# store held 1162 files of that run's own: it threw the installed ones away. Most likely the store is only valid with
# the LaunchServices database it was built against (the account's 0/com.apple.LaunchServices.dv, made fresh in every
# run); that is not verified. Next: harvest that database too, or boot a copy of the golden image once and use it as
# the image every run copies.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=../../scripts/lib/env.sh
. "$here/../../scripts/lib/env.sh"

store=Library/Caches/com.apple.iconservices.store
caches=${BERINGIA_ICON_CACHES:-$BERINGIA_WORK/icon-caches/$MACOS_BUILD}

harvest() {
	local run_id=$1 img tmp armed
	[ "$(id -u)" = 0 ] || die "run as root (the caches keep macOS's owners)"
	case $run_id in *[!0-9-]*|'') die "RUN_ID looks like 20261201-121334" ;; esac
	img=$BERINGIA_WORK/runs/$run_id/system.img
	[ -f "$img" ] || die "no disk copy $img (pruned?)"
	# not while XNU still has the copy open: its file system is not consistent on disk until the shutdown
	armed=$(sed -n 's/^run_id=//p' "${BERINGIA_WIN_DIR:-/nonexistent}/run/armed" 2> /dev/null || true)
	[ "$armed" != "$run_id" ] || die "run $run_id is still going; stop it first"
	if [ -r /sys/module/beringia_xnu/parameters/disk ] && [ "$(cat /sys/module/beringia_xnu/parameters/disk)" = "$img" ]; then
		die "run $run_id is still going; stop it first"
	fi
	grep -q '^apfs ' /proc/modules || { if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi; }
	tmp=$caches.new
	rm -rf "$tmp"
	mkdir -p "$tmp"
	# read-only in a private mount namespace (a plain loop mount from WSL leaks into its other namespaces); only
	# directory walks and the caches' own files are read, never the system's (compressed) files
	unshare -m --propagation private bash -c 'set -euo pipefail; img=$1 tmp=$2 store=$3 cm=$4
		m=$(mktemp -d); "$cm" -o ro "$img" "$m"; trap "cd /; \"$cm\" -u \"$m\"; rmdir \"$m\"" EXIT
		cd "$m"
		[ -d "$store" ] || { echo "error: no $store in the copy" >&2; exit 1; }
		set -- "$store"
		for c in private/var/folders/*/*/C; do
			[ -d "$c/com.apple.iconservices" ] || continue
			# the account directories themselves too, empty, so that install makes them with their owners and modes
			set -- "$@" --no-recursion "${c%/*/*}" "${c%/*}"
			for s in 0 C T X; do [ ! -d "${c%/*}/$s" ] || set -- "$@" "${c%/*}/$s"; done
			set -- "$@" --recursion "$c/com.apple.iconservices"
			[ ! -d "$c/com.apple.iconservicesagent" ] || set -- "$@" "$c/com.apple.iconservicesagent"
		done
		tar --numeric-owner -cf - "$@" | tar -C "$tmp" --numeric-owner -xpf -' _ "$img" "$tmp" "$store" \
		"$here/container-mount.sh"
	rm -rf "$caches"
	mv "$tmp" "$caches"
	{
		echo "run=$run_id"
		echo "harvested=$(date -Iseconds)"
		echo "store_files=$(find "$caches/$store" -type f | wc -l)"
		echo "bytes=$(du -sb "$caches" | cut -f1)"
	} > "$caches.txt"
	log "icon caches from run $run_id in $caches: $(sed -n 's/^store_files=//p' "$caches.txt") store files, $(du -sh "$caches" | cut -f1)"
}

install_caches() {
	local mnt=$1
	# a single-volume image, or a container's Data volume (where /private is)
	[ -d "$mnt/System/Library" ] || [ -d "$mnt/private" ] || die "$mnt does not look like a mounted system volume"
	if [ ! -d "$caches/$store" ]; then
		log "icon caches: none in $caches (harvest a finished run first); nothing installed"
		return 0
	fi
	# --no-overwrite-dir: directories the image has (/Library/Caches is 1777 root:admin) keep their owners and modes
	tar -C "$caches" --numeric-owner -cf - Library private |
		tar -C "$mnt" --numeric-owner --no-overwrite-dir -xpf -
	# The account directory must be whole: a finished run has four parts in it (0: the account's own files, among them
	# LaunchServices' database; C: caches; T: temporary files; X). With C alone installed, run 20261201-224452 spent its
	# first five minutes in lsd and trustd with the four hosted CPUs fully busy, and Chrome drew nothing by 250 s; most
	# likely dirhelper makes the parts only with a missing account directory (not verified: that run's image is gone).
	# A harvest from before 2026-12-01 23:00 has C only, so any part missing is made here, owned like C, with the modes
	# a finished run has.
	local c u s mode
	for c in "$caches"/private/var/folders/*/*/C; do
		[ -d "$c" ] || continue
		u=$mnt/${c#"$caches"/}
		u=${u%/C}
		for s in 0:755 C:700 T:700 X:755; do
			mode=${s#*:} s=${s%%:*}
			[ -d "$u/$s" ] || install -d -m "$mode" -o "$(stat -c %u "$c")" -g "$(stat -c %g "$c")" "$u/$s"
		done
	done
	log "icon caches: installed from $caches ($(du -sh "$caches" | cut -f1)$( [ ! -f "$caches.txt" ] || sed -n 's/^run=/, harvested from run /p' "$caches.txt"))"
}

case ${1:-} in
harvest) [ $# = 2 ] || die "usage: $0 harvest RUN_ID"; harvest "$2" ;;
install) [ $# = 2 ] || die "usage: $0 install MOUNTPOINT"; install_caches "$2" ;;
*) die "usage: $0 harvest RUN_ID | install MOUNTPOINT" ;;
esac
