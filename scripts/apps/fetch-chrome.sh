#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Fetch Google Chrome for macOS (the universal DMG Google publishes; it holds an x86_64 slice) and extract
# "Google Chrome.app" into $BERINGIA_WORK/apps/, for experiments that copy it into a run's disk image:
#
#   scripts/apps/fetch-chrome.sh            -> $BERINGIA_WORK/apps/Google Chrome.app (and chrome-version.txt)
#
#   experiment.sh --image-patch '"$BERINGIA_CLI" image patch copy-into "$BERINGIA_WORK/apps/Google Chrome.app" \
#       "/Applications/Google Chrome.app" "$MNT" && ...'
#
# Nothing of Chrome goes into the repository. Needs 7-Zip 24.01 or later, which reads the DMG (UDIF) and the HFS+ file
# system in it: the DMG's blocks are XZ (ULMO), which 7-Zip unpacks since 24.01, so Ubuntu 24.04's 7zip (23.01, and it
# installs 7z, not 7zz) cannot. Without a 7zz or 7z that new on PATH, the official Linux build pinned below is fetched
# into $BERINGIA_WORK/tools/7zip. An app bundle depends on its symlinks (Versions/Current in every framework), so they
# are checked (7-Zip 25 restores the one with "..", ksadmin -> ../Helpers/ksadmin in GoogleUpdater, only with -snld).
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"
umask 022  # 7-Zip masks the modes it restores with the umask: keep the DMG's 0755 and 0644

: "${CHROME_DMG_URL:=https://dl.google.com/chrome/mac/universal/stable/GGRO/googlechrome.dmg}"
: "${SEVENZIP_URL:=https://www.7-zip.org/a/7z2501-linux-x64.tar.xz}"
: "${SEVENZIP_SHA256:=4ca3b7c6f2f67866b92622818b58233dc70367be2f36b498eb0bdeaaa44b53f4}"
apps=$BERINGIA_WORK/apps
dmg=$apps/googlechrome.dmg
app=$apps/Google\ Chrome.app
mkdir -p "$apps"

# The banner's version: "7-Zip (z) 25.01 (x64) : ..." -> 2501.
zver() { "$1" | sed -n 's/^7-Zip.* \([0-9]*\)\.\([0-9][0-9]\) .*/\1\2/p'; }
z=
for c in 7zz 7z; do
	c=$(command -v "$c") && [ "$(zver "$c")" -ge 2401 ] 2>/dev/null && { z=$c; break; }
done
if [ -z "$z" ]; then
	z=$BERINGIA_WORK/tools/7zip/7zz
	if [ ! -x "$z" ]; then
		log "no 7-Zip 24.01 or later on PATH: fetching $SEVENZIP_URL"
		mkdir -p "${z%/*}"
		curl -fL --retry 4 -o "$z.tar.xz" "$SEVENZIP_URL"
		echo "$SEVENZIP_SHA256  $z.tar.xz" | sha256sum -c --quiet || die "$SEVENZIP_URL does not match SEVENZIP_SHA256"
		tar xJf "$z.tar.xz" -C "${z%/*}" 7zz
		rm -f "$z.tar.xz"
	fi
fi

log "downloading $CHROME_DMG_URL"
curl -fL --retry 4 -o "$dmg.tmp" "$CHROME_DMG_URL"
mv -f "$dmg.tmp" "$dmg"

tmp=$(mktemp -d "$apps/extract.XXXX")
trap 'rm -rf "$tmp"' EXIT
log "extracting with $z"
"$z" x -y -snld -o"$tmp" "$dmg" > "$apps/extract.log" 2>&1 ||
	{ tail -5 "$apps/extract.log" >&2; die "7-Zip failed ($apps/extract.log)"; }
src=$(find "$tmp" -maxdepth 3 -type d -name 'Google Chrome.app' | head -1)
[ -n "$src" ] || die "no Google Chrome.app in the DMG"

fw="$src/Contents/Frameworks/Google Chrome Framework.framework"
[ -L "$fw/Versions/Current" ] || die "the framework's Versions/Current is not a symlink: the extraction lost the symlinks"
exe="$src/Contents/MacOS/Google Chrome"
lipo=$BERINGIA_TOOLCHAIN/toolchain/bin/x86_64-apple-darwin-lipo
[ -x "$lipo" ] || command -v file > /dev/null || die "need the Darwin toolchain's lipo or file(1) to check the architectures"
"$lipo" -info "$exe" 2>/dev/null | grep -q x86_64 || file "$exe" | grep -q x86_64 || die "$exe has no x86_64 slice"

ver=$(python3 -I -c 'import plistlib, sys; print(plistlib.load(open(sys.argv[1], "rb"))["CFBundleShortVersionString"])' \
	"$src/Contents/Info.plist")
rm -rf "$app"
mv "$src" "$app"
echo "$ver $(sha256sum "$dmg" | cut -d' ' -f1)" > "$apps/chrome-version.txt"
log "Google Chrome $ver: $app ($(du -sh "$app" | cut -f1)); symlinks: $(find "$app" -type l | wc -l)"
