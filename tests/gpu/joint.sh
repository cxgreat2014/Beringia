#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# T4: ADR 0008 stage 1 end to end. A hosted macOS process's Metal device on the host's GPU through the ring:
# Metal, the CPU Metal plugin's libxnu_m2v (client.c on the ring), AGXDeviceUserClient, host calls 39-41, native/linux/host/gpu.c,
# beringia-gpud and dzn. Run as root, with the machine to itself (the run queue):
#
#   BERINGIA_SSH_KEY=KEY tests/gpu/joint.sh [--part a|b] [--keep-running]
#
# Two parts, both by default (two runs):
# - a: gpu-xnu's gpu/dxg/scripts/ring-run.sh --expect-open, unchanged (gpuring plain, sandboxed and denied, metaltest
#   on the CPU device and with XM2V_REMOTE=ring, device events), with beringia-gpud started for the instance as soon as
#   the host module has made its device; then its summary and the host's side checked here.
# - b: what ring-run.sh cannot do, in a run of its own that stays up with ssh into macOS: the latency over 10,000, no
#   doorbells while idle, kill -9 of a client, of its serving process and of the daemon, a clean stop with the daemon.
#   It has its own boot only because ring-run.sh has no --keep-running and installs no ssh key; with those two hooks
#   in ring-run.sh (BERINGIA_RING_KEEP=1 for experiment.sh --keep-running and no summary, BERINGIA_SSH_KEY for
#   image patch remote-login --key), part b would run in part a's run and its boot would go.
# --keep-running (part b) leaves the run and the daemon going and skips the end.
#
# What it assumes of the macOS side (gpu-xnu's, read from ADR 0008's stage 1 text, native/include/beringia/ring.h and their tree
# on 2026-12-02). A failed check names the assumption it rests on.
#   A1  The kernel has ABI 5 (abi.h: BERINGIA_PENDING_DEVICE, device_events), and the loader says "device events on"
#       in the trace once the kernel reports it.
#   A2  BeringiaMetalAccelerator (beringia_metal=1) has the user client AGXDeviceUserClient (IOServiceOpen type 'BGRN'),
#       built into the kernel collection that BERINGIA_KERNEL names.
#   A3  build-remote-client.sh's output ($BERINGIA_REMOTE_CLIENT_OUT, default $BERINGIA_WORK/gpu/dzn/remote-client):
#       XnuCpuMetal.bundle, whose libxnu_m2v takes XM2V_REMOTE=ring (the ring, or the CPU device if OPEN fails),
#       macos/gpuring, and macos/metaltest built from this tree (it has --empty).
#   A4  gpuring --expect-open prints "gpuring: PASS" once a ring opens, also in a sandbox that admits only
#       AGXDeviceUserClient.
#   A5  The remote device's name says "Direct3D12" (dzn on the host's GPU); the CPU device's says "llvmpipe". Since
#       XM2V_REMOTE=ring falls back to the CPU device, every check of the ring looks at the name.
#   A6  With XM2V_STATS the library prints "xm2v ring: device N, ...-byte rings, device events on" (or "off").
#   A7  An ordinary user's process (an app, over ssh) may open the user client: no root, no entitlement.
#   A8  A process that dies closes its ring (clientDied: GPU_CLOSE), and a ring that is DEAD makes the client's next
#       wait fail: metaltest --empty ends at once (exit 4, or the library's "the renderer is gone").
#   A9  The client rings (GPU_KICK) only when the daemon's word has the bit of what it did, and sleeps in the kext's
#       WAIT, so an idle device makes no GPU_KICK and needs no doorbell from the daemon.
#   A10 Metal in metaltest needs no IOKit user client but AGXDeviceUserClient and IOSurfaceRootUserClient (the strict
#       sandbox). Not known: the check says what it found.
#   A11 ring-run.sh prints "run directory DIR" last, and DIR/ring/summary.txt has its daemon's lines: "== gpuring: exit
#       N", "== gpuring (admitted): exit N", "== gpuring (denied): exit N", four "metaltest: summary device '...'" lines
#       (CPU, ring, CPU, ring), and "BeringiaDeviceEvents before: N" / "after: N" (the run raises bit 0 three times).
#
# Checks (PASS, FAIL or SKIP lines in <run dir>/joint/result.txt; exit 0 only if none failed):
# - while the run goes: the loader's device events (A1); beringia-gpud on the instance's device, as the tree's owner, on
#   Linux CPUs outside XNU's; ssh into macOS; gpuring, plain and sandboxed; metaltest on the ring (the remote device:
#   blit, kernel, 100 dispatches, 200 frames), in a sandbox without network (so no TCP) and in the strict one;
# - ADR 0008 stage 1's criteria: an empty commit+wait under 100 us median over 10,000 (sandboxed); no GPU_KICK and no
#   daemon doorbell in 20 s of an idle open device; kill -9 of a client (its ring closes, no serving process is left),
#   of its serving process and of the daemon (the client fails within 1 s, XNU runs on, and a restarted daemon serves
#   a new client);
# - the end: a clean halt (stop.sh, which also ends the daemon), both modules unloaded, no BUG, Oops, WARNING or stall
#   in Linux's log since the boot.
set -uo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
keep=0 part=ab
while [ $# -gt 0 ]; do
	case $1 in
	--keep-running) keep=1 ;;
	--part) part=$2; shift ;;
	*) die "unknown option $1" ;;
	esac
	shift
