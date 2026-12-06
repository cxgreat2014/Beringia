#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build apfsprogs (mkapfs, apfsck) at the pinned revision with Beringia's patches, for the system image
# (docs/adr/0011-apfs-container-image.md). Run as your user.
#
#   tools/disk/build-apfsprogs.sh        ->  $BERINGIA_APFSPROGS/mkapfs/mkapfs, $BERINGIA_APFSPROGS/apfsck/apfsck
#
# APFSPROGS_GIT and APFSPROGS_COMMIT (scripts/lib/env.sh) pin the upstream (v0.2.1); the patches are
# tools/disk/apfsprogs/*.patch, applied in order to a clean checkout of that commit, so a second run gives the same
# tree. The first one patches mkapfs to make several volumes, with roles and a volume group (-V, -G). Cloning needs
# github.com (git honours https_proxy / ALL_PROXY where WSL cannot reach it directly).
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
src=$BERINGIA_APFSPROGS
[ "$(id -u)" != 0 ] || die "run as your user: the checkout and the binaries are yours"
if [ ! -d "$src/.git" ]; then
	log "cloning $APFSPROGS_GIT into $src"
	git clone -q "$APFSPROGS_GIT" "$src"
fi
git -C "$src" cat-file -e "$APFSPROGS_COMMIT^{commit}" 2> /dev/null || git -C "$src" fetch -q origin ||
	die "cannot fetch $APFSPROGS_GIT"
git -C "$src" checkout -q --detach "$APFSPROGS_COMMIT"
# the patches go onto exactly the pinned tree: drop earlier patches and build outputs
git -C "$src" reset -q --hard
git -C "$src" clean -q -fdx
for p in "$BERINGIA_ROOT"/tools/disk/apfsprogs/*.patch; do
	git -C "$src" apply --whitespace=nowarn "$p" || die "$(basename "$p") does not apply to $APFSPROGS_COMMIT"
	log "applied $(basename "$p")"
done
for d in lib mkapfs apfsck; do
	make -s -C "$src/$d" > /dev/null
done
log "mkapfs and apfsck in $src ($(git -C "$src" rev-parse --short HEAD) + $(ls "$BERINGIA_ROOT"/tools/disk/apfsprogs/*.patch | wc -l) patch(es))"
