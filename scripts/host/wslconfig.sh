#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Suggest a kernelCommandLine for .wslconfig that reserves memory for XNU, from this VM's physical memory map.
#   scripts/host/wslconfig.sh [LOW_GiB] [HIGH_GiB]     defaults: 3 GiB below 4 GiB at 512 MiB, 5 GiB above 4 GiB
# Run as root (it reads the kernel log). The firmware's map, the BIOS-e820 lines of this boot, says where the RAM is
# whatever is reserved now. The range above 4 GiB goes at 8 GiB where the RAM reaches that far (memory=16GB and more),
# else as high as it fits, on a 1 GiB boundary.
#   WSLCONFIG_E820=FILE   read the map from FILE (lines as dmesg prints them) and not from the kernel log: for tests
set -euo pipefail
low=${1:-3}
high=${2:-5}
if [ -n "${WSLCONFIG_E820:-}" ]; then
	map=$(cat "$WSLCONFIG_E820")
else
	[ "$(id -u)" = 0 ] || { echo "run as root (reads the kernel log)"; exit 1; }
	map=$(dmesg | grep -E 'BIOS-e820: .*usable' || true)
	# a run's console fills the kernel's ring buffer within minutes: the journal has the boot's first lines for good
	[ -n "$map" ] || map=$(journalctl -k -b --no-pager -o cat 2>/dev/null | grep -E 'BIOS-e820: .*usable' || true)
fi
[ -n "$map" ] || { echo "no BIOS-e820 lines in the kernel log or the journal: restart WSL and run this again"; exit 1; }
echo "# RAM in this boot's firmware map:"
echo "$map"
lowbase=0x20000000
lowend=$((lowbase + (low << 30)))
[ $lowend -le $((0xf0000000)) ] || { echo "low range too large for the 32-bit hole"; exit 1; }
# the RAM that starts at 4 GiB, and where HIGH GiB fit in it
top=$(echo "$map" | sed -n 's/.*\[mem 0x0*100000000-0x\([0-9a-f]*\)\] usable.*/\1/p' | head -1)
[ -n "$top" ] || { echo "the map has no RAM above 4 GiB"; exit 1; }
top=$((0x$top + 1))
highbase=$(((top - (high << 30)) & ~((1 << 30) - 1)))
[ $highbase -le $((8 << 30)) ] || highbase=$((8 << 30))
[ $highbase -ge $((4 << 30)) ] ||
	{ printf '%s GiB do not fit above 4 GiB (the RAM there ends at %#x): raise memory= in .wslconfig\n' "$high" $top; exit 1; }
highbase=$(printf '%#x' $highbase)
echo
echo "kernelCommandLine=memmap=${low}G\$${lowbase} memmap=${high}G\$${highbase} nopti ibt=off nmi_watchdog=0"
printf '# then in local.env: BERINGIA_CARVE=%#x:%#x,%s:%#x\n' $lowbase $((low << 30)) $highbase $((high << 30))
echo
echo "# or the high part from a CMA area, Linux's between runs (ADR 0007; needs a kernel built with CMA, which WSL's is not):"
printf 'kernelCommandLine=memmap=%sG$%s cma=%sG@%s-%#x nopti ibt=off nmi_watchdog=0\n' $low $lowbase $high $highbase \
	$((highbase + (high << 30)))
printf '# then in local.env: BERINGIA_CARVE=%#x:%#x and BERINGIA_RAM=%sG\n' $lowbase $((low << 30)) $high