done
case $part in a|b|ab) ;; *) die "--part a or b" ;; esac
root=$BERINGIA_ROOT
owner=$(stat -c %U "$root")
rc=${BERINGIA_REMOTE_CLIENT_OUT:-$BERINGIA_WORK/gpu/dzn/remote-client}
out_gpud=$BERINGIA_GPUD_OUT   # cargo xtask gpud's output
dzn=$BERINGIA_WORK/gpu/dzn
vk=${VULKAN_LOADER:-/usr/lib/x86_64-linux-gnu/libvulkan.so.1}
settle=${BERINGIA_JOINT_SETTLE:-150}    # seconds of macOS uptime before the measurements: the login's own work is over
bin=/usr/local/libexec/beringia
if [ "$part" != a ]; then
	: "${BERINGIA_SSH_KEY:?set BERINGIA_SSH_KEY: a private key whose .pub goes into the account}"
	[ -f "$BERINGIA_SSH_KEY.pub" ] || die "no $BERINGIA_SSH_KEY.pub"
	BERINGIA_SSH_KEY=$(realpath -s "$BERINGIA_SSH_KEY")
fi
[ "$part" = b ] || [ -x "$root/gpu/dxg/scripts/ring-run.sh" ] || die "no gpu/dxg/scripts/ring-run.sh (gpu-xnu's; A11)"
[ -x "$out_gpud/beringia-gpud" ] || die "no beringia-gpud (cargo xtask gpud as $owner)"
for f in "$rc/XnuCpuMetal.bundle/Contents/Frameworks/libxnu_m2v_local.dylib" "$rc/macos/metaltest" "$rc/macos/gpuring"; do
	[ -e "$f" ] || die "no $f (gpu/dxg/scripts/build-remote-client.sh; A3)"
done
grep -a -q -- '--empty' "$rc/macos/metaltest" || die "$rc/macos/metaltest has no --empty: build it from this tree (A3)"
grep -q 'BERINGIA_PENDING_DEVICE' "$root/native/include/beringia/abi.h" || die "abi.h has no ABI 5 (A1)"
kc=${BERINGIA_KERNEL:-}
[ -z "$kc" ] || [ ! -f "$kc" ] || grep -a -q AGXDeviceUserClient "$kc" || die "no AGXDeviceUserClient in $kc (A2)"
[ -z "$(beringia_loaded)" ] || die "a run is active: the test needs the machine to itself"

