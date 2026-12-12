#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build the system image as an APFS container laid out as macOS's (docs/adr/0011-apfs-container-image.md, phase 1),
# from the single-volume golden image (as root).
#
#   tools/disk/build-container.sh [--size SIZE] [--data-from-template] SOURCE_IMAGE OUTPUT_IMAGE      e.g.
#   tools/disk/build-container.sh $BERINGIA_ASSETS/system.cryptex.img $BERINGIA_ASSETS/system.container.img
#
# - The container (tools/disk/build-apfsprogs.sh's mkapfs -V): BeringiaSystem (role System) and "BeringiaSystem -
#   Data" (role Data) in a volume group, Preboot, VM; SIZE (default 40G) sparse.
# - System: SOURCE_IMAGE's tree without the content of the paths in its /usr/share/firmlinks, and without the names a
#   Mac's System volume does not have (/AppleInternal, /.TemporaryItems, /home, /mnt, /sw, /Firmware, /manifest.json:
#   left by the bring-up's extraction; docs/research/2026-12-12-image-audit.md, section 3, rows 2-4). The mount points
#   under /System/Volumes are there, empty (row 1), and hard links stay hard links (row 10; linux-apfs-rw writes them
#   so that macOS executes every name: experiment S1, docs/research/2026-12-12-image-builder-phase0.md). The firmlinks
#   are those of the OTA's firmlinks_payload (17 in 25A353; BERINGIA_FIRMLINKS_PAYLOAD, tools/disk/firmlinks-payload.py).
#   Each of those is an empty directory there with the com.apple.fs.firmlink attribute (the target, as the OTA's
#   firmlinks_payload has it) and the BSD flags that payload gives each path (SF_FIRMLINK with SF_NOUNLINK,
#   SF_RESTRICTED, or UF_HIDDEN on /Volumes, /cores, /opt, /private) through tools/disk/apfs-inode-flags.py after the
#   copy: apfs.kext's firmlink list (FSIOC_FIRMLINK_CTL, which Finder's GetFirmlinks and LaunchServices' FileIDTree
#   use) fails with plain SF_FIRMLINK (run 20261203-144732). Not sealed.
# - Data: the content of the firmlinked paths at their targets (Applications, Library, Users, private, usr/local, ...).
#   With --data-from-template: the System volume's own template of a Data volume instead (/System/Library/Templates/Data),
#   and nothing of SOURCE_IMAGE's firmlinked paths; the firmlink targets the template lacks are empty directories. This
#   is the experiment S2 of docs/research/2026-12-12-image-builder-phase0.md: what macOS still misses on such a volume.
# - Preboot: SOURCE_IMAGE's /System/Volumes/Preboot directory, and the App cryptex (BERINGIA_APP_CRYPTEX) as a tree in
#   Cryptexes/App, where /System/Cryptexes/App points. The cryptex's System/Applications/Safari.app is also copied into
#   the System volume, and /Applications/Safari.app points at it there: LaunchServices does not register a bundle
#   reachable only through Preboot (run 20261203-134432: `open -a` found no application at all).
# - The framework links the OS cryptex merge lost (tools/disk/framework-links.py) are made once, here.
# - No file where a dylib of the dyld shared cache is (tools/disk/cache-shadows.py): what SOURCE_IMAGE has of those is
#   not copied, and a System volume that ends up with one is refused. To dyld such a file replaces the cache's dylib,
#   and every program that uses it loses its prebuilt loader. The bring-up's tree has one, /usr/lib/libSystem.B.dylib,
#   extracted from the cache before the tree had a cache: with it every launch built its loaders anew, a fifth of a
#   boot's CPU time (docs/research/2026-12-12-boot-record.md).
# - The bring-up overrides a machine without Bluetooth hardware needs (bringup_system, bringup_data below):
#   BTAudioHALPlugin.driver out of the System volume's HAL plug-ins, bluetoothd disabled on the Data volume. A source
#   that has them already is copied as it is.
# - VM: empty.
# - No hard links: every name is a file of its own (about 1 GiB more on the System volume, 9 724 files with 33 615
#   names in 25A353). macOS 26 cannot execute a file with several links that linux-apfs-rw wrote on a System volume in
#   a volume group: execve fails with ENOENT while stat finds it (/usr/bin/grep, /usr/bin/id, run 20261202-092630),
#   although the same links, written the same way, work in the single-volume image.
# - Every directory gets INODE_NO_RSRC_FORK (tools/disk/apfs-inode-flags.py --dirs), as Apple's fsck_apfs wants.
# - SIP's file protection, as the System volume's own /System/Library/Sandbox/rootless.conf gives it
#   (tools/disk/rootless.py): the com.apple.rootless attributes, and SF_RESTRICTED on every inode it protects. With
#   SIP's file system protection on, XNU maps a dyld shared cache file only with that flag (run 20261207-124923). The
#   loader still turns that protection off (docs/current-issues.md); the record is in sections 7 and 9 of
#   docs/research/2026-12-07-system-image-root-fix.md.
#
# Then apfsck and tools/disk/apfs-volumes.py check the result, and OUTPUT_IMAGE is made immutable (chattr +i), as the
# golden image is. SOURCE_IMAGE is only read, through a read-only loop device and a read-only mount; this script does
# not change its attributes. Copies through linux-apfs-rw without extended attributes: those of a compressed file are
# its compressed data, and the copy is already decompressed. Takes a while: about 30 GB are read and written through
# linux-apfs-rw. Queue it as a job that holds the whole machine, so that no run boots while it copies (r0's run queue:
# runq.sh submit --slot whole -- ...; its bg class runs beside runs and does not keep them away).
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root"
size=40G
data_from=source
while :; do
	case ${1:-} in
	--size) size=$2; shift 2 ;;
	--data-from-template) data_from=template; shift ;;
	*) break ;;
	esac
