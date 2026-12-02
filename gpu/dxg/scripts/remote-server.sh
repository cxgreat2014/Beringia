#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# xm2v-server (xnulinux's gpu/xnu-m2v-remote, built by test-m2v-remote.sh) on dzn for the hosted macOS: it listens on
# the Linux end of the instance's link (beringia0, or beringiaN for BERINGIA_INSTANCE=N), where a macOS process whose
# CPU Metal plugin has the switch library (build-remote-client.sh) and XM2V_REMOTE=192.168.77.1:17001 (instance N:
# 192.168.(77+N).1:(17001+N), docs/adr/0009-two-instances.md) in its environment sends its Metal device's calls.
#
#   gpu/dxg/scripts/remote-server.sh [ADDRESS:PORT]      default: the instance's, as above (BERINGIA_NET_PREFIX: .1)
#
# - Run it as your user: it opens /dev/dxg as any Vulkan program does and needs no privilege.
# - It waits until ADDRESS is on an interface (BERINGIA_REMOTE_WAIT seconds, default 900), so it can be started before
#   the run whose network puts it there (tools/net/beringia-net.sh up), and serves until it is stopped. Stop it with
#   its process group: it is a pipeline, and the server forks a process per connection.
# - A process per connection, each one Metal device of one macOS process; nothing is authenticated or encrypted
#   (xnulinux's README), which is why it listens on beringia0 only, never on 0.0.0.0.
# - XM2V_ICD: another Vulkan driver's manifest (default dzn's, $BERINGIA_WORK/gpu/dzn/dzn_icd.json). XM2V_STATS: each
#   connection's process prints the calls it took every 10 s (on unless set empty). Every line is time-stamped.
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
dzn=$BERINGIA_WORK/gpu/dzn
server=$dzn/xnulinux/gpu/xnu-m2v-remote/xm2v-server
listen=${1:-${BERINGIA_NET_PREFIX:-192.168.$((77 + bi))}.1:$((17001 + bi))}
addr=${listen%:*} port=${listen##*:}
[ "$addr" != "$listen" ] && [ -n "$port" ] || die "usage: $0 [ADDRESS:PORT]"
loader=${VULKAN_LOADER:-/usr/lib/x86_64-linux-gnu/libvulkan.so.1}
icd=${XM2V_ICD:-$dzn/dzn_icd.json}
wait=${BERINGIA_REMOTE_WAIT:-900}
[ -x "$server" ] || die "no $server (gpu/dxg/scripts/test-m2v-remote.sh builds it)"
[ -f "$icd" ] || die "no $icd (gpu/dxg/scripts/build-dzn.sh)"
[ "$(id -u)" != 0 ] || log "warning: running as root; xm2v-server needs no privilege"
export MESA_SHADER_CACHE_DIR=$dzn/cache/mesa
mkdir -p "$dzn/cache/m2v" "$MESA_SHADER_CACHE_DIR"
if [ -n "${XM2V_STATS-1}" ]; then export XM2V_STATS=1; else unset XM2V_STATS; fi

stamp() {   # each line with the wall-clock time, to match the macOS side's log
	local line ts
	while IFS= read -r line; do
		printf -v ts '%(%T)T' -1
		printf '%s.%s %s\n' "$ts" "${EPOCHREALTIME#*.}" "$line"
	done
}
for ((i = 0; ; i++)); do
	ip -4 -o addr show | grep -q " inet $addr/" && break
	[ "$i" -lt "$wait" ] || die "$addr is on no interface after $wait s (tools/net/beringia-net.sh up)"
	[ "$i" != 0 ] || log "waiting for $addr (the run's network)"
	sleep 1
done
log "$(date +%T) xm2v-server on $addr:$port, $icd, stats ${XM2V_STATS:-off}"
"$server" "$addr:$port" "$loader" "$icd" "$dzn/cache/m2v" 2>&1 | stamp
