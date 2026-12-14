#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# metal-ring.sh: ADR 0008 stage 1 checks in the hosted macOS, as a root LaunchDaemon (gpu/dxg/scripts/ring-run.sh
# installs it with beringia image patch probe-daemon; its output goes to /var/tmp/org.beringia.metalring.log).
#
#   metal-ring.sh SETTLE GPURING_OPTION
#
# After SETTLE seconds of uptime (the login's own Metal work is over): gpuring (the user client alone; GPURING_OPTION is
# its --expect-open or --expect-unsupported), the same in a sandbox that denies every IOKit user client but
# AGXDeviceUserClient and in one that denies them all (with --expect-open also gpuring --forge-close, a process that
# forges CLOSED in its ring's header), then metaltest on the CPU device and with XM2V_REMOTE=ring,
# which uses the ring when the host has the remote device and the CPU device when it does not; last the accelerator's
# count of device events, before and after the run raises some (at SETTLE + 60 s of uptime). The last line says
# "finished". Absolute paths throughout: a daemon's PATH is minimal.
settle=$1 expect=$2
bin=/usr/local/libexec/beringia
say() { echo "metal-ring: $(/bin/date +%T) $*"; }

say "settle $settle s, gpuring $expect, kern.bootargs: $(/usr/sbin/sysctl -n kern.bootargs)"
# kern.boottime reads "{ sec = 1764552431, usec = 0 } Mon Dec ..."
boot=$(/usr/sbin/sysctl -n kern.boottime | /usr/bin/sed -n 's/^{ sec = \([0-9]*\),.*/\1/p')
[ -n "$boot" ] || boot=$(/bin/date +%s)
while [ $(($(/bin/date +%s) - boot)) -lt "$settle" ]; do /bin/sleep 5; done
say "uptime $(($(/bin/date +%s) - boot)) s"

say "== gpuring $expect"
"$bin/gpuring" "$expect" 2>&1
say "== gpuring: exit $?"
allow='(version 1)(allow default)(deny iokit-open)(allow iokit-open (iokit-user-client-class "AGXDeviceUserClient"))'
say "== gpuring in a sandbox that admits only AGXDeviceUserClient"
/usr/bin/sandbox-exec -p "$allow" "$bin/gpuring" "$expect" 2>&1
say "== gpuring (admitted): exit $?"
say "== gpuring in a sandbox that denies every user client (AGXDeviceUserClient must not open)"
/usr/bin/sandbox-exec -p '(version 1)(allow default)(deny iokit-open)' "$bin/gpuring" --expect-denied 2>&1
say "== gpuring (denied): exit $?"
if [ "$expect" = --expect-open ]; then
	# a hostile process forges CLOSED in the header while it closes: the kernel must keep the pages (its log says)
	say "== gpuring --forge-close"
	"$bin/gpuring" --forge-close 2>&1
	say "== gpuring (forge): exit $?"
	/bin/sleep 3
fi

say "== cpu: metaltest"
/usr/bin/time -p "$bin/metaltest" 2>&1
say "== cpu: exit $?"
say "== ring: XM2V_REMOTE=ring metaltest"
/usr/bin/env XM2V_REMOTE=ring /usr/bin/time -p "$bin/metaltest" 2>&1
say "== ring: exit $?"
# twice each, alternating: what the choice costs, apart from caches warming
say "== cpu-2: metaltest"
/usr/bin/time -p "$bin/metaltest" 2>&1
say "== cpu-2: exit $?"
say "== ring-2: XM2V_REMOTE=ring metaltest"
/usr/bin/env XM2V_REMOTE=ring /usr/bin/time -p "$bin/metaltest" 2>&1
say "== ring-2: exit $?"
# device events: the run raises bit 0 three times at 130 s (ring-run.sh)
events() { /usr/sbin/ioreg -r -c BeringiaMetalAccelerator -d 1 | /usr/bin/sed -n 's/.*"BeringiaDeviceEvents" = \([0-9]*\).*/\1/p'; }
say "BeringiaDeviceEvents before: $(events)"
while [ $(($(/bin/date +%s) - boot)) -lt $((settle + 60)) ]; do /bin/sleep 5; done
say "BeringiaDeviceEvents after: $(events) (uptime $(($(/bin/date +%s) - boot)) s)"
say "finished"