done
[ $# = 2 ] || die "usage: $0 [--size SIZE] [--data-from-template] SOURCE_IMAGE OUTPUT_IMAGE"
src_img=$1 out=$2
mkapfs=$BERINGIA_APFSPROGS/mkapfs/mkapfs apfsck=$BERINGIA_APFSPROGS/apfsck/apfsck
[ -x "$mkapfs" ] && [ -x "$apfsck" ] || die "no $mkapfs (tools/disk/build-apfsprogs.sh)"
[ -f "$src_img" ] || die "no $src_img"
[ ! -e "$out" ] || die "$out exists (remove it first: chattr -i, rm)"
[ -n "${BERINGIA_APP_CRYPTEX:-}" ] && [ -f "$BERINGIA_APP_CRYPTEX" ] || die "no App cryptex (BERINGIA_APP_CRYPTEX)"
payload=${BERINGIA_FIRMLINKS_PAYLOAD:-$BERINGIA_ASSETS/installer/ota-$MACOS_BUILD-full/patch-metadata/firmlinks_payload}
[ -f "$payload" ] || die "no $payload (the OTA's firmlinks_payload: which paths a Mac makes firmlinks; BERINGIA_FIRMLINKS_PAYLOAD)"
root=$BERINGIA_ROOT
grep -q '^apfs ' /proc/modules || { if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi; }

log "the container: $out ($size)"
truncate -s "$size" "$out.tmp"
"$mkapfs" -V BeringiaSystem:system:group -V "BeringiaSystem - Data:data:group" -V Preboot:preboot -V VM:vm "$out.tmp"

inos=$(mktemp) rl=$(mktemp)
trap 'rm -f "$inos" "$rl"' EXIT
unshare -m --propagation private bash -s "$src_img" "$out.tmp" "$inos" "$root" "$BERINGIA_APP_CRYPTEX" "$rl" "$data_from" \
	"$payload" <<'EOF'
set -euo pipefail
src_img=$1 img=$2 inos=$3 root=$4 cryptex=$5 rl=$6 data_from=$7 payload=$8
src=$(mktemp -d) t=$(mktemp -d) app=$(mktemp -d) fl=$(mktemp) ex=$(mktemp)
# Every mount and umount with a limit: a wedged linux-apfs-rw hangs them for good (2026-12-02); then stop, and do no
# more APFS work until WSL has restarted.
lim() {
	timeout 300 "$@" && return 0
	local rc=$?
	if [ "$rc" = 124 ]; then
		echo "build-container: $1 timed out: linux-apfs-rw may be wedged; WSL needs a restart" >&2
		exit 124
	fi
	return "$rc"
}
# Loop devices of our own (losetup -f), never mount -o loop: mount reuses a read-only loop device already attached to
# the same file, and the golden image's is the origin of every running snapshot (scripts/run/disk-copy.sh), which
# device-mapper holds: "already mounted or mount point busy" (job 20261202-032126-image-723115).
sdev=$(losetup -r -f --show "$src_img")
lim mount -t apfs -o ro "$sdev" "$src"
losetup -d "$sdev"      # in use: it goes with its mount
dev=$(losetup -f --show "$img")
dropper=
# A global sync waits for every file system's writeback, other runs' disks and drvfs included, so only
# drop_cache_if_idle below uses one, and it refuses while a macOS guest is loaded; umount flushes as before.
# (set +e: under errexit a failing command in the trap, an umount of what is not mounted, would be the exit status)
trap 'set +e; [ -n "${dropper:-}" ] && kill "$dropper" 2> /dev/null
	for d in "$t" "$src" "$app"; do mountpoint -q "$d" && timeout 300 umount "$d"; done; losetup -d "$dev" 2> /dev/null
	rm -f "$fl" "$ex"; true' EXIT
# One volume of the container mounted at a time, and only that one: linux-apfs-rw 0.3.22 oopsed (apfs_node_locate_key,
# in mkdir) with two volumes of one container mounted read-write together, and wedged the machine.
vol() { lim mount -t apfs -o "readwrite,vol=$1" "$dev" "$t"; }

# The App cryptex is another image (not a volume of this container): it stays mounted while the container's volumes
# are written, for Safari.app on the System volume and for the tree on Preboot.
adev=$(losetup -r -f --show "$cryptex")
lim mount -t apfs -o ro "$adev" "$app"
losetup -d "$adev"      # in use: it goes with its mount

# The firmlinks: "PATH<TAB>TARGET", TARGET relative to the Data volume's root.
grep -P '^/[^\t]+\t[^\t]+$' "$src/usr/share/firmlinks" > "$fl" || true
# only those the update makes firmlinks (a Mac has no /AppleInternal directory on its System volume)
python3 -I "$root/tools/disk/firmlinks-payload.py" "$payload" > "$fl.ota"
awk -F'\t' 'NR == FNR { ota[$0] = 1; next } ota[$1]' "$fl.ota" "$fl" > "$fl.kept"
mv "$fl.kept" "$fl"; rm -f "$fl.ota"
echo "firmlinks: $(wc -l < "$fl") (the update's)"
while IFS=$'\t' read -r path _; do printf '%s/*\n' "$path"; done < "$fl" > "$ex"
# the mount points under /System/Volumes as empty directories, as a Mac has them (audit, section 3, row 1)
echo '/System/Volumes/*/*' >> "$ex"
# names a Mac's System volume does not have: the bring-up's extraction left them in the source tree (rows 2-4)
printf '%s\n' /AppleInternal /.TemporaryItems /home /mnt /sw /Firmware /manifest.json >> "$ex"
# and what stands where a dylib of the source's shared cache is (exit status 1: there are some; 2: no cache to read)
shadows=$(python3 -I "$root/tools/disk/cache-shadows.py" "$src") || [ $? = 1 ]
if [ -n "$shadows" ]; then
	echo "not copied, the shared cache has them: $(tr '\n' ' ' <<< "$shadows")"
	printf '%s\n' "$shadows" >> "$ex"
fi

# Hard links kept (-H): macOS executes every name of a file linux-apfs-rw wrote with several (experiment S1, run
# 20261212-083028); without them the System volume carried 9 476 groups of separate copies, about 1 GiB. --inplace: no
# temporary file renamed into place; linux-apfs-rw renames by a link and an unlink, which leaves the file a hard link's
# sibling records with one name (258 693 files in the first build, 2 510 in the single-volume image).
cp_tree() { rsync -a -H --inplace --numeric-ids "$@"; }

# The bring-up overrides, build steps since the image is built here (each idempotent: a source image that has them is
# left as it is; tests/tools/test_build_container.py runs both on a scratch tree).
# - bringup_system ROOT: BTAudioHALPlugin.driver out of /System/Library/Audio/Plug-Ins/HAL, into HAL.beringia-disabled
#   next to it. It is coreaudiod's client of bluetoothd's com.apple.BTAudioHALPlugin.xpc and, with bluetoothd
#   disabled, retries the lookup without pause, about 7000 log entries a second.
# - bringup_data ROOT: bluetoothd disabled in launchd's overrides (/private/var/db/com.apple.xpc.launchd/disabled.plist,
#   on the Data volume). There is no Bluetooth controller, so bluetoothd waits forever for an IOBluetoothHCIController
#   and never answers its clients; Language Chooser (first boot) blocks in -[IOBluetoothHostController
#   defaultController] until it does.
bringup_system() {
	local hal=$1/System/Library/Audio/Plug-Ins/HAL off=$1/System/Library/Audio/Plug-Ins/HAL.beringia-disabled
	if [ -d "$hal/BTAudioHALPlugin.driver" ]; then
		mkdir -p "$off"
		rm -rf "$off/BTAudioHALPlugin.driver"
		mv "$hal/BTAudioHALPlugin.driver" "$off/"
	fi
	echo "HAL plug-ins disabled: $(ls "$off" 2> /dev/null | tr '\n' ' ')"
}
bringup_data() { python3 -I "$root/tools/disk/launchd-disabled.py" com.apple.bluetoothd "$1"; }

# The copy makes the APFS module split its metadata btree; that asks for order-0 __GFP_MOVABLE|__GFP_COMP
# pages through bdev_getblk, and with the source and destination images filling the page cache the allocation
# failed in apfs_create_node, aborted the transaction and turned the mount read-only (jobs
# 20261203-174417-image-t22-validate7-276150 and 20261203-174720-image-t22-validate7b-281543).  Keep free
# memory above the watermarks for the copy: sync and drop the page cache before it and every 20 s while it runs.
# Never while a macOS guest is loaded: queued with --slot whole (above) the build has the machine to itself, but a
# run started outside the queue must keep its page cache.
drop_cache_if_idle() {
	if grep -qE '^beringia_(host|xnu)[0-9]* ' /proc/modules; then
		echo "drop caches: skipped, a macOS module is loaded ($(date +%T))"
		return 0
	fi
	sync || true
	echo 3 > /proc/sys/vm/drop_caches 2> /dev/null || true
	echo "drop caches: done ($(date +%T))"
}
drop_cache_if_idle
( while :; do sleep 20; drop_cache_if_idle; done ) &
dropper=$!

echo "== System: $(date +%T)"
vol 0
saf=0
cp_tree --exclude-from="$ex" "$src/" "$t/"
mkdir -p "$t/System/Volumes/Data" "$t/System/Volumes/Preboot" "$t/System/Volumes/VM"
while IFS=$'\t' read -r path target; do
	mkdir -p "$t$path"
	python3 -I -c 'import os, sys; os.setxattr(sys.argv[1], "osx.com.apple.fs.firmlink", sys.argv[2].encode() + b"\0")' \
		"$t$path" "$target"
	# The BSD flags the OTA's firmlinks_payload gives each path (FLG): SF_FIRMLINK with SF_NOUNLINK, SF_RESTRICTED,
	# or UF_HIDDEN on the hidden ones. apfs.kext's firmlink list (FSIOC_FIRMLINK_CTL, what Finder's GetFirmlinks and
	# LaunchServices' FileIDTree ask for) needs them: with plain SF_FIRMLINK the query fails (run 20261203-144732).
	case $path in
	/System/Library/Assets | /System/Library/AssetsV2 | /System/Library/PreinstalledAssets | \
		/System/Library/PreinstalledAssetsV2 | /System/Library/CoreServices/CoreTypes.bundle/Contents/Library)
		bsdfl=0x00880000 ;;
	/Volumes | /cores | /opt) bsdfl=0x00808000 ;;
	/private) bsdfl=0x00908000 ;;
	*) bsdfl=0x00900000 ;;
	esac
	printf '%s %s\n' "$(stat -c %i "$t$path")" "$bsdfl" >> "$inos"