klog_mark() { dmesg | tail -1 | sed -n 's/^\[ *\([0-9]*\.[0-9]*\)\].*/\1/p'; }
klog_since() { dmesg | awk -v t="${1:-0}" '{ s = $0; sub(/^\[ */, "", s); if (s + 0 > t + 0) print }'; }
log0=$(klog_mark)
stats() { cat "/sys/class/beringia/beringia${bi}-gpu/stats" 2> /dev/null; }
stat_of() { stats | sed -n "s/.* $1 \\([0-9]*\\).*/\\1/p"; }   # stat_of FIELD
as_owner=(setpriv --reuid="$owner" --regid="$(id -g "$owner")" --init-groups
	env HOME="$(getent passwd "$owner" | cut -d: -f6)" USER="$owner")
fails=0 results=/dev/null
res() {   # res CHECK PASS|FAIL|SKIP DETAIL
	printf '%-4s %-26s %s\n' "$2" "$1" "$3" | tee -a "$results"
	[ "$2" != FAIL ] || fails=$((fails + 1))
}
clean_log() {   # Linux's log since the start: no BUG, Oops, WARNING or stall
	local n
	klog_since "$log0" > "$1/dmesg.txt"
	n=$(grep -c -E 'BUG:|Oops:|WARNING:|rcu: INFO|soft lockup|hung_task|general protection|sleeping function' "$1/dmesg.txt")
	if [ "$n" = 0 ]; then res linux-log-clean PASS "Linux's log since the start"
	else res linux-log-clean FAIL "$n lines in $1/dmesg.txt"; fi
}
gpud='' glog='' starts=0
# start_gpud DIR: the daemon for this instance, as the owner, on the Linux CPUs XNU does not use (the loader's
# linux_cpu and ncpus); its log DIR/gpud-N.log ($glog), its pid $gpud
start_gpud() {
	local cpus first count others
	cpus=$(cat "$BERINGIA_INST_SYSFS/cpus" 2> /dev/null)
	first=$(echo "$cpus" | sed -n 's/.*first_linux_cpu=\([0-9]*\).*/\1/p')
	count=$(echo "$cpus" | sed -n 's/^ncpus=\([0-9]*\).*/\1/p')
	others=$(seq 0 $(($(nproc) - 1)) | awk -v a="${first:-1}" -v b="$((${first:-1} + ${count:-4} - 1))" '$1 < a || $1 > b' |
		paste -sd,)
	starts=$((starts + 1))
	glog=$1/gpud-$starts.log
	XM2V_STATS=1 taskset -c "$others" "${as_owner[@]}" "$out_gpud/beringia-gpud" -i "$bi" "$vk" "$dzn/dzn_icd.json" \
		"$dzn/cache/m2v" > "$glog" 2>&1 &
	gpud=$!
	for _ in $(seq 100); do
		grep -q "rings of $BERINGIA_GPU_DEV" "$glog" && return 0
		kill -0 "$gpud" 2> /dev/null || return 1
		sleep 0.1
	done
	return 1
}

