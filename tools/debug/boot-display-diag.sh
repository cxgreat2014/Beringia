#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Captures the display-association evidence from the running guest (a short-boot diagnostic):
# CoreDisplay's display/offline log lines, the IOFB's IOAccel/IODisplay properties, and this boot's
# launchd spawn timeline. Runs as an beringia experiment --do action from the repository root:
#   tools/debug/boot-display-diag.sh EVIDENCE_DIR
# Writes EVIDENCE_DIR/display-diag.log.
set -uo pipefail
[ $# -ge 1 ] || { echo "usage: boot-display-diag.sh EVIDENCE_DIR" >&2; exit 2; }
ev=$1
log=$ev/display-diag.log
say() { printf '%s %s\n' "$(date +%H:%M:%S)" "$*" >> "$log"; }
say "display-diag start"

ip=
deadline=$(( $(date +%s) + 20 ))
while [ "$(date +%s)" -lt "$deadline" ]; do
  ip=$(awk '{print $3}' /run/beringia/dnsmasq.leases 2>/dev/null | grep '^192\.168\.77\.' | tail -1)
  if [ -n "$ip" ] && timeout 2 bash -c "echo >/dev/tcp/$ip/22" 2>/dev/null; then break; fi
  ip=
  sleep 1
done
if [ -z "$ip" ]; then
  say "no ssh before deadline"
  exit 0
fi

cat > "$ev/askpass-diag.sh" <<'EOF'
#!/bin/sh
printf '%s\n' "${BERINGIA_GUEST_PASSWORD:-beringia}"
EOF
chmod 700 "$ev/askpass-diag.sh"
export BERINGIA_GUEST_PASSWORD=${BERINGIA_GUEST_PASSWORD:-beringia}
export SSH_ASKPASS="$ev/askpass-diag.sh" SSH_ASKPASS_REQUIRE=force DISPLAY=:0
say "ssh $ip"

ssh_run() {  # $1 = timeout seconds, $2 = command
  timeout "$1" ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
    -o PreferredAuthentications=password -o PubkeyAuthentication=no -o ConnectTimeout=5 \
    "beringia@$ip" "$2"
}
bt=$(ssh_run 30 'sysctl -n kern.boottime' 2>/dev/null)
say "guest boottime: ${bt:-unknown}"
up=$(printf '%s' "${bt:-}" | sed -n 's/.*{ sec = \([0-9]*\),.*/\1/p')
if [ -z "$up" ]; then
  say "no boottime; skipping (cannot verify the guest)"
  exit 0
fi
age=$(( $(date +%s) - up ))
say "guest uptime ${age} s"
if [ "$age" -gt 180 ]; then
  say "stale guest (uptime ${age} s); not diagnosing"
  exit 0
fi

timeout 45 ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
  -o PreferredAuthentications=password -o PubkeyAuthentication=no -o ConnectTimeout=5 \
  "beringia@$ip" 'bash -s' >> "$log" 2>&1 <<'EOS'
date; sysctl -n kern.boottime; echo "== uptime"; uptime
echo "== ioreg IOAccel/IODisplay"
ioreg -l -w0 -p IOService -r -n BeringiaAppleParavirtFramebuffer 2>/dev/null | grep -E "IOAccel|IODisplay|AppleParavirt" | head -20
echo "== CoreDisplay offline / pipe"
echo beringia | sudo -S log show --last 90s --info --debug --predicate 'eventMessage CONTAINS "AddCGXDisplayDeviceToDeviceList" OR eventMessage CONTAINS "setup_virtual_framebuffers" OR eventMessage CONTAINS "Unable to find display pipe"' 2>/dev/null | tail -120
echo "== CoreDisplay subsystem"
echo beringia | sudo -S log show --last 90s --info --debug --predicate 'subsystem == "com.apple.CoreDisplay"' 2>/dev/null | tail -200
echo "== launchd spawns"
echo beringia | sudo -S log show --last 90s --info --debug --predicate 'eventMessage CONTAINS "WILL_SPAWN" OR eventMessage CONTAINS "SPAWNED"' 2>/dev/null | tail -400
echo "== done"
EOS
say "display-diag done"
