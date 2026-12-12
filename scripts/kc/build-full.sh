#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build the full-system prelinked kernel: Apple's kexts listed in scripts/kc/full-system.kexts plus Beringia's own
# (built first). Output: $BERINGIA_BUILD/kc/prelinkedkernel (scripts/kc/build.sh). Log: $BERINGIA_BUILD/kc/build.log.
#
#   scripts/kc/build-full.sh [--no-kexts]     --no-kexts: use the Beringia kexts as they are built
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../lib/env.sh"
beringia_kexts=(BeringiaDisk BeringiaSMC BeringiaFramebuffer BeringiaInput BeringiaNet BeringiaChannel BeringiaSMB BeringiaFS BeringiaAudio)
if [ "${1:-}" != --no-kexts ]; then
	for k in "${beringia_kexts[@]}"; do
		"$BERINGIA_ROOT/native/macos/kexts/$k/build.sh" > /dev/null || die "building $k failed"
	done
fi
mapfile -t kexts < <(grep -v '^#' "$here/full-system.kexts" | grep -v '^$')
for k in "${beringia_kexts[@]}"; do
	kexts+=("$(realpath --relative-to="$BERINGIA_KDK_EXTENSIONS" "$BERINGIA_BUILD/kexts/$k/$k.kext")")
done
mkdir -p "$BERINGIA_BUILD/kc"
"$here/build.sh" "${kexts[@]}" > "$BERINGIA_BUILD/kc/build.log" 2>&1 || { tail -20 "$BERINGIA_BUILD/kc/build.log" >&2; die "KC build failed"; }
log "KC: $(grep -c 'kcinject: OK' "$BERINGIA_BUILD/kc/build.log") kexts; log $BERINGIA_BUILD/kc/build.log"
