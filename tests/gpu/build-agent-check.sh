#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Cross-build the guest capture agent and check that what came out is the program we meant to build.
#
#   bash tests/gpu/build-agent-check.sh
#
# The build is `cargo xtask macos beringia-capture` (crates/guest-capture, linked by darwin-cc with the macOS SDK and
# ld64.lld). This does not run the agent: the guest that has ScreenCaptureKit and the capture ring is a macOS
# run, not this Linux side. What it can prove here is that the source compiles and links against ScreenCaptureKit
# and IOSurface, is a 64-bit Mach-O, and carries the --synthetic path that tells the ring/agent apart from SCK/TCC.
# llvm-objdump reads the load commands when it is available; otherwise the dylib paths and the usage strings are
# still in the file, so plain strings is the fallback (nothing is installed for this check).
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
root=$(cd "$(dirname "$0")/../.." && pwd)
agent_out=
if [ -z "${BERINGIA_MACOS_OUT:-}" ]; then
	agent_out=$(mktemp -d)
	out=$agent_out
else
	out=$BERINGIA_MACOS_OUT
fi
bin=$out/beringia-capture
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"; [ -z "$agent_out" ] || rm -rf "$agent_out"' EXIT

fail() {
	echo "FAIL $*" >&2
	exit 1
}

echo "==> building beringia-capture into $out"
(cd "$root" && BERINGIA_MACOS_OUT="$out" cargo xtask macos beringia-capture) || fail "cargo xtask macos beringia-capture"

[ -f "$bin" ] || fail "no $bin"
[ -x "$bin" ] || fail "$bin is not executable"

# 64-bit little-endian Mach-O: the first four bytes are 0xfeedfacf, stored cf fa ed fe.
magic=$(od -An -tx1 -N4 "$bin" | tr -d ' \n')
[ "$magic" = "cffaedfe" ] || fail "$bin is not a 64-bit little-endian Mach-O (magic '$magic')"
echo "PASS mach-o magic $magic"

strings -a "$bin" > "$tmp/strings"
for s in --synthetic --all --window-id --owner --seconds --fps --delay; do
	grep -q -- "$s" "$tmp/strings" || fail "the usage string $s is not in $bin"
done
echo "PASS usage strings (--synthetic --all --window-id --owner --seconds --fps --delay)"

objdump=
for c in "${LLVM_BIN:-/usr/lib/llvm-21/bin}/llvm-objdump" llvm-objdump-21 llvm-objdump; do
	if command -v "$c" > /dev/null 2>&1; then
		objdump=$c
		break
	fi
done
if [ -n "$objdump" ] && "$objdump" --macho --dylibs-used "$bin" > "$tmp/dylibs" 2> /dev/null; then
	grep -q ScreenCaptureKit "$tmp/dylibs" || fail "$bin does not link ScreenCaptureKit"
	grep -q IOSurface "$tmp/dylibs" || fail "$bin does not link IOSurface"
	echo "PASS dylibs-used ($objdump --macho --dylibs-used): ScreenCaptureKit IOSurface"
else
	# The load commands name the framework paths, so strings sees them even without llvm-objdump.
	grep -q 'ScreenCaptureKit.framework' "$tmp/strings" || fail "$bin does not name ScreenCaptureKit.framework"
	grep -q 'IOSurface.framework' "$tmp/strings" || fail "$bin does not name IOSurface.framework"
	echo "PASS dylibs (strings fallback): ScreenCaptureKit.framework IOSurface.framework"
fi

echo "PASS beringia-capture: $bin"
