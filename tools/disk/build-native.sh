#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build the system image in macOS's native layout from a full update's payload (as root): an APFS container with
# BeringiaSystem (role System) and "BeringiaSystem - Data" (role Data) in a volume group, Preboot and VM.
#
#   tools/disk/build-native.sh [--size SIZE] [--bootstrap] PAYLOADV2 CRYPTEX1 OUTPUT_IMAGE      e.g.
#   tools/disk/build-native.sh --update PAYLOADV2 CRYPTEX1 CONTAINER
#   tools/disk/build-native.sh $BERINGIA_ASSETS/ota/AssetData/payloadv2 $BERINGIA_ASSETS/cryptex1 \
#       $BERINGIA_ASSETS/system.container.img
#
# PAYLOADV2 is the update's AssetData/payloadv2 (payload.NNN, links.txt, firmlinks_payload). CRYPTEX1 holds what a Mac
# keeps in Preboot/<volume group>/cryptex1/current: os.dmg and app.dmg (restored from the update's image patches by
# macOS's own RawImagePatch), their .root_hash and .trustcache files and apticket.x86legacyap.im4m.
#
# - System: the payload as the update writes it (`beringia image extract`: hard links from links.txt, owners, modes,
#   extended attributes, times; BSD flags set offline afterwards with tools/disk/apfs-inode-flags.py --from), then
#   the update's firmlinks_payload over it (the firmlinked directories with SF_FIRMLINK and their
#   com.apple.fs.firmlink attributes). What the payload holds under a firmlinked path goes to the Data volume
#   instead, under the firmlink's target, as the installer writes it through the firmlink. Nothing of the OS cryptex
#   is on the System volume (the user's decision of 2026-12-14: pure native): dyld grafts it from Preboot.
# - Data: the System volume's own template of it (System/Library/Templates/Data, written from the payload), plus the
#   firmlinked content above; firmlink targets the template lacks are empty directories.
# - Preboot: <volume group UUID>/cryptex1/current with CRYPTEX1's files and os.clone.dmg, a real copy of os.dmg (the
#   pre-reboot OS cryptex libignition asks for; a hard link fails the graft with EMLINK, run 20261213-235253).
# - VM: empty.
# --bootstrap: the system that restores the cryptexes on a machine that has none yet (tools/disk/restore-cryptexes.sh):
#   CRYPTEX1 is then the OS cryptex's dyld shared cache as `beringia image dyld-cache` writes it from the update's image
#   patch (System/Library/dyld/...), put on the System volume as the cryptex holds it, with SF_RESTRICTED as Apple's
#   images give the cache's files (0x00080000; docs/research/2026-12-07-system-image-root-fix.md, section on the
#   OS cryptex's files); Preboot gets no cryptex1, and libignition, finding no OS cryptex to graft, takes the System
#   volume's cache (docs/research/2026-12-12-image-builder-phase0.md, the B experiment). It boots far enough to run
#   macOS's RawImagePatch; it is never a golden image.
# --update: a macOS update installed over the user's own system (the control panel's install, `beringia macos install`):
#   CONTAINER is the user's disk (a block device, or an image file), macOS shut down, a snapshot taken before when the
#   user keeps one. The System volume is emptied and written as above; the Data volume keeps everything of the user's
#   and gets only what the update writes through the firmlinks (Apple's own directories: the payload's content under a
#   firmlinked path), as the installer writes it; the template is not applied again (it seeds a new Data volume only);
#   Preboot's cryptex1 is replaced. No apfsck: it cannot read a container macOS has booted ("Keybag entry: is too
#   big.", tools/disk/warm-golden.sh); tools/disk/apfs-volumes.py checks the volumes instead.
# - The hosted deviations, each with its reason (and nothing else differs from what the update writes):
#   * BTAudioHALPlugin.driver moved out of /System/Library/Audio/Plug-Ins/HAL: there is no Bluetooth controller; the
#     plug-in retries bluetoothd's service without pause, about 7000 log entries a second (the former build-container.sh).
#   * bluetoothd disabled on the Data volume: it waits forever for a controller and Language Chooser blocks on it.
#   * cloudd disabled: it aborts at boot on a volume without data protection (SIGILL, run 20261203-134432).
# Then INODE_NO_RSRC_FORK on every directory (Apple's fsck_apfs wants it), apfsck, tools/disk/apfs-volumes.py, and
# OUTPUT_IMAGE immutable (chattr +i). One volume mounted at a time (linux-apfs-rw 0.3.22 oopsed with two). Queue it
# as a job that holds the whole machine (r0's run queue: runq.sh submit --slot whole).
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root"
size=40G
bootstrap=0 update=0
while [ $# -gt 3 ]; do
	case $1 in
	--size) size=$2; shift 2 ;;
	--bootstrap) bootstrap=1; shift ;;
	--update) update=1; shift ;;
	*) break ;;
	esac
