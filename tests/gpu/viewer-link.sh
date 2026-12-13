#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Viewer-link round trip with no guest and no daemon (see viewer-link.c). Needs only a C compiler.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out=${TMPDIR:-/tmp}/viewer-link-test
cc=${CC:-cc}

$cc -O2 -g -std=gnu11 -Wall -Wextra -Wno-unused-parameter -I"$root/gpu/remote" -I"$root/native/include" \
	-o "$out" "$here/viewer-link.c" "$root/gpu/remote/viewer_link.c"
"$out"
