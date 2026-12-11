#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build a redistributable Beringia WSL runtime archive for a specific WSL kernel version.
#
#   scripts/release/bundle.sh --version VER --kernel KVER --staging DIR --out DIR
#
# Per ADR 0014 / Decision D2, NO Apple binaries, headers, KDK files, XNU binaries, kernel collections,
# macOS disk images, or DSMOS keys may enter the bundle. A compliance scan runs before archiving and
# aborts the build on any match.
set -euo pipefail

VERSION=""
KERNEL=""
STAGING=""
OUT_DIR=""

while [ $# -gt 0 ]; do
	case $1 in
	--version) VERSION=$2; shift 2 ;;
	--kernel) KERNEL=$2; shift 2 ;;
	--staging) STAGING=$2; shift 2 ;;
	--out) OUT_DIR=$2; shift 2 ;;
	-h|--help)
		echo "usage: $0 --version VER --kernel KVER --staging DIR --out DIR"
		exit 0 ;;
	*) echo "error: unknown option: $1" >&2; exit 2 ;;
	esac
done

[ -n "$VERSION" ] || { echo "error: --version is required" >&2; exit 2; }
[ -n "$KERNEL" ]  || { echo "error: --kernel is required" >&2; exit 2; }
[ -n "$STAGING" ] && [ -d "$STAGING" ] || { echo "error: --staging directory not found: $STAGING" >&2; exit 2; }
[ -n "$OUT_DIR" ] || { echo "error: --out is required" >&2; exit 2; }

REPO_ROOT=$(cd "$(dirname "$0")/../.." && pwd)

# Compliance gate (D2 / ADR 0014): fail immediately if any Apple / KDK / XNU / OSK artifact is staged.
scan_forbidden() {
	local dir=$1 bad=0
	while IFS= read -r -d '' f; do
		local base=${f##*/}
		case $base in
		Apple*.kext|*.kc|*.pkg|*.dmg|*.ipsw|*.osk|*.key|kernel.development|kernel.release|system.warm.img|system.container.img|system.cryptex.img|system.golden.img|dyld_shared_cache*|KernelDebugKit*|Dont\ Steal\ Mac\ OS\ X*)
			echo "COMPLIANCE ERROR: forbidden Apple/secret artifact in staging: $f" >&2
			bad=1 ;;
		esac
		case $f in
		*/KDK/*|*/KernelDebugKit*|*/AppleInternal/*|*/PrivateHeaders/platform/*)
			echo "COMPLIANCE ERROR: forbidden KDK path in staging: $f" >&2
			bad=1 ;;
		esac
	done < <(find "$dir" -mindepth 1 -print0)
	return "$bad"
}

scan_forbidden "$STAGING"

mkdir -p "$OUT_DIR"
cp "$REPO_ROOT/NOTICE.md" "$OUT_DIR/THIRD-PARTY-NOTICES.txt"
cat >> "$OUT_DIR/THIRD-PARTY-NOTICES.txt" <<'EOF'

Source availability:
  Beringia (GPL-2.0-only): https://github.com/cxgreat2014/Beringia
  Linux WSL2 kernel (GPL-2.0): https://github.com/microsoft/WSL2-Linux-Kernel
  Mesa / dzn (MIT): https://gitlab.freedesktop.org/mesa/mesa
  LLVM / cctools / OpenCorePkg / apfsprogs: pinned commits in scripts/lib/env.sh
  Apple macOS, KDK, XNU binaries, and DSMOS keys are NOT included in this package.
EOF

BASE="beringia-runtime-${VERSION}-wsl${KERNEL}"
if command -v zstd >/dev/null 2>&1; then
	ARCHIVE="$OUT_DIR/${BASE}.tar.zst"
	tar -C "$STAGING" -cf - . | zstd -q -T0 -o "$ARCHIVE"
else
	ARCHIVE="$OUT_DIR/${BASE}.tar.gz"
	tar -C "$STAGING" -czf "$ARCHIVE" .
fi

(
	cd "$OUT_DIR"
	sha256sum "$(basename "$ARCHIVE")" "THIRD-PARTY-NOTICES.txt" > SHA256SUMS
)
echo "bundled: $ARCHIVE"
