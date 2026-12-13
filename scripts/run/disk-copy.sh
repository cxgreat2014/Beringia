#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Make the disk for one run from the golden image, which itself is never booted or written.
#
#   scripts/run/disk-copy.sh RUN_ID            make RUN_ID's disk; prints its path
#   scripts/run/disk-copy.sh --attach RUN_ID   prints the path of RUN_ID's disk, made again from its files if needed
#                                              (a snapshot is gone after a restart of the WSL VM; its files are not)
#
# BERINGIA_GOLDEN (scripts/lib/env.sh) is the golden image; keep it immutable (sudo chattr +i) so nothing can write it.
# It must be a warm image (tools/disk/warm-golden.sh, its .provenance file beside it) of the APFS container
# tools/disk/build-container.sh builds: an image without a Preboot volume (the old
# single-volume one) is refused before any disk is made. XNU no longer hides a plain Preboot directory (the two hosted
# patches that did, 0039 and 0049 before the series was re-exported without them, are gone), and by 0049's header
# such a boot panics in init_featureflags (unverified: the run it cites is gone).
# The disk is one of (BERINGIA_DISK_MODE):
#
#   snapshot  (the default, as root) a device-mapper snapshot of the golden image, made in under a second
#             (docs/adr/0009-two-instances.md): the golden image on a read-only loop device that every run shares, and
#             the run's writes in a sparse file $BERINGIA_WORK/runs/RUN_ID/disk.cow as big as the image, over which a
#             persistent "snapshot" target is /dev/mapper/beringia-RUN_ID. Both loop devices are set to direct I/O (loop_direct
#             below). dm-snapshot is a module of the WSL kernel: the kernel's own where WSL ships its modules
#             (modprobe), else BERINGIA_DM_SNAPSHOT_KO, else the one built in LINUX_KDIR (drivers/md), else
#             scripts/host/dm-snapshot.sh's. Without it, or if the snapshot cannot be made, this falls back to a copy.
#   copy      a sparse copy, $BERINGIA_WORK/runs/RUN_ID/system.img, on the Linux file system (a 40 GiB sparse image
#             with ~30 GiB of data copies in well under a minute there; never under /mnt/c).
#
# At most BERINGIA_KEEP_COPIES disks of each instance (default 2, this one included; docs/adr/0009-two-instances.md)
# exist at a time, not counting those of runs that are loaded (a running instance's disk is never removed): older ones
# are removed before the new one is made, and their runs keep their directory, without the disk. Then at least
# BERINGIA_DISK_FREE_GIB (default 16) GiB must be free on the file system of $BERINGIA_WORK/runs (for a copy, that much
# besides the copy itself), or no disk is made: a snapshot whose copy-on-write file cannot grow is invalidated, and the
# run's disk then fails with I/O errors (a run writes a few GB: 3.6 GB in run 20261201-213950). A run's own logs are then only its own, and an experiment that patches its
# disk (scripts/run/experiment.sh --image-patch) cannot affect the next one.
#
# The space matters on the Windows side. WSL's virtual disk (ext4.vhdx) grows with every copy and does not shrink
# when files are deleted inside it, unless it is sparse (wsl --manage DISTRO --set-sparse true) and the freed blocks
# are trimmed. So after removing old disks this script trims the file system; on a disk that is not sparse that only
# keeps the blocks for reuse. A full Windows drive makes the whole distribution fail with I/O errors.
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"

attach=0
if [ "${1:-}" = --attach ]; then attach=1; shift; fi
run_id=${1:?usage: disk-copy.sh [--attach] RUN_ID}
# device: the user's own system disk, a VHDX beringia.exe attached (scripts/run/desktop.sh sets this mode when the
# config names one, BERINGIA_SYSTEM_PTUUID): booted as it is and its writes kept; nothing is made or pruned.
if [ "${BERINGIA_DISK_MODE:-}" = device ]; then
	: "${BERINGIA_SYSTEM_PTUUID:?device mode needs BERINGIA_SYSTEM_PTUUID (the config key disk.ptuuid)}"
	dev=$(python3 -I "$BERINGIA_ROOT/tools/beringia/disk.py" find "$BERINGIA_SYSTEM_PTUUID") ||
		die "the system disk (partition table $BERINGIA_SYSTEM_PTUUID) is not attached:" \
			"beringia.exe attaches it (wsl --mount --vhd PATH --bare)"
	echo "$dev"
	exit 0
