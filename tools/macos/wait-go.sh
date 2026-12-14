#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Wait for a flag file, then run the redwindow installed beside this script with the remaining arguments.
#
#   wait-go.sh FLAG [redwindow arguments...]
#
# Installed as an Aqua LaunchAgent by beringia image patch probe-daemon --aqua LABEL tools/macos/wait-go.sh FLAG ARGS...
# Its launchd start is at login, before a test can time the window's events; creating FLAG (for example over ssh)
# starts them then. It also ends an earlier redwindow, so a probe sees one window of that owner.
flag=$1
shift
while [ ! -f "$flag" ]; do sleep 1; done
pkill -x redwindow 2>/dev/null
sleep 1
exec /usr/local/libexec/beringia/redwindow "$@"
