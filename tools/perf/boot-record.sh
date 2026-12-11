#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# A performance record of one boot of the desktop entry (scripts/run/desktop.sh), from both sides. Run as root:
#
#   sudo tools/perf/boot-record.sh [ktrace|stacks|light] [OUT_DIR]
#
#   ktrace (default)  XNU traces from its start: boot-args trace= (the event buffer, bsd/kern/kdebug_common.c),
#                     trace_typefilter= (the scheduler, kperf's samples, dyld, process and disk events) and kperf=
#                     (a kernel and a user stack of every CPU each millisecond, osfmk/kperf/kperf.c). The buffer does
#                     not wrap: it holds the boot's first 35 s or so. After the desktop it is written out in macOS
#                     (ktrace dump -E), read there by spindump, and copied out. tools/perf/ktsum.py gives the boot
#                     second by second (who had the CPUs, execs, disk requests); tools/perf/spinsum.py gives where the
#                     samples were taken (processes, kernel functions, the way into the kernel, user binaries).
#   stacks            nothing in the boot-args; from the console channel's first answer (launchd starts its daemon 12
#                     to 17 s in) as root: spindump of the whole system (40 s, a sample every 50 ms), fs_usage of the
#                     disk I/O, ps every 10 s, top and vm_stat once a second.
#   light             the least disturbance: top, vm_stat and iostat once a second over the channel.
#
# In every mode, Linux's side: /proc/stat of every CPU and the busiest processes once a second, and the loader's
# statistics every 5 s with the handling times (beringia_xnu.ko stats_secs=5 stats_timing=1).
#
# OUT_DIR defaults to $BERINGIA_WORK/boot-records/<time>-<mode>: the trace alone is 500 MB, so it does not go into the
# run's directory. summary.txt there is what this prints. The record costs time itself: compare the phases it prints
# with a run without it before reading a number as the boot's own.
#
#   BOOT_RECORD_SECONDS      how long the run goes on after the desktop (default 60; ktrace and stacks 170, for
#                            spindump's reading and writing)
#   BOOT_RECORD_TRACE_ARGS   the boot-args of the ktrace mode (default: trace=8000000
#                            trace_typefilter=C0x25,S0x0140,C0x1f,S0x0401,S0x0302 kperf=0xf@1000000)
#   BOOT_RECORD_MARKS        ktsum's --marks, NAME=SECONDS,... on the guest's clock (default: launchd, WindowServer,
#                            the login, the Dock and LoginComplete as boot-timeline.py found them)
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
# shellcheck source=../../scripts/lib/env.sh
. "$root/scripts/lib/env.sh"
# shellcheck source=../../scripts/lib/display.sh
. "$root/scripts/lib/display.sh"
[ "$(id -u)" = 0 ] || die "run as root (sudo $0)"
mode=${1:-ktrace}
case $mode in ktrace | stacks | light) ;; *) die "usage: $0 [ktrace|stacks|light] [OUT_DIR]" ;; esac
out=${2:-$BERINGIA_WORK/boot-records/$(date +%Y%m%d-%H%M%S)-$mode}
owner=$(stat -c %U "$root")
! beringia_active || die "a run is loaded: end it first"
mkdir -p "$out"
args=$BERINGIA_DESKTOP_BOOT_ARGS
secs=${BOOT_RECORD_SECONDS:-60}
# spindump writes its report after the sampling, slowly while the guest is busy: the run has to outlast it
[ "$mode" = stacks ] && secs=${BOOT_RECORD_SECONDS:-170}
if [ "$mode" = ktrace ]; then
	args="$args ${BOOT_RECORD_TRACE_ARGS:-trace=8000000 trace_typefilter=C0x25,S0x0140,C0x1f,S0x0401,S0x0302 kperf=0xf@1000000}"
	secs=${BOOT_RECORD_SECONDS:-170}
fi
echo "$args" > "$out/boot-args"
stamp() { while IFS= read -r l; do printf '%s %s\n' "$(date +%s.%N | cut -c1-14)" "$l"; done; }

# ---- what macOS runs, as root, once the console channel answers
case $mode in
light)
	cat > "$out/guest.zsh" <<'IN'
zmodload zsh/datetime
mkdir -p /var/tmp/bootrec; cd /var/tmp/bootrec
[ -e started ] && exit 0
: > started
print "rec-start guest=$EPOCHREALTIME"
/usr/bin/top -l 50 -s 1 -n 30 -o cpu -stats pid,command,cpu,time,threads,state > top.txt 2>&1 &
/usr/bin/vm_stat 1 > vm_stat.txt 2>&1 & vp=$!
/usr/sbin/iostat -d -w 1 > iostat.txt 2>&1 & ip=$!
sleep 52; kill $vp $ip 2> /dev/null
wait
print "rec-done guest=$EPOCHREALTIME"
IN
	files="top.txt vm_stat.txt iostat.txt"
	;;