done
[ $# = 3 ] || die "usage: $0 [--size SIZE] [--bootstrap] PAYLOADV2 CRYPTEX1 OUTPUT_IMAGE | --update PAYLOADV2 CRYPTEX1 CONTAINER"
[ "$bootstrap$update" != 11 ] || die "--bootstrap and --update together"
payload=$1 cx=$2 out=$3
root=$BERINGIA_ROOT
mkapfs=$BERINGIA_APFSPROGS/mkapfs/mkapfs apfsck=$BERINGIA_APFSPROGS/apfsck/apfsck
beringia=${BERINGIA_CLI:-$root/target/release/beringia}
[ -x "$mkapfs" ] && [ -x "$apfsck" ] || die "no $mkapfs (tools/disk/build-apfsprogs.sh)"
[ -x "$beringia" ] || die "no $beringia (cargo build --release -p beringia)"
[ -f "$payload/payload.000" ] && [ -f "$payload/links.txt" ] && [ -f "$payload/firmlinks_payload" ] ||
	die "$payload: not an update's payloadv2 (payload.000, links.txt, firmlinks_payload)"
if [ "$bootstrap" = 1 ]; then
	[ -f "$cx/System/Library/dyld/dyld_shared_cache_x86_64h" ] ||
		die "no $cx/System/Library/dyld/dyld_shared_cache_x86_64h (beringia image dyld-cache)"
else
	for f in os.dmg app.dmg os.dmg.root_hash app.dmg.root_hash os.dmg.trustcache app.dmg.trustcache apticket.x86legacyap.im4m; do
		[ -f "$cx/$f" ] || die "no $cx/$f"
	done
fi
if [ "$update" = 1 ]; then
	[ -b "$out" ] || [ -f "$out" ] || die "$out: no such disk"
	grep -qE '^beringia_(host|xnu)[0-9]* ' /proc/modules && die "a run is loaded: macOS must be shut down"
	! grep -q "^$(realpath "$out") " /proc/mounts || die "$out is mounted"
	# System, Data and Preboot are written by slot (vol=0, 1, 2 below): a container laid out otherwise would have its
	# Data volume emptied as the System one
	python3 -I "$root/tools/disk/apfs-volumes.py" --at system,data,preboot "$out" || die "$out is not laid out as this builder lays out a container"
else
	[ ! -e "$out" ] || die "$out exists (remove it first: chattr -i, rm)"
fi
grep -q '^apfs ' /proc/modules || { if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi; }

if [ "$update" = 1 ]; then
	target=$out
	log "the update of $out"
else
	target=$out.tmp
	log "the container: $out ($size)"
	truncate -s "$size" "$target"
	"$mkapfs" -V BeringiaSystem:system:group -V "BeringiaSystem - Data:data:group" -V Preboot:preboot -V VM:vm "$target"
fi
uuid=$(python3 -I "$root/tools/disk/apfs-volumes.py" --boot-group "$target" | tr a-f A-F)
[ ${#uuid} = 36 ] || die "no boot volume group in $target"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

unshare -m --propagation private bash -s "$target" "$payload" "$cx" "$uuid" "$root" "$beringia" "$work" "$bootstrap" "$update" <<'EOF'
set -euo pipefail
img=$1 payload=$2 cx=$3 uuid=$4 root=$5 beringia=$6 work=$7 bootstrap=$8 update=$9
t=$(mktemp -d)
lim() {	# every mount and umount with a limit: a wedged linux-apfs-rw hangs them for good
	timeout 300 "$@" && return 0
	local rc=$?
	[ "$rc" = 124 ] && { echo "build-native: $1 timed out: linux-apfs-rw may be wedged; WSL needs a restart" >&2; exit 124; }
	return "$rc"
}
dev=$(losetup -f --show "$img")
dropper=
trap 'set +e; [ -n "${dropper:-}" ] && kill "$dropper" 2> /dev/null; mountpoint -q "$t" && timeout 300 umount "$t"; losetup -d "$dev" 2> /dev/null; true' EXIT
vol() { lim mount -t apfs -o "readwrite,vol=$1" "$dev" "$t"; grep -q " $t apfs rw" /proc/mounts || { echo "volume $1 did not mount read-write" >&2; exit 1; }; }
# Free memory above the watermarks while ~20 GB go through linux-apfs-rw (the former build-container.sh: an allocation failure
# in apfs_create_node turned the mount read-only); never while a macOS guest is loaded.
drop() { grep -qE '^beringia_(host|xnu)[0-9]* ' /proc/modules && return 0; sync; echo 3 > /proc/sys/vm/drop_caches 2> /dev/null || true; }
drop; ( while :; do sleep 20; drop; done ) & dropper=$!
inos() { find "$1" -xdev -printf '%i\n' | sort -u; }

echo "== System: $(date +%T)"
vol 0
if [ "$update" = 1 ]; then
	# the old system goes whole: nothing on the System volume is the user's
	echo "the old System volume: $(find "$t" -xdev | wc -l) entries removed"
	find "$t" -mindepth 1 -maxdepth 1 -exec rm -rf {} +
fi
"$beringia" image extract --owners --flags "$work/flags.0" "$payload" "$t"
"$beringia" image extract --owners --flags "$work/flags.0fl" "$payload/firmlinks_payload" "$t"
# the firmlinks: "PATH<TAB>TARGET" (usr/share/firmlinks), only those the update makes (firmlinks_payload)
python3 -I "$root/tools/disk/firmlinks-payload.py" "$payload/firmlinks_payload" > "$work/fl.ota"
grep -P '^/[^\t]+\t[^\t]+$' "$t/usr/share/firmlinks" | awk -F'\t' 'NR == FNR { ota[$0] = 1; next } ota[$1]' "$work/fl.ota" - > "$work/fl"
echo "firmlinks: $(wc -l < "$work/fl")"
: > "$work/moved"
while IFS=$'\t' read -r path target; do
	[ -d "$t$path" ] || { echo "build-native: firmlink $path is not a directory on the System volume" >&2; exit 1; }
	if [ -n "$(ls -A "$t$path")" ]; then
		echo "the payload's content of $path goes to the Data volume's $target: $(find "$t$path" -mindepth 1 | wc -l) entries"
		printf '%s\t%s\n' "${path#/}" "$target" >> "$work/moved"
		find "$t$path" -mindepth 1 -maxdepth 1 -exec rm -rf {} +
	fi
done < "$work/fl"
mkdir -p "$t/System/Volumes/Data" "$t/System/Volumes/Preboot" "$t/System/Volumes/VM"
# deviation: BTAudioHALPlugin out of the HAL plug-ins (see the header)
hal=$t/System/Library/Audio/Plug-Ins/HAL
if [ -d "$hal/BTAudioHALPlugin.driver" ]; then
	mkdir -p "$hal.beringia-disabled"; mv "$hal/BTAudioHALPlugin.driver" "$hal.beringia-disabled/"
fi
# pure native: the System volume carries nothing of the OS cryptex
for p in System/Library/dyld/dyld_shared_cache_x86_64h usr/lib/libSystem.B.dylib; do
	[ ! -e "$t/$p" ] || { echo "build-native: /$p is on the System volume: it belongs to the OS cryptex" >&2; exit 1; }
done
if [ "$bootstrap" = 1 ]; then
	# the bootstrap: the OS cryptex's dyld cache on the System volume, SF_RESTRICTED as Apple's images have it
	( cd "$cx" && find . -type f -printf '%P\n' ) | while IFS= read -r f; do
		install -D -o 0 -g 0 -m 0644 "$cx/$f" "$t/$f"
		printf '%s 0x00080000\n' "$(stat -c %i "$t/$f")" >> "$work/flags.0dyld"
	done
	echo "the bootstrap's dyld cache: $(wc -l < "$work/flags.0dyld") files"
fi
inos "$t" > "$work/inos.0"
cp "$t/usr/share/firmlinks" "$work/firmlinks"
lim umount "$t"

echo "== Data: $(date +%T)"
vol 1
if [ "$update" = 0 ]; then
	"$beringia" image extract --owners --flags "$work/flags.1" --subtree System/Library/Templates/Data "$payload" "$t"
fi
while IFS=$'\t' read -r path target; do
	if [ "$update" = 1 ] && [ -d "$t/$target" ]; then
		# what the update writes through this firmlink replaces the old system's entries of the same names, one
		# by one (a bundle whole: a file the new one lacks would break its signature); the user's own stay
		names=$(mktemp -d)
		"$beringia" image extract --xattr-prefix user. --subtree "$path" "$payload" "$names" > /dev/null
		for n in "$names"/* "$names"/.[!.]*; do
			[ -e "$n" ] || [ -L "$n" ] || continue
			echo "the update replaces $target/${n##*/}"
			rm -rf "$t/$target/${n##*/}"
		done
		rm -rf "$names"
	fi
	mkdir -p "$t/$target"
	"$beringia" image extract --owners --flags "$work/flags.1.$(echo "$target" | tr / _)" --subtree "$path" "$payload" "$t/$target"
done < "$work/moved"
while IFS=$'\t' read -r path target; do
	[ -e "$t/$target" ] || [ -L "$t/$target" ] || { echo "firmlink target not in the template: $target"; mkdir -p "$t/$target"; }
done < "$work/fl"
# deviations: bluetoothd and cloudd disabled (see the header)
"$beringia" image patch launchd-disabled com.apple.bluetoothd com.apple.cloudd "$t"
inos "$t" > "$work/inos.1"
lim umount "$t"

echo "== Preboot: $(date +%T)"
vol 2
if [ "$bootstrap" = 1 ]; then
	lim umount "$t"
	echo "== done writing (bootstrap: no cryptex1): $(date +%T)"
	exit 0
fi
c=$t/$uuid/cryptex1/current
rm -rf "$c"
mkdir -p "$c"
for f in os.dmg app.dmg os.dmg.root_hash app.dmg.root_hash os.dmg.trustcache app.dmg.trustcache apticket.x86legacyap.im4m; do
	cp "$cx/$f" "$c/$f"
done
cp "$c/os.dmg" "$c/os.clone.dmg"	# a copy of its own: the graft refuses a file with two links (EMLINK)
chown -R 0:0 "$t/$uuid"; find "$t/$uuid" -type d -exec chmod 755 {} +; find "$t/$uuid" -type f -exec chmod 644 {} +
ls -la "$c"
lim umount "$t"
echo "== done writing: $(date +%T)"
EOF

# BSD flags, offline: only the inodes still in the volume (the firmlinked content moved to Data is gone from System)
for v in 0 1; do
	# no flags file for a volume is no flag to set (--update writes Data's only for what the update moves there)
	{ cat "$work"/flags."$v"* 2> /dev/null || true; } | sort -k1,1 | awk 'NR == FNR { keep[$1] = 1; next } keep[$1]' "$work/inos.$v" - > "$work/kept.$v"
	log "volume $v: BSD flags on $(wc -l < "$work/kept.$v") inodes"
	[ ! -s "$work/kept.$v" ] || python3 -I "$root/tools/disk/apfs-inode-flags.py" --from "$work/kept.$v" "$target" "$v"
done
# the firmlink attribute is the file system's: FILE_SYSTEM_OWNED as well as DATA_EMBEDDED (the former build-container.sh)
python3 -I "$root/tools/disk/apfs-xattr-flags.py" "$target" 0 com.apple.fs.firmlink 0x4
for v in 0 1 2 3; do python3 -I "$root/tools/disk/apfs-inode-flags.py" --dirs "$target" "$v" 0x8000; done
if [ "$update" = 1 ]; then
	python3 -I "$root/tools/disk/apfs-volumes.py" "$target"
	log "updated $out (volume group $uuid)"
	exit 0
fi
log "apfsck"
"$apfsck" "$target" || log "warning: apfsck found problems in $target (above)"
python3 -I "$root/tools/disk/apfs-volumes.py" "$target"
mv "$target" "$out"
chattr +i "$out" 2> /dev/null || log "warning: could not make $out immutable"
log "built $out (volume group $uuid)"