# ---- part a: ring-run.sh --expect-open, with the daemon
part_a() {
	local tmp=$out_gpud/joint-a status=0 rda sum w
	rm -rf "$tmp"
	"${as_owner[@]}" mkdir -p "$tmp"
	results=$tmp/result.txt
	: > "$results"
	echo "joint test, part a (ring-run.sh --expect-open), $(date -Is)" | tee -a "$results"
	# the daemon as soon as boot.sh has given the instance's device to the owner and the loader is in (its CPUs)
	(
		for _ in $(seq 1200); do
			[ -c "$BERINGIA_GPU_DEV" ] && [ "$(stat -c %U "$BERINGIA_GPU_DEV")" = "$owner" ] &&
				[ -r "$BERINGIA_INST_SYSFS/cpus" ] && break
			sleep 0.25
		done
		start_gpud "$tmp" && echo "$gpud" > "$tmp/gpud.pid"
		wait
	) &
	w=$!
	"$root/gpu/dxg/scripts/ring-run.sh" --expect-open > "$tmp/ring-run.log" 2>&1 || status=$?
	rda=$(sed -n 's/.*run directory \([^ ]*\) (experiment.sh exit.*/\1/p' "$tmp/ring-run.log" | tail -1)
	sum=$rda/ring/summary.txt
	if [ -f "$tmp/gpud.pid" ]; then res a-gpud-started PASS "beringia-gpud -i $bi (pid $(cat "$tmp/gpud.pid"))"
	else res a-gpud-started FAIL "the daemon did not start: $(tail -2 "$tmp"/gpud-*.log 2> /dev/null | tr '\n' ' ')"; fi
	if [ -f "$sum" ]; then
		cp "$sum" "$tmp/"
		for c in 'gpuring' 'gpuring (admitted)' 'gpuring (denied)'; do
			if grep -q "== $c: exit 0" "$sum"; then res "a-$(echo "$c" | tr -d '()' | tr ' ' -)" PASS "exit 0 (A4)"
			else res "a-$(echo "$c" | tr -d '()' | tr ' ' -)" FAIL "$(grep "== $c: exit" "$sum" | head -1) (A4, A11)"; fi
		done
		# the second and fourth summaries are XM2V_REMOTE=ring's: the remote device, every check passed
		grep 'metaltest: summary' "$sum" | sed -n '2p;4p' > "$tmp/ring-summaries.txt"
		if [ "$(grep -c "Direct3D12.* 0 failed" "$tmp/ring-summaries.txt")" = 2 ]; then
			res a-metal-ring PASS "$(head -1 "$tmp/ring-summaries.txt" | grep -o "device '[^']*'")"
		else
			res a-metal-ring FAIL "$(head -1 "$tmp/ring-summaries.txt" | cut -c1-140) (A5, A11)"
		fi
		b0=$(sed -n 's/.*BeringiaDeviceEvents before: \([0-9]*\).*/\1/p' "$sum") b1=$(sed -n 's/.*BeringiaDeviceEvents after: \([0-9]*\).*/\1/p' "$sum")
		if [ -n "$b0" ] && [ -n "$b1" ] && [ "$((b1 - b0))" -ge 3 ]; then res a-device-events PASS "$b0 -> $b1 (A1)"
		else res a-device-events FAIL "BeringiaDeviceEvents ${b0:-?} -> ${b1:-?} (A1, A11)"; fi
	else
		res a-ring-run FAIL "no summary (ring-run.sh exit $status: $(tail -2 "$tmp/ring-run.log" | tr '\n' ' ' | cut -c1-160))"
	fi
	# the host's side: every ring the run opened was served and closed, and the stop ended the daemon
	opened=$(cat "$tmp"/gpud-*.log 2> /dev/null | grep -c 'ring [0-9]* ([0-9]* bytes): process')
	closed=$(cat "$tmp"/gpud-*.log 2> /dev/null | grep -c 'ring [0-9]* closed$')
	if [ "$opened" -ge 4 ] && [ "$opened" = "$closed" ]; then res a-rings-served PASS "$opened rings opened and closed"
	else res a-rings-served FAIL "$opened rings opened, $closed closed (2 gpuring and 2 metaltest expected)"; fi
	if [ "$status" = 0 ] && [ -z "$(beringia_loaded)" ] && ! { [ -f "$tmp/gpud.pid" ] && kill -0 "$(cat "$tmp/gpud.pid")" 2> /dev/null; }; then
		res a-clean-stop PASS "ring-run.sh exit 0, the modules unloaded, the daemon ended by stop.sh"
	else
		res a-clean-stop FAIL "ring-run.sh exit $status; loaded: $(beringia_loaded | tr '\n' ' ')"
		[ ! -f "$tmp/gpud.pid" ] || kill "$(cat "$tmp/gpud.pid")" 2> /dev/null
	fi
	kill "$w" 2> /dev/null
	clean_log "$tmp"
	[ -z "$rda" ] || { mkdir -p "$rda/joint" && cp "$results" "$tmp"/gpud-*.log "$rda/joint/" 2> /dev/null; }
	gpud=''
}
if [ "$part" != b ]; then
	part_a
	[ "$part" = a ] && { echo "part a: $fails failed"; exit $((fails != 0)); }
	log0=$(klog_mark)
