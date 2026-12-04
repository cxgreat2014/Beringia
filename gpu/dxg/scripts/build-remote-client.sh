#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# The macOS half of xnulinux's remote renderer (gpu/xnu-m2v-remote at the commit xnulinux.sh pins, GPL-2.0-or-later),
# built for x86_64 macOS on Linux: the libxnu_m2v.dylib "that is either" (switch.c, client.c and gen.py's output, as
# xnulinux's into-bundle.sh builds it on a Mac). A process gets the real bridge, renamed libxnu_m2v_local.dylib beside
# it, unless it has XM2V_REMOTE=host:port in its environment: then every call of xnu_m2v.h is a message over TCP to
# xm2v-server (built by test-m2v-remote.sh, run on dzn by remote-server.sh). With XM2V_REMOTE=ring, or XNU booted with
# beringia_metal=2 (or xm2v-remote=1), the messages go through the ring of ADR 0008 stage 1 instead
# (patches/xnulinux, src/xr_ring.c on gpu/remote/ring.h), and a host without the remote device leaves the process on
# the CPU device.
# - gen.py reads Beringia's xnu_m2v.h (gpu/cpu-metal/src/m2v-bridge), the header the bundle's bridge and the Linux
#   server are built from, so the three agree. The sources are copied out of the checkout, where test-m2v-remote.sh
#   builds, into $out/src, and patches/xnulinux/*.patch applied there (Beringia's changes, GPL-2.0-or-later like the
#   sources; nothing of xnulinux is committed here).
# - Built with gpu/cpu-metal/scripts/darwin-cc, so the install name (@rpath/libxnu_m2v.dylib, which the plugin links
#   against) is set and the link ad-hoc signed in one step, as for the bundle's other libraries: nothing rewrites a
#   signed file. Checked: the install name, the signature, and that every xm2v_ symbol the plugin imports is exported.
# - $out/XnuCpuMetal.bundle is a copy of build-bundle.sh's with the real bridge renamed and the switch in its place.
#   The real bridge keeps its install name and signature (switch.c opens it by path). Installed in place of the CPU
#   bundle it changes nothing for a process without XM2V_REMOTE.
# - tools/macos/metaltest and gpuring are built into $out/macos, not into $BERINGIA_BUILD (shared between work trees).
# Output: $BERINGIA_WORK/gpu/dzn/remote-client/{libxnu_m2v.dylib,XnuCpuMetal.bundle,macos/metaltest}, or
# $BERINGIA_REMOTE_CLIENT_OUT (a work tree's own).
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
. "$(dirname "$0")/xnulinux.sh"
here=$(cd "$(dirname "$0")/.." && pwd)
out=${BERINGIA_REMOTE_CLIENT_OUT:-$BERINGIA_WORK/gpu/dzn/remote-client}
cpu_bundle=$BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle
include=$here/../cpu-metal/src/m2v-bridge/include
agent_flags=()
[ -z "${BERINGIA_CPU_METAL_AGENTS:-}" ] || agent_flags=(-DXR_CPU_AGENT="\"${BERINGIA_CPU_METAL_AGENTS}\"")
otool=$BERINGIA_TOOLCHAIN/toolchain/bin/x86_64-apple-darwin-otool
nm=${BERINGIA_HOST_NM:-llvm-nm-21}
[ -f "$cpu_bundle/Contents/Frameworks/libxnu_m2v.dylib" ] ||
	die "no $cpu_bundle with libxnu_m2v.dylib (gpu/cpu-metal/scripts/build-bundle.sh)"
command -v "$nm" > /dev/null || die "$nm is missing (Debian/Ubuntu: llvm-21; or set BERINGIA_HOST_NM)"
[ -x "$otool" ] || die "no $otool (BERINGIA_TOOLCHAIN)"
fetch_xnulinux

src=$out/src
rm -rf "$src"
mkdir -p "$src"
cp "$xnulinux/gpu/xnu-m2v-remote/"{client.c,switch.c,proto.h,gen.py} "$xnulinux/gpu/xnu-drm/xnudrm_proto.h" "$src/"
for p in "$here"/patches/xnulinux/*.patch; do
	patch -s -p3 -d "$src" --no-backup-if-mismatch < "$p" || die "$(basename "$p") does not apply to xnulinux $xnulinux_commit"
done
cp "$here/src/xr_ring.c" "$here/src/xr_ring.h" "$src/"
python3 -I "$src/gen.py" "$include/xnu_m2v.h"   # writes beside itself

# into-bundle.sh's flags; its -arch and -mmacosx-version-min are darwin-cc's target (x86_64, macOS 26)
lib=$out/libxnu_m2v.dylib
export BERINGIA_SDK
"$here/../cpu-metal/scripts/darwin-cc" -O2 -Wall -dynamiclib -DXR_SWITCH -I"$src" -I"$include" \
	"${agent_flags[@]}" \
	-I"$here/../../xnu/include" -I"$here/../../kexts/BeringiaFramebuffer" -I"$here/../remote" \
	"$src/client.c" "$src/switch.c" "$src/xr_ring.c" -framework IOKit -framework CoreFoundation \
	-install_name @rpath/libxnu_m2v.dylib -Wno-incompatible-pointer-types-discards-qualifiers -o "$lib"
[ "$("$otool" -D "$lib" | tail -1)" = "@rpath/libxnu_m2v.dylib" ] || die "$lib: install name is not @rpath/libxnu_m2v.dylib"
"$otool" -l "$lib" | grep -c LC_CODE_SIGNATURE > /dev/null || die "$lib: not signed"
# Plain assignments, so that a failing nm stops the script (a process substitution's status would be lost)
symbols() { "$nm" "$@" | grep -o '_xm2v_[A-Za-z0-9_]*' | sort -u; }
plugin=$cpu_bundle/Contents/MacOS/XnuCpuMetal
[ -f "$plugin" ] || die "no $plugin (gpu/cpu-metal/scripts/build-bundle.sh)"
imports=$(symbols -u "$plugin")
exports=$(symbols -gU "$lib")
[ -n "$imports" ] || die "no xm2v_ symbol imported by $plugin: is it the CPU Metal plugin?"
missing=$(comm -23 <(printf '%s\n' "$imports") <(printf '%s\n' "$exports"))
[ -z "$missing" ] || die "the plugin imports what the switch does not export: $missing"
log "built $lib ($(wc -l <<< "$exports") xm2v_ symbols; the plugin imports $(wc -l <<< "$imports"))"

bundle=$out/XnuCpuMetal.bundle
rm -rf "$bundle"
cp -a "$cpu_bundle" "$bundle"
mv "$bundle/Contents/Frameworks/libxnu_m2v.dylib" "$bundle/Contents/Frameworks/libxnu_m2v_local.dylib"
cp "$lib" "$bundle/Contents/Frameworks/libxnu_m2v.dylib"
log "built $bundle (the CPU bundle of $(date -r "$cpu_bundle/Contents/MacOS/XnuCpuMetal" '+%F %T') with the switch)"

BERINGIA_MACOS_OUT=$out/macos "$here/../../tools/macos/build.sh" metaltest gpuring
