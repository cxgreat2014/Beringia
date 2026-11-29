#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Build LLVM 22 static libraries (X86 target only) for x86_64 macOS on Linux: llvmpipe, under lavapipe, JIT-compiles
# shaders with them. Tools are not built for the target; CMake builds the native tablegen and llvm-config it needs.
# Output: $BERINGIA_WORK/gpu/dist/llvm (include/, lib/*.a, and bin/llvm-config, a host binary describing the target build).
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")" && pwd)
src=$BERINGIA_WORK/gpu/src/llvm-project
build=$BERINGIA_WORK/gpu/build/llvm-darwin
prefix=$BERINGIA_WORK/gpu/dist/llvm
[ -d "$src/llvm" ] || die "run gpu/cpu-metal/scripts/fetch-sources.sh first"
export BERINGIA_SDK
jobs=${BERINGIA_JOBS:-12}
if [ ! -f "$build/build.ninja" ]; then
	cmake -G Ninja -S "$src/llvm" -B "$build" \
		-DCMAKE_TOOLCHAIN_FILE="$here/darwin.cmake" \
		-DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$prefix" \
		-DLLVM_TARGETS_TO_BUILD=X86 -DLLVM_DEFAULT_TARGET_TRIPLE=x86_64-apple-macos26.0 \
		-DLLVM_HOST_TRIPLE=x86_64-apple-macos26.0 \
		-DLLVM_ENABLE_PROJECTS= -DLLVM_ENABLE_RUNTIMES= \
		-DLLVM_BUILD_TOOLS=OFF -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF \
		-DLLVM_INCLUDE_DOCS=OFF -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_LIBXML2=OFF \
		-DLLVM_ENABLE_TERMINFO=OFF -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_ENABLE_LIBPFM=OFF -DLLVM_ENABLE_RTTI=ON \
		-DLLVM_BUILD_LLVM_DYLIB=OFF -DLLVM_ENABLE_ASSERTIONS=OFF \
		-DCROSS_TOOLCHAIN_FLAGS_NATIVE="-DCMAKE_C_COMPILER=clang-21;-DCMAKE_CXX_COMPILER=clang++-21"
fi
nice -n 15 ninja -C "$build" -j"$jobs"
ninja -C "$build" install > /dev/null
# llvm-config for Mesa's meson: LLVM builds a native one for a cross build (NativeLLVMConfig, tools need not be built).
# It computes its paths from its own location, so installed in $prefix/bin it reports the target libraries. Its
# --system-libs are the Linux host's (-lrt -ldl -lz -lzstd -lxml2); the macOS build has none of those but libm.
nice -n 15 ninja -C "$build" -j"$jobs" NativeLLVMConfig > /dev/null
install -m755 "$build/NATIVE/bin/llvm-config" "$prefix/bin/llvm-config-native"
cat > "$prefix/bin/llvm-config" <<'EOF'
#!/bin/sh
# llvm-config for the x86_64 macOS build of LLVM (gpu/cpu-metal/scripts/build-llvm.sh): the native llvm-config with
# the target's system libraries.
out=$("$(dirname "$0")/llvm-config-native" "$@") || exit $?
case " $* " in
*" --system-libs "*) printf '%s\n' "$out" |
	awk '{ n = 0; for (i = 1; i <= NF; i++) if ($i !~ /^-l(rt|dl|zstd|xml2|z)$/) printf "%s%s", (n++ ? " " : ""), $i; print "" }' ;;
*) printf '%s\n' "$out" ;;
esac
EOF
chmod 755 "$prefix/bin/llvm-config"
log "LLVM for x86_64 macOS in $prefix"
