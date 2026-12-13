#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# ADR 0008 stage 1 on Linux alone: beringia-gpud, and the guest's side of the ring in xnulinux's client.c built for
# Linux (crates/gpud-loopclient's libxnu_m2v_ring.a, linked into the test programs). No macOS.
#
#   gpu/remote/scripts/test-loopback.sh [--kmod] [capture-open|capture-rings] [ICD...]        dzn (default) and/or lvp
#
# - capture-open: the capture ring's opening path only (Task A2): an OPEN with flags BERINGIA_GPU_OPEN_CAPTURE must be
#   accepted and reach gpud's capture route, with no Metal serving process forked, while an undefined flag (4) must be
#   refused. It runs through the same stand-ins as the rest: the loopback device, or with --kmod the test module's
#   guest stand-in and the real native/linux/host/gpu.c. No GPU, ICD or metallib is used.
# - capture-rings: two capture rings with one ring's FRAME chunk split across two drains. Ring A's chunk is half
#   written, the daemon drains it, ring B's whole frame is written and drained, then A's second half is written. With
#   one shared chunk buffer A would publish a mix of B's and A's bytes; with a buffer per ring each frame must match
#   its own checksum (gpud runs with BERINGIA_CAPTURE_CHECK=1, which logs each published frame's checksum). No GPU,
#   ICD or metallib is used.
#
# - Without --kmod, no host module either: the daemon's loopback device (a unix socket standing in for
#   /dev/beringia-gpu), the ring in a memfd both map, the doorbells eventfds.
# - With --kmod, through native/linux/host/gpu.c itself, in the test module tests/gpu/kmod (loaded and its devices given to this
#   user by tests/gpu/run.sh): the daemon on /dev/beringia-gpu9, the client on the stand-in for the guest's end,
#   /dev/beringia-gpu9-guest, which makes the ring in kernel pages and makes the host calls with interrupts off.
#
# - ringtest: the ring alone (framing, wrap-around, messages longer than the ring, a broken counter; latency).
# - t2, t3: xnulinux's tests through the ring. t3's last part kills the daemon with -9 (its supervisor; the serving
#   process dies with it) and expects the committed command buffer to fail.
# - bgr10: test/bgr10.c, BGR10A2Unorm as a render target (CoreDisplay's GPU pass renders into it), through the ring
#   and against the bridge in the process: clears, draws, write masks, blends and the blend constant read back as
#   Metal's bytes, and sampled.
# - bench (dzn only): test/bench.c through the ring, without spinning, with a 4 MiB ring (T1's largest; not with
#   --kmod, whose stand-in takes its pages from the page allocator), and without --kmod over TCP to the same daemon on
#   127.0.0.1 and against the bridge in the process. During the bench's idle part the serving process's CPU time is
#   sampled by thread (/proc/PID/task/*/schedstat).
# - kill (dzn only): a client killed with -9 leaves no serving process; a serving process, and the daemon, killed with
#   -9 fail the client (bench's empty commit+wait loop, which ends at the first failed wait); the time from the kill to
#   the client's exit.
# Needs build.sh's output, gpu/dxg/scripts/build-dzn.sh's dzn and test-m2v-remote.sh's t2.metallib. BENCH_N (10000),
# BENCH_IDLE (10 s). Output: $BERINGIA_GPUD_OUT/results/ (or results-kmod/; summary.txt).
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
kmod=0
mode=all
while [ $# -gt 0 ]; do
	case "$1" in
	--kmod) kmod=1; shift ;;
	capture-open|capture-rings) mode=$1; shift ;;
	*) break ;;
	esac
