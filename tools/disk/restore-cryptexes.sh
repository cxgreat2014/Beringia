#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Restore the update's OS and App cryptex images on a machine that has no macOS yet (as root; one boot: queue it as a
# job that holds the whole machine, r0's runq.sh submit --slot whole). The native image needs them
# (tools/disk/build-native.sh CRYPTEX1); the update ships them only as RIDIFF10 patches, and macOS's own RawImagePatch,
# which restores them bit for bit, runs only in a booted macOS (docs/research/2026-12-12-image-builder-phase0.md,
# "还原 OS 映像的第二条路"). So a bootstrap system boots once:
#   1. the OS cryptex's dyld shared cache, from the update's patch (beringia image dyld-cache);
#   2. the bootstrap image: the update's System volume with that cache on it and no cryptex in Preboot
#      (tools/disk/build-native.sh --bootstrap);
#   3. into its Data volume: both patches, tools/macos/rawimgpatch and the console channel's daemon;
#   4. boot it (scripts/run/boot.sh with the image itself as the disk, the software display path: nothing is shown),
#      run rawimgpatch for app.dmg and os.dmg over the console channel (RawImagePatch checks what it wrote against the
#      digests the patch carries), shut it down;
#   5. CRYPTEX1 from the restored images and the update's root hashes, trust caches and ticket (beringia image
#      cryptex1), with SHA256SUMS; the bootstrap image is removed.
#
#   tools/disk/restore-cryptexes.sh [ASSETS]     ASSETS: default $BERINGIA_ASSETS (ota/AssetData in it); writes
#                                                ASSETS/cryptex1
#
# Needs the kernel and the kernel collection (beringia setup builds them), beringia-chand (tools/beringia/build.sh),
# rawimgpatch (tools/macos/build.sh rawimgpatch), the Rust beringia and apfsprogs; about 40 GB free under
# BERINGIA_WORK. Evidence: BERINGIA_WORK/restore-cryptexes (kept when it fails; the next try keeps its logs in
# restore-cryptexes.failed-<time> and starts anew) and the boot's run directory.
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
# shellcheck source=scripts/lib/display.sh
. "$(dirname "$0")/../../scripts/lib/display.sh"	# the boot arguments of a desktop run (BERINGIA_DESKTOP_BOOT_ARGS)
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
[ $# -le 1 ] || die "usage: $0 [ASSETS]"
root=$BERINGIA_ROOT
assets=${1:-$BERINGIA_ASSETS}
ota=$assets/ota/AssetData
patches=$ota/payloadv2/image_patches
out=$assets/cryptex1
beringia=${BERINGIA_CLI:-$root/target/release/beringia}
chand=$BERINGIA_BUILD/tools/beringia/beringia-chand
rawimg=$BERINGIA_BUILD/tools/macos/rawimgpatch
for f in "$patches/cryptex-system-x86_64" "$patches/cryptex-app" "$ota/boot/Firmware" "$beringia" "$chand" "$rawimg"; do
	[ -e "$f" ] || die "no $f"
done
[ ! -e "$out/os.dmg" ] || die "$out/os.dmg exists: the cryptexes are restored"
beringia_active && die "a run is going: end it first"
owner=$(stat -c %U "$root")
w=$BERINGIA_WORK/restore-cryptexes
if [ -e "$w" ]; then
	# a try that failed (beringia setup runs this again): its logs kept beside it, its 40G image not
	kept=$w.failed-$(date +%Y%m%d-%H%M%S)
	mkdir -p "$kept"
	cp -a "$w"/*.log "$w"/*.txt "$kept"/ 2> /dev/null || true
	for l in $(losetup -n -O NAME -j "$w/bootstrap.img" 2> /dev/null); do losetup -d "$l"; done
	for f in "$w/bootstrap.img" "$w/bootstrap.img.tmp"; do
		if [ -e "$f" ]; then chattr -i "$f"; fi
	done
	rm -rf "$w"
	log "an earlier try failed: its logs are in $kept"
fi
free=$(df -BG --output=avail "$BERINGIA_WORK" | tail -1 | tr -dc 0-9)
# what the bootstrap writes (25F80, measured): the System volume 19.2 GB, the dyld cache 5.8 GB, the patches and os.dmg
# on Data about 4 GB; the image is sparse
[ "$free" -ge 40 ] || die "$BERINGIA_WORK has $free GiB free; the bootstrap needs about 40"
mkdir -p "$w"
img=$w/bootstrap.img
ok=0
finish() {
	set +e
	local l
	for l in $(losetup -n -O NAME -j "$img" 2> /dev/null); do losetup -d "$l"; done
	chattr -i "$img" 2> /dev/null
	if [ "$ok" = 1 ]; then rm -rf "$w"; else log "failed: $w is kept for a look"; fi
}
trap finish EXIT
grep -q '^apfs ' /proc/modules || { if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi; }

log "1. the OS cryptex's dyld cache $(date +%T)"
"$beringia" image dyld-cache "$patches/cryptex-system-x86_64" "$w/dyld" | tee "$w/dyld.txt"
log "2. the bootstrap image $(date +%T)"
"$root/tools/disk/build-native.sh" --bootstrap "$ota/payloadv2" "$w/dyld" "$img" > "$w/build.log" 2>&1 ||
	{ tail -5 "$w/build.log" >&2; die "build-native --bootstrap failed ($w/build.log)"; }
chattr -i "$img"
rm -rf "$w/dyld"
log "3. the patches, rawimgpatch and the console channel into its Data volume $(date +%T)"
unshare -m --propagation private bash -c 'set -e; m=$(mktemp -d); cm=$1/tools/disk/container-mount.sh
	trap "set +e; if mountpoint -q \"$m\"; then \"$cm\" -u \"$m\"; fi; rmdir \"$m\"" EXIT
	"$cm" -o readwrite "$2" "$m"
	grep -q " $m apfs rw" /proc/mounts || { echo "the Data volume did not mount read-write" >&2; exit 1; }
	d=$m/private/var/tmp/beringia-cx
	mkdir -p "$d"
	cp "$3/cryptex-system-x86_64" "$3/cryptex-app" "$4" "$d/"
	chmod 755 "$d/rawimgpatch"
	cd "$1"; python3 -I tools/disk/chan-daemon.py "$5" "$m"; sync' _ "$root" "$img" "$patches" "$rawimg" "$chand" \
	> "$w/put.log" 2>&1 || { tail -5 "$w/put.log" >&2; die "writing into the bootstrap's Data volume ($w/put.log)"; }

log "4. the bootstrap boot $(date +%T)"
run_id=$(date +%Y%m%d-%H%M%S)
args=${BERINGIA_DESKTOP_BOOT_ARGS//beringia_metal=2/beringia_metal=0}
args=${args//beringia_present=2/beringia_present=0}
env BERINGIA_RUN_ID="$run_id" BERINGIA_DISK="$img" BERINGIA_BOOT_ARGS="$args" \
	BERINGIA_NOTE="restore-cryptexes: the bootstrap of $assets" "$root/scripts/run/boot.sh" 1 > "$w/boot.log" 2>&1 ||
	{ "$root/scripts/run/stop.sh" > /dev/null 2>&1 || true; tail -5 "$w/boot.log" >&2; die "the bootstrap did not boot ($w/boot.log)"; }
guest() {	# TIMEOUT ARG...: a command in macOS as root, over the console channel
	local t=$1
	shift
	runuser -u "$owner" -- timeout "$t" python3 -I "$root/tools/beringia/beringia" --wait 5 exec -u root -n -- "$@"
}
stop_it() { "$root/scripts/run/stop.sh" > "$w/stop.log" 2>&1 || true; }
n=0
until guest 30 /usr/bin/true > /dev/null 2>&1; do
	n=$((n + 1))
	beringia_panicked && { stop_it; die "XNU panicked in the bootstrap (run $run_id)"; }
	[ -d "/sys/module/$BERINGIA_XNU_MOD" ] || die "the bootstrap ended by itself (run $run_id)"
	[ "$n" -lt 60 ] || { stop_it; die "the console channel did not answer in 10 minutes (run $run_id)"; }
	sleep 10
done
log "the console channel answers after $((n * 10)) s; RawImagePatch: app.dmg, then os.dmg $(date +%T)"
rc=0
guest 3600 /bin/sh -c 'cd /private/var/tmp/beringia-cx && ./rawimgpatch cryptex-app app.dmg &&
	./rawimgpatch cryptex-system-x86_64 os.dmg && rm -f cryptex-app cryptex-system-x86_64 && /bin/sync' \
	> "$w/restore.log" 2>&1 || rc=$?
cat "$w/restore.log"
stop_it
grep -q "XNU shut down and halted" "$w/stop.log" || log "warning: the bootstrap did not shut down orderly ($w/stop.log)"
[ "$rc" = 0 ] || die "RawImagePatch failed ($w/restore.log, run $run_id)"

log "5. CRYPTEX1 $(date +%T)"
mkdir -p "$w/restored"
unshare -m --propagation private bash -c 'set -e; m=$(mktemp -d); cm=$1/tools/disk/container-mount.sh
	trap "set +e; if mountpoint -q \"$m\"; then \"$cm\" -u \"$m\"; fi; rmdir \"$m\"" EXIT
	"$cm" -o readwrite "$2" "$m"
	cp "$m/private/var/tmp/beringia-cx/os.dmg" "$m/private/var/tmp/beringia-cx/app.dmg" "$3/"' _ "$root" "$img" "$w/restored" ||
	die "copying the restored images out of the bootstrap"
rm -rf "$out.tmp"
"$beringia" image cryptex1 --firmware "$ota/boot/Firmware" --restored "$w/restored" "$out.tmp"
(cd "$out.tmp" && sha256sum -- * > SHA256SUMS)
chown -R "$owner:" "$out.tmp"
mv "$out.tmp" "$out"
cat "$out/SHA256SUMS"
ok=1
log "restored: $out (bootstrap run $run_id)"
