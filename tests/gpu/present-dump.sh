#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# beringia-gpud's dump of presented images with no guest and no daemon (see present-dump.c). Needs a C compiler and
# zlib (zlib1g-dev).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/present-dump-test.XXXXXX")
trap 'rm -rf "$work"' EXIT
cc=${CC:-cc}

$cc -O2 -g -std=gnu11 -Wall -Wextra -Wno-unused-parameter -I"$root/gpu/remote" \
	-o "$work/present-dump" "$here/present-dump.c" "$root/gpu/remote/present_dump.c" "$root/gpu/remote/shots.c" -lz
"$work/present-dump" "$work"
