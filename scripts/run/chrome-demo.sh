#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Boot the hosted macOS with Google Chrome open, and leave it running for the WSLg viewer. Run as root:
#
#   scripts/run/chrome-demo.sh [URL] [EXPERIMENT-OPTIONS...]
#
# The default URL is the offline test page (tools/macos/beringia.html). The options (the first starts with -) go to
# experiment.sh as they are, e.g. --do "250:tools/perf/chrome-set.sh before" (measurements while the run goes).
#
# Before: scripts/apps/fetch-chrome.sh ($BERINGIA_WORK/apps/Google Chrome.app), the CPU Metal bundle
# (gpu/cpu-metal/scripts/build-bundle.sh), tools/macos/build.sh (cgprobe), and the host modules built as the tree's
# owner (experiment.sh checks). The network comes up three seconds after the modules load (tools/net/beringia-net.sh).
# When tools/beringia/build.sh has built beringia-chand (or BERINGIA_CHAND names it), the image gets it too
# (tools/disk/chan-daemon.py), and tools/beringia/beringia exec and console reach macOS without the network.
# After: the viewer on WSLg, tools/input/viewer.py (as root, with WSLg's DISPLAY/WAYLAND_DISPLAY); to end the run,
# scripts/run/stop.sh, then tools/net/beringia-net.sh down.
#
# BERINGIA_CHROME_GOLDEN   the image (default: $BERINGIA_ASSETS/system.cryptex.img, the one with the OS cryptex merged)
# BERINGIA_NCPUS           hosted CPUs (default 4)
# BERINGIA_CHROME_FLAGS    Chrome's flags (default: no first-run dialogs, a mock keychain, no GPU)
# BERINGIA_CHROME_BOOT_ARGS  XNU's boot arguments (default: the desktop configuration with Metal for applications)
# BERINGIA_CHROME_SHOTS    screenshot times, in seconds after the modules load (default 120,240,360,480)
# BERINGIA_CHROME_EXTRA_PATCH  more image-patch commands, run before the account is made; each takes the mount point
#                          from "$MNT" (e.g. a probe: python3 -I tools/disk/probe-daemon.py LABEL PROGRAM "$MNT")
# BERINGIA_ICON_CACHES=1   experimental, off by default: install the icon caches harvested from an earlier run
#                          (tools/disk/icon-caches.sh). iconservicesagent throws them away and builds its own, and a
#                          first version of the tool broke a run's login (docs/current-issues.md, Performance)
# BERINGIA_FS_DRIVES       Windows folders as macOS volumes through BeringiaFS (ADR 0010): NAME=PATH entries separated
#                          by ";" (tools/fs/beringia-fs.sh), each mounted at /Volumes/NAME at boot (tools/disk/fs-mount.py);
#                          the server starts with the network. Unset: no drives.
# BERINGIA_SSH_KEY         a private key whose .pub goes into the account's authorized_keys (tools/disk/remote-login.py;
#                          Remote Login is on either way); then: ssh -i KEY beringia@ADDRESS, the address from
#                          /run/beringia/dnsmasq.leases (instance 1: /run/beringia1/). Keep the key outside the
#                          repository. With a key sshd takes keys only;
#                          BERINGIA_SSH_PASSWORDS=1 keeps password logins too.
# BERINGIA_INSTANCE        0 or 1: one of two runs at once (docs/adr/0009-two-instances.md); each has its own display,
#                          input, network (192.168.77.0/24, 192.168.78.0/24), disk and share of the memory and CPUs
# BERINGIA_SHARES          Windows folders for macOS (tools/net/beringia-share.sh; default the Windows Desktop, mounted
#                          at /Volumes/Desktop; "none" for none). Needs smbd (docs/setup/wsl2.md).
# BERINGIA_APP_CRYPTEX     the App cryptex image, for Safari (tools/disk/app-cryptex.sh; for 25A353 x86_64
#                          090-87766-656.dmg); unset: no Safari. Usually set in local.env.
#
# experiment.sh reads local.env again: it must set BERINGIA_GOLDEN, BERINGIA_NCPUS and BERINGIA_BOOT_ARGS with
# ": "${VAR:=...}"" (as the shipped example does), or its values replace the ones exported here.
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"