done < "$fl"
if [ -d "$app/System/Applications/Safari.app" ]; then
	mkdir -p "$t/System/Applications"
	cp -R --preserve=mode,timestamps --no-preserve=links,xattr \
		"$app/System/Applications/Safari.app" "$t/System/Applications/"
	saf=1
fi
python3 -I "$root/tools/disk/framework-links.py" "$t" | tail -1
bringup_system "$t"
python3 -I "$root/tools/disk/cache-shadows.py" "$t" ||
	{ echo "build-container: files of the System volume stand where the shared cache's dylibs are (above)" >&2; exit 1; }
# SIP's file protection as the volume's own rootless.conf gives it (tools/disk/rootless.py): its com.apple.rootless
# attributes now, through the mount, and SF_RESTRICTED on each inode it protects once the container is unmounted.
cp "$t/System/Library/Sandbox/rootless.conf" "$rl"
python3 -I "$root/tools/disk/rootless.py" xattrs "$rl" "$t"
lim umount "$t"

echo "== Data: $(date +%T)"
vol 1
if [ "$data_from" = template ]; then
	[ -d "$src/System/Library/Templates/Data" ] || { echo "build-container: the source has no /System/Library/Templates/Data" >&2; exit 1; }
	echo "== Data: from the template, $(find "$src/System/Library/Templates/Data" | wc -l) entries"
	cp_tree "$src/System/Library/Templates/Data/" "$t/"
	while IFS=$'\t' read -r path target; do
		[ -e "$t/$target" ] || [ -L "$t/$target" ] || { echo "firmlink target not in the template: $target"; mkdir -p "$t/$target"; }
	done < "$fl"
