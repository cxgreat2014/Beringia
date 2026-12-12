#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# /dev/beringia-gpu through the real host code, without macOS. As root, with the machine to itself (the run queue):
#
#   tests/gpu/run.sh
#
# 1. The host modules of both instances (no loader, so no XNU runs) load side by side, each on its share of the
#    reservation and with its device: /dev/beringia-gpu, /dev/beringia-gpu1. beringia-gpud -i 1, as the tree's owner,
#    opens instance 1's; a second daemon on it is refused. Both modules unload.
# 2. beringia_gputest.ko (tests/gpu/kmod: native/linux/host/gpu.c as instance 9, and a stand-in for the guest's end that makes the
#    host calls with interrupts off), its devices given to the tree's owner, who runs
#    gpu/remote/scripts/test-loopback.sh --kmod dzn: ringtest, t2, t3, the bench and kill -9 of a client, of its
#    serving process and of the daemon, all through native/linux/host/gpu.c's records, mappings, eventfds and device events.
# 3. Still through the test module: a ring opened while no daemon runs fails with ENODEV; a close the daemon does not
#    confirm (its supervisor stopped) is revoked and CLOSED after 1 s, and the late confirmation is taken. The same for
#    a display ring, which the supervisor serves itself: it survives touching the revoked ring and confirms the close.
# 4. Linux's log has no BUG, Oops, WARNING or sleeping-in-atomic line since the start, and the test module unloads.
# Every section starts with none of the test's devices open: a process left over from the one before is a failure of
# that one, and is ended. Whatever way the script ends, it ends every process that holds one of its devices and
# unloads the modules it loaded. It builds the host modules, the loaders and the test module as the tree's owner
# first. Before, as the owner: gpu/remote/scripts/build.sh (and what it needs: gpu/dxg's dzn and the bridge).
# PASS/FAIL lines; exit 0 if all pass.
set -uo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root"
root=$BERINGIA_ROOT
owner=$(stat -c %U "$root")
out=$BERINGIA_GPUD_OUT
dzn=$BERINGIA_WORK/gpu/dzn
icd=$dzn/dzn_icd.json
vk=${VULKAN_LOADER:-/usr/lib/x86_64-linux-gnu/libvulkan.so.1}
metallib=$dzn/xnulinux/gpu/xnu-m2v-remote/t2.metallib
ko=$root/tests/gpu/kmod/beringia_gputest.ko
logs=$out/results-kmod/run
ring_env=(XM2V_RING=dev:/dev/beringia-gpu9-guest XM2V_REMOTE=127.0.0.1:1)
devs=(/dev/beringia-gpu /dev/beringia-gpu1 /dev/beringia-gpu9 /dev/beringia-gpu9-guest)
[ -x "$out/beringia-gpud" ] || die "no $out/beringia-gpud (gpu/remote/scripts/build.sh as $owner)"
[ -z "$(beringia_loaded)" ] || die "a run is active: the test needs the machine to itself"
grep -q '^beringia_gputest ' /proc/modules && die "beringia_gputest is loaded already"
# As the owner, by exec: "${as_owner[@]}" PROGRAM ... & makes $! the program itself (a shell function would be a
# subshell's pid).
as_owner=(setpriv --reuid="$owner" --regid="$(id -g "$owner")" --init-groups
	env HOME="$(getent passwd "$owner" | cut -d: -f6)" USER="$owner")
rc=0
pass() { echo "PASS $*"; }
fail() { echo "FAIL $*"; rc=1; }
wait_for() {   # wait_for SECONDS PATTERN FILE
	local i
	for ((i = 0; i < $1 * 10; i++)); do
		grep -q -- "$2" "$3" 2> /dev/null && return 0
		sleep 0.1
	done
	return 1
}
# Linux's log since a mark: by the time stamp of its last line then (the log is a ring that is often full, where a count
# of lines marks nothing)
klog_mark() { dmesg | tail -1 | sed -n 's/^\[ *\([0-9]*\.[0-9]*\)\].*/\1/p'; }
klog_since() { dmesg | awk -v t="${1:-0}" '{ s = $0; sub(/^\[ */, "", s); if (s + 0 > t + 0) print }'; }
holders() {   # the processes that have one of the test's devices open or mapped
	local d
	# fuser prints the pids with their kind of use appended (1234m: mapped)
	for d in "${devs[@]}"; do [ -e "$d" ] && fuser "$d" 2> /dev/null; done | tr -s ' \t' '\n' | tr -cd '0-9\n' |
		grep . | sort -u
}
# End every holder (SIGTERM: a daemon then ends its serving processes; SIGKILL after 3 s) and wait until none is left
free_devices() {
	local i p
	for ((i = 0; i < 50; i++)); do
		p=$(holders)
		[ -n "$p" ] || return 0
		# shellcheck disable=SC2086  # one pid per word
		if [ "$i" -lt 30 ]; then kill -TERM $p 2> /dev/null; else kill -KILL $p 2> /dev/null; fi
		sleep 0.1
	done
	return 1
}
# At the start of a section: nothing may be left over from the one before
clean_start() {
	local p
	p=$(holders)
	[ -z "$p" ] && return 0
	fail "left over before $1: $(ps -o pid=,args= -p "$(echo "$p" | paste -sd,)" | cut -c1-100 | tr '\n' ';')"
	free_devices || fail "processes still hold the test's devices: $(holders | tr '\n' ' ')"
}
loaded=()
cleanup() {
	local m
	free_devices || echo "FAIL processes still hold the test's devices: $(holders | tr '\n' ' ')"
	for m in beringia_gputest beringia_host1 beringia_host; do
		case " ${loaded[*]} " in *" $m "*) grep -q "^$m " /proc/modules && { rmmod "$m" || echo "FAIL rmmod $m"; } ;; esac
	done
}
trap cleanup EXIT
trap 'exit 1' INT TERM