url=file:///Users/Shared/beringia.html
# an experiment option in first place (it starts with -) keeps the default URL
case ${1:-} in
'' | -*) ;;
*) url=$1; shift ;;
esac
app=$BERINGIA_WORK/apps/Google\ Chrome.app
bundle=$BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle
cgprobe=$BERINGIA_BUILD/tools/macos/cgprobe
chand=${BERINGIA_CHAND:-$BERINGIA_BUILD/tools/beringia/beringia-chand}
fsmount=${BERINGIA_FSD_OUT:-$BERINGIA_BUILD/fs}/beringia-mount
[ -d "$app" ] || die "no $app (scripts/apps/fetch-chrome.sh)"
[ -d "$bundle" ] || die "no $bundle (gpu/cpu-metal/scripts/build-bundle.sh)"
[ -x "$cgprobe" ] || die "no $cgprobe (tools/macos/build.sh)"
[ -z "${BERINGIA_SSH_KEY:-}" ] || [ -f "$BERINGIA_SSH_KEY.pub" ] || die "no $BERINGIA_SSH_KEY.pub (BERINGIA_SSH_KEY)"
# experiment.sh runs the image patch from the repository root: a relative path must not depend on the caller's directory
[ -z "${BERINGIA_SSH_KEY:-}" ] || BERINGIA_SSH_KEY=$(realpath -s "$BERINGIA_SSH_KEY")   # -s: the .pub sits next to the name given

export BERINGIA_GOLDEN=${BERINGIA_CHROME_GOLDEN:-$BERINGIA_ASSETS/system.cryptex.img}
export BERINGIA_NCPUS=${BERINGIA_NCPUS:-4}
export BERINGIA_BOOT_ARGS=${BERINGIA_CHROME_BOOT_ARGS:-"-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_hide_preboot=1 beringia_no_coredump=1 beringia_pci=1 beringia_accel=0 beringia_metal=1 amfi_get_out_of_my_way=1"}
# No first-run dialogs, no keychain, software rendering and compositing, no updater or background traffic, a
# throwaway profile, and Chrome's own log on stderr (open-app.sh keeps it in /var/tmp). If helpers fail to start,
# add --no-sandbox.
flags=${BERINGIA_CHROME_FLAGS:-"--user-data-dir=/tmp/beringia-chrome --no-first-run --no-default-browser-check --use-mock-keychain --disable-gpu --disable-gpu-compositing --disable-updater-scheduler --disable-component-update --disable-background-networking --disable-features=MachPortRendezvousValidatePeerRequirements --enable-logging=stderr --v=1"}

# The image patch is one shell command line; experiment.sh appends the mount point to its last command and sets MNT.
q() { printf '%q' "$1"; }
patch="python3 -I tools/disk/copy-into.py $(q "$bundle") /Library/GPUBundles/XnuCpuMetal.bundle \"\$MNT\""
patch+=" && python3 -I tools/disk/hosted-settings.py \"\$MNT\""
# the OS cryptex's frameworks (WebKit, Safari's) came into the image without their symlinks: remotemanagementd's crash
# loop and Safari need them
patch+=" && python3 -I tools/disk/framework-links.py \"\$MNT\""
if [ -z "${BERINGIA_APP_CRYPTEX:-}" ]; then
	log "no BERINGIA_APP_CRYPTEX (the App cryptex image, docs/usage.md#safari-and-other-applications): no Safari"
elif [ -f "$BERINGIA_APP_CRYPTEX" ]; then
	patch+=" && bash tools/disk/app-cryptex.sh $(q "$BERINGIA_APP_CRYPTEX") \"\$MNT\""
else
	die "no App cryptex $BERINGIA_APP_CRYPTEX (BERINGIA_APP_CRYPTEX)"
fi
patch+=" && python3 -I tools/disk/copy-into.py $(q "$app") $(q "/Applications/Google Chrome.app") \"\$MNT\""
patch+=" && python3 -I tools/disk/copy-into.py tools/macos/beringia.html /Users/Shared/beringia.html \"\$MNT\""
# shellcheck disable=SC2086  # the flags are separate words
patch+=" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.openapp tools/macos/open-app.sh"
patch+=" $(q "Google Chrome") $flags $(q "$url") \"\$MNT\""
patch+=" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.cgprobe $(q "$cgprobe") --delay 120 --rounds 6"
patch+=" --interval 60 \"\$MNT\""
if [ -x "$chand" ]; then
	patch+=" && python3 -I tools/disk/chan-daemon.py $(q "$chand") \"\$MNT\""
