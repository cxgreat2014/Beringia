#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# One snapshot of the GUI session's display set and window list for the boot UI question.
# Runs as an experiment.sh --do action from the repository root:  boot-window-diag.sh EVIDENCE_DIR
# Kickstarts the gui/501 agent org.beringia.windowlist (installed by display-acceptance.sh's patch chain; gui/501
# exists only after a login) and harvests /var/tmp/org.beringia.windowlist.log; copies the snapshots the
# login window's agent org.beringia.windowlist-lw (image patch probe-daemon --session LoginWindow --interval 2)
# has taken every 2 s so far; saves the full process list, InstallerProgress's log lines and a
# CoreDisplay log section. GUI state must come from an agent in a GUI session, not a root ssh session.
set -uo pipefail
[ $# -ge 1 ] || { echo "usage: boot-window-diag.sh EVIDENCE_DIR" >&2; exit 2; }
ev=$1
ts=$(date +%s)
log=$ev/window-diag-$ts.log
say() { printf '%s %s\n' "$(date +%H:%M:%S)" "$*" >> "$log"; }
say "boot-window-diag start"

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

cat > "$ev/askpass-wdiag.sh" <<'EOF'
#!/bin/sh
printf '%s\n' "${BERINGIA_GUEST_PASSWORD:-beringia}"
EOF
chmod 700 "$ev/askpass-wdiag.sh"
export BERINGIA_GUEST_PASSWORD=${BERINGIA_GUEST_PASSWORD:-beringia}
export SSH_ASKPASS="$ev/askpass-wdiag.sh" SSH_ASKPASS_REQUIRE=force DISPLAY=:0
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

say "kickstart org.beringia.windowlist"
ssh_run 20 'echo beringia | sudo -S launchctl kickstart -k gui/501/org.beringia.windowlist' >> "$log" 2>&1
ssh_run 20 'ps -A -o pid,stat,comm' > "$ev/ps-full-$ts.log" 2>&1
ssh_run 20 'cat /var/tmp/org.beringia.windowlist.log' >> "$log" 2>&1
ssh_run 20 'cat /var/tmp/org.beringia.windowlist-lw.log' > "$ev/windowlist-lw-$ts.log" 2>&1
ssh_run 20 'echo beringia | sudo -S log show --last 90s --info --debug --predicate "eventMessage CONTAINS \"InstallerProgress\"" | tail -100' > "$ev/installer-log-$ts.log" 2>&1
ssh_run 20 'echo beringia | sudo -S log show --last 90s --info --debug --predicate "subsystem == \"com.apple.CoreDisplay\"" | tail -400' > "$ev/coredisplay-$ts.log" 2>&1
say "done"
