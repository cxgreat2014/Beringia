#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Samples the guest's CPU/process state once a second through the login window (a short-boot diagnostic).
# Runs as an experiment.sh --do action from the repository root:
#   tools/debug/login-sample.sh EVIDENCE_DIR [SECONDS]      (default 25 samples)
# Writes EVIDENCE_DIR/login-sample.log: "--"-separated samples, each a bare epoch line (date +%s.%N),
# the sysctl vm.loadavg line and the top 12 processes by pcpu (pid, stat, wchan, pcpu, comm). ONE ssh
# session runs a guest-side loop, so the sampler itself stays light (the guest is CPU-starved during
# login; see the 2026-12-07 investigation).
set -uo pipefail
[ $# -ge 1 ] || { echo "usage: login-sample.sh EVIDENCE_DIR [SECONDS]" >&2; exit 2; }
ev=$1
secs=${2:-25}
log=$ev/login-sample.log
say() { printf '%s %s\n' "$(date +%H:%M:%S)" "$*" >> "$log"; }
say "login-sample start (want ${secs} samples)"

# sshd comes up seconds after the guest's network; poll the lease and the port.
ip=
deadline=$(( $(date +%s) + 30 ))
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

cat > "$ev/askpass-sample.sh" <<'EOF'
#!/bin/sh
printf '%s\n' "${BERINGIA_GUEST_PASSWORD:-beringia}"
EOF
chmod 700 "$ev/askpass-sample.sh"
export BERINGIA_GUEST_PASSWORD=${BERINGIA_GUEST_PASSWORD:-beringia}
export SSH_ASKPASS="$ev/askpass-sample.sh" SSH_ASKPASS_REQUIRE=force DISPLAY=:0
ssh_run() {  # $1 = timeout seconds, $2 = command
  timeout "$1" ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
    -o PreferredAuthentications=password -o PubkeyAuthentication=no -o ConnectTimeout=5 \
    "beringia@$ip" "$2"
}

bt=$(ssh_run 30 'sysctl -n kern.boottime' 2>/dev/null)
say "guest $ip boottime: ${bt:-unknown}"
up=$(printf '%s' "${bt:-}" | sed -n 's/.*{ sec = \([0-9]*\),.*/\1/p')
if [ -z "$up" ]; then
  say "no boottime; skipping (cannot verify the guest)"
  exit 0
fi
age=$(( $(date +%s) - up ))
say "guest uptime ${age} s"
if [ "$age" -gt 180 ]; then
  say "stale guest (uptime ${age} s); not sampling"
  exit 0
fi

say "sampling from $ip for ${secs} s"
ssh_run $((secs + 20)) "i=0; while [ \$i -lt $secs ]; do date +%s.%N; sysctl -n vm.loadavg; ps -A -o pid,stat,wchan=,pcpu,comm | sort -k4 -nr | head -12; echo --; sleep 1; i=\$((i+1)); done" >> "$log" 2>&1
say "sampling done"