for d in host loader tests/gpu/kmod; do
	"${as_owner[@]}" make -s -C "$root/$d" KDIR="$LINUX_KDIR" 2>&1 | grep -v objtool
	[ "${PIPESTATUS[0]}" = 0 ] || die "building $d failed"
done
"${as_owner[@]}" mkdir -p "$logs"
log0=$(klog_mark)

echo "== 1. the host modules of instances 0 and 1"
if insmod "$root/native/linux/host/beringia_host.ko" carve="$(beringia_share 0)" && loaded+=(beringia_host) &&
	insmod "$root/native/linux/host/beringia_host1.ko" carve="$(beringia_share 1)" && loaded+=(beringia_host1); then
	if [ -c /dev/beringia-gpu ] && [ -c /dev/beringia-gpu1 ]; then
		pass "devices /dev/beringia-gpu and /dev/beringia-gpu1; $(grep -c ' bh1_gpu_\| bh1_device_' /proc/kallsyms) bh1_gpu_*/bh1_device_* symbols"
	else
		fail "devices: $(ls /dev/beringia-gpu* 2>&1 | tr '\n' ' ')"
	fi
	chown "$owner" /dev/beringia-gpu1
	"${as_owner[@]}" "$out/beringia-gpud" -i 1 "$vk" "$icd" > "$logs/instance1-gpud.log" 2>&1 &
	p=$!
	if wait_for 10 'rings of /dev/beringia-gpu1' "$logs/instance1-gpud.log"; then
		pass "beringia-gpud -i 1 opened /dev/beringia-gpu1 as $owner: $(cat /sys/class/misc/beringia-gpu1/stats)"
	else
		fail "beringia-gpud -i 1: $(tail -2 "$logs/instance1-gpud.log")"
	fi
	if timeout 10 "${as_owner[@]}" "$out/beringia-gpud" -i 1 "$vk" "$icd" > "$logs/instance1-second.log" 2>&1; then
		fail "a second daemon on /dev/beringia-gpu1 ran"
	elif grep -q 'busy' "$logs/instance1-second.log"; then
		pass "a second daemon is refused: $(head -1 "$logs/instance1-second.log")"
	else
		fail "a second daemon: $(head -2 "$logs/instance1-second.log")"
	fi
	kill "$p" 2> /dev/null
	wait "$p" 2> /dev/null
	if [ -z "$(holders)" ] && grep -q '^daemon 0' /sys/class/misc/beringia-gpu1/stats; then
		pass "the daemon is gone: $(cat /sys/class/misc/beringia-gpu1/stats)"
	else
		fail "the daemon is not gone: $(cat /sys/class/misc/beringia-gpu1/stats)"
		free_devices
	fi
	if rmmod beringia_host1 && rmmod beringia_host; then pass "both host modules unloaded"; else fail "rmmod"; fi
else
	fail "insmod of the host modules"
fi

echo "== 2. native/linux/host/gpu.c with the stand-in for the guest: test-loopback.sh --kmod dzn"
clean_start "section 2"
insmod "$ko" || die "insmod $ko failed"
loaded+=(beringia_gputest)
for _ in $(seq 50); do [ -c /dev/beringia-gpu9 ] && [ -c /dev/beringia-gpu9-guest ] && break; sleep 0.1; done
chown "$owner" /dev/beringia-gpu9 /dev/beringia-gpu9-guest
"${as_owner[@]}" bash "$root/gpu/remote/scripts/test-loopback.sh" --kmod dzn > "$logs/test-loopback.log" 2>&1
r=$?
grep -v 'ring guest' "$out/results-kmod/summary.txt" 2> /dev/null
if [ "$r" = 0 ] && ! grep -q -E 'exit [1-9]|WRONG' "$out/results-kmod/summary.txt"; then
	pass "test-loopback.sh --kmod dzn"
