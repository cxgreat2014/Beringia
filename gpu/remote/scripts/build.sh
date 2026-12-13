#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# beringia-gpud and the loopback client of gpu/remote, built against the same patched xnulinux gpu/xnu-m2v-remote
# checkout used by the TCP and macOS builds (gpu/dxg/scripts/xnulinux.sh applies patches/xnulinux once), and the
# bridge that gpu/dxg/scripts/test-m2v-remote.sh builds for Linux. Nothing of xnulinux is committed here.
#
# Output in $BERINGIA_GPUD_OUT (scripts/lib/env.sh: $BERINGIA_WORK/gpu/remote):
#   beringia-gpud          the daemon (gpud.c): /dev/beringia-gpu, loop:PATH or TCP
#   (the *-ring programs link crates/gpud-loopclient's libxnu_m2v_ring.a: client.c on the loopback ring, or TCP
#    without XM2V_RING)
#   bench-ring, t2-ring, t3-ring    test/bench.c and xnulinux's t2.c and t3.c against that library
#   bench-local            test/bench.c against the bridge itself, in the process
#   bgr10-ring, bgr10-local test/bgr10.c through the ring and against the bridge itself
#   display-readback-ring, display-readback-local  fused display ABI, whole/changed-page and padded-stride tests
#   ringtest               test/ringtest.c: the ring alone, no GPU
#   readback-offload       test/readback_offload.c: a get_bytes must not make a later light op wait (TCP, pipelined)
#   capture-ring-test      test/capture_ring_test.c: the capture wire format and chunk sender/parser on a ring
#   capture-surface-test   test/capture_surface_test.c: the two-slot surface registry with a fake publish and clock
#   capture-rings-test     test/capture_rings_test.c: two capture rings with a chunk split across drains (loopback)
#   capture-open-test      test/capture_open_test.c: one ring open with chosen flags through the loopback device or the
#                          guest stand-in (tests/gpu/kmod), for the capture ring's opening path
#   capture-chain-test     test/capture_chain_test.c: a capture producer -> gpud's loopback -> viewer-link v2 ->
#                          a fake relay (SETUP/FRAME/UNMAP/ACK), including the 1080p end-to-end rate case
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
. "$(dirname "$0")/../../dxg/scripts/xnulinux.sh"
here=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$here/../.." && pwd)
bridge=$BERINGIA_WORK/gpu/dzn/m2v-bridge/target/release
out=$BERINGIA_GPUD_OUT
remote=$xnulinux/gpu/xnu-m2v-remote
[ -f "$bridge/libxnu_m2v.so" ] ||
	die "no $bridge/libxnu_m2v.so: gpu/dxg/scripts/test-m2v-remote.sh builds the bridge for Linux"

fetch_xnulinux
# gen.py reads xnu_m2v.h where xnulinux keeps the bridge, which test-m2v-remote.sh links to Beringia's; pass ours
# explicitly as well, so an op added to Beringia's header is generated even when that checkout has not been refreshed
[ -f "$xnulinux/gpu/xnu-cpu-metal/src/xnu-m2v-bridge/include/xnu_m2v.h" ] ||
	die "no bridge header in $xnulinux: run gpu/dxg/scripts/test-m2v-remote.sh once"
(cd "$remote" && python3 gen.py "$root/gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h" > /dev/null)

mkdir -p "$out"
inc=(-I"$here" -I"$root/native/include" -I"$root/native/linux/host/include" -I"$root/tests/gpu/kmod" -I"$remote"
	-I"$root/gpu/cpu-metal/src/m2v-bridge/include")
# xnulinux's own flags (its build.sh), and ours are kept warning-free under them. BERINGIA_GPUD_SANITIZE=address
# selects an instrumented debug build for crash forensics; normal builds remain optimized.
cflags=(-g -Wall -Wno-discarded-qualifiers -Wno-unused-function -pthread)
if [ -n "${BERINGIA_GPUD_SANITIZE:-}" ]; then
	cflags+=(-O1 "-fsanitize=${BERINGIA_GPUD_SANITIZE}" -fno-omit-frame-pointer)
else
	cflags+=(-O2)
