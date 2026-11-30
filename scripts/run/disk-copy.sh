#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Make the disk for one run: a sparse copy of the golden image, which itself is never booted or written.
#
#   scripts/run/disk-copy.sh RUN_ID          prints the path of the copy
#
# BERINGIA_GOLDEN (local.env) is the golden image; keep it immutable (sudo chattr +i) so nothing can write it. The
# copy goes to $BERINGIA_WORK/runs/RUN_ID/system.img, on the Linux file system (a 40 GiB sparse image with ~30 GiB of
# data copies in well under a minute there; never under /mnt/c). At most BERINGIA_KEEP_COPIES copies (default 2,
# this one included) exist at a time: older ones are deleted before the copy is made, and their runs keep their
# directory, without the image. A run's own logs are then only its own, and an experiment that patches its disk
# (scripts/run/experiment.sh --image-patch) cannot affect the next one.
#
# The space matters on the Windows side. WSL's virtual disk (ext4.vhdx) grows with every copy and does not shrink
# when files are deleted inside it, unless it is sparse (wsl --manage DISTRO --set-sparse true) and the freed blocks
# are trimmed. So after deleting old copies this script trims the file system; on a disk that is not sparse that only
# keeps the blocks for reuse. A full Windows drive makes the whole distribution fail with I/O errors.
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"

run_id=${1:?usage: disk-copy.sh RUN_ID}
: "${BERINGIA_GOLDEN:?set BERINGIA_GOLDEN to the golden system image (local.env)}"
[ -f "$BERINGIA_GOLDEN" ] || die "no golden image at $BERINGIA_GOLDEN"
dir=$BERINGIA_WORK/runs/$run_id
copy=$dir/system.img
[ ! -e "$copy" ] || die "$copy exists already"

keep=${BERINGIA_KEEP_COPIES:-2}
[ "$keep" -ge 1 ] || die "BERINGIA_KEEP_COPIES must be 1 or more"
golden=$(realpath "$BERINGIA_GOLDEN")
removed=0
# Oldest first by modification time (run ids need not sort by date); never the golden image itself.
while read -r _ old; do
	for f in "$old/system.img" "$old/system.img.tmp"; do
		[ -e "$f" ] && [ "$(realpath "$f")" != "$golden" ] && rm -f "$f" && removed=1
	done
done < <(find "$BERINGIA_WORK/runs" -mindepth 2 -maxdepth 2 \( -name system.img -o -name system.img.tmp \) \
	-printf '%T@ %h\n' 2>/dev/null | sort -k2,2 -u | sort -n | head -n "-$((keep - 1))")
if [ "$removed" = 1 ] && [ "$(id -u)" = 0 ]; then
	sync -f "$BERINGIA_WORK/runs"	# ext4 frees the blocks at the journal commit: before that, fstrim skips them
	fstrim "$(df --output=target "$BERINGIA_WORK/runs" | tail -1)" 2>/dev/null || true
fi

mkdir -p "$dir"
cp --sparse=always "$BERINGIA_GOLDEN" "$copy.tmp"
mv -f "$copy.tmp" "$copy"
echo "$copy"
