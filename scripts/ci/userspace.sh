#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# CI: the user-space tests that need no hardware and no GPU, under AddressSanitizer and UBSan (any error is fatal).
#
#   scripts/ci/userspace.sh [OUT]       OUT: where the binaries go (default: a temporary directory)
#
# - native/include/beringia/ring.h compiled as C++ (the kext side is C++) and as C11 with -pedantic (the ring itself is
#   tested in Rust: cargo test -p beringia-gpud --test ring, CI's rust job).
# - gpu/dxg/test/ring (the macOS client's ring transport against a stand-in kext and daemon), when the tree has it: its
#   own run.sh, which builds a sanitized variant itself.
# - the console channel's tests (cargo test -p beringia --test chan: the CLI, its multiplexer and crates/guest-chand
#   over a Unix socket).
# Each part prints PASS, FAIL or SKIP; the exit status is the number of failures.
set -uo pipefail
cd "$(dirname "$0")/../.."
root=$PWD
out=${1:-$(mktemp -d)}
mkdir -p "$out"
export ASAN_OPTIONS=detect_leaks=1:abort_on_error=1 UBSAN_OPTIONS=print_stacktrace=1:halt_on_error=1
fails=0
res() { printf '%-4s %-28s %s\n' "$1" "$2" "${3:-}"; [ "$1" != FAIL ] || fails=$((fails + 1)); }
run() {   # run NAME LOG COMMAND...: PASS when the command succeeds, FAIL with the log's tail otherwise
	local name=$1 logf=$2
	shift 2
	if "$@" > "$logf" 2>&1; then res PASS "$name" "$(tail -1 "$logf" | cut -c1-90)"
	else res FAIL "$name" "$(tail -3 "$logf" | tr '\n' ' ' | cut -c1-200)"; fi
}

# ---- native/include/beringia/ring.h, as the kext (C++) and the C clients include it
cc=${CC:-cc} cxx=${CXX:-c++}
inc=(-Inative/include -Inative/linux/host/include -Itests/gpu/kmod)
printf '#include "beringia/ring.h"\nint main(void) { struct bgr r; return (int)bgr_data_size(4096 + 2 * (1 << 20)) * 0 + (int)sizeof(r) * 0; }\n' \
	> "$out/ring-include.c"
run ring.h-c++ "$out/ring-cxx.log" "$cxx" -std=c++17 -Wall -Wextra -Werror -fsyntax-only -x c++ "${inc[@]}" "$out/ring-include.c"
run ring.h-c11 "$out/ring-c11.log" "$cc" -std=c11 -pedantic -Wall -Wextra -Werror -fsyntax-only "${inc[@]}" "$out/ring-include.c"

# ---- gpu/dxg/test/ring (gpu-xnu's), when present
if [ -x gpu/dxg/test/ring/run.sh ] || [ -f gpu/dxg/test/ring/run.sh ]; then
	run dxg-ring "$out/dxg-ring.log" timeout 900 bash gpu/dxg/test/ring/run.sh
else
	res SKIP dxg-ring "no gpu/dxg/test/ring in this tree"
fi

# ---- the console channel (crates/cli/tests/chan.rs) against crates/guest-chand
if [ -f crates/cli/tests/chan.rs ] && [ -f crates/guest-chand/src/main.rs ]; then
	run chan-loopback "$out/chan-loopback.log" timeout 900 cargo test -q -p beringia --test chan
else
	res SKIP chan-loopback "no crates/cli/tests/chan.rs in this tree"
fi
echo "$fails failed (logs in $out)"
exit "$fails"