else
	log "no $chand (tools/beringia/build.sh): no console channel daemon in this run"
fi
fs_do=()
if [ -n "${BERINGIA_FS_DRIVES:-}" ]; then
	[ -x "$fsmount" ] || die "no $fsmount (tools/fs/build.sh)"
	names=()
	IFS=';' read -r -a entries <<< "$BERINGIA_FS_DRIVES"
	for e in "${entries[@]}"; do [ -z "$e" ] || names+=("$(q "${e%%=*}")"); done
	patch+=" && python3 -I tools/disk/fs-mount.py $(q "$fsmount") ${names[*]} \"\$MNT\""
	fs_do=(--do "3:tools/fs/beringia-fs.sh up")
fi
[ -z "${BERINGIA_CHROME_EXTRA_PATCH:-}" ] || patch+=" && $BERINGIA_CHROME_EXTRA_PATCH"
[ "${BERINGIA_ICON_CACHES:-0}" = 0 ] || patch+=" && tools/disk/icon-caches.sh install \"\$MNT\""
patch+=" && python3 -I tools/disk/gui-user.py \"\$MNT\""
# Windows folders: this run's account and password now, smbd once the network is up (beringia-net.sh up starts it);
# after gui-user.py, whose account mounts them
share=$BERINGIA_STATE/share/client.conf
# The default share (the Windows Desktop, read-write) only when macOS takes no password over ssh: without a key, or
# with BERINGIA_SSH_PASSWORDS=1, its admin account answers to a password anyone may know. BERINGIA_SHARES set
# explicitly is honoured either way.
if [ -z "${BERINGIA_SHARES+set}" ] && { [ -z "${BERINGIA_SSH_KEY:-}" ] || [ "${BERINGIA_SSH_PASSWORDS:-0}" != 0 ]; }; then
	log "no Windows folders by default: macOS takes a password over ssh (set BERINGIA_SSH_KEY, or BERINGIA_SHARES)"
	BERINGIA_SHARES=none
fi
if [ "${BERINGIA_SHARES:-}" = none ]; then
	"$(dirname "$0")/../../tools/net/beringia-share.sh" down > /dev/null
elif ! command -v smbd > /dev/null; then
	log "no smbd (apt install samba samba-vfs-modules): no Windows folders"
else
	# a new password replaces the one of a run that may still be going: experiment.sh would refuse it anyway
	! beringia_active || die "a run of instance $bi is still active: end it with scripts/run/stop.sh"
	"$(dirname "$0")/../../tools/net/beringia-share.sh" prepare || die "tools/net/beringia-share.sh prepare failed"
	patch+=" && python3 -I tools/disk/windows-share.py $(q "$share") \"\$MNT\""
fi
# after gui-user.py: the key goes into the account's home
patch+=" && python3 -I tools/disk/remote-login.py${BERINGIA_SSH_KEY:+ --key $(q "$BERINGIA_SSH_KEY.pub")}"
[ "${BERINGIA_SSH_PASSWORDS:-0}" = 0 ] || patch+=" --allow-passwords"

log "Chrome on $(basename "$BERINGIA_GOLDEN"), $BERINGIA_NCPUS CPUs, $url"
"$(dirname "$0")/experiment.sh" --note "Chrome: $url ($flags)" --shots "${BERINGIA_CHROME_SHOTS:-120,240,360,480}" \
	--grep 'Google Chrome|Chrome Helper|crash' --do "3:tools/net/beringia-net.sh up" "${fs_do[@]}" --image-patch "$patch" \
	--keep-running "$@"
e=${BERINGIA_INSTANCE:+BERINGIA_INSTANCE=$bi }
log "running. Watch and use it on WSLg (as root):"
echo "  env ${e}DISPLAY=:0 WAYLAND_DISPLAY=wayland-0 XDG_RUNTIME_DIR=/mnt/wslg/runtime-dir python3 -I tools/input/viewer.py"
echo "End it: ${e}scripts/run/stop.sh && ${e}tools/net/beringia-net.sh down"