else
	fail "test-loopback.sh --kmod dzn (exit $r): $(tail -3 "$logs/test-loopback.log" | tr '\n' ' ')"
fi
echo "  device: $(cat /sys/class/misc/beringia-gpu9/stats)"

echo "== 2b. the capture ring's opening path (native/linux/host/gpu.c's mask, gpud's capture route)"
clean_start "capture-open"
"${as_owner[@]}" bash "$root/gpu/remote/scripts/test-loopback.sh" --kmod capture-open > "$logs/capture-open.log" 2>&1
r=$?
if [ "$r" = 0 ] && grep -q '^PASS capture-open' "$out/results-kmod/summary.txt"; then
	pass "capture-open: $(grep '^PASS capture-open' "$out/results-kmod/summary.txt" | paste -sd'; ' | cut -c1-200)"
else
	fail "capture-open (exit $r): $(grep -E '^(PASS|FAIL) capture-open' "$out/results-kmod/summary.txt" 2>/dev/null |
		tail -2 | tr '\n' ' ' | cut -c1-300)"
fi
echo "  device: $(cat /sys/class/misc/beringia-gpu9/stats)"

echo "== 3. no daemon; a close the daemon does not confirm"
clean_start "section 3"
"${as_owner[@]}" env "${ring_env[@]}" "$out/t2-ring" - - "$metallib" > "$logs/nodaemon.log" 2>&1
r=$?
if [ "$r" != 0 ] && grep -q 'No such device' "$logs/nodaemon.log"; then
	pass "a ring opened with no daemon: $(grep -m1 'No such device' "$logs/nodaemon.log" | cut -c1-120)"
else
	fail "a ring opened with no daemon (exit $r): $(tail -2 "$logs/nodaemon.log" | tr '\n' ' ')"
fi
"${as_owner[@]}" "$out/beringia-gpud" -d /dev/beringia-gpu9 "$vk" "$icd" "$dzn/cache/m2v" > "$logs/revoke-gpud.log" 2>&1 &
gpud=$!
if ! wait_for 10 'rings of' "$logs/revoke-gpud.log"; then
	fail "the daemon for the revocation did not start: $(tail -2 "$logs/revoke-gpud.log" | tr '\n' ' ')"
else
	"${as_owner[@]}" env "${ring_env[@]}" "$out/bench-ring" "$vk" "$icd" "$metallib" 100 60 > "$logs/revoke-client.log" 2>&1 &
	client=$!
	if wait_for 60 'before idle' "$logs/revoke-client.log"; then
		id=$(grep -o 'ring [0-9]* ([0-9]* bytes)' "$logs/revoke-gpud.log" | tail -1 | awk '{ print $2 }')
		mark=$(klog_mark)
		forced0=$(sed -n 's/.* forced \([0-9]*\).*/\1/p' /sys/class/misc/beringia-gpu9/stats)
		kill -STOP "$gpud"
		kill -9 "$client"
		wait "$client" 2> /dev/null
		sleep 2
		new=$(klog_since "$mark")
		forced1=$(sed -n 's/.* forced \([0-9]*\).*/\1/p' /sys/class/misc/beringia-gpu9/stats)
		if [ "${forced1:-0}" = "$((${forced0:-0} + 1))" ] && echo "$new" | grep -q "ring $id CLOSED [0-9]* ms after"; then
			pass "an unconfirmed close: revoked by force; $(echo "$new" | grep -o "ring $id CLOSED [0-9]* ms after its close")"
		else
			fail "an unconfirmed close: forced $forced0 -> $forced1; $(echo "$new" | tr '\n' ' ' | cut -c1-300)"
		fi
		kill -CONT "$gpud"
		if wait_for 5 "ring $id closed" "$logs/revoke-gpud.log"; then
			pass "the late confirmation is taken: $(grep "ring $id closed\|confirming" "$logs/revoke-gpud.log" | tail -1)"
		else
			fail "the late confirmation: $(tail -2 "$logs/revoke-gpud.log" | tr '\n' ' ' | cut -c1-200)"
		fi
	else
		fail "the client for the revocation: $(tail -2 "$logs/revoke-client.log" | tr '\n' ' ' | cut -c1-200)"
		kill -9 "$client" 2> /dev/null
		wait "$client" 2> /dev/null
	fi
	kill -CONT "$gpud" 2> /dev/null