done
dzn=$BERINGIA_WORK/gpu/dzn
out=$BERINGIA_GPUD_OUT
results=$out/results
[ "$kmod" = 0 ] || results=$out/results-kmod
metallib=$dzn/xnulinux/gpu/xnu-m2v-remote/t2.metallib
loader=${VULKAN_LOADER:-/usr/lib/x86_64-linux-gnu/libvulkan.so.1}
lvp_icd=${LVP_ICD:-}
for f in /usr/share/vulkan/icd.d/lvp_icd.json /usr/share/vulkan/icd.d/lvp_icd.x86_64.json; do
	[ -n "$lvp_icd" ] || [ ! -f "$f" ] || lvp_icd=$f
done
n=${BENCH_N:-10000}
idle=${BENCH_IDLE:-10}
port=${XM2V_PORT:-17011}
sock=$out/gpu.sock
cache=$dzn/cache/m2v
icds=("$@")
[ ${#icds[@]} -gt 0 ] || icds=(dzn)
[ -x "$out/beringia-gpud" ] || die "run gpu/remote/scripts/build.sh first"
[ -f "$metallib" ] || die "no $metallib: run gpu/dxg/scripts/test-m2v-remote.sh once"
[ -f "$dzn/dzn_icd.json" ] || die "run gpu/dxg/scripts/build-dzn.sh first"
export MESA_SHADER_CACHE_DIR=$dzn/cache/mesa
mkdir -p "$results" "$cache" "$MESA_SHADER_CACHE_DIR"
summary=$results/summary.txt
: > "$summary"
note() { echo "$*" | tee -a "$summary"; }
if [ "$kmod" = 1 ]; then
	dspec=/dev/beringia-gpu9
	ring_env=(XM2V_RING=dev:/dev/beringia-gpu9-guest XM2V_REMOTE=127.0.0.1:1)
	[ -w "$dspec" ] && [ -w /dev/beringia-gpu9-guest ] || die "no test module's devices for $(id -un) (tests/gpu/run.sh)"
else
	dspec=loop:$sock
	ring_env=(XM2V_RING="$sock" XM2V_REMOTE=127.0.0.1:1)
fi

icd_file() { [ "$1" = dzn ] && echo "$dzn/dzn_icd.json" || echo "$lvp_icd"; }

gpud=
# The test module's device takes one opener at a time, and the serving processes of a daemon killed with -9 die after
# it (PR_SET_PDEATHSIG): the next daemon waits until none of them holds the device.
wait_free() {
	local i
	[ "$kmod" = 1 ] || return 0
	for ((i = 0; i < 100; i++)); do
		fuser -s "$dspec" 2> /dev/null || return 0
		sleep 0.1
	done
	die "$dspec is still open after 10 s: $(fuser "$dspec" 2>&1)"
}
start_gpud() {   # start_gpud LOG ICD [ENV...]: the daemon on the device, as xm2v-server.t3 (t3 kills that)
	local logf=$1 icd=$2
	shift 2
	wait_free
	[ "$kmod" = 1 ] || rm -f "$sock"
	env "$@" XM2V_STATS=1 "$out/xm2v-server.t3" -d "$dspec" "$loader" "$icd" "$cache" > "$logf" 2>&1 &
	gpud=$!
	for _ in $(seq 100); do   # ready once it has the device
		if [ "$kmod" = 1 ]; then grep -q 'rings of' "$logf" && return 0; else [ -S "$sock" ] && return 0; fi
		kill -0 "$gpud" 2> /dev/null || die "beringia-gpud exited: $(tail -3 "$logf")"
		sleep 0.05
	done
	die "beringia-gpud did not open $dspec"
}
stop_gpud() {
	[ -n "$gpud" ] || return 0
	kill "$gpud" 2> /dev/null || true   # SIGTERM: it ends its serving processes, then itself
	wait "$gpud" 2> /dev/null || true
	gpud=
	wait_free
}
# The daemon stops on any exit; the exit status stays the script's (a bare `trap stop_gpud EXIT` replaces it with
# stop_gpud's own, so a failed check would end as 0).
on_exit() {
	local status=$?

	stop_gpud
	exit "$status"
}
trap on_exit EXIT
check() {   # check NAME COMMAND...: run, log, record the exit status, the time and the verdict
	local name=$1 t0 rc=0
	shift
	t0=$(date +%s%N)
	timeout 600 "$@" > "$results/$name.log" 2>&1 || rc=$?
	printf '%-22s exit %-3s %7d ms  %s\n' "$name" "$rc" $((($(date +%s%N) - t0) / 1000000)) \
		"$(grep -E 'as expected|WRONG|FAILED|ringtest:|^(PASS|FAIL):' "$results/$name.log" | tail -1 | cut -c1-100)" |
		tee -a "$summary"
}
threads_ns() {   # one line per thread of process $1: tid, CPU ns, name
	local t a
	for t in /proc/"$1"/task/*; do
		read -r a _ < "$t/schedstat" 2> /dev/null && echo "${t##*/} $a $(cat "$t/comm" 2> /dev/null)"
	done
	return 0   # a thread may exit between the glob and its schedstat read
}
# The process that serves the newest ring, from the daemon's log (LOG): not any child of the daemon, which keeps a
# warm one forked ahead of the next ring (gpud.c, warm_start).
# the last serving process the daemon's log names, or nothing (no match is not a failure under pipefail)
serving_in() { { grep -o 'ring [0-9]* ([0-9]* bytes): process [0-9]*' "$1" || true; } | tail -1 | awk '{print $NF}'; }
wait_exit() {   # wait_exit PID SECONDS: 0 once it is gone
	local i
	for ((i = 0; i < $2 * 100; i++)); do
		kill -0 "$1" 2> /dev/null || return 0
		sleep 0.01
	done
	return 1
}

# The capture ring's opening path (Task A2), through the daemon and the host's stand-in the rest of this script uses:
# - an OPEN with flags 2 (BERINGIA_GPU_OPEN_CAPTURE) is accepted, its OPEN record reaches gpud's capture route, and no
#   Metal serving process is forked for it (the helper holds the ring open while the daemon handles the record);
# - an OPEN with flags 4 (undefined) is refused, and the daemon never sees an OPEN for it.
capture_open_mode() {
	local file=$dzn/dzn_icd.json log=$results/capture-open-gpud.log client=$results/capture-open.log
	local bad=$results/capture-open-badflag.log rc=0 routed=0 child pid forked
	[ -f "$file" ] || die "no ICD manifest for dzn"
	[ -x "$out/capture-open-test" ] || die "run gpu/remote/scripts/build.sh first"
	start_gpud "$log" "$file" BERINGIA_VIEWER_LINK=0 BERINGIA_CAPTURE_SINK=1
	env "${ring_env[@]}" "$out/capture-open-test" 2 1500 > "$client" 2>&1 &
	pid=$!
	for _ in $(seq 100); do
		if grep -q 'capture ring open' "$log"; then routed=1; break; fi
		if grep -q ': process [0-9]*\( (warm)\)\?$' "$log"; then break; fi	# a Metal serving process: not routed
		kill -0 "$pid" 2> /dev/null || break
		sleep 0.05
	done
	child=$(serving_in "$log")
	forked=$(grep -c ': process [0-9]*\( (warm)\)\?$' "$log" || true)
	wait "$pid" || rc=1
	if [ "$routed" = 1 ] && [ -z "$child" ] && [ "$forked" = 0 ]; then
		note "PASS capture-open: flags CAPTURE accepted, the OPEN record routed to the capture ring, no Metal process"
	else
		note "FAIL capture-open: flags CAPTURE: routed $routed, Metal processes forked $forked," \
			"serving process ${child:-none}, client: $(tail -1 "$client")"
		rc=1
	fi
	if env "${ring_env[@]}" "$out/capture-open-test" --expect-fail 4 0 > "$bad" 2>&1 &&
		grep -q 'open refused' "$bad" && [ "$(grep -c 'capture ring open' "$log")" = 1 ]; then
		note "PASS capture-open: flags 4 refused ($(tail -1 "$bad"))"
	else
		note "FAIL capture-open: flags 4: $(tail -1 "$bad")"
		rc=1
	fi
	stop_gpud
	return $rc
}

# Two capture rings with a FRAME chunk split across drains (the per-ring chunk buffer's regression): the client writes
# half of ring A's chunk, lets gpud drain it, writes all of ring B's frame, then writes A's second half. gpud's sink
# logs each published frame's checksum; each must be the checksum of the bytes that ring sent.
capture_rings_mode() {
	local file=$dzn/dzn_icd.json log=$results/capture-rings-gpud.log client=$results/capture-rings.log
	local rc=0 a b asurf asum bsurf bsum
	[ -f "$file" ] || die "no ICD manifest for dzn"
	[ -x "$out/capture-rings-test" ] || die "run gpu/remote/scripts/build.sh first"
	start_gpud "$log" "$file" BERINGIA_VIEWER_LINK=0 BERINGIA_CAPTURE_CHECK=1 BERINGIA_CAPTURE_SINK=1
	env "${ring_env[@]}" "$out/capture-rings-test" > "$client" 2>&1 || rc=1
	stop_gpud
	a=$(sed -n 's/.*A surface=\([0-9]*\) sum=\([0-9a-f]*\).*/\1 \2/p' "$client" | head -1)
	b=$(sed -n 's/.*B surface=\([0-9]*\) sum=\([0-9a-f]*\).*/\1 \2/p' "$client" | head -1)
	asurf=${a%% *}
	asum=${a##* }
	bsurf=${b%% *}
	bsum=${b##* }
	if [ "$rc" = 0 ] && [ -n "$a" ] && [ -n "$b" ] &&
		grep -q "capture check surface=$asurf frame=1 epoch=1 sum=$asum" "$log" &&
		grep -q "capture check surface=$bsurf frame=1 epoch=1 sum=$bsum" "$log"; then
		note "PASS capture-rings: two rings interleaved across drains publish their own bytes (A $asum, B $bsum)"
	else
		note "FAIL capture-rings: client rc $rc; A [$a] B [$b];" \
			"daemon: $(grep 'capture check' "$log" | tr '\n' ' ' | cut -c1-200)"
		rc=1
	fi
	return $rc
}

if [ "$mode" = capture-open ]; then
	capture_open_mode
	exit
fi

if [ "$mode" = capture-rings ]; then
	capture_rings_mode
	exit
fi

[ -x "$out/ringtest" ] && check ringtest "$out/ringtest"

for icd in "${icds[@]}"; do
	file=$(icd_file "$icd")
	[ -f "$file" ] || die "no ICD manifest for $icd"
	start_gpud "$results/$icd-t2-gpud.log" "$file"
	check "$icd-display-readback-ring" env "${ring_env[@]}" "$out/display-readback-ring" - -
	whole_created=0
	if [ ! -e /var/tmp/xm2v-read-whole ]; then : > /var/tmp/xm2v-read-whole; whole_created=1; fi
	check "$icd-display-readback-whole" env "${ring_env[@]}" "$out/display-readback-ring" - -
	[ "$whole_created" = 0 ] || rm -f /var/tmp/xm2v-read-whole
	check "$icd-display-readback-offload" env "${ring_env[@]}" DISPLAY_READBACK_OFFLOAD=1 "$out/display-readback-ring" - -
	check "$icd-t2-ring" env "${ring_env[@]}" "$out/t2-ring" - - "$metallib"
	check "$icd-bgr10-ring" env "${ring_env[@]}" "$out/bgr10-ring" - - "$metallib"
	stop_gpud
	check "$icd-display-readback-local" "$out/display-readback-local" "$loader" "$file"
	check "$icd-bgr10-local" "$out/bgr10-local" "$loader" "$file" "$metallib"
	start_gpud "$results/$icd-t3-gpud.log" "$file"
	check "$icd-t3-ring" env "${ring_env[@]}" "$out/t3-ring" - - "$metallib" "$gpud"
	wait "$gpud" 2> /dev/null || true
	gpud=
	for fault in stale duplicate drop eof; do
		client_mode=$fault
		[ "$fault" != duplicate ] || client_mode=repeat
		start_gpud "$results/$icd-ack-$fault-gpud.log" "$file" "BERINGIA_DISPLAY_ACK_FAULT=$fault"
		check "$icd-display-ack-$fault" env "${ring_env[@]}" DISPLAY_READBACK_ACK_MODE="$client_mode" \
			BERINGIA_DISPLAY_ACK_TIMEOUT_MS=100 "$out/display-readback-ring" - -
		stop_gpud
	done
done

case " ${icds[*]} " in *" dzn "*) ;; *) log "results in $results"; exit 0 ;; esac
file=$dzn/dzn_icd.json

# bench NAME CLIENT-ENV... -- DAEMON-ENV...: the daemon's serving process's CPU time sampled in the bench's idle part
bench() {
	local name=$1 cenv=() denv=() child t0 t1
	shift
	while [ $# -gt 0 ] && [ "$1" != -- ]; do cenv+=("$1"); shift; done
	[ $# -gt 0 ] && shift
	denv=("$@")
	start_gpud "$results/bench-$name-gpud.log" "$file" "${denv[@]}"
	env "${cenv[@]}" "${ring_env[@]}" "$out/bench-ring" "$loader" "$file" "$metallib" "$n" "$idle" \
		> "$results/bench-$name.log" 2>&1 &
	local pid=$!
	until grep -q 'before idle\|FAILED' "$results/bench-$name.log" || ! kill -0 "$pid" 2> /dev/null; do sleep 0.2; done
	child=$(serving_in "$results/bench-$name-gpud.log")
	[ -n "$child" ] || die "bench $name: no serving process ($(tail -2 "$results/bench-$name.log"))"
	sleep 1
	threads_ns "$child" > "$results/bench-$name-threads0.txt"
	t0=$(date +%s%N)
	sleep $((idle > 3 ? idle - 3 : 1))
	threads_ns "$child" > "$results/bench-$name-threads1.txt"
	t1=$(date +%s%N)
	wait "$pid" || true
	stop_gpud
	note "bench $name:"
	grep '^bench:' "$results/bench-$name.log" | sed 's/^/  /' | tee -a "$summary"
	# by thread, so that a thread that ends meanwhile does not take its earlier time out of the sum
	note "  the serving process (pid $child), $(((t1 - t0) / 1000000)) ms idle: us of CPU by thread:" \
		"$(join "$results/bench-$name-threads0.txt" "$results/bench-$name-threads1.txt" |
			awk '{ d = ($4 - $2) / 1000; s += d; if (d > 0) printf "%s(%s) %d, ", $3, $1, d } END { printf "total %d", s }')"
	grep -E 'closed: ring' "$results/bench-$name-gpud.log" | sed 's/^/  daemon /' | tee -a "$summary" || true
}
bench ring --
bench ring-nospin BERINGIA_GPU_SPIN_US=0 -- BERINGIA_GPU_SPIN_US=0
[ "$kmod" = 1 ] || bench ring-4M XM2V_RING_DATA=$((4 << 20)) --

# the same bench over TCP to the same daemon, and in the process (the ring's references; not with --kmod)
if [ "$kmod" = 0 ]; then
	[ -z "$(ss -Hltn "sport = :$port")" ] || die "something already listens on port $port (set XM2V_PORT)"
	"$out/beringia-gpud" "127.0.0.1:$port" "$loader" "$file" "$cache" > "$results/bench-tcp-gpud.log" 2>&1 &
	gpud=$!
	for _ in $(seq 50); do grep -q "port $port" "$results/bench-tcp-gpud.log" && break; sleep 0.1; done
	env XM2V_REMOTE="127.0.0.1:$port" "$out/bench-ring" "$loader" "$file" "$metallib" "$n" 0 \
		> "$results/bench-tcp.log" 2>&1 || true
	pkill -P "$gpud" 2> /dev/null || true
	stop_gpud
	note "bench tcp (127.0.0.1):"
	grep '^bench:' "$results/bench-tcp.log" | sed 's/^/  /' | tee -a "$summary"
	"$out/bench-local" "$loader" "$file" "$metallib" "$n" "$idle" > "$results/bench-local.log" 2>&1 || true
	note "bench local (the bridge in the process):"
	grep '^bench:' "$results/bench-local.log" | sed 's/^/  /' | tee -a "$summary"
fi

# kill -9: a client, then a serving process
start_gpud "$results/kill-gpud.log" "$file"
env "${ring_env[@]}" "$out/bench-ring" "$loader" "$file" "$metallib" 1000000 0 > "$results/kill-client.log" 2>&1 &
pid=$!
sleep 4
child=$(serving_in "$results/kill-gpud.log")
[ -n "$child" ] || die "no serving process for the client (kill-client.log: $(tail -2 "$results/kill-client.log"))"
kill -9 "$pid"
wait "$pid" 2> /dev/null || true
if wait_exit "$child" 2; then
	note "kill -9 of a client: its serving process $child is gone" \
		"($(grep -c 'closed$' "$results/kill-gpud.log") close confirmed)"
else
	note "kill -9 of a client: WRONG: serving process $child still there"
fi
env "${ring_env[@]}" "$out/bench-ring" "$loader" "$file" "$metallib" 1000000 0 > "$results/kill-server.log" 2>&1 &
pid=$!
sleep 4
child=$(serving_in "$results/kill-gpud.log")
[ -n "$child" ] || die "no serving process for the client (kill-server.log: $(tail -2 "$results/kill-server.log"))"
t0=$(date +%s%N)
kill -9 "$child"
if wait_exit "$pid" 5; then
	t1=$(date +%s%N)
	rc=0
	wait "$pid" || rc=$?
	note "kill -9 of the serving process: the client exited (status $rc) $(((t1 - t0) / 1000000)) ms later:" \
		"$(grep -E 'FAILED|renderer|ring:' "$results/kill-server.log" | head -2 | tr '\n' ' ' | cut -c1-160)"
else
	note "kill -9 of the serving process: WRONG: the client still runs after 5 s"
	kill -9 "$pid" 2> /dev/null || true
fi
sleep 0.5
stop_gpud
start_gpud "$results/kill-daemon-gpud.log" "$file"
env "${ring_env[@]}" "$out/bench-ring" "$loader" "$file" "$metallib" 1000000 0 > "$results/kill-daemon.log" 2>&1 &
pid=$!
sleep 4
t0=$(date +%s%N)
kill -9 "$gpud"
if wait_exit "$pid" 5; then
	t1=$(date +%s%N)
	rc=0
	wait "$pid" || rc=$?
	note "kill -9 of the daemon (supervisor): the client exited (status $rc) $(((t1 - t0) / 1000000)) ms later:" \
		"$(grep -E 'FAILED|renderer|ring:' "$results/kill-daemon.log" | head -2 | tr '\n' ' ' | cut -c1-160)"
else
	note "kill -9 of the daemon: WRONG: the client still runs after 5 s"
	kill -9 "$pid" 2> /dev/null || true
fi
wait "$gpud" 2> /dev/null || true
gpud=
sleep 0.5
left=$(pgrep -f "xm2v-server.t3 -d $dspec" | tr '\n' ' ' || true)
[ -z "$left" ] || note "WRONG: daemon processes left: $left"
log "results in $results"
