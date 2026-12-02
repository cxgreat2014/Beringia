#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# ADR 0008's stage 1 from the macOS side in one run: the ABI 5 kernel, BeringiaMetalAccelerator's AGXDeviceUserClient
# and the client library's ring transport, checked from a root LaunchDaemon (tools/macos/metal-ring.sh). As root, from
# the repository:
#
#   gpu/dxg/scripts/ring-run.sh [--expect-open | --expect-unsupported]
#
# - Boots the desktop configuration as remote-run.sh does (the image with the OS cryptex, 4 CPUs, Metal for
#   applications) with the remote-capable CPU Metal bundle, gpuring and metaltest from build-remote-client.sh
#   ($BERINGIA_REMOTE_CLIENT_OUT, default $BERINGIA_WORK/gpu/dzn/remote-client), and this tree's kernel (BERINGIA_KERNEL).
# - The daemon runs gpuring (plain, in a sandbox that admits only AGXDeviceUserClient, in one that admits none), then
#   metaltest on the CPU device and with XM2V_REMOTE=ring. Against a loader without calls 39-41 OPEN answers
#   kIOReturnUnsupported and XM2V_REMOTE=ring falls back to the CPU device (--expect-unsupported); with the host side
#   and beringia-gpud running (T4), --expect-open.
# - Device events (ABI 5): at 130 s the loader's device_event parameter raises bit 0 three times and bit 5 (which
#   nobody registered) once; the daemon reads BeringiaMetalAccelerator's BeringiaDeviceEvents (the kext's count of bit
#   0) before and after.
# - The timeline is fixed (no network): screenshots at BERINGIA_RING_SHOTS (default 150,300), the daemon starts its
#   checks at BERINGIA_RING_SETTLE seconds of uptime (default 100). After the stop: the daemon's log from the image,
#   and ring/summary.txt in the run directory (the loader's ABI, the kexts' lines, every check).
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
expect=${1:-}
case $expect in ''|--expect-open|--expect-unsupported) ;; *) die "unknown option $expect" ;; esac
root=$BERINGIA_ROOT
rc=${BERINGIA_REMOTE_CLIENT_OUT:-$BERINGIA_WORK/gpu/dzn/remote-client}
settle=${BERINGIA_RING_SETTLE:-100}
shots=${BERINGIA_RING_SHOTS:-150,300}
for f in "$rc/XnuCpuMetal.bundle/Contents/Frameworks/libxnu_m2v_local.dylib" "$rc/macos/metaltest" "$rc/macos/gpuring"; do
	[ -e "$f" ] || die "no $f (gpu/dxg/scripts/build-remote-client.sh)"
done
[ ! -d /sys/module/beringia_xnu ] || die "a run is active"

export BERINGIA_GOLDEN=${BERINGIA_REMOTE_GOLDEN:-$BERINGIA_ASSETS/system.cryptex.img}
export BERINGIA_NCPUS=${BERINGIA_NCPUS:-4}
export BERINGIA_BOOT_ARGS=${BERINGIA_REMOTE_BOOT_ARGS:-"-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_hide_preboot=1 beringia_no_coredump=1 beringia_pci=1 beringia_accel=0 beringia_metal=1 amfi_get_out_of_my_way=1"}

q() { printf '%q' "$1"; }
patch="python3 -I tools/disk/copy-into.py $(q "$rc/XnuCpuMetal.bundle") /Library/GPUBundles/XnuCpuMetal.bundle \"\$MNT\""
for p in metaltest gpuring; do
	patch+=" && python3 -I tools/disk/copy-into.py $(q "$rc/macos/$p") /usr/local/libexec/beringia/$p \"\$MNT\""
done
patch+=" && python3 -I tools/disk/hosted-settings.py \"\$MNT\""
patch+=" && python3 -I tools/disk/probe-daemon.py org.beringia.metalring tools/macos/metal-ring.sh $settle $(q "${expect:---either}")"
patch+=" \"\$MNT\" && python3 -I tools/disk/gui-user.py"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
status=0
ev=/sys/module/$BERINGIA_XNU_MOD/parameters/device_event
"$root/scripts/run/experiment.sh" --note "ADR 0008 stage 1, the macOS side: ABI 5, AGXDeviceUserClient, XM2V_REMOTE=ring" \
	--shots "$shots" --settle 15 --image-patch "$patch" \
	--do "130:for b in 0 0 0 5; do echo \$b > $ev || exit 1; sleep 1; done" 2>&1 | tee "$tmp/experiment.log" || status=$?

run_id=$(sed -n 's/^==> experiment \([0-9]\{8\}-[0-9]\{6\}\).*/\1/p' "$tmp/experiment.log" | head -1)
run_dir=$BERINGIA_WIN_DIR/runs/$run_id
[ -n "$run_id" ] && [ -d "$run_dir" ] || die "experiment.sh made no run directory (exit $status)"
mkdir -p "$run_dir/ring"
cp "$tmp/experiment.log" "$run_dir/ring/"
"$root/tools/debug/run-files.sh" "$run_id" /var/tmp/org.beringia.metalring.log || true
log=$run_dir/files/var_tmp_org.beringia.metalring.log
{
	echo "run $run_id: gpuring ${expect:-(either answer)}"
	# trace.txt is this run's host log (console.log holds every run since WSL started)
	grep -a -E 'Beringia loader, ABI|device events|device event [0-9]|shutdown requested|halt \(|BeringiaMetalAccelerator|AGXDeviceUserClient' \
		"$run_dir/trace.txt" 2> /dev/null | sed 's/\r$//' | head -30 || true
	grep -a -E '^metal-ring: .*(==|finished|BeringiaDeviceEvents)|^gpuring: |MTLCreateSystemDefaultDevice|metaltest: summary|libxnu_m2v|xm2v ring|^(real|user|sys) ' \
		"$log" 2> /dev/null || echo "(no log from the daemon)"
	grep -E '^screenshots:' "$run_dir/summary.txt" 2> /dev/null || true
} > "$run_dir/ring/summary.txt"
cat "$run_dir/ring/summary.txt"
log "run directory $run_dir (experiment.sh exit $status)"
exit "$status"
