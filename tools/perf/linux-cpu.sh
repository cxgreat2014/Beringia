#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Linux's own view of its CPUs during a run: each CPU's busy share over SECONDS from /proc/stat (user, system, irq and
# softirq against the total), the hosted CPUs marked, and the share the loader's per-CPU lines give back to Linux in
# BERINGIA_CALL_IDLE over the same time (native/linux/loader/cpustats.c). A hosted CPU's thread counts as busy for all the time it
# is in XNU, so this tells an idle macOS that sleeps from one that keeps its CPUs. Into the armed run's perf/ (as
# tools/perf/fbperf.sh does), or BERINGIA_PERF_OUT; also on stdout. Run as root, or as an experiment action:
#
#   tools/perf/linux-cpu.sh [SECONDS [LABEL]]            default 30 s, label "linux-cpu"
#   scripts/run/chrome-demo.sh --do "660:tools/perf/linux-cpu.sh 30 quiet"
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=../../scripts/lib/env.sh
. "$here/../../scripts/lib/env.sh"
secs=${1:-30} label=${2:-linux-cpu}
case $secs in '' | *[!0-9]*) die "SECONDS is a whole number" ;; esac
arm=${BERINGIA_WIN_RUN:+$BERINGIA_WIN_RUN/armed}
rd=
if [ -n "$arm" ] && [ -f "$arm" ]; then rd=$(sed -n 's/^run_dir_wsl=//p' "$arm"); fi
out=${BERINGIA_PERF_OUT:-${rd:+$rd/perf}}
first=-1 count=0
if [ -n "$rd" ] && [ -f "$rd/meta.txt" ]; then
	first=$(sed -n 's/^linux_cpu=//p' "$rd/meta.txt") count=$(sed -n 's/^ncpus=//p' "$rd/meta.txt")
	first=${first:--1} count=${count:-0}
fi
a=$(grep '^cpu[0-9]' /proc/stat)
sleep "$secs"
b=$(grep '^cpu[0-9]' /proc/stat)
report=$(paste <(echo "$a") <(echo "$b") | awk -v first="$first" -v count="$count" -v label="$label" -v secs="$secs" \
	-v now="$(date +%FT%T)" '
	{
		n = (NF) / 2
		# fields: cpuN user nice system idle iowait irq softirq steal ...
		cpu = substr($1, 4) + 0
		tot = 0; idle = 0
		for (i = 2; i <= n; i++) { d = $(i + n) - $i; if (i <= 9) tot += d; if (i == 5 || i == 6) idle += d }
		busy = tot ? 100 * (tot - idle) / tot : 0
		hosted = cpu >= first && cpu < first + count
		line = line sprintf(" %d%s:%.0f", cpu, hosted ? "*" : "", busy)
		if (hosted) { hs += busy; hn++ } else { ls += busy; ln++ }
	}
	END {
		printf "%s %s: %d s, hosted CPUs (*) %.1f%% busy, the others %.1f%%; per CPU busy %%:%s\n", now, label,
			secs, hn ? hs / hn : 0, ln ? ls / ln : 0, line
	}')
echo "$report"
if [ -n "$rd" ] && [ -f "$rd/trace.txt" ]; then
	# the loader's lines from the same time: the last one of each hosted CPU (stats_secs apart)
	grep "xnu: cpu [0-9]*: .* s, idle " "$rd/trace.txt" | tail -n "$count" | sed 's/^/  /'
fi
if [ -n "$out" ]; then
	mkdir -p "$out"
	{
		echo "$report"
		[ -z "$rd" ] || grep "xnu: cpu [0-9]*: .* s, idle " "$rd/trace.txt" 2> /dev/null | tail -n "$count" | sed 's/^/  /'
	} >> "$out/linux-cpu.txt"
fi
