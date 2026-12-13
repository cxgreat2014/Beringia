#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# dzn's allocations per command buffer. crates/gpud-loopclient/tests/c/bench.c against the bridge in the process (bench-local) makes 1,020
# dispatches, each in a command buffer of its own, committed and waited for. Under strace, this counts the
# LX_DXCREATEALLOCATION ioctls the process makes in that part (_IOWR(0x47, 0x06), include/uapi/misc/d3dkmthk.h of the
# WSL2 kernel; the part is between the bench's "empty" and "dispatch" report lines). Each is a round trip to the
# host, and the first of the eight or nine that creating and destroying a committed resource takes. Without
# patches/mesa-dzn/0001 dzn creates a 4 MiB upload buffer in every command buffer that dispatches or draws with
# dynamic buffers, one allocation and more per dispatch; with it the command buffers hand the buffers on. The test
# fails when the part creates more than ALLOC_MAX allocations (default 60: the bench's three buffers, its pipeline,
# and the upload buffers in flight at once). Opening the device creates about 400 by itself, which is not counted.
# Needs `cargo xtask gpud`'s output, gpu/dxg/scripts/build-dzn.sh's dzn, test-m2v-remote.sh's t2.metallib, and strace.
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
dzn=$BERINGIA_WORK/gpu/dzn
out=$BERINGIA_GPUD_OUT
metallib=$dzn/xnulinux/gpu/xnu-m2v-remote/t2.metallib
loader=${VULKAN_LOADER:-/usr/lib/x86_64-linux-gnu/libvulkan.so.1}
max=${ALLOC_MAX:-60}
command -v strace > /dev/null || die "strace is not installed"
[ -x "$out/bench-local" ] || die "run cargo xtask gpud first"
[ -f "$metallib" ] || die "no $metallib: run gpu/dxg/scripts/test-m2v-remote.sh once"
[ -f "$dzn/dzn_icd.json" ] || die "run gpu/dxg/scripts/build-dzn.sh first"
export MESA_SHADER_CACHE_DIR=$dzn/cache/mesa
results=$out/results
mkdir -p "$results" "$MESA_SHADER_CACHE_DIR"
trace=$results/alloc-churn.strace
strace -f -e trace=ioctl,write -o "$trace" stdbuf -oL "$out/bench-local" "$loader" "$dzn/dzn_icd.json" "$metallib" 100 0 \
	> "$results/alloc-churn.log" 2>&1 || { tail -3 "$results/alloc-churn.log"; die "bench-local failed under strace"; }
grep -q '^bench: dispatch' "$results/alloc-churn.log" || die "the bench made no dispatches ($results/alloc-churn.log)"
read -r created all opening < <(awk '
	/write\(1, "bench: empty/ { part = 1 }
	/write\(1, "bench: dispatch/ { part = 2 }
	/_IOC\([^)]*, 0x47, 0x0?6, / { if (part == 1) created++; else if (!part) opening++ }
	/_IOC\([^)]*, 0x47, / { if (part == 1) all++ }
	END { print created + 0, all + 0, opening + 0 }' "$trace")
rm -f "$trace"
echo "alloc-churn: $created allocations created in 1,020 dispatches ($all dxg ioctls in that part; $opening allocations before it); at most $max allowed"
if [ "$created" -le "$max" ]; then echo "alloc-churn: as expected"; else echo "alloc-churn: FAILED"; exit 1; fi
