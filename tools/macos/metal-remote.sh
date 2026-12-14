#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# metal-remote.sh: metaltest on the CPU Metal device and on the remote one on the host's GPU (ADR 0008, stage 0), in
# turns, in the hosted macOS.
#
#   metal-remote.sh SERVER COLLECTOR SETTLE ARG... [-- ARG...]...
#
# - Run it as a root LaunchDaemon (gpu/dxg/scripts/remote-run.sh installs it with beringia image patch probe-daemon): such a
#   process is not sandboxed and may open sockets, which stage 0's client needs.
# - It needs the switch library in the CPU Metal bundle (gpu/dxg/scripts/build-remote-client.sh) and metaltest in
#   /usr/local/libexec/beringia.
# - SERVER: xm2v-server's host:port, given to the remote turns as XM2V_REMOTE. The CPU turns run without it, as every
#   other process does.
# - COLLECTOR: a host:port on Linux that takes this log, whole, after each turn ("-" for none). Its own copy stays in
#   /var/tmp/metal-remote.log. The last line says "finished".
# - SETTLE: seconds after the boot before the first turn, so that the login's own Metal work is over.
# - Each "--"-separated group of metaltest ARGs is one round: a CPU turn, then a remote turn. A remote turn adds
#   --hold 11, so the server's 10-second statistics include it.
# - Absolute paths throughout: a daemon's PATH is minimal.
server=$1 collector=$2 settle=$3
shift 3
mt=/usr/local/libexec/beringia/metaltest
own=/var/tmp/metal-remote.log
say() { echo "metal-remote: $(/bin/date +%T) $*"; }

# This log so far to the collector (each time all of it: the collector keeps the newest copy)
send() {
	[ "$collector" = - ] && return 0
	/usr/bin/nc -w 10 -G 5 "${collector%:*}" "${collector##*:}" < "$own" > /dev/null 2>&1 ||
		say "sending the log to $collector failed"
}

# turn NAME ARGS: metaltest with ARGS (a remote turn with XM2V_REMOTE), timed by /usr/bin/time: its CPU time in macOS
turn() {
	name=$1
	shift
	say "== $name: metaltest $*"
	case $name in
	remote*) /usr/bin/env XM2V_REMOTE="$server" /usr/bin/time -p "$mt" "$@" --hold 11 2>&1 ;;
	*) /usr/bin/time -p "$mt" "$@" 2>&1 ;;
	esac
	say "== $name: exit $?"
	send
}

main() {
	say "server $server, collector $collector, settle $settle s, kern.bootargs: $(/usr/sbin/sysctl -n kern.bootargs)"
	i=0
	until addr=$(/usr/sbin/ipconfig getifaddr en0 2> /dev/null) && [ -n "$addr" ]; do
		i=$((i + 1))
		[ "$i" -le 600 ] || { say "en0 got no address in 600 s"; send; return 1; }
		/bin/sleep 1
	done
	say "en0 $addr"
	# kern.boottime reads "{ sec = 1764552431, usec = 0 } Mon Dec ..."
	boot=$(/usr/sbin/sysctl -n kern.boottime | /usr/bin/sed -n 's/^{ sec = \([0-9]*\),.*/\1/p')
	[ -n "$boot" ] || boot=$(/bin/date +%s)
	say "uptime $(($(/bin/date +%s) - boot)) s; waiting until $settle s"
	while [ $(($(/bin/date +%s) - boot)) -lt "$settle" ]; do /bin/sleep 5; done
	# The server's port answers (a connection that sends nothing makes a server process that exits at once)
	i=0
	until /usr/bin/nc -z -G 2 "${server%:*}" "${server##*:}" > /dev/null 2>&1; do
		i=$((i + 1))
		[ "$i" -le 120 ] || { say "nothing answers on $server"; send; return 1; }
		/bin/sleep 2
	done
	say "$server answers, uptime $(($(/bin/date +%s) - boot)) s"
	# the link's own round trip, against which a dispatch's round trip through the server can be read
	/sbin/ping -q -c 20 -i 0.2 "${server%:*}" 2>&1 | /usr/bin/tail -2
	send
	round=1
	set -- "$@" --
	args=
	for a in "$@"; do
		if [ "$a" = -- ]; then
			# shellcheck disable=SC2086  # the round's arguments are words
			turn "cpu-$round" $args
			# shellcheck disable=SC2086
			turn "remote-$round" $args
			round=$((round + 1)) args=
		else
			args="$args $a"
		fi
	done
}

# The last line, "finished", is what remote-run.sh waits for
: > "$own"
{
	main "$@"
	say "finished (status $?)"
} 2>&1 | /usr/bin/tee -a "$own"
send
