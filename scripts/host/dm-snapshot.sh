#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build the device-mapper snapshot target (dm-snapshot.ko) for the running WSL kernel, for the per-run disk snapshots of
# scripts/run/disk-copy.sh (docs/adr/0009-two-instances.md). The WSL kernel has it as a module (CONFIG_DM_SNAPSHOT=m)
# but ships no modules. Run as your user:
#
#   scripts/host/dm-snapshot.sh        prints the module's path
#
# A kernel tree that has built its modules has it already ($LINUX_KDIR/drivers/md/dm-snapshot.ko), and disk-copy.sh
# uses that one. Otherwise this builds it out of tree from that tree's own sources, into
# $BERINGIA_WORK/deps/dm-snapshot/, where disk-copy.sh looks next (or set BERINGIA_DM_SNAPSHOT_KO).
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"
md=$LINUX_KDIR/drivers/md
[ -f "$md/dm-snap.c" ] || die "no $md/dm-snap.c: LINUX_KDIR must be the running kernel's tree (scripts/host/wsl-kernel.sh)"
grep -q '^CONFIG_DM_SNAPSHOT=m' "$LINUX_KDIR/.config" || die "the kernel's configuration has no CONFIG_DM_SNAPSHOT=m"
if [ -f "$md/dm-snapshot.ko" ]; then
	echo "$md/dm-snapshot.ko"
	exit 0
fi
out=$BERINGIA_WORK/deps/dm-snapshot
mkdir -p "$out"
# the objects of drivers/md/Makefile's dm-snapshot-y, and its private headers from the tree itself
objs="dm-snap.o dm-exception-store.o dm-snap-transient.o dm-snap-persistent.o"
for o in $objs; do cp -f "$md/${o%.o}.c" "$out/"; done
printf '%s\n' '# SPDX-License-Identifier: GPL-2.0-only' 'obj-m := dm-snapshot.o' "dm-snapshot-y := $objs" \
	"ccflags-y := -I$md" > "$out/Kbuild"
make -s -C "$LINUX_KDIR" M="$out" modules >&2
echo "$out/dm-snapshot.ko"
