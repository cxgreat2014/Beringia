#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# launch-app.sh: open each named application in this GUI session and log whether it stays up.
# Run as an Aqua LaunchAgent (beringia image patch probe-daemon --aqua); output in /var/tmp/<label>.log, read after the run
# with tools/debug/run-files.sh. Absolute paths throughout: a LaunchAgent's PATH is minimal.
for app in "$@"; do
  echo "== open -a \"$app\" ($(/bin/date '+%H:%M:%S'))"
  /usr/bin/open -a "$app" 2>&1
  echo "open rc=$?"
  sleep 15
  echo "== processes matching \"$app\":"
  /bin/ps -axo pid,comm | /usr/bin/grep -i "$app" || echo "(none)"
  echo
done
echo "== done"