else
while IFS=$'\t' read -r path target; do
	mkdir -p "$t/$target"
	[ ! -d "$src$path" ] || cp_tree "$src$path/" "$t/$target/"
done < "$fl"
fi
# The source's boot state, which belongs to its volume UUIDs and its last boot; the container's volumes are new.
# With the source's LaunchServices database `open -a` finds no application at all ("Unable to find application
# named ...") and Finder crashes in libxpc; iconservicesagent gets a store built against another volume; and the
# crash reports and the unified log are the source's runs, which the e2e counts as the new run's (run
# 20261203-134432). lsd, logd and iconservicesagent rebuild all of it at boot.
echo "== Data: clearing the source's boot state"
for d in "$t"/private/var/folders/*/*; do
	rm -rf "$d"/0/com.apple.LaunchServices.dv "$d"/C/com.apple.LaunchServices* \
		"$d"/C/com.apple.iconservices "$d"/C/com.apple.iconservicesagent "$d"/T/com.apple.iconservicesagent
done
rm -rf "$t/Library/Caches/com.apple.iconservices.store" "$t/Library/Logs/DiagnosticReports" \
	"$t/private/var/db/diagnostics"
mkdir -p "$t/Library/Logs/DiagnosticReports" "$t/private/var/db/diagnostics"
# Safari is now in /System/Applications (above): point the Desktop link there instead of into the Preboot cryptex.
ls -la "$t/Applications/" | sed -n 1,8p
if [ "$saf" = 1 ]; then
	rm -f "$t/Applications/Safari.app"
	ln -s ../System/Applications/Safari.app "$t/Applications/Safari.app"
fi
# The source image's user template and homes carry its own crash reports; gui-user.py copies the template into the new
# home every run, so the e2e counted them as the run's (Finder x6, CacheDeleteExtension x4, quicklook x6, cloudd x5,
# all dated 2026-12-02, in run 20261203-144732).
rm -rf "$t"/Users/*/Library/Logs/DiagnosticReports
# cloudd aborts at boot on a volume that does not support data protection (SIGILL in CloudKitDaemon, 12 times in run
# 20261203-134432); Beringia has no iCloud, so the daemon is disabled in this image.
python3 -I "$root/tools/disk/launchd-disabled.py" com.apple.cloudd "$t" ||
	echo "warning: could not disable com.apple.cloudd"
