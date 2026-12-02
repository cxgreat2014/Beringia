#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# ADR 0008's stage 0 in one run: a macOS process's Metal calls made on the host's GPU (dzn) through xnulinux's remote
# client over TCP, timed against the CPU device. As root, from the repository:
#
#   gpu/dxg/scripts/remote-run.sh [--keep-running] [ARG... [-- ARG...]...]
#
# - Boots the desktop configuration as chrome-demo.sh does (the image with the OS cryptex, 4 CPUs, Metal for
#   applications), with the remote-capable CPU Metal bundle (build-remote-client.sh) in /Library/GPUBundles.
# - Runs xm2v-server on dzn on 192.168.77.1:17001 as the tree's owner (remote-server.sh) from before the boot to the end;
#   with BERINGIA_INSTANCE=N, on instance N's link, 192.168.(77+N).1:(17001+N) (docs/adr/0009-two-instances.md).
# - A root LaunchDaemon in macOS (tools/macos/metal-remote.sh) runs metaltest in rounds, each on the CPU device and then
#   with XM2V_REMOTE on the remote one. ARGs are metaltest's for each round, rounds separated by "--" (default:
#   --repeat 100 --render 200 twice, cold and warm, then --n 1048576 --repeat 10). The remote device is not the default:
#   no other process in macOS has XM2V_REMOTE, and the switch gives them the real bridge.
# - The daemon sends its log after each turn to a listener here (192.168.77.1:17002). The run ends once the log says
#   "finished", or after BERINGIA_REMOTE_TIMEOUT seconds (default 900), with stop.sh and beringia-net.sh down, unless
#   --keep-running (the server then keeps serving; its process group is printed).
# - In the run directory: remote/server.log (time-stamped), remote/metal-remote.log (as received), remote/summary.txt,
#   remote/experiment.log, and files/var_tmp_metal-remote.log (the daemon's own copy, read from the image after the stop).
# BERINGIA_REMOTE_GOLDEN (default $BERINGIA_ASSETS/system.cryptex.img), BERINGIA_NCPUS (4), BERINGIA_REMOTE_BOOT_ARGS
# (the desktop's, beringia_metal=1 amfi_get_out_of_my_way=1 included: the bundle's libraries are ad-hoc signed),
# BERINGIA_REMOTE_SETTLE (seconds after the boot before the first turn, default 90: the login's own Metal work is over),
# BERINGIA_REMOTE_PORT (17001 + N; the listener takes the next one), BERINGIA_REMOTE_SHOTS (screenshots, default 240:
# experiment.sh's timeline waits in the --wait action at 4 s, so they are taken once the daemon has finished, whatever
# their names say).
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"

marker='metal-remote: [0-9:]* finished'
# --wait FILE SECS: experiment.sh's action (below) that holds the run's timeline until the daemon's log says it
# finished, XNU panicked or SECS passed
if [ "${1:-}" = --wait ]; then
	for ((i = 0; i < $3; i += 5)); do
		grep -q "$marker" "$2" 2> /dev/null && { echo "the daemon finished after $i s"; exit 0; }
		dmesg | grep -c "XNU PANIC" > /dev/null && { echo "XNU panicked"; exit 1; }   # -c: no SIGPIPE
		sleep 5
	done
	echo "the daemon did not finish in $3 s"
	exit 1
