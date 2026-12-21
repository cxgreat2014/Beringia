#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# A hosted CPU that spins in XNU with interrupts off after XNU's halt must come back without a stop (rmmod), or Linux's
# RCU stall detector panics WSL before beringia stop --run recalls it (run 20261213-200519: cpu 5 waited for a spin
# lock in _hw_lock_lock_contended after the halt, the watch's diagnostic NMIs went in and out of XNU, and 21 s after
# the halt "Kernel panic - not syncing: RCU Stall"). This check halts the running XNU with beringia_xnu.ko's
# debug_halt_spin on and waits, without stopping the run:
#   (a) the loader's line: the CPU spins in the foreign world with interrupts off after the halt;
#   (b) at least one diagnostic NMI of the run-time watch claimed for it (a D line);
#   (c) the CPU leaves the foreign world after its spin line, within wedge_secs + 5 s of the halt: the host call that
#       its diagnostic NMI brings ends the run, as every host call does once XNU halted (ldr_forward, hostcalls.c);
#   (d) no NMI that Linux did not know (the three lines of default_do_nmi, as tests/host/wedge-check.sh counts them).
# Only kernel lines from the check's own marker on count. Run as root on instance 0's run while it goes on, then
# beringia stop --run (the check ends the run's XNU; a CPU that failed (c) is recalled by the stop):
#   tests/host/halt-spin-check.sh CPU
# Boot the run with BERINGIA_STALL_SECS=60 when the check may fail: fail-fast panics on an RCU stall after 20 s.
# It sets beringia_host.ko's wedge_nmis to 3 for its wait and puts debug_halt_spin and wedge_nmis back on exit.
# Exit 0: every check passed; 1: one failed; 2: usage or setup error (nothing was changed, or XNU did not halt).
set -uo pipefail

cpu=${1:-}
[[ $# -eq 1 && $cpu =~ ^[0-9]+$ ]] || { echo "usage: $0 CPU" >&2; exit 2; }
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 2; }
hp=/sys/module/beringia_host/parameters
xp=/sys/module/beringia_xnu/parameters
inst=/sys/class/beringia/inst${BERINGIA_INSTANCE:-0}
spin=$xp/debug_halt_spin
nmis=$hp/wedge_nmis
[ -w "$spin" ] && [ -w "$inst/shutdown" ] || { echo "no $spin or $inst/shutdown: no run, or an older loader" >&2; exit 2; }
[ -w "$nmis" ] || { echo "no $nmis: a host module without the watch's diagnostic NMIs" >&2; exit 2; }
[ "$(awk '{print $1}' "$inst/state")" = running ] || { echo "XNU is not running (state $(cat "$inst/state"))" >&2; exit 2; }
wsecs=$(cat "$hp/wedge_secs" 2>/dev/null)
[[ $wsecs =~ ^[1-9][0-9]*$ ]] || { echo "the watch is off (wedge_secs '$wsecs')" >&2; exit 2; }
ncpus=$(sed -n 's/.*ncpus=\([0-9]*\).*/\1/p' "$inst/cpus" 2>/dev/null)
[[ $ncpus =~ ^[1-9][0-9]*$ ]] && [ "$cpu" -lt "$ncpus" ] || { echo "cpu $cpu: the run has '$ncpus' CPU(s)" >&2; exit 2; }
halt_wait=${HALT_CHECK_WAIT:-180}

log=$(mktemp) || exit 2
follow='' armed=0
old_nmis=$(cat "$nmis")
# shellcheck disable=SC2317  # runs from the EXIT trap
cleanup() {
	[ -z "$follow" ] || kill "$follow" 2>/dev/null
	if [ "$armed" = 1 ]; then
		echo -1 > "$spin"
		echo "$old_nmis" > "$nmis"
	fi
	rm -f "$log"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
marker="halt-spin-check $$ $(date +%s) debug_halt_spin $cpu"
dmesg -W > "$log" 2>/dev/null &
follow=$!
sleep 0.5
echo "$marker" > /dev/kmsg
armed=1
echo 3 > "$nmis"
echo "$cpu" > "$spin"
echo 1 > "$inst/shutdown"
t=0
until [ "$(awk '{print $1}' "$inst/state")" = halted ]; do
	[ "$t" -lt "$halt_wait" ] || { echo "XNU did not halt within $halt_wait s of the shutdown request" >&2; exit 2; }
	sleep 1; t=$((t + 1))
done
echo "XNU halted $t s after the shutdown request; waiting $((wsecs + 5)) s"
sleep $((wsecs + 5))
kill "$follow" 2>/dev/null
wait "$follow" 2>/dev/null
follow=''
lines=$(sed -n "/$marker/,\$p" "$log")
[ -n "$lines" ] || lines=$(dmesg | sed -n "/$marker/,\$p")
[ -n "$lines" ] || { echo "the marker is not in the kernel log" >&2; exit 2; }

fail=0
result() {	# STATUS(0: pass) LABEL TEXT
	if [ "$1" = 0 ]; then printf 'PASS (%s) %s\n' "$2" "$3"; else printf 'FAIL (%s) %s\n' "$2" "$3"; fail=1; fi
}
first() { grep -nF -m1 -- "$1" <<< "$lines" | cut -d: -f1; }

s=$(first "xnu: debug: cpu $cpu spins in the foreign world with interrupts off (debug_halt_spin)")
result "$([ -n "$s" ]; echo $?)" a "spin line for cpu $cpu: ${s:-none}"
n=$(grep -cF -- "xnu: cpu $cpu: diagnostic NMI: it was at" <<< "$lines")
result "$([ "$n" -ge 1 ]; echo $?)" b "D lines for cpu $cpu: $n"
l=$(grep -nF -- "cpu $cpu: left the foreign world" <<< "$lines" | cut -d: -f1 | awk -v s="${s:-0}" '$1 > s' | head -1)
result "$([ -n "$s" ] && [ -n "$l" ]; echo $?)" c "cpu $cpu left the foreign world after its spin, before any stop: $([ -n "$l" ] && echo "line $l" || echo no)"
unknown='Uhhuh\. NMI received for unknown reason|NMI: PCI system error \(SERR\)|NMI: IOCK error'
n=$(grep -cE -- "$unknown" <<< "$lines")
result "$([ "$n" = 0 ]; echo $?)" d "unknown NMI lines (Uhhuh, SERR, IOCK): $n"

echo "--- the halt's, the watch's and the loader's lines since the marker:"
grep -E "halt \(|debug_halt_spin|cpu $cpu: (left the foreign world|in the foreign world and no host call|sent a diagnostic NMI)|xnu: cpu $cpu: (diagnostic NMI|recalled)|$unknown" <<< "$lines" | head -40
[ "$fail" = 0 ] && echo "halt-spin-check: PASSED" || echo "halt-spin-check: FAILED"
exit "$fail"