stacks)
	cat > "$out/guest.zsh" <<'IN'
zmodload zsh/datetime
mkdir -p /var/tmp/bootrec; cd /var/tmp/bootrec
[ -e started ] && exit 0
: > started
print "rec-start guest=$EPOCHREALTIME"
/usr/bin/top -l 50 -s 1 -n 30 -o cpu -stats pid,command,cpu,time,threads,state > top.txt 2>&1 &
/usr/bin/vm_stat 1 > vm_stat.txt 2>&1 & vp=$!
/usr/bin/fs_usage -w -f diskio -t 40 > fs_usage.txt 2> fs_usage.err &
( for i in 0 1 2 3 4 5; do print "== ps guest=$EPOCHREALTIME"; /bin/ps -axo pid,ppid,uid,time,etime,comm; sleep 10; done ) > ps.txt 2>&1 &
/usr/sbin/spindump -notarget 40 50 -noProcessingWhileSampling -o /var/tmp/bootrec/spindump.txt > spindump.out 2>&1
print "spindump-done guest=$EPOCHREALTIME rc=$?"
kill $vp 2> /dev/null
wait
print "rec-done guest=$EPOCHREALTIME"
IN
	files="top.txt vm_stat.txt fs_usage.txt fs_usage.err ps.txt spindump.txt spindump.out"
	;;
ktrace)
	cat > "$out/guest.zsh" <<'IN'
zmodload zsh/datetime
mkdir -p /var/tmp/bootrec; cd /var/tmp/bootrec
[ -e started ] && exit 0
: > started
print "rec-start guest=$EPOCHREALTIME"
{ /usr/sbin/sysctl ktrace; /usr/bin/ktrace info; } > ktrace-state.txt 2>&1
sleep 48
print "dump-start guest=$EPOCHREALTIME"
/usr/bin/ktrace dump -E /var/tmp/bootrec/boot.ktrace > dump.out 2>&1
print "dump-done guest=$EPOCHREALTIME rc=$?"
/usr/sbin/spindump -i boot.ktrace -o /var/tmp/bootrec/spindump-ktrace.txt > spindump-ktrace.out 2>&1
print "spindump-done guest=$EPOCHREALTIME rc=$?"
print "rec-done guest=$EPOCHREALTIME"
IN
	files="ktrace-state.txt dump.out boot.ktrace spindump-ktrace.txt spindump-ktrace.out"
	;;
esac
chown -R "$owner" "$out"

# ---- the boot
BERINGIA_DESKTOP_BOOT_ARGS=$args BERINGIA_EMIT_PHASES=1 DESKTOP_BOOT_TIMEOUT=${DESKTOP_BOOT_TIMEOUT:-200} DESKTOP_SECONDS=$secs \
	"$root/scripts/run/desktop.sh" 2>&1 | stamp > "$out/desktop.log" &
dpid=$!
xmod=beringia_xnu; [ "$bi" = 0 ] || xmod=beringia_xnu$bi
until grep -q "^$xmod " /proc/modules; do kill -0 $dpid 2> /dev/null || break; sleep 0.1; done
date +%s.%N | cut -c1-14 > "$out/modules-epoch"
echo 5 > "/sys/module/$xmod/parameters/stats_secs" 2> /dev/null || true
echo 1 > "/sys/module/$xmod/parameters/stats_timing" 2> /dev/null || true
( while kill -0 $dpid 2> /dev/null; do date +%s.%N | cut -c1-14; grep '^cpu' /proc/stat; sleep 1; done ) > "$out/procstat.log" &
( top -b -d 1 -n 200 -w 160 -o %CPU 2> /dev/null | awk '/^top - /{n=0; print "== " $0; next} {n++} n>=6 && n<=20' ) > "$out/linux-top.log" &
tpid=$!
( while kill -0 $dpid 2> /dev/null; do
	runuser -u "$owner" -- timeout 400 python3 -I "$root/tools/beringia/beringia" --wait 2 exec -u root -n -- /bin/zsh -c "$(cat "$out/guest.zsh")" 2>&1
	sleep 0.3
done ) | stamp | grep -v -e 'did not answer' -e 'cannot open' > "$out/guest.log" &
wait $dpid
sleep 2
pkill -f 'beringia --wait 2 exec' 2> /dev/null || true
kill $tpid 2> /dev/null || true

