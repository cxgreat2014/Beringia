#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The kernel paths a hosted CPU pays for, timed from user space (crates/guest-probes/src/bin/hcbench.rs: getppid, a pipe
# round trip, fork, posix_spawn, mmap, page faults, a thread round trip) on Linux and inside the hosted macOS, into the
# armed run's perf/hcbench.txt (or BERINGIA_PERF_OUT), labelled. Run as root, or as an experiment action:
#
#   tools/perf/hcbench.sh linux [LABEL]    build it for Linux (once) and run it on a CPU that runs no hosted CPU
#   tools/perf/hcbench.sh macos [LABEL]    run it in macOS over the console channel (beringia exec),
#                                          from /usr/local/bin/hcbench, which an image patch puts there:
#       BERINGIA_CHROME_EXTRA_PATCH='"$BERINGIA_CLI" image patch copy-into $BERINGIA_BUILD/tools/macos/hcbench /usr/local/bin/hcbench "$MNT"'
#   BERINGIA_HCBENCH_ARGS: hcbench's arguments (-q, test names); BERINGIA_HCBENCH_OUT: where the Linux build goes
#   (default $BERINGIA_BUILD/tools/linux)
#
# Build the macOS binary first: cargo xtask macos hcbench.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
# shellcheck source=../../scripts/lib/env.sh
. "$root/scripts/lib/env.sh"
where=${1:-}
label=${2:-$where}
arm=${BERINGIA_WIN_RUN:+$BERINGIA_WIN_RUN/armed}
rd=
if [ -n "$arm" ] && [ -f "$arm" ]; then rd=$(sed -n 's/^run_dir_wsl=//p' "$arm"); fi
out=${BERINGIA_PERF_OUT:-${rd:+$rd/perf}}
# shellcheck disable=SC2206	# arguments, split on purpose
args=(${BERINGIA_HCBENCH_ARGS:-})
case $where in
linux)
	bin=${BERINGIA_HCBENCH_OUT:-$BERINGIA_BUILD/target/release}/hcbench
	if [ ! -x "$bin" ]; then
		(cd "$root" && cargo xtask build --release -p beringia-guest-probes --bin hcbench)
		if [ -n "${BERINGIA_HCBENCH_OUT:-}" ]; then
			mkdir -p "$BERINGIA_HCBENCH_OUT"
			cp "$BERINGIA_BUILD/target/release/hcbench" "$bin"
		fi
	fi
	# a Linux CPU that runs no hosted CPU: the last online one but one (fbperf takes the last), as chrome-set does
	n=$(getconf _NPROCESSORS_ONLN)
	cpu=$((n - 2))
	result=$(taskset -c "$cpu" "$bin" "${args[@]}")
	what="Linux $(uname -r), CPU $cpu"
	;;
macos)
	result=$("$BERINGIA_CLI" exec -n /usr/local/bin/hcbench "${args[@]}")
	what="macOS (hosted, $(sed -n 's/^ncpus=//p' "${rd:-/nonexistent}/meta.txt" 2> /dev/null || echo "?") CPUs)"
	;;
*) die "usage: $0 linux|macos [LABEL]" ;;
esac
report=$(printf '%s %s: %s\n%s\n' "$(date +%FT%T)" "$label" "$what" "$(sed 's/^/  /' <<< "$result")")
echo "$report"
if [ -n "$out" ]; then
	mkdir -p "$out"
	echo "$report" >> "$out/hcbench.txt"
fi
