#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# netprobe - bring-up probe for the hosted macOS's network (as root, from a LaunchDaemon: tools/disk/probe-daemon.py
# installs this script like a program). Logs en0's state, the DHCP lease, the routes, then reachability of the Linux
# end (192.168.77.1), of the internet, DNS and an HTTPS fetch. Every step runs even if an earlier one fails.
#
#   netprobe.sh [DELAY]
sleep "${1:-0}"
step() { echo "== $*"; "$@" 2>&1; echo "== exit $?"; }
step /sbin/ifconfig en0
step /usr/sbin/ipconfig getifaddr en0
step /usr/sbin/ipconfig getpacket en0
step /usr/sbin/netstat -rn -f inet
step /sbin/ping -c 3 -t 5 192.168.77.1
step /sbin/ping -c 3 -t 5 1.1.1.1
step /usr/bin/dscacheutil -q host -a name kernel.org
step /usr/bin/curl -sS -o /dev/null -m 20 -w "http %{http_code} in %{time_total}s from %{remote_ip}\n" https://kernel.org/
echo "== done"
