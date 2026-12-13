#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# The loopback test of the ring transport (ring_test.c, on native/include/beringia/ring.h) on Linux: a small ring that every long
# message wraps and streams through, the default 1 MiB ring, the same under AddressSanitizer and UBSan, and OPEN
# refused as an older loader (-ENOSYS) and a host without beringia-gpud (-ENODEV) refuse it.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
cc=${CC:-cc}
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
flags=(-O2 -g -Wall -Wextra -Werror -pthread -DXR_RING_FAKE -I"$here" -I"$root/gpu/dxg/src" -I"$root/native/include"
	-I"$root/native/macos/kexts/BeringiaFramebuffer" -I"$root/gpu/remote")
srcs=("$here/ring_test.c" "$root/gpu/dxg/src/xr_ring.c")
"$cc" "${flags[@]}" "${srcs[@]}" -o "$out/ring_test"
"$cc" "${flags[@]}" -fsanitize=address,undefined -fno-sanitize-recover=undefined "${srcs[@]}" -o "$out/ring_test_asan"
"$out/ring_test" 3000
RING_DATA=1048576 "$out/ring_test" 3000
RING_DATA=65536 "$out/ring_test_asan" 1500
FAKE_ENOSYS=1 "$out/ring_test"
FAKE_ENODEV=1 "$out/ring_test"
echo "ring tests: PASS"
