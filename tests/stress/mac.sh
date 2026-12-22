#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# The macOS half of the stress test (tests/stress/desktop-30min.sh): one step of a round, run inside the hosted macOS
# over ssh as the logged-in user. desktop-30min.sh copies it to ~/.beringia-stress/mac.sh at the start of a test.
#
#   mac.sh front                  the frontmost application's name
#   mac.sh app NAME [WAIT]        open NAME (open -a), wait until it is frontmost (WAIT s, default 30), quit it
#                                 (osascript's quit, which needs no Automation consent), wait until it has gone (20 s)
#   mac.sh chrome URL [WAIT]      open URL in the running Chrome (a new tab) and wait until Chrome is frontmost
#   mac.sh finder DIR...          open each DIR in a Finder window and wait until Finder is frontmost
#   mac.sh mdfind QUERY           Spotlight queries through mds (mdfind)
#   mac.sh walk N ROOT...         list every file under the ROOTs (find -xdev), then read up to N of them (< 256 KiB)
#   mac.sh churn                  CPU and memory: gzip 64 MiB of random data, touch 1 GiB, zip and unzip an app
#   mac.sh sample                 load, memory, swap and the busiest processes (top, vm_stat)
#   mac.sh pids NAME...           the pid of each process named NAME exactly ("-" if none)
#
# The last line of every step starts with "= " and sums it up; desktop-30min.sh records it. Exit status 0 when the
# step did what it should, 3 when the application never came to the front, 4 when it did not quit, 1 otherwise.
# Never sends an Apple event that needs consent: one from ssh (e.g. to Finder) puts a TCC dialog on the screen
# ("sshd-keygen-wrapper wants access to control ...") that takes the focus until someone answers it.
set -u
PATH=/usr/bin:/bin:/usr/sbin:/sbin
work=$HOME/.beringia-stress

now() { perl -MTime::HiRes=time -e 'printf "%.2f\n", time'; }
since() { perl -e 'printf "%.1f\n", $ARGV[1] - $ARGV[0]' "$1" "$(now)"; }
front() { lsappinfo info -only name "$(lsappinfo front)" 2>/dev/null | sed -n 's/^"LSDisplayName"="\(.*\)"$/\1/p'; }
wait_front() {	# NAME SECONDS: 0 once NAME is frontmost
	w=0
	while [ "$w" -lt "$2" ]; do
		[ "$(front)" = "$1" ] && return 0
		sleep 1
		w=$((w + 1))
	done
	[ "$(front)" = "$1" ]
}
running() { pgrep -f "/$1.app/Contents/MacOS/" > /dev/null; }

cmd=${1:-}
[ $# -gt 0 ] && shift
case $cmd in
front)
	echo "= $(front)"
	;;
app)
	name=$1 wait=${2:-30}
	t0=$(now)
	if ! open -a "$name"; then
		echo "= open -a failed"
		exit 1
	fi
	rc=0
	if wait_front "$name" "$wait"; then tf=$(since "$t0"); else tf="never (front: $(front))"; rc=3; fi
	t1=$(now)
	# Use ignoring application responses so an app confirmation sheet (e.g. Terminal shell prompt)
	# cannot block osascript for the 120 s AppleEvent timeout; the 20 s poll + SIGTERM loop handles it.
	osascript -e "ignoring application responses" -e "tell application \"$name\" to quit" -e "end ignoring" > /dev/null 2>&1
	w=0
	while running "$name" && [ "$w" -lt 40 ]; do
		sleep 0.5
		w=$((w + 1))
	done
	if running "$name"; then
		# a sheet or a dialog refused the quit: end it, so that the next round starts the same way
		pkill -TERM -f "/$name.app/Contents/MacOS/"
		echo "= front $tf s, did not quit in 20 s: terminated"
		exit 4
	fi
	echo "= front $tf s, quit $(since "$t1") s"
	exit "$rc"
	;;
chrome)
	t0=$(now)
	open -a "Google Chrome" "$1" || { echo "= open failed"; exit 1; }
	if wait_front "Google Chrome" "${2:-30}"; then echo "= front $(since "$t0") s"; else echo "= not frontmost (front: $(front))"; exit 3; fi
	;;