bringup_data "$t"
lim umount "$t"

echo "== Preboot: $(date +%T)"
vol 2
[ ! -d "$src/System/Volumes/Preboot" ] || cp_tree "$src/System/Volumes/Preboot/" "$t/"
mkdir -p "$t/Cryptexes/App"
cp -R --preserve=mode,timestamps --no-preserve=links,xattr "$app/." "$t/Cryptexes/App/"
chown -R -h 0:0 "$t/Cryptexes"
lim umount "$app"
lim umount "$t"
echo "== done copying: $(date +%T)"
EOF
log "SF_FIRMLINK on the System volume's $(wc -l < "$inos") firmlinked directories"
# One call per flag value (the OTA's: SF_NOUNLINK, SF_RESTRICTED, and UF_HIDDEN on the hidden dirs).
for bsdfl in 0x00900000 0x00880000 0x00808000 0x00908000; do
	list=$(awk -v want="$bsdfl" '$2 == want { print $1 }' "$inos")
	if [ -n "$list" ]; then
		# shellcheck disable=SC2086	# one inode number per word
		python3 -I "$root/tools/disk/apfs-inode-flags.py" "$out.tmp" 0 "$bsdfl" $list | tail -1
	fi
	done
	# The firmlink attribute is the filesystem's: FILE_SYSTEM_OWNED as well as DATA_EMBEDDED, as linux-apfs-rw
	# writes a symlink's com.apple.fs.symlink (0x6). With 0x2 alone apfs.kext does not take the entries for
	# firmlinks: Finder's GetFirmlinks resolved all 18 of them to ENOENT and failed with error 49154 (run
	# 20261203-152123; the same volume's com.apple.fs.symlink records were 0x6).
	python3 -I "$root/tools/disk/apfs-xattr-flags.py" "$out.tmp" 0 com.apple.fs.firmlink 0x4
	# INODE_NO_RSRC_FORK on every directory: Apple's fsck_apfs calls a volume corrupt for each one without it
	for v in 0 1 2 3; do python3 -I "$root/tools/disk/apfs-inode-flags.py" --dirs "$out.tmp" "$v" 0x8000; done
log "SIP: SF_RESTRICTED where the System volume's rootless.conf protects"
python3 -I "$root/tools/disk/rootless.py" flags "$rl" "$out.tmp" 0
python3 -I "$root/tools/disk/rootless.py" check "$rl" "$out.tmp" 0 /System/Library/dyld/dyld_shared_cache_x86_64h ||
	die "the System volume is not as its rootless.conf says (above)"
log "apfsck"
# a finding is reported, not fatal: the image is not anyone's golden image until a run has booted it
"$apfsck" "$out.tmp" || log "warning: apfsck found problems in $out.tmp (above)"
python3 -I "$root/tools/disk/apfs-volumes.py" "$out.tmp"
mv "$out.tmp" "$out"
chattr +i "$out" 2> /dev/null || log "warning: could not make $out immutable"
log "built $out"
