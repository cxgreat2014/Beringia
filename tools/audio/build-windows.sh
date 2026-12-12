#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Builds beringia-sound.exe, the Windows player of the sound macOS plays (app/beringia-sound), into
# $BERINGIA_BUILD/tools/audio/beringia-sound.exe, where scripts/lib/display.sh takes it from. Cross-compiled on Linux:
# needs rustup's x86_64-pc-windows-gnu target and MinGW-w64's linker
# (rustup target add x86_64-pc-windows-gnu; apt install gcc-mingw-w64-x86-64).
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
root=$(cd "$(dirname "$0")/../.." && pwd)
out=$BERINGIA_BUILD/tools/audio
mkdir -p "$out"
cargo build --quiet --release --manifest-path "$root/app/Cargo.toml" -p beringia-sound \
	--target x86_64-pc-windows-gnu --target-dir "$BERINGIA_BUILD/app-target" \
	--config 'target.x86_64-pc-windows-gnu.linker="x86_64-w64-mingw32-gcc"'
install -m 0755 "$BERINGIA_BUILD/app-target/x86_64-pc-windows-gnu/release/beringia-sound.exe" "$out/beringia-sound.exe"
log "built $out/beringia-sound.exe"
