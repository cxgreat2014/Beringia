#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build Mandiant's unifiedlog_iterator (macos-UnifiedLogs, Apache-2.0; a program of its own, run by
# beringia debug harvest) at the pinned commit: it decodes a run's unified log into unifiedlog.jsonl.gz, which
# tools/disk/warm-golden.sh judges each warm-up boot by. Run as your user.
#
#   tools/debug/build-unifiedlog.sh   ->  $BERINGIA_UNIFIEDLOGS/unifiedlog_iterator, its LICENSE beside it
#
# UNIFIEDLOGS_GIT and UNIFIEDLOGS_COMMIT (scripts/lib/env.sh) pin the upstream; the example builds with its own
# Cargo.lock (--locked). A release ships the program and its licence (cargo xtask release, prebuilt).
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
src=$BERINGIA_UNIFIEDLOGS
[ "$(id -u)" != 0 ] || die "run as your user: the checkout and the program are yours"
if [ ! -d "$src/.git" ]; then
	log "cloning $UNIFIEDLOGS_GIT into $src"
	git clone -q "$UNIFIEDLOGS_GIT" "$src"
fi
git -C "$src" cat-file -e "$UNIFIEDLOGS_COMMIT^{commit}" 2> /dev/null || git -C "$src" fetch -q origin ||
	die "cannot fetch $UNIFIEDLOGS_GIT"
git -C "$src" checkout -q --detach "$UNIFIEDLOGS_COMMIT"
git -C "$src" reset -q --hard
(cd "$src/examples" && CARGO_TARGET_DIR="$src/target" cargo build -q --release --locked -p unifiedlog_iterator) ||
	die "building unifiedlog_iterator failed"
install -m 0755 "$src/target/release/unifiedlog_iterator" "$src/unifiedlog_iterator"
log "unifiedlog_iterator in $src ($(git -C "$src" rev-parse --short HEAD))"
