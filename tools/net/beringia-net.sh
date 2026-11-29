#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The Linux end of the hosted macOS's Ethernet link (beringia0, host/net.c; en0 in macOS, kexts/BeringiaNet).
#
#   tools/net/beringia-net.sh up | down | status          (run as root, while beringia_host.ko is loaded)
#
# up: 192.168.77.1/24 on beringia0, IPv4 forwarding, NAT for 192.168.77.0/24 out of the default route (an nftables
# table of its own, "beringia"), and dnsmasq on beringia0 only (DHCP 192.168.77.10-50, DNS forwarding to the host's
# resolvers). Nothing outside beringia0 and that table is changed; down removes both and stops dnsmasq.
# BERINGIA_NET_PREFIX (default 192.168.77) picks another /24.
set -euo pipefail
dev=beringia0
p=${BERINGIA_NET_PREFIX:-192.168.77}
state=/run/beringia
pidfile=$state/dnsmasq.pid
die() { echo "beringia-net: $*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || die "run as root"

up() {
	ip link show "$dev" > /dev/null 2>&1 || die "no $dev (is beringia_host.ko loaded?)"
	mkdir -p "$state"
	ip link set "$dev" up
	ip -4 addr show dev "$dev" | grep -q " $p.1/24 " || ip addr add "$p.1/24" dev "$dev"
	# DHCP and DNS first: the link is usable to the host even if NAT cannot be set up
	[ -f "$pidfile" ] && kill "$(cat "$pidfile")" 2> /dev/null || true
	dnsmasq --interface="$dev" --bind-interfaces --except-interface=lo --pid-file="$pidfile" \
		--dhcp-range="$p.10,$p.50,12h" --dhcp-option=option:router,"$p.1" --dhcp-option=option:dns-server,"$p.1" \
		--dhcp-leasefile="$state/dnsmasq.leases" --dhcp-authoritative --log-dhcp --log-facility="$state/dnsmasq.log"
	sysctl -qw net.ipv4.ip_forward=1
	local wan nat=off
	wan=$(ip -4 route show default | awk '{ for (i = 1; i < NF; i++) if ($i == "dev") { print $(i + 1); exit } }')
	nft delete table ip beringia 2> /dev/null || true
	# No conntrack match ("ct state"): this WSL kernel has nftables' ct expression only as a module it does not ship;
	# masquerade itself is built in. The forward chain accepts both directions of beringia0 instead.
	if [ -n "$wan" ] && nft -f - <<EOF
table ip beringia {
	chain postrouting {
		type nat hook postrouting priority srcnat;
		ip saddr $p.0/24 oifname "$wan" masquerade
	}
	chain forward {
		type filter hook forward priority filter;
		iifname "$dev" accept
		oifname "$dev" accept
	}
}
EOF
	then
		nat="via $wan"
	else
		echo "beringia-net: warning: no NAT (default route: ${wan:-none}); the link reaches the host only" >&2
	fi
	echo "beringia-net: $dev $p.1/24, NAT $nat, DHCP $p.10-50 (leases $state/dnsmasq.leases)"
}

down() {
	[ -f "$pidfile" ] && kill "$(cat "$pidfile")" 2> /dev/null || true
	rm -f "$pidfile"
	nft delete table ip beringia 2> /dev/null || true
	if ip link show "$dev" > /dev/null 2>&1; then
		ip addr flush dev "$dev"
		ip link set "$dev" down
	fi
	echo "beringia-net: down"
}

status() {
	ip -br addr show "$dev" 2> /dev/null || echo "no $dev"
	[ -f "$pidfile" ] && kill -0 "$(cat "$pidfile")" 2> /dev/null && echo "dnsmasq: running" || echo "dnsmasq: not running"
	[ -f "$state/dnsmasq.leases" ] && cat "$state/dnsmasq.leases"
	nft list table ip beringia > /dev/null 2>&1 && echo "nat: on" || echo "nat: off"
	ip -s link show "$dev" 2> /dev/null | sed -n '3,6p'
}

case ${1:-} in
up) up ;;
down) down ;;
status) status ;;
*) die "usage: $0 up | down | status" ;;
esac