fi
log "beringia-gpud"
gcc "${cflags[@]}" "${inc[@]}" "$here/gpud.c" "$here/gpudev.c" "$here/ringio.c" "$here/gputrace.c" "$here/viewer_link.c" \
	"$here/viewer_link2.c" "$here/capture_ring.c" "$here/capture_surface.c" "$here/present_dump.c" "$here/shots.c" \
	-L"$bridge" -lxnu_m2v -Wl,-rpath,"$bridge" -lz -o "$out/beringia-gpud"
log "libxnu_m2v_ring.a (crates/gpud-loopclient)"
(cd "$root" && BERINGIA_XNULINUX_REMOTE="$remote" cargo xtask build -q --release -p beringia-gpud-loopclient --features client)
rm -f "$out/libxnu_m2v_ring.so"   # the C loop client's, before crates/gpud-loopclient
# a Rust staticlib and the system libraries it needs (cargo rustc -- --print native-static-libs)
ringlib=("$BERINGIA_BUILD/target/release/libxnu_m2v_ring.a" -lgcc_s -lutil -lrt -lpthread -lm -ldl)
log "tests"
gcc "${cflags[@]}" -Wextra "${inc[@]}" "$here/test/ringtest.c" "$here/ringio.c" -o "$out/ringtest"
gcc "${cflags[@]}" -Wextra "${inc[@]}" "$here/test/capture_ring_test.c" "$here/capture_ring.c" \
	-o "$out/capture-ring-test"
gcc "${cflags[@]}" -Wextra "${inc[@]}" "$here/test/capture_surface_test.c" "$here/capture_surface.c" \
	-o "$out/capture-surface-test"
gcc "${cflags[@]}" -Wextra "${inc[@]}" "$here/test/capture_rings_test.c" -o "$out/capture-rings-test"
gcc "${cflags[@]}" -Wextra "${inc[@]}" "$here/test/capture_open_test.c" -o "$out/capture-open-test"
gcc "${cflags[@]}" -Wextra "${inc[@]}" -pthread "$here/test/capture_chain_test.c" "$here/capture_ring.c" \
	"$here/viewer_link2.c" -o "$out/capture-chain-test"
# shellcheck disable=SC2016  # $ORIGIN is the dynamic linker's, not the shell's
origin='-Wl,-rpath,$ORIGIN'
gcc "${cflags[@]}" "${inc[@]}" "$here/test/bench.c" "${ringlib[@]}" -o "$out/bench-ring"
gcc "${cflags[@]}" "${inc[@]}" "$here/test/bench.c" -L"$bridge" -lxnu_m2v -Wl,-rpath,"$bridge" -o "$out/bench-local"
gcc "${cflags[@]}" "${inc[@]}" "$here/test/bgr10.c" "${ringlib[@]}" -lm -o "$out/bgr10-ring"
gcc "${cflags[@]}" "${inc[@]}" "$here/test/bgr10.c" -L"$bridge" -lxnu_m2v -Wl,-rpath,"$bridge" -lm -o "$out/bgr10-local"
gcc "${cflags[@]}" -Wextra "${inc[@]}" -pthread "$here/test/display_readback.c" "${ringlib[@]}" -o "$out/display-readback-ring"
gcc "${cflags[@]}" -Wextra "${inc[@]}" -pthread "$here/test/display_readback.c" -L"$bridge" -lxnu_m2v -Wl,-rpath,"$bridge" -o "$out/display-readback-local"
gcc "${cflags[@]}" -Wextra "${inc[@]}" -pthread "$here/test/readback_offload.c" "${ringlib[@]}" -o "$out/readback-offload"
gcc "${cflags[@]}" "${inc[@]}" "$remote/t2.c" "${ringlib[@]}" -o "$out/t2-ring"
gcc "${cflags[@]}" "${inc[@]}" "$remote/t3.c" "${ringlib[@]}" -o "$out/t3-ring"
# t3 ends the renderer with pkill -f xm2v-server.t3: the daemon under that name
ln -sfn beringia-gpud "$out/xm2v-server.t3"
log "built in $out (xnulinux $xnulinux_commit)"
