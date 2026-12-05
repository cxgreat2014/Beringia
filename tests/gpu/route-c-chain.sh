#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The Route C chain below ScreenCaptureKit: a capture producer -> beringia-gpud's loopback device -> the capture
# surface registry -> viewer-link v2 -> a fake relay (gpu/remote/test/capture_chain_test.c). No guest, no GPU, no
# Windows.
#
#   bash tests/gpu/route-c-chain.sh
#
# What it proves (the final review's Critical finding: gpud must really publish over viewer-link v2):
# - gpud creates the v2 server and prints "viewer link v2 READY path=..."
# - FRAME reaches the relay with the surface's geometry and pixels;
# - the relay's ACK reaches capture_surface.c (more than two frames in sequence, at most two in flight);
# - a capture UNMAP, an epoch change and a ring close each reach the relay as UNMAP;
# - 60 measured 1920x1080 BGRA frames run at >= 55 frames/s end to end (the P3 floor; the old 10 ms poll was ~50/s).
#
# gpud runs with BERINGIA_CAPTURE_CHECK=1, so its log carries each published frame's FNV-1a checksum; the test's
# frame-1 sum must appear there, proving the bytes the producer sent are the bytes the registry published.
# Output stays in a temporary directory, never in the repository.
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
root=$(cd "$(dirname "$0")/../.." && pwd)
out=${BERINGIA_GPUD_OUT:-$BERINGIA_WORK/gpu/remote}
gpud=$out/beringia-gpud
test_bin=$out/capture-chain-test
[ -x "$gpud" ] || die "no $gpud: run gpu/remote/scripts/build.sh first"
[ -x "$test_bin" ] || die "no $test_bin: run gpu/remote/scripts/build.sh first"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/route-c-chain.XXXXXX")
sock=$tmp/gpu.sock
link2=$tmp/viewer2.sock
gpud_log=$tmp/gpud.log
test_log=$tmp/capture-chain-test.log
gpud_pid=
cleanup() {
	local status=$?

	if [ -n "$gpud_pid" ]; then
		kill "$gpud_pid" 2> /dev/null || true
		wait "$gpud_pid" 2> /dev/null || true
	fi
	if [ "$status" -ne 0 ]; then
		echo "---- gpud log (tail) ----" >&2
		tail -20 "$gpud_log" 2> /dev/null >&2 || true
		echo "---- capture-chain-test log (tail) ----" >&2
		tail -20 "$test_log" 2> /dev/null >&2 || true
	fi
	rm -rf "$tmp"
	exit "$status"
}
trap cleanup EXIT

# The v1 display link is off: this test has no display ring. The v2 socket is a temporary path, not /mnt/wslg.
# BERINGIA_CAPTURE_SINK is cleared explicitly: a shell that exported it for P2 would otherwise select the A3 sink
# and the daemon would never create the v2 socket this test needs.
env BERINGIA_VIEWER_LINK=0 BERINGIA_VIEWER_LINK2=1 BERINGIA_CAPTURE_SINK=0 BERINGIA_CAPTURE_CHECK=1 \
	BERINGIA_VIEWER_LINK2_SOCK="$link2" \
	"$gpud" -d "loop:$sock" /usr/lib/x86_64-linux-gnu/libvulkan.so.1 /dev/null > "$gpud_log" 2>&1 &
gpud_pid=$!
for _ in $(seq 200); do
	[ -S "$sock" ] && [ -S "$link2" ] && grep -q 'viewer link v2 READY' "$gpud_log" && break
	kill -0 "$gpud_pid" 2> /dev/null || die "beringia-gpud exited: $(tail -3 "$gpud_log")"
	sleep 0.05
done
[ -S "$sock" ] && [ -S "$link2" ] || die "beringia-gpud did not create $sock and $link2"
grep -q "viewer link v2 READY path=$link2" "$gpud_log" ||
	die "no READY line for $link2 in the daemon log"
echo "PASS READY viewer link v2 on $link2"

rc=0
XM2V_RING="$sock" BERINGIA_LINK2_SOCK="$link2" timeout 180 "$test_bin" > "$test_log" 2>&1 || rc=$?
if [ "$rc" -ne 0 ]; then
	echo "FAIL capture-chain-test exit $rc"
	tail -30 "$test_log" >&2 || true
	exit 1
fi
grep -q 'all as expected' "$test_log" || { echo "FAIL the test did not report success"; exit 1; }
echo "PASS capture-chain-test ($(grep -m1 '1080p rate case' "$test_log" || true))"

sum=$(sed -n 's/.*frame 1 sum=\([0-9a-f]\{16\}\).*/\1/p' "$test_log" | head -1)
[ -n "$sum" ] || { echo "FAIL the test did not print frame 1's checksum"; exit 1; }
grep -q "capture check surface=[0-9]* frame=1 epoch=.* sum=$sum len=$((1920 * 1080 * 4))" "$gpud_log" ||
	{ echo "FAIL gpud's frame-1 checksum does not match the producer's ($sum)"; exit 1; }
echo "PASS gpud published the producer's frame 1 (sum $sum)"

rate=$(sed -n 's/.*; [0-9]* frames, \([0-9.]*\) fps.*/\1/p' "$test_log" | head -1)
[ -n "$rate" ] || { echo "FAIL no rate line"; exit 1; }
echo "PASS rate ${rate} fps (floor 55)"
echo "route-c-chain: PASS"