fi
kill "$gpud" 2> /dev/null
wait "$gpud" 2> /dev/null
echo "  device: $(cat /sys/class/misc/beringia-gpu9/stats)"

# The display ring is the supervisor's own (no serving process): revoked before the supervisor reads its CLOSE, as
# bh_gpu_reset does to every ring when the loader unloads, its next touch of the ring is SIGBUS. Without the
# supervisor's handler (gpud.c, on_ring_sigbus) that ended the daemon at the end of display acceptance and T12 trial runs (core dumps:
# bgr_sleep_end after the poll). Here the revocation is the 1-s forced one of section 3, with the supervisor stopped in
# its poll; on SIGCONT it wakes to the CLOSE and touches the ring first.
echo "== 3b. a display ring revoked before the supervisor reads its CLOSE"
clean_start "section 3b"
"${as_owner[@]}" "$out/beringia-gpud" -d /dev/beringia-gpu9 "$vk" "$icd" "$dzn/cache/m2v" > "$logs/revoke-display-gpud.log" 2>&1 &
gpud=$!
if ! wait_for 10 'rings of' "$logs/revoke-display-gpud.log"; then
	fail "the daemon for the display ring did not start: $(tail -2 "$logs/revoke-display-gpud.log" | tr '\n' ' ')"
else
	# BERINGIA_GPU_OPEN_DISPLAY (abi.h) is 1; the ring stays open 30 s unless the client is killed first
	"${as_owner[@]}" env "${ring_env[@]}" "$out/capture-open-test" 1 30000 > "$logs/revoke-display-client.log" 2>&1 &
	client=$!
	if wait_for 10 'display ring served here' "$logs/revoke-display-gpud.log"; then
		id=$(grep -o 'ring [0-9]* ([0-9]* bytes): display ring served here' "$logs/revoke-display-gpud.log" | tail -1 |
			awk '{ print $2 }')
		sleep 1	# the supervisor back in its poll, waiting on the ring
		mark=$(klog_mark)
		kill -STOP "$gpud"
		kill -9 "$client"
		wait "$client" 2> /dev/null
		sleep 2
		if klog_since "$mark" | grep -q "ring $id CLOSED [0-9]* ms after"; then
			pass "the display ring was revoked with the supervisor stopped: $(klog_since "$mark" |
				grep -o "ring $id CLOSED [0-9]* ms after its close")"
		else
			fail "the display ring was not revoked: $(klog_since "$mark" | tr '\n' ' ' | cut -c1-300)"
		fi
		kill -CONT "$gpud"
		if wait_for 5 "ring $id closed" "$logs/revoke-display-gpud.log" && kill -0 "$gpud" 2> /dev/null &&
			grep -q "ring $id: display ring revoked before its close was read" "$logs/revoke-display-gpud.log"; then
			pass "the supervisor took the revoked ring and confirmed its close: $(grep "ring $id: display ring revoked\|ring $id closed" \
				"$logs/revoke-display-gpud.log" | tr '\n' ' ')"
		else
			sleep 1
			wait_status=running
			kill -0 "$gpud" 2> /dev/null || { wait "$gpud"; wait_status="exit $?"; }
			fail "the supervisor after the revocation ($wait_status): $(tail -3 "$logs/revoke-display-gpud.log" | tr '\n' ' ' |
				cut -c1-300)"
		fi
	else
		fail "the display ring: $(tail -2 "$logs/revoke-display-client.log" "$logs/revoke-display-gpud.log" | tr '\n' ' ' |
			cut -c1-300)"
		kill -9 "$client" 2> /dev/null
		wait "$client" 2> /dev/null
	fi
	kill -CONT "$gpud" 2> /dev/null
fi
kill "$gpud" 2> /dev/null
wait "$gpud" 2> /dev/null
echo "  device: $(cat /sys/class/misc/beringia-gpu9/stats)"

echo "== 4. unload; Linux's log"
clean_start "section 4"
if rmmod beringia_gputest; then pass "the test module unloaded"; else fail "rmmod beringia_gputest"; fi
klog_since "$log0" > "$logs/dmesg.txt"
n=$(grep -c -E 'BUG:|Oops:|WARNING:|sleeping function|scheduling while atomic|general protection' "$logs/dmesg.txt")
if [ "$n" = 0 ]; then
	pass "linux-log-clean"
else
	fail "linux-log-clean: $n lines"
	grep -E -A5 'BUG:|Oops:|WARNING:' "$logs/dmesg.txt" | head -40
fi
grep 'beringia9:' "$logs/dmesg.txt" | sed 's/^\[[ 0-9.]*\] //; s/ring [0-9]*/ring N/; s/[0-9]* ms/M ms/' | sort | uniq -c | sort -rn | head -8
exit "$rc"
