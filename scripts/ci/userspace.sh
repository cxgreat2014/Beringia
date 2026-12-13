#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# CI: the user-space tests that need no hardware and no GPU, under AddressSanitizer and UBSan (any error is fatal).
#
#   scripts/ci/userspace.sh [OUT]       OUT: where the binaries go (default: a temporary directory)
#
# - gpu/remote: the ring alone (test/ringtest.c on ring.h and ringio.c), plain and sanitized; ring.h also compiled as
#   C++ (the kext side is C++) and as C11 with -pedantic; gpudev.c compiled.
# - gpu/dxg/test/ring (the macOS client's ring transport against a stand-in kext and daemon), when the tree has it: its
#   own run.sh, which builds a sanitized variant itself.
# - tests/chan/loopback.py (the console channel's daemon, CLI and multiplexer over a Unix socket), when the tree has
#   it: with beringia-chand built sanitized.
# Each part prints PASS, FAIL or SKIP; the exit status is the number of failures.
set -uo pipefail
cd "$(dirname "$0")/../.."
root=$PWD
out=${1:-$(mktemp -d)}
mkdir -p "$out"
san=(-fsanitize=address,undefined -fno-sanitize-recover=all -fno-omit-frame-pointer)
export ASAN_OPTIONS=detect_leaks=1:abort_on_error=1 UBSAN_OPTIONS=print_stacktrace=1:halt_on_error=1
fails=0
res() { printf '%-4s %-28s %s\n' "$1" "$2" "${3:-}"; [ "$1" != FAIL ] || fails=$((fails + 1)); }
run() {   # run NAME LOG COMMAND...: PASS when the command succeeds, FAIL with the log's tail otherwise
	local name=$1 logf=$2
	shift 2
	if "$@" > "$logf" 2>&1; then res PASS "$name" "$(tail -1 "$logf" | cut -c1-90)"
	else res FAIL "$name" "$(tail -3 "$logf" | tr '\n' ' ' | cut -c1-200)"; fi
}

# ---- gpu/remote
cc=${CC:-cc} cxx=${CXX:-c++}
inc=(-Igpu/remote -Inative/include -Inative/linux/host/include -Itests/gpu/kmod)
run ringtest-build "$out/ringtest-build.log" "$cc" -O2 -g -Wall -Wextra -Werror -pthread "${inc[@]}" \
	gpu/remote/test/ringtest.c gpu/remote/ringio.c -o "$out/ringtest"
run ringtest-asan-build "$out/ringtest-asan-build.log" "$cc" -O1 -g -Wall -Wextra -Werror -pthread "${san[@]}" "${inc[@]}" \
	gpu/remote/test/ringtest.c gpu/remote/ringio.c -o "$out/ringtest-asan"
[ -x "$out/ringtest" ] && run ringtest "$out/ringtest.log" timeout 300 "$out/ringtest"
[ -x "$out/ringtest-asan" ] && run ringtest-asan "$out/ringtest-asan.log" timeout 900 "$out/ringtest-asan"
printf '#include "beringia/ring.h"\nint main(void) { struct bgr r; return (int)bgr_data_size(4096 + 2 * (1 << 20)) * 0 + (int)sizeof(r) * 0; }\n' \
	> "$out/ring-include.c"
run ring.h-c++ "$out/ring-cxx.log" "$cxx" -std=c++17 -Wall -Wextra -Werror -fsyntax-only -x c++ "${inc[@]}" "$out/ring-include.c"
run ring.h-c11 "$out/ring-c11.log" "$cc" -std=c11 -pedantic -Wall -Wextra -Werror -fsyntax-only "${inc[@]}" "$out/ring-include.c"
run gpudev-compile "$out/gpudev.log" "$cc" -O2 -Wall -Wextra -Werror -fsyntax-only "${inc[@]}" gpu/remote/gpudev.c

# ---- gpu/dxg/test/ring (gpu-xnu's), when present
if [ -x gpu/dxg/test/ring/run.sh ] || [ -f gpu/dxg/test/ring/run.sh ]; then
	run dxg-ring "$out/dxg-ring.log" timeout 900 bash gpu/dxg/test/ring/run.sh
else
	res SKIP dxg-ring "no gpu/dxg/test/ring in this tree"
fi

# ---- tests/chan/loopback.py (console's), when present: beringia-chand sanitized
if [ -f tests/chan/loopback.py ] && [ -f tools/beringia/chand.c ]; then
	# build.sh takes CC as one word: the sanitizer flags go in a wrapper
	printf '#!/bin/sh\nexec %s %s "$@"\n' "$cc" "${san[*]}" > "$out/cc-san"
	chmod +x "$out/cc-san"
	if CC=$out/cc-san BERINGIA_CHAND_OUT="$out/chand" bash tools/beringia/build.sh --linux > "$out/chand-build.log" 2>&1; then
		run chan-loopback "$out/chan-loopback.log" timeout 900 python3 -I tests/chan/loopback.py \
			--daemon "$out/chand/beringia-chand-linux" --keep "$out/chan-work"
	else
		res FAIL chan-loopback "building beringia-chand: $(tail -2 "$out/chand-build.log" | tr '\n' ' ')"
	fi
else
	res SKIP chan-loopback "no tests/chan/loopback.py in this tree"
fi
echo "$fails failed (logs in $out)"
exit "$fails"
