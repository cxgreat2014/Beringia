#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Put a launchable Safari into a mounted system image: the whole per-run step scripts/run/chrome-demo.sh does (as root).
#
#   tools/disk/safari-app.sh MOUNTPOINT
#
# Safari is not on the system volume since macOS 13: it is in the App cryptex, an APFS image that cryptexd grafts at
# /System/Volumes/Preboot/Cryptexes/App. The image's /System/Cryptexes/App is a symlink there, and both
# /Applications/Safari.app and the Dock's default Safari tile (Dock.app/Contents/Resources/default.plist:
# /System/Cryptexes/App/System/Applications/Safari.app) reach it through that symlink. Beringia's single-volume image
# has no Preboot volume and nothing grafts the cryptex (app-cryptex.sh's header), so both dangle and the Dock draws the
# item as a question mark. No LaunchServices registration is involved: chrome-demo.sh runs no lsregister and Safari
# opens with the cryptex copied in alone.
#
# This is chrome-demo.sh's order, as one step:
#   1. framework-links.py: the OS cryptex's frameworks (WebKit, JavaScriptCore, Safari's) came into the image without
#      their Versions/Current and top-level links. Idempotent (nothing is changed when the links exist), so it is safe
#      next to a caller that already ran it (ws-metal-trial.sh does).
#   2. app-cryptex.sh: the App cryptex's tree to /System/Volumes/Preboot/Cryptexes/App, where the links above point.
# Only the run's copy changes; the golden image is not touched. Meant for experiment.sh --image-patch, whose shell runs
# from the repository root with the mount point last (the patch runs in a private mount namespace).
#
# BERINGIA_APP_CRYPTEX   the App cryptex image (for 25A353 x86_64: 090-87766-656.dmg, "AppCryptex.apfs", 48 MB), as
#                        docs/usage.md#safari-and-other-applications says, usually in local.env. The --image-patch
#                        shell inherits exported variables only, and local.env's assignments are not exported, so when
#                        this is unset in the environment this script reads the repository's local.env itself.
set -euo pipefail
[ "$(id -u)" = 0 ] || { echo "safari-app: run as root" >&2; exit 1; }
[ $# -eq 1 ] || { echo "usage: $0 MOUNTPOINT" >&2; exit 1; }
root=$1
[ -d "$root/System/Library" ] || { echo "safari-app: $root does not look like a mounted system volume" >&2; exit 1; }
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
if [ -z "${BERINGIA_APP_CRYPTEX:-}" ] && [ -f "$here/../../scripts/lib/env.sh" ]; then
	# shellcheck source=/dev/null  # the path is resolved at run time
	. "$here/../../scripts/lib/env.sh"
fi
img=${BERINGIA_APP_CRYPTEX:-}
if [ -z "$img" ]; then
	echo "safari-app: no BERINGIA_APP_CRYPTEX (the App cryptex image, docs/usage.md#safari-and-other-applications);" \
		"no Safari (set BERINGIA_APP_CRYPTEX, usually in local.env)" >&2
	exit 1
fi
[ -f "$img" ] || { echo "safari-app: no App cryptex $img" >&2; exit 1; }
python3 -I "$here/framework-links.py" "$root"
bash "$here/app-cryptex.sh" "$img" "$root"
# The Dock's default tile and /Applications/Safari.app go through /System/Cryptexes/App; fail here, before the boot,
# rather than with a question mark in the Dock.
for p in System/Volumes/Preboot/Cryptexes/App/System/Applications/Safari.app \
	System/Cryptexes/App/System/Applications/Safari.app; do
	[ -d "$root/$p" ] || { echo "safari-app: $p is missing after the copy" >&2; exit 1; }
done
echo "safari-app: Safari installed from $(basename "$img")"
