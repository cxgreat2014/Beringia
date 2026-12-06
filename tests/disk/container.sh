#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Offline test of the APFS container writer (phase 0 of docs/adr/0011-apfs-container-image.md), no boot (as root).
#
#   tests/disk/container.sh          (after tools/disk/build-apfsprogs.sh)
#
# Makes a 2 GiB container with mkapfs -V: System and Data in a volume group, Preboot and VM, and checks it with
# apfsck, with tools/disk/apfs-volumes.py (roles, the group, the system volume's inode number space) and with
# linux-apfs-rw: every volume mounts read-only; a directory, a file, a hard link and a symbolic link written into each
# one keep apfsck happy and land in the right inode number space; the build's directory-flag fixup
# (tools/disk/apfs-inode-flags.py --dirs) keeps it happy too. A one-volume container (no -V) is checked as well: it
# must be what mkapfs made before the patch. One PASS or FAIL line per check; exit status 0 only if none failed.
set -uo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (the volumes are mounted)"
mkapfs=$BERINGIA_APFSPROGS/mkapfs/mkapfs apfsck=$BERINGIA_APFSPROGS/apfsck/apfsck
vols="python3 -I $BERINGIA_ROOT/tools/disk/apfs-volumes.py"
[ -x "$mkapfs" ] && [ -x "$apfsck" ] || die "no $mkapfs or $apfsck (tools/disk/build-apfsprogs.sh)"
grep -q '^apfs ' /proc/modules || { if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi; }
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
fails=0
res() { printf '%-4s %-24s %s\n' "$2" "$1" "$3"; [ "$2" != FAIL ] || fails=$((fails + 1)); }
ok() { if "${@:3}" > "$t/out" 2>&1; then res "$1" PASS "$2"; else res "$1" FAIL "$2: $(tail -1 "$t/out")"; fi; }

truncate -s 1G "$t/one.img"
ok one-volume "mkapfs without -V, apfsck" sh -c "'$mkapfs' -L untitled '$t/one.img' && '$apfsck' '$t/one.img'"
$vols --json "$t/one.img" > "$t/one.json" 2>&1
if python3 -I -c 'import json,sys; v=json.load(open(sys.argv[1]))["volumes"]; sys.exit(not (len(v) == 1 and v[0]["role"] == 0 and not v[0]["in_group"] and v[0]["next_obj_id"] == 16))' "$t/one.json"
then res one-volume-layout PASS "one volume, role none, no group"; else res one-volume-layout FAIL "$(head -c 300 "$t/one.json")"; fi

img=$t/four.img
truncate -s 2G "$img"
ok four-volumes "mkapfs -V x4" "$mkapfs" -V BeringiaSystem:system:group -V 'BeringiaSystem - Data:data:group' \
	-V Preboot:preboot -V VM:vm "$img"
ok apfsck "the empty container" "$apfsck" "$img"
$vols --json "$img" > "$t/four.json" 2>&1
python3 -I - "$t/four.json" > "$t/layout" 2>&1 <<'PY'
import json, sys
v = json.load(open(sys.argv[1]))["volumes"]
want = [("BeringiaSystem", 0x1, True), ("BeringiaSystem - Data", 0x40, True), ("Preboot", 0x10, False), ("VM", 0x8, False)]
got = [(x["name"], x["role"], x["in_group"]) for x in v]
assert got == want, got
assert v[0]["group"] and v[0]["group"] == v[1]["group"] and v[2]["group"] is None and v[3]["group"] is None, "group ids"
assert v[0]["next_obj_id"] == 0x0FFFFFFF00000010 and all(x["next_obj_id"] == 16 for x in v[1:]), "next_obj_id"
print("System and Data in group %s; Preboot, VM; system inodes from 0x0FFFFFFF00000010" % v[0]["group"])
PY
if [ $? = 0 ]; then res layout PASS "$(cat "$t/layout")"; else res layout FAIL "$(tail -1 "$t/layout")"; fi

m=$t/m
mkdir -p "$m"
for n in 0 1 2 3; do
	if mount -t apfs -o ro,loop,vol=$n "$img" "$m" 2> "$t/out"; then
		res "mount-ro-vol$n" PASS "$(grep " $m " /proc/mounts | cut -d' ' -f4)"
		umount "$m"
	else
		res "mount-ro-vol$n" FAIL "$(tail -1 "$t/out")"
	fi
done
for n in 0 1 2 3; do
	if mount -t apfs -o readwrite,loop,vol=$n "$img" "$m" 2> "$t/out"; then
		mkdir "$m/d" && echo hello > "$m/d/f" && ln "$m/d/f" "$m/d/h" && ln -s f "$m/d/l"
		ino=$(stat -c %i "$m/d/f")
		umount "$m"
		# the system volume's new inodes are in the group's system space, the others' below it
		if [ "$n" = 0 ]; then [ "$ino" -ge 1152921500311879696 ]; else [ "$ino" -lt 1152921500311879696 ]; fi &&
			res "write-vol$n" PASS "inode $ino" || res "write-vol$n" FAIL "inode $ino in the wrong number space"
	else
		res "write-vol$n" FAIL "$(tail -1 "$t/out")"
	fi
done
ok apfsck-after-writes "the container with a file in each volume" "$apfsck" "$img"

# The build's fixup on each volume (tools/disk/build-container.sh): INODE_NO_RSRC_FORK on every directory, which the
# root and private directories that mkapfs makes lack. apfsck must still pass, and a second pass find nothing to do.
flags="python3 -I $BERINGIA_ROOT/tools/disk/apfs-inode-flags.py --dirs $img"
for n in 0 1 2 3; do $flags "$n" 0x8000; done > "$t/dirs" 2>&1
if grep -q '^volume 0: internal_flags 0x8000 set on [1-9][0-9]* of ' "$t/dirs" && [ "$(grep -c ' set on ' "$t/dirs")" = 4 ]
then res dirs-no-rsrc-fork PASS "$(head -1 "$t/dirs")"; else res dirs-no-rsrc-fork FAIL "$(tail -1 "$t/dirs")"; fi
ok apfsck-after-dirs "the container after the fixup" "$apfsck" "$img"
for n in 0 1 2 3; do $flags "$n" 0x8000; done > "$t/dirs2" 2>&1
if [ "$(grep -c ' set on 0 of ' "$t/dirs2")" = 4 ]; then res dirs-idempotent PASS "nothing left to set"
else res dirs-idempotent FAIL "$(grep -v ' set on 0 of ' "$t/dirs2" | head -1)"; fi
echo "failed $fails"
exit $((fails > 0))
