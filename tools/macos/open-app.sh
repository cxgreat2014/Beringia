#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# open-app.sh: open one application with arguments in this GUI session, then log its processes for a while.
#
#   open-app.sh APP [ARG...]     e.g. open-app.sh "Google Chrome" --no-first-run file:///Users/Shared/beringia.html
#
# Run as an Aqua LaunchAgent (tools/disk/probe-daemon.py --aqua org.beringia.openapp tools/macos/open-app.sh ...);
# output in /var/tmp/<label>.log, read after the run with tools/debug/run-files.sh. BERINGIA_OPEN_ROUNDS (default 40)
# rounds of BERINGIA_OPEN_INTERVAL (default 15) seconds. Absolute paths throughout: a LaunchAgent's PATH is minimal.
app=$1
shift
rounds=${BERINGIA_OPEN_ROUNDS:-40}
interval=${BERINGIA_OPEN_INTERVAL:-15}
# The application's own stdout and stderr (e.g. Chrome's --enable-logging=stderr), for run-files.sh.
out=/var/tmp/open-app.$(echo "$app" | /usr/bin/tr -c 'A-Za-z0-9\n' '_')
echo "== open -n -a \"$app\" --args $* ($(/bin/date '+%H:%M:%S')); its output: $out.out, $out.err"
/usr/bin/open -n -a "$app" --stdout "$out.out" --stderr "$out.err" --args "$@" 2>&1
echo "open rc=$?"
i=0
while [ "$i" -lt "$rounds" ]; do
	/bin/sleep "$interval"
	echo "== $(/bin/date '+%H:%M:%S') processes matching \"$app\" (pid, rss KiB, %cpu, command):"
	/bin/ps -axo pid=,rss=,%cpu=,comm= | /usr/bin/grep -i "$app" | /usr/bin/grep -v grep || echo "(none)"
	i=$((i + 1))
done
echo "== done"