fi

# ---- part b: the boot: the desktop configuration with the remote-capable bundle, gpuring, metaltest, an account with
# the key (what ring-run.sh would do with the two hooks above)
log "part b boots a copy of $BERINGIA_GOLDEN"
export BERINGIA_NCPUS
export BERINGIA_BOOT_ARGS=${BERINGIA_JOINT_BOOT_ARGS:-"-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_no_coredump=1 beringia_pci=1 beringia_accel=0 beringia_metal=1 amfi_get_out_of_my_way=1"}
q() { printf '%q' "$1"; }
patch="\"\$BERINGIA_CLI\" image patch copy-into $(q "$rc/XnuCpuMetal.bundle") /Library/GPUBundles/XnuCpuMetal.bundle \"\$MNT\""
for p in metaltest gpuring; do
	patch+=" && \"\$BERINGIA_CLI\" image patch copy-into $(q "$rc/macos/$p") $bin/$p \"\$MNT\""
done
patch+=" && \"\$BERINGIA_CLI\" image patch remote-login --key $(q "$BERINGIA_SSH_KEY.pub")"   # experiment.sh adds the mount point
"$BERINGIA_CLI" experiment --note "T4: ADR 0008 stage 1 end to end (ring, AGXDeviceUserClient, beringia-gpud)" \
	--shots 90 --do '3:"$BERINGIA_CLI" net up' --image-patch "$patch" --keep-running || die "experiment.sh failed"
arm=$BERINGIA_WIN_RUN/armed
rd=$(sed -n 's/^run_dir_wsl=//p' "$arm" 2> /dev/null)
run_id=$(sed -n 's/^run_id=//p' "$arm" 2> /dev/null)
[ -d "$rd" ] || die "no run directory (armed: $arm)"
out=$rd/joint
mkdir -p "$out"
chown "$owner" "$out"
results=$out/result.txt
: > "$results"
echo "joint test, part b, run $run_id, $(date -Is), tree $(git -c safe.directory="$root" -C "$root" rev-parse --short HEAD 2> /dev/null)" |
	tee -a "$results"

bg=()   # background ssh sessions (clients), ended at the exit
cleanup() {
	local p
	for p in "${bg[@]}"; do kill "$p" 2> /dev/null; done
	if [ "$keep" = 0 ] && beringia_active; then
		"$BERINGIA_CLI" stop --run > "$out/stop-on-exit.txt" 2>&1
		"$BERINGIA_CLI" net down > /dev/null 2>&1
	fi
	[ "$keep" = 1 ] || { [ -z "$gpud" ] || kill "$gpud" 2> /dev/null; }
}
trap cleanup EXIT
trap 'exit 1' INT TERM

# ---- while the run goes
if grep -a -q 'device events on' "$rd/trace.txt" 2> /dev/null || klog_since "$log0" | grep -q 'device events on'; then
	res device-events PASS "$(grep -a -h -m1 'device events on' "$rd/trace.txt" 2> /dev/null | tr -d '\r' | cut -c1-80)"
else
	res device-events FAIL "the loader never attached the device events (A1)"
fi
if start_gpud "$out"; then
	res gpud-started PASS "$(stats)"
else
	res gpud-started FAIL "$(tail -2 "$glog" | tr '\n' ' ')"
fi
started=$(date -d "$(sed -n 's/^date=//p' "$rd/meta.txt")" +%s 2> /dev/null || echo 0)
ip=
for _ in $(seq 120); do
	ip=$(awk -v t="$started" '$1 - 43200 >= t - 60 { print $3; exit }' "$BERINGIA_STATE/dnsmasq.leases" 2> /dev/null)
	[ -n "$ip" ] && break
	sleep 5
done
sshm() {   # sshm [-t SECONDS] COMMAND: as the account, in macOS
	local t=300
	[ "$1" != -t ] || { t=$2; shift 2; }
	timeout "$t" ssh -i "$BERINGIA_SSH_KEY" -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
		-o ConnectTimeout=30 -o LogLevel=ERROR "beringia@$ip" "$@"
}
ok_ssh=0
if [ -n "$ip" ]; then
	for _ in $(seq 30); do sshm -t 90 true 2> /dev/null && { ok_ssh=1; break; }; sleep 5; done