finder)
	t0=$(now)
	for d in "$@"; do open "$d" || { echo "= open $d failed"; exit 1; }; done
	if wait_front Finder 30; then echo "= $# windows, front $(since "$t0") s"; else echo "= not frontmost (front: $(front))"; exit 3; fi
	;;
mdfind)
	# They exercise mds and its query path. On the single-volume image the index was empty (mdutil -i on failed with
	# -400 there), so they found nothing; what the container image's index answers has not been checked here.
	a=$(mdfind -name "$1" 2>/dev/null | wc -l | tr -d ' ')
	b=$(mdfind "kMDItemDisplayName == '$1*'cd" 2>/dev/null | wc -l | tr -d ' ')
	c=$(mdfind -onlyin /System/Applications "$1" 2>/dev/null | wc -l | tr -d ' ')
	echo "= results $a, $b, $c"
	;;
walk)
	n=$1
	shift
	t0=$(now)
	files=$(find "$@" -xdev -type f 2>/dev/null | wc -l | tr -d ' ')
	t1=$(since "$t0")
	t0=$(now)
	bytes=$(find "$@" -xdev -type f -size -256k 2>/dev/null | head -n "$n" | tr '\n' '\0' |
		xargs -0 cat 2>/dev/null | wc -c | tr -d ' ')
	echo "= $files files listed in $t1 s; $((bytes / 1024)) KiB read in $(since "$t0") s"
	[ "$files" -gt 0 ]
	;;
churn)
	mkdir -p "$work"
	t0=$(now)
	z=$(dd if=/dev/urandom bs=1m count=64 2>/dev/null | gzip -6 | wc -c | tr -d ' ')
	t1=$(since "$t0")
	t0=$(now)
	m=$(perl -e '$x = "x" x (512 << 20); $y = "y" x (512 << 20); print length($x) + length($y)')
	t2=$(since "$t0")
	t0=$(now)
	rm -rf "$work/unzip" "$work/app.zip"
	ditto -c -k /System/Applications/Chess.app "$work/app.zip" && ditto -x -k "$work/app.zip" "$work/unzip" &&
		[ -d "$work/unzip/Contents" ] || { echo "= zip and unzip failed"; exit 1; }
	rm -rf "$work/unzip" "$work/app.zip"
	echo "= gzip $((z >> 20)) MiB in $t1 s, $((m >> 20)) MiB touched in $t2 s, zip+unzip in $(since "$t0") s"
	;;
sample)
	# the second sample of top: the first has no CPU shares yet; the command last, as it may contain spaces
	t=$(top -l 2 -s 1 -n 6 -o cpu -stats pid,cpu,rsize,command | awk '/^Processes:/ { n++ } n == 2')
	vm=$(vm_stat)
	printf '%s\n%s\n' "$t" "$vm"
	sysctl vm.swapusage vm.loadavg
	pg=$(echo "$vm" | awk '/page size of/ { print $8 }')
	free=$(echo "$vm" | awk -v p="$pg" '/^Pages free/ { gsub("\\.", "", $3); print int($3 * p / 1048576) }')
	comp=$(echo "$vm" | awk -v p="$pg" '/occupied by compressor/ { gsub("\\.", "", $5); print int($5 * p / 1048576) }')
	swap=$(sysctl -n vm.swapusage | awk '{ print $6 }')
	load=$(sysctl -n vm.loadavg | awk '{ print $2 }')
	procs=$(ps -ax | wc -l | tr -d ' ')
	busiest=$(echo "$t" | awk 'f && n < 3 { c = $4; for (i = 5; i <= NF; i++) c = c " " $i; printf "%s %s%%, ", c, $2; n++ }
		/^PID/ { f = 1 }')
	echo "= load $load, free $free MiB, compressed $comp MiB, swap used $swap, $procs processes; busiest: ${busiest%, }"
	;;
pids)
	out=
	for p in "$@"; do
		pid=$(pgrep -x "$p" | head -1)
		out="$out$p=${pid:--} "
	done
	echo "= ${out% }"
	;;
*)
	echo "usage: mac.sh front|app|chrome|finder|mdfind|walk|churn|sample|pids ..." >&2
	exit 2
	;;
esac