fi
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
keep=0
[ "${1:-}" != --keep-running ] || { keep=1; shift; }
[ $# -gt 0 ] || set -- --repeat 100 --render 200 -- --repeat 100 --render 200 -- --n 1048576 --repeat 10
root=$BERINGIA_ROOT
rc=$BERINGIA_WORK/gpu/dzn/remote-client
prefix=${BERINGIA_NET_PREFIX:-192.168.$((77 + bi))}   # the instance's link (docs/adr/0009-two-instances.md)
port=${BERINGIA_REMOTE_PORT:-$((17001 + bi))}
server=$prefix.1:$port collector=$prefix.1:$((port + 1))
timeout=${BERINGIA_REMOTE_TIMEOUT:-900}
settle=${BERINGIA_REMOTE_SETTLE:-90}
shots=${BERINGIA_REMOTE_SHOTS:-240}
owner=$(stat -c %U "$root")
for f in "$rc/XnuCpuMetal.bundle/Contents/Frameworks/libxnu_m2v_local.dylib" "$rc/macos/metaltest"; do
	[ -e "$f" ] || die "no $f (gpu/dxg/scripts/build-remote-client.sh)"
done
[ -x "$BERINGIA_WORK/gpu/dzn/xnulinux/gpu/xnu-m2v-remote/xm2v-server" ] ||
	die "no xm2v-server (gpu/dxg/scripts/test-m2v-remote.sh builds it)"
[ -f "$BERINGIA_WORK/gpu/dzn/dzn_icd.json" ] || die "no dzn (gpu/dxg/scripts/build-dzn.sh)"
[ ! -d "/sys/module/$BERINGIA_XNU_MOD" ] || die "a run of instance $bi is active"

export BERINGIA_GOLDEN=${BERINGIA_REMOTE_GOLDEN:-$BERINGIA_ASSETS/system.cryptex.img}
export BERINGIA_NCPUS=${BERINGIA_NCPUS:-4}
export BERINGIA_BOOT_ARGS=${BERINGIA_REMOTE_BOOT_ARGS:-"-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_hide_preboot=1 beringia_no_coredump=1 beringia_pci=1 beringia_accel=0 beringia_metal=1 amfi_get_out_of_my_way=1"}

# The logs are written here during the run (its directory is made by boot.sh, inside experiment.sh) and copied after
tmp=$rc/runs/$(date +%Y%m%d-%H%M%S)
mkdir -p "$tmp"
server_pid='' collector_pid=''
stop_helpers() {
	[ -z "$collector_pid" ] || kill "$collector_pid" 2> /dev/null || true
	collector_pid=
	if [ "$keep" = 0 ] && [ -n "$server_pid" ]; then
		kill -- "-$server_pid" 2> /dev/null || true
		server_pid=
	fi
}
trap stop_helpers EXIT

# The server as the tree's owner, in a process group of its own (setsid) so that it can be stopped with its children
setsid setpriv --reuid="$owner" --regid="$(id -g "$owner")" --init-groups \
	env HOME="$(getent passwd "$owner" | cut -d: -f6)" USER="$owner" \
	"$root/gpu/dxg/scripts/remote-server.sh" "$server" < /dev/null > "$tmp/server.log" 2>&1 &
server_pid=$!
# The listener: each connection brings the daemon's whole log so far, which replaces the copy here. Its sender may not
# shut down its side, so 3 s without data end a copy.
python3 -I -c '
import os, re, socket, sys, time
addr, port, out, end = sys.argv[1], int(sys.argv[2]), sys.argv[3], time.time() + float(sys.argv[4])
while True:   # the address appears when the run brings its network up
    try:
        s = socket.create_server((addr, port))
        break
    except OSError:
        if time.time() > end:
            sys.exit("no %s:%d" % (addr, port))
        time.sleep(1)
s.settimeout(5)
while time.time() < end:
    try:
        c, peer = s.accept()
    except socket.timeout:
        continue
    c.settimeout(3)
    data = b""
    try:
        while True:
            b = c.recv(65536)
            if not b:
                break
            data += b
    except OSError:
        pass
    c.close()
    with open(out + ".part", "wb") as f:
        f.write(data)
    os.replace(out + ".part", out)
    print("%s %d bytes from %s" % (time.strftime("%T"), len(data), peer[0]), flush=True)
    if re.search(rb"metal-remote: [0-9:]* finished", data):
        break
' "${collector%:*}" "${collector##*:}" "$tmp/metal-remote.log" "$((timeout + 3600))" < /dev/null > "$tmp/collector.log" 2>&1 &
# (its deadline also covers the disk copy and the boot before the daemon's timeline starts; stop_helpers ends it)
collector_pid=$!

q() { printf '%q' "$1"; }
patch="python3 -I tools/disk/copy-into.py $(q "$rc/XnuCpuMetal.bundle") /Library/GPUBundles/XnuCpuMetal.bundle \"\$MNT\""
patch+=" && python3 -I tools/disk/copy-into.py $(q "$rc/macos/metaltest") /usr/local/libexec/beringia/metaltest \"\$MNT\""
patch+=" && python3 -I tools/disk/hosted-settings.py \"\$MNT\""
patch+=" && python3 -I tools/disk/probe-daemon.py org.beringia.metalremote tools/macos/metal-remote.sh"
patch+=" $server $collector $settle"
for a in "$@"; do patch+=" $(q "$a")"; done
patch+=" \"\$MNT\" && python3 -I tools/disk/gui-user.py"
opts=(--note "ADR 0008 stage 0: metaltest on the CPU and on the remote device ($server, dzn): $*" --shots "$shots" --settle 15
	--do "3:tools/net/beringia-net.sh up" --do "4:gpu/dxg/scripts/remote-run.sh --wait $(q "$tmp/metal-remote.log") $timeout"
	--image-patch "$patch")
[ "$keep" = 0 ] || opts+=(--keep-running)
log "logs in $tmp until the run directory exists; $BERINGIA_NCPUS CPUs, $(basename "$BERINGIA_GOLDEN")"
status=0
"$root/scripts/run/experiment.sh" "${opts[@]}" 2>&1 | tee "$tmp/experiment.log" || status=$?
[ "$keep" = 1 ] || "$root/tools/net/beringia-net.sh" down || true
stop_helpers

run_id=$(sed -n 's/^==> experiment \([0-9]\{8\}-[0-9]\{6\}\).*/\1/p' "$tmp/experiment.log" | head -1)
run_dir=$BERINGIA_WIN_DIR/runs/$run_id
[ -n "$run_id" ] && [ -d "$run_dir" ] || die "experiment.sh made no run directory (exit $status); logs in $tmp"
mkdir -p "$run_dir/remote"
cp "$tmp"/*.log "$run_dir/remote/"
if [ "$keep" = 0 ]; then
	"$root/tools/debug/run-files.sh" "$run_id" /var/tmp/metal-remote.log /var/tmp/org.beringia.metalremote.log || true
fi
{
	echo "run $run_id: server $server, rounds: $*"
	grep -E '== [a-z]+-[0-9]+:|MTLCreateSystemDefaultDevice|metaltest: summary|^(real|user|sys) |FAIL' \
		"$tmp/metal-remote.log" 2> /dev/null || echo "(no log from the daemon)"
	echo "server: $(grep -c 'is not a conformant Vulkan implementation' "$tmp/server.log") device(s) opened on dzn;" \
		"statistics lines:"
	grep -E '\[[0-9]+\] [0-9]+ messages' "$tmp/server.log" || echo "(none)"
	grep -E '^screenshots:' "$run_dir/summary.txt" 2> /dev/null || true
} > "$run_dir/remote/summary.txt"
cat "$run_dir/remote/summary.txt"
[ "$keep" = 0 ] || log "left running; the server is process group $server_pid (kill -- -$server_pid), then stop.sh"
log "run directory $run_dir (experiment.sh exit $status)"
exit "$status"