fi
if [ "$ok_ssh" = 1 ]; then res ssh-into-macos PASS "beringia@$ip"; else res ssh-into-macos FAIL "${ip:-no lease}"; fi
[ "$ok_ssh" = 1 ] || exit 1
# kern.boottime reads "{ sec = 1764552431, usec = 0 } ..."
up=$(sshm 'echo $(( $(date +%s) - $(sysctl -n kern.boottime | sed -n "s/^{ sec = \([0-9]*\),.*/\1/p") ))')
[ "${up:-0}" -ge "$settle" ] || sleep $((settle - ${up:-0}))

no_net='(version 1)(allow default)(deny network*)'
strict='(version 1)(allow default)(deny network*)(deny iokit-open)(allow iokit-open (iokit-user-client-class "AGXDeviceUserClient") (iokit-user-client-class "IOSurfaceRootUserClient"))'
agx_only='(version 1)(allow default)(deny iokit-open)(allow iokit-open (iokit-user-client-class "AGXDeviceUserClient"))'
remote_name() { grep -o "MTLCreateSystemDefaultDevice: [^(]*" "$1" | head -1 | sed 's/^MTLCreateSystemDefaultDevice: //'; }

sshm "$bin/gpuring --expect-open" > "$out/gpuring.txt" 2>&1
if grep -q '^gpuring: PASS' "$out/gpuring.txt"; then res gpuring PASS "the user client opens a ring (A2, A4, A7)"
else res gpuring FAIL "$(grep -m2 'FAIL' "$out/gpuring.txt" | tr '\n' ' ' | cut -c1-160) (A2, A4, A7)"; fi
sshm "sandbox-exec -p '$agx_only' $bin/gpuring --expect-open" > "$out/gpuring-sandbox.txt" 2>&1
if grep -q '^gpuring: PASS' "$out/gpuring-sandbox.txt"; then res gpuring-sandboxed PASS "only AGXDeviceUserClient admitted"
else res gpuring-sandboxed FAIL "$(tail -1 "$out/gpuring-sandbox.txt" | cut -c1-160) (A4)"; fi

metal_check() {   # metal_check NAME SANDBOX-PROFILE ARGS...: metaltest on the ring, which must be the remote device
	local name=$1 profile=$2 dev
	shift 2
	sshm "env XM2V_STATS=1 XM2V_REMOTE=ring sandbox-exec -p '$profile' $bin/metaltest $*" > "$out/$name.txt" 2>&1
	dev=$(remote_name "$out/$name.txt")
	if ! echo "$dev" | grep -q Direct3D12; then
		res "$name" FAIL "the device is '${dev:-none}', not the remote one: $(grep -m1 'no remote device\|xm2v ring' "$out/$name.txt" | cut -c1-120) (A5)"
	elif ! grep -q 'summary.* 0 failed' "$out/$name.txt"; then
		res "$name" FAIL "$(grep -m1 'FAIL' "$out/$name.txt" | cut -c1-160)"
	else
		res "$name" PASS "$dev; $(grep -m1 'xm2v ring: device' "$out/$name.txt" | cut -c1-80)"
	fi
}
metal_check metal-ring "(version 1)(allow default)" --repeat 100 --render 200 --iosurface
ios_ok=$(grep -c 'metaltest: iosurface .* -> ok' "$out/metal-ring.txt" 2>/dev/null || echo 0)
if [ "$ios_ok" = 5 ]; then res metal-iosurface PASS "5/5 iosurface cases ok"
else res metal-iosurface FAIL "only $ios_ok/5 iosurface cases ok"; fi
metal_check metal-no-network "$no_net" --repeat 100 --render 200
metal_check metal-strict-sandbox "$strict" --repeat 10   # A10: what it finds is the answer

