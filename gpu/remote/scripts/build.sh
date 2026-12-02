#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# beringia-gpud and the loopback client of gpu/remote, built against xnulinux's gpu/xnu-m2v-remote at the commit
# gpu/dxg/scripts/xnulinux.sh pins (its server.c and client.c are compiled in unchanged from that checkout; nothing of
# it is copied here) and the bridge that gpu/dxg/scripts/test-m2v-remote.sh builds for Linux.
#
# Output in $BERINGIA_WORK/gpu/remote (or $BERINGIA_GPUD_OUT):
#   beringia-gpud          the daemon (gpud.c): /dev/beringia-gpu, loop:PATH or TCP
#   libxnu_m2v_ring.so     client.c on the loopback ring, or TCP without XM2V_RING (loopclient.c)
#   bench-ring, t2-ring, t3-ring, bgr10-ring    test/bench.c, xnulinux's t2.c and t3.c, and test/bgr10.c against
#                          that library
#   bench-local, bgr10-local    test/bench.c and test/bgr10.c against the bridge itself, in the process
#   ringtest               test/ringtest.c: the ring alone, no GPU
# BERINGIA_M2V_BRIDGE: another build of the bridge's directory (its libxnu_m2v.so), which the daemon and the -local
# tests then load (their run path), e.g. one built against a metal2vulkan tree with a patch under test.
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
. "$(dirname "$0")/../../dxg/scripts/xnulinux.sh"
here=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$here/../.." && pwd)
bridge=${BERINGIA_M2V_BRIDGE:-$BERINGIA_WORK/gpu/dzn/m2v-bridge/target/release}
out=${BERINGIA_GPUD_OUT:-$BERINGIA_WORK/gpu/remote}
remote=$xnulinux/gpu/xnu-m2v-remote
[ -f "$bridge/libxnu_m2v.so" ] ||
	die "no $bridge/libxnu_m2v.so: gpu/dxg/scripts/test-m2v-remote.sh builds the bridge for Linux"

fetch_xnulinux
# gen.py reads xnu_m2v.h where xnulinux keeps the bridge, which test-m2v-remote.sh links to Beringia's
[ -f "$xnulinux/gpu/xnu-cpu-metal/src/xnu-m2v-bridge/include/xnu_m2v.h" ] ||
	die "no bridge header in $xnulinux: run gpu/dxg/scripts/test-m2v-remote.sh once"
(cd "$remote" && python3 gen.py > /dev/null)

mkdir -p "$out"
inc=(-I"$here" -I"$root/xnu/include" -I"$root/host/include" -I"$root/tests/gpu/kmod" -I"$remote"
	-I"$root/gpu/cpu-metal/src/m2v-bridge/include")
# xnulinux's own flags (its build.sh), and ours are kept warning-free under them
cflags=(-O2 -g -Wall -Wno-discarded-qualifiers -Wno-unused-function -pthread)
log "beringia-gpud"
gcc "${cflags[@]}" "${inc[@]}" "$here/gpud.c" "$here/gpudev.c" "$here/ringio.c" "$here/gputrace.c" \
	-L"$bridge" -lxnu_m2v -Wl,-rpath,"$bridge" -o "$out/beringia-gpud"
log "libxnu_m2v_ring.so"
gcc "${cflags[@]}" "${inc[@]}" -fPIC -shared "$here/loopclient.c" "$here/ringio.c" -o "$out/libxnu_m2v_ring.so"
log "tests"
gcc "${cflags[@]}" -Wextra "${inc[@]}" "$here/test/ringtest.c" "$here/ringio.c" -o "$out/ringtest"
# shellcheck disable=SC2016  # $ORIGIN is the dynamic linker's, not the shell's
origin='-Wl,-rpath,$ORIGIN'
gcc "${cflags[@]}" "${inc[@]}" "$here/test/bench.c" -L"$out" -lxnu_m2v_ring "$origin" -o "$out/bench-ring"
gcc "${cflags[@]}" "${inc[@]}" "$here/test/bench.c" -L"$bridge" -lxnu_m2v -Wl,-rpath,"$bridge" -o "$out/bench-local"
gcc "${cflags[@]}" -Wextra "${inc[@]}" "$here/test/bgr10.c" -L"$out" -lxnu_m2v_ring "$origin" -lm -o "$out/bgr10-ring"
gcc "${cflags[@]}" -Wextra "${inc[@]}" "$here/test/bgr10.c" -L"$bridge" -lxnu_m2v -Wl,-rpath,"$bridge" -lm \
	-o "$out/bgr10-local"
gcc "${cflags[@]}" "${inc[@]}" "$remote/t2.c" -L"$out" -lxnu_m2v_ring "$origin" -o "$out/t2-ring"
gcc "${cflags[@]}" "${inc[@]}" "$remote/t3.c" -L"$out" -lxnu_m2v_ring "$origin" -o "$out/t3-ring"
# t3 ends the renderer with pkill -f xm2v-server.t3: the daemon under that name
ln -sfn beringia-gpud "$out/xm2v-server.t3"
log "built in $out (xnulinux $xnulinux_commit)"