fi
: "${BERINGIA_GOLDEN:?BERINGIA_GOLDEN is empty: no golden image to copy (scripts/lib/env.sh)}"
[ "$attach" = 1 ] || [ -f "$BERINGIA_GOLDEN" ] || die "no golden image at $BERINGIA_GOLDEN"
golden=$(realpath -m "$BERINGIA_GOLDEN")
if [ "$attach" = 0 ]; then
	# A golden image is a warm one: tools/disk/warm-golden.sh writes the provenance file beside the image it seals. A
	# container straight from build-container.sh has none, and a run of it would be a first boot and a first login
	# (docs/research/2026-12-08-first-login-black-screen.md), with no account for the entries to log in to.
	[ -f "$golden.provenance" ] ||
		die "$BERINGIA_GOLDEN is not a warm golden image: no $golden.provenance" \
			"(make it with tools/disk/warm-golden.sh)"
	python3 -I "$BERINGIA_ROOT/tools/disk/apfs-volumes.py" --require preboot "$golden" ||
		die "$BERINGIA_GOLDEN is no golden image: it has no Preboot volume" \
			"(build the container with tools/disk/build-container.sh)"
fi
runs=$BERINGIA_WORK/runs
dir=$runs/$run_id
chunk=32	# sectors of 512 bytes: 16 KiB copied from the image the first time a run writes into it

# The instance a run belongs to, from its id (instance N >= 1's end in -iN).
inst_of() { case $1 in *-i[0-9]) echo "${1##*-i}" ;; *) echo 0 ;; esac; }

has_snapshot_target() { local t; t=$(dmsetup targets 2>/dev/null || true); grep -q '^snapshot ' <<< "$t"; }
have_dm_snapshot() {
	local ko
	[ "$(id -u)" = 0 ] && command -v dmsetup > /dev/null || return 1
	has_snapshot_target && return 0
	# the kernel's own module where WSL ships its modules (Microsoft's kernel does: /lib/modules/<release>)
	modprobe -q dm_snapshot 2>/dev/null || true
	has_snapshot_target && return 0
	for ko in "${BERINGIA_DM_SNAPSHOT_KO:-}" "$LINUX_KDIR/drivers/md/dm-snapshot.ko" \
		"$BERINGIA_WORK/deps/dm-snapshot/dm-snapshot.ko"; do
		[ -n "$ko" ] && [ -f "$ko" ] || continue
		insmod "$ko" 2>/dev/null || true
		has_snapshot_target && return 0
	done
	return 1
}