# ---- the latency criterion, sandboxed (no network: the ring for certain), against the CPU device for comparison
sshm "env XM2V_REMOTE=ring sandbox-exec -p '$no_net' $bin/metaltest --empty 10000" > "$out/latency-ring.txt" 2>&1
sshm "$bin/metaltest --empty 10000" > "$out/latency-cpu.txt" 2>&1
med=$(sed -n 's/.*empty command buffers.*median \([0-9.]*\) us p99 \([0-9.]*\) us.*/\1 \2/p' "$out/latency-ring.txt")
cpu=$(sed -n 's/.*empty command buffers.*median \([0-9.]*\) us.*/\1/p' "$out/latency-cpu.txt")
if ! remote_name "$out/latency-ring.txt" | grep -q Direct3D12; then
	res empty-commit-wait FAIL "not on the remote device (A5)"
elif [ -n "$med" ] && awk -v m="${med% *}" 'BEGIN { exit !(m < 100) }'; then
	res empty-commit-wait PASS "median ${med% *} us, p99 ${med#* } us over 10000 (the CPU device: ${cpu:-?} us)"
else
	res empty-commit-wait FAIL "median ${med:-none} (target under 100 us; the CPU device: ${cpu:-?} us)"
fi

# ---- idle: a device open and unused for 20 s makes no doorbell either way
sshm -t 120 "env XM2V_REMOTE=ring $bin/metaltest --empty 100 --hold 40" > "$out/idle.txt" 2>&1 &
bg+=($!)
for _ in $(seq 60); do grep -q 'holding the device' "$out/idle.txt" && break; sleep 1; done
sleep 3
k0=$(stat_of kicks) r0=$(stat_of rung)
sleep 20
k1=$(stat_of kicks) r1=$(stat_of rung)
if ! grep -q 'holding the device' "$out/idle.txt"; then
	res idle-no-doorbells FAIL "the idle client did not get to its hold: $(tail -1 "$out/idle.txt" | cut -c1-120)"
elif [ "$k1" = "$k0" ] && [ "$r1" = "$r0" ]; then
	res idle-no-doorbells PASS "20 s: 0 GPU_KICK, 0 doorbells from the daemon (kicks $k1, rung $r1 in all)"
else
	res idle-no-doorbells FAIL "20 s: $((k1 - k0)) GPU_KICK, $((r1 - r0)) doorbells from the daemon (A9)"
fi
wait "${bg[-1]}" 2> /dev/null

# ---- kill -9. A client on the ring in its empty loop: the long-running background ssh session
client() {   # client NAME: start one, wait until it has the remote device; its pid in $cpid
	sshm -t 600 "env XM2V_REMOTE=ring $bin/metaltest --empty 5000000" > "$out/$1.txt" 2>&1 &
	cpid=$!
	bg+=("$cpid")
	for _ in $(seq 60); do grep -q 'MTLCreateSystemDefaultDevice: .*Direct3D12' "$out/$1.txt" && return 0; sleep 0.5; done
	return 1
}
ended_within() {   # ended_within PID SECONDS: wait for it; its time in ms in $took, or 1 if it runs on
	local t0 i
	t0=$(date +%s%N)
	for ((i = 0; i < $2 * 100; i++)); do
		if ! kill -0 "$1" 2> /dev/null; then took=$((($(date +%s%N) - t0) / 1000000)); return 0; fi
		sleep 0.01
	done
	return 1
}
# The process that serves the newest ring, from the daemon's log: not any child of the daemon, which keeps a warm one
# forked ahead of the next ring (crates/gpud/src/supervisor.rs, warm_start)
serving_in() { grep -o 'ring [0-9]* ([0-9]* bytes): process [0-9]*' "$1" | tail -1 | awk '{print $NF}'; }
xnu_ok() { [ "$(awk '{ print $1 }' "$BERINGIA_INST_SYSFS/state" 2> /dev/null)" = running ] &&
	! klog_since "$log0" | grep -q 'XNU PANIC'; }

