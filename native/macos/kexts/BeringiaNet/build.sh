#!/usr/bin/env bash
# SPDX-License-Identifier: APSL-2.0
# Build BeringiaNet.kext (the Ethernet link) as a thin x86_64 MH_KEXT_BUNDLE for scripts/kc/build.sh.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=../../../../scripts/lib/env.sh
. "$here/../../../../scripts/lib/env.sh"

out=$BERINGIA_BUILD/kexts/BeringiaNet
bundle=$out/BeringiaNet.kext
exe=$bundle/Contents/MacOS/BeringiaNet
obj=$out/BeringiaNet.o
cxx=$BERINGIA_TOOLCHAIN/binx86/target-clang++
ld=$BERINGIA_TOOLCHAIN/toolchain/bin/x86_64-apple-darwin-ld
kheaders=$BERINGIA_SDK/System/Library/Frameworks/Kernel.framework/Headers

[ -x "$cxx" ] || die "no Darwin clang++ at $cxx"
[ -x "$ld" ] || die "no ld64 at $ld"
[ -f "$kheaders/IOKit/network/IOEthernetController.h" ] || die "no kernel network headers at $kheaders"
[ -d "$BERINGIA_KDK_EXTENSIONS/IONetworkingFamily.kext" ] || die "no KDK extensions at $BERINGIA_KDK_EXTENSIONS"
mkdir -p "$bundle/Contents/MacOS"

# -D__MACTYPES__=1: IOHIDDescriptorParser.h would otherwise pull the SDK's user-space MacTypes.h (through
# -isystem $SDK/usr/include), which redefines UInt64/Boolean against libkern/OSTypes.h; the kernel build suppresses it
# the same way.
log "compiling BeringiaNet (thin x86_64, macOS kernel ABI)"
"$cxx" \
	--target=x86_64-apple-macos26.0 -arch x86_64 -mmacosx-version-min=26.0 \
	-std=gnu++2b -fsized-deallocation -fapple-kext -static -mkernel -msoft-float \
	-O2 -g -c "$here/BeringiaNet.cpp" -o "$obj" \
	-nostdlibinc -fno-builtin -fno-common -fsigned-bitfields -fmerge-all-constants \
	-fc++-static-destructors=none -fno-stack-protector \
	-DAPPLE -DKERNEL -DKERNEL_PRIVATE -DPRIVATE -D__MACHO__=1 \
	-DXNU_TARGET_OS_OSX -DXNU_PLATFORM_MacOSX -DLIBKERNCPP -DIOKIT \
	-Dx86_64 -DX86_64 -D__X86_64__ -DLP64 -DPAGE_SIZE_FIXED \
	-DCURRENT_MACHINE_CONFIG_LC=none -D__MACTYPES__=1 \
	-I"$BERINGIA_ROOT/native/include" -isystem "$kheaders" -isystem "$BERINGIA_SDK/usr/include" \
	-Wall -Wextra -Werror -Wno-unused-parameter -Wno-missing-field-initializers \
	-Wno-deprecated-declarations

log "linking MH_KEXT_BUNDLE"
"$ld" -arch x86_64 -macosx_version_min 26.0 -kext -static \
	-pagezero_size 0 -headerpad 152 -o "$exe" "$obj"
cp "$here/Info.plist" "$bundle/Contents/Info.plist"
python3 -I -c 'import plistlib, sys; plistlib.load(open(sys.argv[1], "rb"))' "$bundle/Contents/Info.plist"

headers=$($LLVM_BIN/llvm-objdump --macho --private-headers "$exe")
grep -Eq 'MH_MAGIC_64 +X86_64 +ALL +0x00 +KEXTBUNDLE' <<<"$headers" ||
	die "output is not a thin x86_64 MH_KEXT_BUNDLE"
printf '%s\n' "$headers" | sed -n '1,5p'

# IONetworkController's vtable slots 2-5 are reserved in the SDK header but used by the shipped family (outputStart ...
# networkInterfaceNotification); the KC linker fills a subclass's reserved-slot entries from the parent's vtable.
python3 -I "$BERINGIA_ROOT/tools/kc/kpibind.py" --strict --allow '_ZN19IONetworkController29_RESERVEDIONetworkController' \
	"$exe" "$bundle/Contents/Info.plist" "$BERINGIA_KDK_EXTENSIONS" "$out/BeringiaNet.bound"
log "built $bundle"
