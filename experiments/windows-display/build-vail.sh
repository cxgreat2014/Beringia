#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build VAIL diagnostics, the WSLg producer/relay and native Windows consumers outside the source tree.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:?usage: tools/winview/build-vail.sh OUT_DIR}
headers=${DIRECTX_HEADERS:-$HOME/beringia-work/gpu/dzn/src/mesa/subprojects/DirectX-Headers-1.0/include/directx}
cxx=${CXX:-x86_64-w64-mingw32-g++-win32}
mkdir -p "$out"
[ -f "$headers/d3d12.h" ] || { echo "no $headers/d3d12.h (set DIRECTX_HEADERS)" >&2; exit 1; }
g++ -std=gnu++17 -O2 -Wall -Wextra -I"$headers" -I"$headers/.." -I"$headers/../wsl/stubs" "$here/vail_share.cpp" \
	-L/usr/lib/wsl/lib -Wl,-rpath,/usr/lib/wsl/lib -ld3d12 -ldxcore -o "$out/vail-share"
"$cxx" -std=c++17 -O2 -Wall -Wextra -static -static-libgcc -static-libstdc++ \
	"$here/vail_import.cpp" -ld3d12 -o "$out/vail-import.exe"
"$cxx" -std=c++17 -O2 -Wall -Wextra -static -static-libgcc -static-libstdc++ \
	"$here/vail_map.cpp" -o "$out/vail-map.exe"
"$cxx" -std=c++17 -O2 -Wall -Wextra -static -static-libgcc -static-libstdc++ \
	"$here/vail_open.cpp" -o "$out/vail-open.exe"
"$cxx" -std=c++17 -O2 -Wall -Wextra -static -static-libgcc -static-libstdc++ \
	"$here/vail_sections.cpp" -o "$out/vail-sections.exe"
"$cxx" -std=c++17 -O2 -Wall -Wextra -static -static-libgcc -static-libstdc++ \
	"$here/vail_views.cpp" -lpsapi -o "$out/vail-views.exe"
# vail-feed: the viewer link's daemon end is beringia-gpud's Rust (crates/gpud/examples/vail-feed.rs)
(cd "$here/../.." && cargo xtask build -q --release -p beringia-gpud --example vail-feed)
(. "$here/../../scripts/lib/env.sh" && cp "$BERINGIA_BUILD/target/release/examples/vail-feed" "$out/vail-feed")
cc -std=gnu11 -O2 -Wall -Wextra -static -I"$here" -I"$here/../../native/linux/link" -I"$here/../../native/include" \
	"$here/vail_relay.c" "$here/../../native/linux/link/viewer_link.c" -o "$out/vail-relay"
cc -std=gnu11 -O2 -Wall -Wextra -static -I"$here" "$here/vail_pool_write.c" -o "$out/vail-pool-write"
"$cxx" -std=c++17 -O2 -Wall -Wextra -static -static-libgcc -static-libstdc++ -I"$here" \
	"$here/vail_pool_read.cpp" -lrpcrt4 -lws2_32 -o "$out/vail-pool-read.exe"
"$cxx" -std=c++17 -O2 -Wall -Wextra -static -static-libgcc -static-libstdc++ \
	"$here/dxgi_capture.cpp" -ld3d11 -ldxgi -o "$out/dxgi-capture.exe"
printf 'built %s\nbuilt %s\nbuilt %s\nbuilt %s\nbuilt %s\nbuilt %s\nbuilt %s\nbuilt %s\nbuilt %s\nbuilt %s\nbuilt %s\n' \
	"$out/vail-share" "$out/vail-import.exe" "$out/vail-map.exe" "$out/vail-open.exe" \
	"$out/vail-sections.exe" "$out/vail-views.exe" "$out/vail-feed" "$out/vail-relay" \
	"$out/vail-pool-write" "$out/vail-pool-read.exe" "$out/dxgi-capture.exe"
