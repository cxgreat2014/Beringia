#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The Linux end of the hosted macOS's Ethernet link (beringia0, native/linux/host/net.c; en0 in macOS, native/macos/kexts/BeringiaNet).
#
#   tools/net/beringia-net.sh up | down | status          (run as root, while beringia_host.ko is loaded)
#
# up: 192.168.77.1/24 on beringia0, IPv4 forwarding, NAT for 192.168.77.0/24 out of the default route (an nftables
# table of its own, "beringia"), and dnsmasq on beringia0 only (DHCP 192.168.77.10-50, DNS forwarding to the host's
# resolvers). Besides beringia0, that table and dnsmasq, up turns on the host-wide net.ipv4.ip_forward; down puts back
# the value it had before up and removes the rest. BERINGIA_NET_PREFIX (default 192.168.77) picks another /24.
#
# BERINGIA_INSTANCE=N (docs/adr/0009-two-instances.md): instance N's link, beringiaN on 192.168.(77+N).0/24, with its
# own dnsmasq (leases in /run/beringiaN/, or /run/beringia/ for instance 0) and NAT table (beringiaN). IPv4 forwarding
# is the host's: the first up saves it, and the down of the last instance whose link is up puts it back.
# The Windows folders go with the network: up starts tools/net/beringia-share.sh's smbd when its prepare has run (as
# scripts/run/chrome-demo.sh does before the boot), and down stops it.
set -euo pipefail
inst=${BERINGIA_INSTANCE:-0}
case $inst in [0-9]) ;; *) echo "beringia-net: BERINGIA_INSTANCE=$inst: want a number" >&2; exit 1 ;; esac
sfx=${inst#0}
dev=beringia$inst
p=${BERINGIA_NET_PREFIX:-192.168.$((77 + inst))}
table=beringia$sfx
state=/run/beringia$sfx
pidfile=$state/dnsmasq.pid
# IPv4 forwarding is the machine's (all WSL2 distributions share the network): its saved value lives in the tmpfs they
# all share, as scripts/lib/env.sh's BERINGIA_MACHINE_STATE
if grep -q ' /mnt/wsl ' /proc/mounts 2> /dev/null; then machine=/mnt/wsl/beringia; else machine=/run/beringia; fi
forward_saved=$machine/ip_forward.before
die() { echo "beringia-net: $*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || die "run as root"

# Stop the dnsmasq this script started (only if the pid file still names a dnsmasq) and wait until it has exited.
stop_dnsmasq() {
	local pid
	[ -f "$pidfile" ] || return 0
	pid=$(cat "$pidfile" 2> /dev/null || true)
	if [ -n "$pid" ] && [ "$(cat "/proc/$pid/comm" 2> /dev/null)" = dnsmasq ]; then
		kill "$pid" 2> /dev/null || true
		for _ in 1 2 3 4 5 6 7 8 9 10; do
			[ -d "/proc/$pid" ] || break
			sleep 0.2
		done
	fi
	rm -f "$pidfile"
}

up() {
	ip link show "$dev" > /dev/null 2>&1 || die "no $dev (is beringia_host$sfx.ko loaded?)"
	mkdir -p "$state" "$machine"
	ip link set "$dev" up
	# not `ip | grep -q` under pipefail: grep's early exit can fail ip with SIGPIPE
	a=$(ip -4 addr show dev "$dev")
	grep -q " $p.1/24 " <<< "$a" || ip addr add "$p.1/24" dev "$dev"
	# DHCP and DNS first: the link is usable to the host even if NAT cannot be set up
	stop_dnsmasq
	dnsmasq --interface="$dev" --bind-interfaces --except-interface=lo --pid-file="$pidfile" \
		--dhcp-range="$p.10,$p.50,12h" --dhcp-option=option:router,"$p.1" --dhcp-option=option:dns-server,"$p.1" \
		--dhcp-leasefile="$state/dnsmasq.leases" --dhcp-authoritative --log-dhcp --log-facility="$state/dnsmasq.log"
	[ -f "$forward_saved" ] || sysctl -n net.ipv4.ip_forward > "$forward_saved"
	sysctl -qw net.ipv4.ip_forward=1
	local wan nat=off
	wan=$(ip -4 route show default | awk '{ for (i = 1; i < NF; i++) if ($i == "dev") { print $(i + 1); exit } }')
	nft delete table ip "$table" 2> /dev/null || true
	# No conntrack match ("ct state"): this WSL kernel has nftables' ct expression only as a module it does not ship;
	# masquerade itself is built in. The forward chain accepts both directions of beringia0 instead.
	if [ -n "$wan" ] && nft -f - <<EOF
table ip $table {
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
	# the shares need the address; a share that fails must not take the network down with it
	if [ -f "$state/share/smb.conf" ]; then
		"$(dirname "$0")/beringia-share.sh" up || echo "beringia-net: warning: the Windows folders did not start" >&2
	fi
}

down() {
	"$(dirname "$0")/beringia-share.sh" down > /dev/null || true
	stop_dnsmasq
	nft delete table ip "$table" 2> /dev/null || true
	# another instance's link still forwards (its NAT table is there): leave forwarding on for it
	t=$(nft list tables ip 2> /dev/null || true)
	if [ -f "$forward_saved" ] && ! grep -q -E '^table ip beringia[0-9]*$' <<< "$t"; then
		sysctl -qw net.ipv4.ip_forward="$(cat "$forward_saved")" || true
		rm -f "$forward_saved"
	fi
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
	nft list table ip "$table" > /dev/null 2>&1 && echo "nat: on" || echo "nat: off"
	ip -s link show "$dev" 2> /dev/null | sed -n '3,6p'
}

case ${1:-} in
up) up ;;
down) down ;;
status) status ;;
*) die "usage: $0 up | down | status" ;;
esac
