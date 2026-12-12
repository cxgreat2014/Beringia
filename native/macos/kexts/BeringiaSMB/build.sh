#!/usr/bin/env bash
# SPDX-License-Identifier: APSL-2.0
# BeringiaSMB.kext for scripts/kc/build.sh: a codeless kext (Info.plist only) whose personality starts smbfs.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=../../../../scripts/lib/env.sh
. "$here/../../../../scripts/lib/env.sh"
bundle=$BERINGIA_BUILD/kexts/BeringiaSMB/BeringiaSMB.kext
mkdir -p "$bundle/Contents"
cp "$here/Info.plist" "$bundle/Contents/Info.plist"
