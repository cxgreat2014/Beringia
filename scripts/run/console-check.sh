#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Checks that a run directory's console copies hold only the run's own bytes, and prints one key=value line for
# meta.txt: "console_check=ok", or "console_check=FAIL <reasons>" (exit 1).
#
#   scripts/run/console-check.sh RUN_DIR RUN_ID [LOG_PREFIX]
#
# The watchdog (scripts/run/wsl-watchdog.ps1) copies only the run's part of the host-side console log, which holds
# every VM start since its last rotation (gigabytes): its copies (console.log, console-<time>.log, console-tail.log,
# console-before.log) are each at most its cap (BERINGIA_CONSOLE_CAP_MB, 64 MB as the watchdog's -ConsoleCapMB) and a
# few note lines; console-run.log is experiment.sh's own cut and starts at this run's marker. Until 2026-12-07 every run
# got the whole log, gigabytes of other runs' bytes. A FAIL:
#   - a watchdog copy over the cap (with 64 KB for note lines);
#   - console.log with the begin marker of another run of the same instance ("LOG_PREFIX run ID begins", boot.sh)
#     before this run's own, or anywhere when it has none: runs of one instance never overlap, so such a marker is
#     another run's history (another instance's runs may overlap this one and are not counted).
# LOG_PREFIX: beringia_host's prefix of this instance's lines (BERINGIA_LOG_PREFIX, "beringia:" for instance 0).
set -u
run_dir=${1:?usage: console-check.sh RUN_DIR RUN_ID [LOG_PREFIX]}
run_id=${2:?usage: console-check.sh RUN_DIR RUN_ID [LOG_PREFIX]}
prefix=${3:-${BERINGIA_LOG_PREFIX:-beringia:}}
cap=$(( ${BERINGIA_CONSOLE_CAP_MB:-64} * 1024 * 1024 + 65536 ))
fails=()

for f in "$run_dir"/console*.log; do
	[ -f "$f" ] || continue
	n=${f##*/}
	[ "$n" != console-run.log ] || continue
	size=$(stat -c %s "$f")
	[ "$size" -le "$cap" ] || fails+=("$n is $size bytes, over the cap of ${BERINGIA_CONSOLE_CAP_MB:-64} MB")
done

if [ -f "$run_dir/console.log" ]; then
	read -r others first < <(LC_ALL=C awk -v p="$prefix run " -v me="$prefix run $run_id begins" '
		index($0, me) { exit }
		{
			i = index($0, p)
			if (!i) next
			rest = substr($0, i + length(p))
			if (rest !~ /^[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]-[0-9][0-9][0-9][0-9][0-9][0-9](-i[0-9]+)? begins/) next
			n++
			if (!first) first = substr(rest, 1, index(rest, " ") - 1)
		}
		END { print n + 0, (first ? first : "-") }' "$run_dir/console.log")
	[ "${others:-0}" = 0 ] ||
		fails+=("console.log has the begin marker of $others other run(s) of this instance before this run's (the first: $first)")
fi

if [ ${#fails[@]} = 0 ]; then
	echo "console_check=ok"
	exit 0
fi
r=$(printf '%s; ' "${fails[@]}")
echo "console_check=FAIL ${r%; }"
exit 1