# ---- what the run left
run=$(sed -n 's/.*BERINGIA_RUN \(.*\)/\1/p' "$out/desktop.log" | head -1)
[ -n "$run" ] || { tail -5 "$out/desktop.log"; die "the boot did not start ($out/desktop.log)"; }
rd=$BERINGIA_RUNS_DIR/$run
echo "$run" > "$out/run-id"
: > "$out/run-files.log"
for f in $files; do "$root/tools/debug/run-files.sh" "$run" "/var/tmp/bootrec/$f" >> "$out/run-files.log" 2>&1 || true; done
for f in "$rd"/files/var_tmp_bootrec_*; do [ ! -e "$f" ] || mv "$f" "$out/${f##*/var_tmp_bootrec_}"; done
python3 -I "$root/tools/perf/boot-timeline.py" "$rd" > "$out/timeline.txt" 2>&1 || true
python3 -I "$root/tools/perf/boot-timeline.py" --json "$rd" > "$out/timeline.json" 2> /dev/null || true
grep -E 'xnu: (cpu [0-9]+:|handling)|kernel tracing started' "$rd/console.log" > "$out/loader-stats.txt" 2> /dev/null || true
kernel=$BERINGIA_BUILD/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped
m=$(cat "$out/modules-epoch")
marks=${BOOT_RECORD_MARKS-$(python3 -I -c '
import json, sys
ev = json.load(open(sys.argv[1]))["events"]
names = (("launchd", "launchd"), ("windowserver", "WindowServer"), ("autologin", "login"), ("dock", "Dock"), ("desktop", "LoginComplete"))
print(",".join("%s=%.2f" % (n, ev[k]["g"]) for k, n in names if ev.get(k, {}).get("g") is not None))' "$out/timeline.json" 2> /dev/null)}
{
	echo "boot record ($mode): run $run, $out"
	echo "== the phases desktop.sh saw, seconds since the modules"
	grep -E 'BERINGIA_PHASE|macOS is up' "$out/desktop.log" | awk -v m="$m" '{ printf "%7.2f %s\n", $1 - m, substr($0, index($0, " ") + 1) }' | cut -c1-100
	echo "== the same boot from its logs (tools/perf/boot-timeline.py; the guest's clock)"
	sed -n -e 1p -e '/^阶段/,/^$/p' "$out/timeline.txt"
	echo "== the loader: idle share of each hosted CPU, 5 s windows"
	sed -n 's/.*xnu: cpu \([0-9]*\): [0-9.]* s, idle \([0-9.]*\)%.*/\1 \2/p' "$out/loader-stats.txt" |
		awk '{ a[$1] = a[$1] " " $2 } END { for (c in a) print "cpu " c ":" a[c] }' | sort
	echo "== Linux: processes with 3% of a CPU or more on average"
	awk '/^== top/ { s++ } $1 ~ /^[0-9]+$/ && NF >= 12 { c[$12] += $9 } END { for (k in c) if (c[k] / s >= 3) printf "%6.1f%% %s\n", c[k] / s, k }' "$out/linux-top.log" | sort -rn
	if [ -s "$out/top.txt" ]; then
		echo "== macOS: top"
		python3 -I "$root/tools/perf/topsum.py" "$out/top.txt" 6 | tail -12
	fi
	if [ -s "$out/boot.ktrace" ]; then
		echo "== the trace (tools/perf/ktsum.py)"
		python3 -I "$root/tools/perf/ktsum.py" "$out/boot.ktrace" ${marks:+--marks "$marks"} 2>&1 | tee "$out/ktsum.txt"
	fi
	for f in spindump-ktrace.txt spindump.txt; do
		[ -s "$out/$f" ] || continue
		echo "== where the samples were taken ($f; tools/perf/spinsum.py)"
		if [ -f "$kernel" ]; then python3 -I "$root/tools/perf/spinsum.py" "$out/$f" --kernel "$kernel" 2>&1 | tee "$out/spinsum.txt"
		else python3 -I "$root/tools/perf/spinsum.py" "$out/$f" 2>&1 | tee "$out/spinsum.txt"; fi
	done
	if grep -qs 'Interrupted' "$out"/spindump*.out; then
		echo "spindump was interrupted before its report was whole (the run ended first): raise BOOT_RECORD_SECONDS"
	fi
} > "$out/summary.txt" 2>&1
chown -R "$owner" "$out"
cat "$out/summary.txt"