if client kill-client; then
	served=$(serving_in "$glog")
	sleep 2
	sshm 'pkill -9 -x metaltest'
	wait "$cpid" 2> /dev/null
	sleep 2
	if [ "$(stat_of open)" = 0 ] && [ -n "$served" ] && ! kill -0 "$served" 2> /dev/null && xnu_ok; then
		res kill-client PASS "its ring closed, its serving process $served gone ($(grep -c ' closed$' "$glog") closes confirmed)"
	else
		res kill-client FAIL "$(stats); its serving process ${served:-unknown} still there (A8)"
	fi
else
	res kill-client FAIL "no client on the remote device: $(tail -1 "$out/kill-client.txt" | cut -c1-120)"
fi

if client kill-serving; then
	child=$(serving_in "$glog")
	kill -9 "$child"
	if ended_within "$cpid" 5 && [ "$took" -lt 1000 ] && xnu_ok; then
		res kill-serving-process PASS "the client failed $took ms later: $(grep -m1 'FAIL\|renderer is gone\|ring is dead' "$out/kill-serving.txt" | cut -c1-80)"
	else
		res kill-serving-process FAIL "the client ${took:+ended after $took ms}${took:-runs on}, XNU $(awk '{ print $1 }' "$BERINGIA_INST_SYSFS/state" 2> /dev/null) (A8)"
		kill "$cpid" 2> /dev/null
	fi
	sleep 2
else
	res kill-serving-process FAIL "no client on the remote device"
fi

took=
if client kill-daemon; then
	kill -9 "$gpud"
	wait "$gpud" 2> /dev/null
	if ended_within "$cpid" 5 && [ "$took" -lt 1000 ] && xnu_ok; then
		res kill-daemon PASS "the client failed $took ms later; $(stats)"
	else
		res kill-daemon FAIL "the client ${took:+ended after $took ms}${took:-runs on}; $(stats) (A8)"
		kill "$cpid" 2> /dev/null
	fi
	sleep 2
	gpud=
	if start_gpud "$out" && sshm "env XM2V_REMOTE=ring $bin/metaltest --empty 100" > "$out/restarted.txt" 2>&1 &&
		remote_name "$out/restarted.txt" | grep -q Direct3D12; then
		res daemon-restarted PASS "a new client has the remote device again"
	else
		res daemon-restarted FAIL "$(tail -1 "$out/restarted.txt" 2> /dev/null | cut -c1-120)"
	fi
else
	res kill-daemon FAIL "no client on the remote device"
fi

# ---- the end
if [ "$keep" = 1 ]; then
	echo "left running: $run_id (daemon pid $gpud); end it with beringia stop --run" | tee -a "$results"
	exit $((fails != 0))
fi
timeout 600 "$BERINGIA_CLI" stop --run > "$out/stop.txt" 2>&1
# a panic leaves the loader "halted" too: a run whose XNU panicked did not halt cleanly (run 20261207-124923)
if beringia_panicked; then res clean-halt FAIL "XNU panicked: $(klog_since "$log0" | grep -a -m1 'panic(cpu' | cut -c1-200)"
elif grep -q 'shut down and halted' "$out/stop.txt"; then res clean-halt PASS "$(grep -m1 'halted' "$out/stop.txt")"
else res clean-halt FAIL "$(grep -m1 '^XNU' "$out/stop.txt" || tail -1 "$out/stop.txt")"; fi
sleep 1
if beringia_active; then
	res modules-unloaded FAIL "$(beringia_loaded | awk -v i="$bi" '$1 == i { printf "%s ", $2 }')still loaded"
elif pgrep -f "beringia-gpud -i $bi " > /dev/null; then
	res modules-unloaded FAIL "the modules are gone, but a beringia-gpud is left: $(pgrep -af "beringia-gpud -i $bi " | head -1)"
else
	res modules-unloaded PASS "$BERINGIA_XNU_MOD and $BERINGIA_HOST_MOD, and no beringia-gpud left"
fi
gpud=''
"$BERINGIA_CLI" net down > /dev/null 2>&1
clean_log "$out"
echo "$fails failed (parts $part)" | tee -a "$results"
exit $((fails != 0))
