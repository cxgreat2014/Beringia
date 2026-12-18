#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# A command buffer abandoned while it records, then its command pool taken back, on dzn:
# crates/gpud-loopclient/tests/c/abandon.c against the bridge in the process (abandon-local), each variant in a
# process of its own, ROUNDS rounds (default 200). On 2026-12-18 beringia-gpud's serving process died of signal 11 in
# NVIDIA's D3D12 driver under this sequence (docs/current-issues.md): dzn_cmd_buffer_reset closed the recording list
# after it had dropped what the list refers to; patches/mesa-dzn/0004 is the fix this test holds. Prints one line a
# variant, "abandon: VARIANT ok" or "abandon: VARIANT died of signal N in round R"; fails when one died, hung
# (VARIANT_TIMEOUT seconds, default 900) or failed.
# Result on 2026-12-18 (RTX 3060 Ti, dzn with patches 0001-0003): no variant faults in 200 rounds, so the sequence as
# modelled here is not what the driver faulted on, and the test guards a sequence that is legal and works. Keep
# ROUNDS at a few hundred: a command buffer released with its encoder never ended is never given back (about 4.9 MB
# of address space each, its upload buffer), and near 1,700 rounds of unended or freed D3D12 removes the device.
# Needs `cargo xtask gpud`'s output, gpu/dxg/scripts/build-dzn.sh's dzn and test-m2v-remote.sh's t2.metallib.
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
dzn=$BERINGIA_WORK/gpu/dzn
out=$BERINGIA_GPUD_OUT
metallib=$dzn/xnulinux/gpu/xnu-m2v-remote/t2.metallib
loader=${VULKAN_LOADER:-/usr/lib/x86_64-linux-gnu/libvulkan.so.1}
rounds=${ROUNDS:-200}
[ -x "$out/abandon-local" ] || die "run cargo xtask gpud first"
[ -f "$metallib" ] || die "no $metallib: run gpu/dxg/scripts/test-m2v-remote.sh once"
[ -f "$dzn/dzn_icd.json" ] || die "run gpu/dxg/scripts/build-dzn.sh first"
export MESA_SHADER_CACHE_DIR=$dzn/cache/mesa ABANDON_CACHE=${ABANDON_CACHE:-/tmp/m2v-cache}
results=$out/results
mkdir -p "$results" "$MESA_SHADER_CACHE_DIR"
bad=0
for v in ${VARIANTS:-unended uncommitted freed}; do
	log=$results/abandon-$v.log
	st=0
	timeout "${VARIANT_TIMEOUT:-900}" "$out/abandon-local" "$loader" "$dzn/dzn_icd.json" "$metallib" "$v" "$rounds" > "$log" 2>&1 || st=$?
	round=$(grep -c '^abandon: round ' "$log" || true)
	if [ "$st" = 0 ] && grep -q "^abandon: $v $rounds rounds ok" "$log"; then
		echo "abandon: $v ok ($rounds rounds)"
	elif [ "$st" = 124 ]; then
		echo "abandon: $v hung in round $((round + 1)) (ended after ${VARIANT_TIMEOUT:-900} s)"
		bad=1
	elif [ "$st" -gt 128 ]; then
		echo "abandon: $v died of signal $((st - 128)) in round $((round + 1))"
		bad=1
	else
		echo "abandon: $v failed (exit $st) in round $((round + 1)): $(tail -1 "$log" | cut -c1-160)"
		bad=1
	fi
done
if [ "$bad" = 0 ]; then echo "abandon: as expected"; else echo "abandon: FAILED"; exit 1; fi
