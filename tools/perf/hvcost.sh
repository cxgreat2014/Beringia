#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# What the privileged instructions a world switch deals in cost on this machine, and which of them leave a guest for
# its hypervisor (tools/perf/hvcost/hvcost.c), as root:
#
#   sudo tools/perf/hvcost.sh [CPU]      the price list, measured on Linux CPU CPU (default: the last one)
#
# Builds the module outside the tree ($BERINGIA_BUILD/hvcost), loads it on that CPU, prints its lines from the kernel
# log and removes it. Not while a run is going on that CPU: a hosted CPU's thread would wait behind the measurement.
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (sudo, or wsl -u root)"
cpu=${1:-$(( $(nproc) - 1 ))}
src=$BERINGIA_ROOT/tools/perf/hvcost
out=$BERINGIA_BUILD/hvcost
owner=$(stat -c %U "$BERINGIA_ROOT")
runuser -u "$owner" -- sh -c "mkdir -p '$out' && cp '$src/hvcost.c' '$src/Kbuild' '$out/' && make -s -C '$LINUX_KDIR' M='$out' modules" ||
	die "the build failed"
grep -q '^hvcost ' /proc/modules && rmmod hvcost
mark="hvcost-$$-$(date +%s)"
echo "$mark" > /dev/kmsg
taskset -c "$cpu" insmod "$out/hvcost.ko"
rmmod hvcost
dmesg | sed -n "/$mark/,\$p" | sed -n 's/^.*hvcost: //p'
