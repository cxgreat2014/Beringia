#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Wedge a hosted CPU of the running XNU run on purpose (beringia_xnu.ko's debug_wedge) and check what the run-time
# watch and the loader log about it (docs/debugging.md, "The run-time wedge watch"):
#   (a) the loader's W line: the CPU spins in the foreign world with interrupts off;
#   (b) the watch's A line for it;
#   (c) at least one D line for it (a diagnostic NMI claimed), each at an address whose nearest symbol at or below it
#       in /proc/kallsyms is bh_hostcall_trampoline [beringia_host] (the spin is its .Lspin, world_asm.S);
#   (d) no L line (a diagnostic NMI nobody claimed);
#   (e) no "Uhhuh" (an NMI Linux did not know).
# Only kernel lines from the check's own marker on count. Run as root, on instance 0's run while it goes on; the
# check does not stop the run, and the CPU stays wedged until scripts/run/stop.sh recalls it (BERINGIA_SHUTDOWN=0:
# XNU cannot shut down orderly with a CPU gone). debug_wedge acts once per load of beringia_xnu.ko.
# Diagnostic NMIs are off by default (beringia_host.ko wedge_nmis=0): the check turns them on (WEDGE_CHECK_NMIS, 3)
# for its wait and puts the old value back. Only on a run whose every XNU CPU has already run a user thread: before
# that an XNU CPU's NMI path is not valid, and an NMI most likely resets the VM (docs/debugging.md, "The run-time
# wedge watch"); a CPU seen at user in a "xnu: forwarded N irqs (...; cpu C was at user ...)" line has.
#   tests/host/wedge-check.sh CPU
# WEDGE_CHECK_SECS (default 8): how long to wait after the knob is set. Exit 0: every check passed; 1: one failed;
# 2: usage or setup error.
set -uo pipefail

cpu=${1:-}
[[ $# -eq 1 && $cpu =~ ^[0-9]+$ ]] || { echo "usage: $0 CPU" >&2; exit 2; }
[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 2; }
param=/sys/module/beringia_xnu/parameters/debug_wedge
[ -w "$param" ] || { echo "no $param: no run, or a loader without debug_wedge" >&2; exit 2; }
nmis=/sys/module/beringia_host/parameters/wedge_nmis
[ -w "$nmis" ] || { echo "no $nmis: a host module without the watch's diagnostic NMIs" >&2; exit 2; }
secs=${WEDGE_CHECK_SECS:-8}
want=${WEDGE_CHECK_NMIS:-3}
[[ $want =~ ^[1-9][0-9]*$ ]] || { echo "WEDGE_CHECK_NMIS must be 1 or more" >&2; exit 2; }

log=$(mktemp) || exit 2
follow=
old_nmis=$(cat "$nmis")
trap '[ -z "$follow" ] || kill "$follow" 2>/dev/null; echo "$old_nmis" > "$nmis"; rm -f "$log"' EXIT
marker="wedge-check $$ $(date +%s) debug_wedge $cpu"
# Every new kernel line from here on: a busy run's console can wrap the ring buffer within the wait.
dmesg -W > "$log" 2>/dev/null &
follow=$!
sleep 0.5
echo "$marker" > /dev/kmsg
echo "$want" > "$nmis"
echo "$cpu" > "$param"
sleep "$secs"
echo -1 > "$param"
echo "$old_nmis" > "$nmis"
kill "$follow" 2>/dev/null
wait "$follow" 2>/dev/null
follow=
lines=$(sed -n "/$marker/,\$p" "$log")
[ -n "$lines" ] || lines=$(dmesg | sed -n "/$marker/,\$p")	# a dmesg without --follow-new
[ -n "$lines" ] || { echo "the marker is not in the kernel log" >&2; exit 2; }

fail=0
result() {	# STATUS(0: pass) LABEL TEXT
	if [ "$1" = 0 ]; then printf 'PASS (%s) %s\n' "$2" "$3"; else printf 'FAIL (%s) %s\n' "$2" "$3"; fail=1; fi
}
count() { grep -cF -- "$1" <<< "$lines"; }

# The nearest symbol at or below a kernel address (hex, no 0x): "name [module]", all of them at that address.
sym_at() {
	local a=$1 best
	while [ "${#a}" -lt 16 ]; do a=0$a; done
	best=$(awk -v a="$a" '($1 "") <= (a "") && ($1 "") > (b "") { b = $1 } END { print b }' /proc/kallsyms)
	[ -n "$best" ] && awk -v b="$best" '$1 == b { print $3, $4 }' /proc/kallsyms
}

n=$(count "xnu: debug: cpu $cpu spins in the foreign world with interrupts off while running (debug_wedge)")
result "$([ "$n" -ge 1 ]; echo $?)" a "W line for cpu $cpu: $n"
n=$(count "cpu $cpu: in the foreign world and no host call for ")
result "$([ "$n" -ge 1 ]; echo $?)" b "A line for cpu $cpu: $n"

d=$(grep -oE "xnu: cpu $cpu: diagnostic NMI: it was at [a-z]+ 0x[0-9a-f]+" <<< "$lines")
nd=0 bad=0
while read -r line; do
	[ -n "$line" ] || continue
	nd=$((nd + 1))
	mode=$(awk '{ print $(NF - 1) }' <<< "$line")
	addr=$(awk '{ print $NF }' <<< "$line")
	sym=$( [ "$mode" = kernel ] && sym_at "${addr#0x}")
	grep -qx 'bh_hostcall_trampoline \[beringia_host\]' <<< "$sym" || bad=$((bad + 1))
	printf '  D: %s %s -> %s\n' "$mode" "$addr" "$(tr '\n' ' ' <<< "${sym:-no symbol}")"
done <<< "$d"
result "$([ "$nd" -ge 1 ] && [ "$bad" = 0 ]; echo $?)" c \
	"D lines for cpu $cpu: $nd, not in bh_hostcall_trampoline [beringia_host]: $bad"

n=$(count ": its diagnostic NMI was never claimed")
result "$([ "$n" = 0 ]; echo $?)" d "L lines (any CPU): $n"
n=$(count "Uhhuh")
result "$([ "$n" = 0 ]; echo $?)" e "Uhhuh lines: $n"

echo "--- the watch's and the loader's lines since the marker:"
grep -E "(cpu [0-9]+: (in the foreign world and no host call|  meanwhile|in Linux in one host call|host calls again after|no longer watched|sent a diagnostic NMI|moved just before its diagnostic NMI|its diagnostic NMI was never claimed|still on the host's boot IDT|an NMI found Linux CPU))|xnu: cpu [0-9]+: (diagnostic NMI|Linux's NMI)|debug_wedge|Uhhuh" <<< "$lines" | head -60
[ "$fail" = 0 ] && echo "wedge-check: PASSED" || echo "wedge-check: FAILED"
exit "$fail"
