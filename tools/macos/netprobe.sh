#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# netprobe - bring-up probe for the hosted macOS's network (as root, from a LaunchDaemon: beringia image patch probe-daemon
# installs this script like a program). Logs en0's state, the DHCP lease, the routes, then reachability of the Linux
# end (192.168.77.1), of the internet, DNS and HTTPS fetches. Every step runs even if an earlier one fails. With a
# SOCKS proxy argument, repeats the same HTTPS set through it (socks5h:// keeps DNS on the proxy side too).
#
#   netprobe.sh [DELAY] [SOCKS_PROXY]
sleep "${1:-0}"
step() { echo "== $*"; "$@" 2>&1; echo "== exit $?"; }
fetch() {
	for url in https://www.google.com/ https://www.kernel.org/ https://www.baidu.com/ https://www.youtube.com/; do
		step /usr/bin/curl -sS -o /dev/null -m 12 "$@" \
			-w "http %{http_code} in %{time_total}s from %{remote_ip}\n" "$url"
	done
}
step /sbin/ifconfig en0
step /usr/sbin/ipconfig getifaddr en0
step /usr/sbin/ipconfig getpacket en0
step /usr/sbin/netstat -rn -f inet
step /sbin/ping -c 3 -t 5 192.168.77.1
step /sbin/ping -c 3 -t 5 1.1.1.1
step /usr/bin/dscacheutil -q host -a name kernel.org
echo "== direct HTTPS"
fetch
if [ -n "${2:-}" ] && [ "$2" != 0 ]; then
	echo "== proxied HTTPS: $2"
	fetch --proxy "$2"
fi
echo "== done"
