#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# open-app.sh: open one application with arguments in this GUI session, then log its processes for a while.
#
#   open-app.sh APP [ARG...]     e.g. open-app.sh "/Applications/Google Chrome.app" --no-first-run file:///Users/...
#
# APP is a bundle path, or the name of an application of the system. Give a path for an application an image patch
# copied in: LaunchServices' database does not know it (on the warm golden image the database was built before the
# copy, and `open -a "Google Chrome"` finds no such application: run 20261209-080428), and a path needs no database.
#
# Run as an Aqua LaunchAgent (beringia image patch probe-daemon --aqua org.beringia.openapp tools/macos/open-app.sh ...);
# output in /var/tmp/<label>.log, read after the run with tools/debug/run-files.sh. BERINGIA_OPEN_ROUNDS (default 40)
# rounds of BERINGIA_OPEN_INTERVAL (default 15) seconds. Absolute paths throughout: a LaunchAgent's PATH is minimal.
app=$1
shift
# the application's name, for its output files and its processes: the path's last part without .app
name=${app##*/}
name=${name%.app}
rounds=${BERINGIA_OPEN_ROUNDS:-40}
interval=${BERINGIA_OPEN_INTERVAL:-15}
# The application's own stdout and stderr (e.g. Chrome's --enable-logging=stderr), for run-files.sh.
out=/var/tmp/open-app.$(echo "$name" | /usr/bin/tr -c 'A-Za-z0-9\n' '_')
echo "== open -n -a \"$app\" --args $* ($(/bin/date '+%H:%M:%S')); its output: $out.out, $out.err"
/usr/bin/open -n -a "$app" --stdout "$out.out" --stderr "$out.err" --args "$@" 2>&1
echo "open rc=$?"
i=0
while [ "$i" -lt "$rounds" ]; do
	/bin/sleep "$interval"
	echo "== $(/bin/date '+%H:%M:%S') processes matching \"$name\" (pid, rss KiB, %cpu, command):"
	/bin/ps -axo pid=,rss=,%cpu=,comm= | /usr/bin/grep -i "$name" | /usr/bin/grep -v grep || echo "(none)"
	i=$((i + 1))
done
echo "== done"
