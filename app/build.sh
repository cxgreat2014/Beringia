#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build the beringia command (app/README.md) into $BERINGIA_BUILD/app/release/beringia. Arguments go to cargo build.
set -euo pipefail
. "$(dirname "$0")/../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")" && pwd)
[ -x "$HOME/.cargo/bin/cargo" ] && PATH=$HOME/.cargo/bin:$PATH
CARGO_TARGET_DIR=$BERINGIA_BUILD/app cargo build --manifest-path "$here/Cargo.toml" --release --locked "$@"
log "built $BERINGIA_BUILD/app/release/beringia"