# Detach the read-only loop devices of golden images (this one, and those the kept snapshots were made of) that no
# snapshot uses any more, e.g. after the golden image was replaced. A loop still mounted is only marked to go away.
golden_loops_gc() {
	local goldens t l ro back mm
	goldens=$( { echo "$golden"; sed -n 's/^golden=//p' "$runs"/*/disk.table 2>/dev/null; } | sort -u)
	t=$(dmsetup table 2>/dev/null || true)
	while read -r l ro back; do
		[ "$ro" = 1 ] && [ -b "$l" ] || continue
		grep -qxF "${back% (deleted)}" <<< "$goldens" || continue
		mm=$(lsblk -dn -o MAJ:MIN "$l" 2>/dev/null | tr -d ' ')
		[ -n "$mm" ] && ! grep -q " $mm " <<< "$t" || continue
		losetup -d "$l" 2>/dev/null && echo "disk-copy: detached $l (${back}), no snapshot uses it" >&2
	done < <(losetup -n -O NAME,RO,BACK-FILE 2>/dev/null || true)
	return 0
}

# Direct I/O on loop device $1: what a run reads and writes goes to the file past Linux's page cache, as the loader's
# own reads and writes of the snapshot do (native/linux/host/main.c, bh_disk_open). macOS caches what it reads; a copy of the same
# blocks in Linux only takes the host's memory. Where the file system cannot, the run goes on and this says so.
loop_direct() {
	losetup --direct-io=on "$1" 2>/dev/null || true
	[ "$(losetup -n -O DIO "$1" 2>/dev/null | tr -d ' ')" = 1 ] ||
		echo "disk-copy: no direct I/O on $1: Linux caches what the run reads from it" >&2
}

# The read-only loop device of the golden image, shared by every snapshot (made if there is none).
golden_loop() {
	local l
	l=$(losetup -n -O NAME,RO -j "$golden" 2>/dev/null | awk '$2 == 1 { print $1; exit }')
	[ -n "$l" ] || l=$(losetup -f --show -r "$golden")
	loop_direct "$l"
	printf '%s\n' "$l"
}

# Put the snapshot of run directory $1 together: its copy-on-write file's loop device (one of its own) and the target.
snapshot_up() {
	local d=$1 name size gl cl made=0
	name=beringia-$(basename "$d")
	if ! dmsetup info "$name" > /dev/null 2>&1; then
		size=$(stat -c %s "$golden")
		gl=$(golden_loop)
		cl=$(losetup -n -O NAME -j "$d/disk.cow" 2>/dev/null | head -1)
		[ -n "$cl" ] || cl=$(losetup -f --show "$d/disk.cow")
		loop_direct "$cl"
		# persistent (P): the exceptions are kept in the file, so the snapshot can be made again after a restart
		# no udev sync: where udev does not answer, dmsetup would wait for it for good; mknodes makes the node
		if ! timeout 60 dmsetup create --noudevsync "$name" --table "0 $((size / 512)) snapshot $gl $cl P $chunk"; then
			losetup -d "$cl" 2>/dev/null || true
			return 1
		fi
		made=1
		echo "golden=$golden" > "$d/disk.table"
		echo "table=0 $((size / 512)) snapshot <golden> <cow> P $chunk" >> "$d/disk.table"
	fi
	dmsetup mknodes "$name" > /dev/null 2>&1 || true
	if [ ! -b "/dev/mapper/$name" ]; then
		# no node to give the loader: take down what was made, so that no device and loop stay behind the fallback
		if [ "$made" = 1 ]; then
			timeout 60 dmsetup remove --noudevsync "$name" 2>/dev/null || true
			losetup -d "$cl" 2>/dev/null || true
		fi
		return 1
	fi
	printf '/dev/mapper/%s\n' "$name"
}

# Take down and delete the disk of run directory $1 (snapshot or copy), unless a loaded run uses it.
remove_disk() {
	local d=$1 name l f
	name=beringia-$(basename "$d")
	if [ -f "$d/disk.cow" ]; then
		[ ! -e "/dev/mapper/$name" ] || ! beringia_disk_in_use "/dev/mapper/$name" || return 0
		if dmsetup info "$name" > /dev/null 2>&1; then
			timeout 60 dmsetup remove --noudevsync "$name" 2>/dev/null ||
				{ echo "disk-copy: $name is busy, kept" >&2; return 0; }
		fi
		for l in $(losetup -n -O NAME -j "$d/disk.cow" 2>/dev/null); do losetup -d "$l" 2>/dev/null || true; done
		rm -f "$d/disk.cow" "$d/disk.table"
		removed=1
	fi
	for f in "$d/system.img" "$d/system.img.tmp"; do
		[ -e "$f" ] && [ "$(realpath "$f")" != "$golden" ] || continue
		beringia_disk_in_use "$f" && continue
		rm -f "$f" && removed=1
	done
	return 0
}

if [ "$attach" = 1 ]; then
	if [ -f "$dir/disk.cow" ]; then
		# over the image it was made of (chrome-demo.sh boots another golden image than local.env's)
		g=$(sed -n 's/^golden=//p' "$dir/disk.table" 2>/dev/null)
		[ -z "$g" ] || golden=$g
		[ -f "$golden" ] || die "no $golden, the image the snapshot of $run_id was made of"
		have_dm_snapshot || die "no dm-snapshot module to put the snapshot of $run_id together"
		snapshot_up "$dir" || die "cannot put the snapshot of $run_id together"
	elif [ -f "$dir/system.img" ]; then
		echo "$dir/system.img"
	else
		die "run $run_id has no disk any more (pruned?)"
	fi
	exit 0
fi

[ ! -e "$dir/system.img" ] && [ ! -e "$dir/disk.cow" ] || die "$dir has a disk already"
keep=${BERINGIA_KEEP_COPIES:-2}
[ "$keep" -ge 1 ] || die "BERINGIA_KEEP_COPIES must be 1 or more"
removed=0
# This instance's disks only (the other instance's last one may still be waiting for its harvest), oldest first by
# modification time (run ids need not sort by date); never the golden image itself, never a disk a loaded run uses
# (counted as kept).
me=$(inst_of "$run_id")
mapfile -t olds < <(find "$runs" -mindepth 2 -maxdepth 2 \( -name system.img -o -name system.img.tmp -o -name disk.cow \) \
	-printf '%T@ %h\n' 2>/dev/null | sort -k2,2 -u | sort -n | cut -d' ' -f2)
live=()
for d in "${olds[@]}"; do
	[ "$(inst_of "$(basename "$d")")" = "$me" ] || continue
	if [ -e "/dev/mapper/beringia-$(basename "$d")" ] && beringia_disk_in_use "/dev/mapper/beringia-$(basename "$d")"; then
		continue
	fi
	[ ! -e "$d/system.img" ] || ! beringia_disk_in_use "$d/system.img" || continue
	live+=("$d")
done
n=$(( ${#live[@]} - (keep - 1) ))
for ((i = 0; i < n; i++)); do remove_disk "${live[$i]}"; done
if [ "$removed" = 1 ] && [ "$(id -u)" = 0 ]; then
	sync -f "$runs"	# ext4 frees the blocks at the journal commit: before that, fstrim skips them
	fstrim "$(df --output=target "$runs" | tail -1)" 2>/dev/null || true
fi

mode=${BERINGIA_DISK_MODE:-snapshot}
floor=$(( ${BERINGIA_DISK_FREE_GIB:-16} << 30 ))
avail=$(df --output=avail -B1 "$runs" 2>/dev/null | tail -1 | tr -d ' ')
need=$floor
[ "$mode" != copy ] || need=$((floor + $(du -B1 "$golden" | cut -f1)))
[ -z "$avail" ] || [ "$avail" -ge "$need" ] ||
	die "only $((avail >> 30)) GiB free on $(df --output=target "$runs" | tail -1) for run $run_id's disk, want $((need >> 30))" \
		"(BERINGIA_DISK_FREE_GIB): a full file system invalidates a snapshot mid-run"
mkdir -p "$dir"
if [ "$mode" = snapshot ]; then
	if have_dm_snapshot; then
		size=$(stat -c %s "$golden")
		# room for every chunk of the image plus the exception store's own metadata (one 16-byte entry per chunk)
		truncate -s $((size + size / 512 + (16 << 20))) "$dir/disk.cow"
		if snapshot_up "$dir"; then golden_loops_gc; exit 0; fi
		rm -f "$dir/disk.cow" "$dir/disk.table"
		echo "disk-copy: the snapshot could not be made; copying the image instead" >&2
	else
		echo "disk-copy: no dm-snapshot (root, dmsetup and the module: scripts/host/dm-snapshot.sh); copying the image" >&2
	fi
elif [ "$mode" != copy ]; then
	die "BERINGIA_DISK_MODE=$mode: want snapshot or copy"
fi
golden_loops_gc
copy=$dir/system.img
cp --sparse=always "$BERINGIA_GOLDEN" "$copy.tmp"
mv -f "$copy.tmp" "$copy"
echo "$copy"
