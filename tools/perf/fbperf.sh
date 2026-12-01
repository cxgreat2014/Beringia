#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Run tools/perf/fbperf with its results in the current run's directory (<run dir>/perf/perf.txt and perf.jsonl), so
# that it also works as an experiment action:
#
#   scripts/run/experiment.sh ... --do "300:tools/perf/fbperf.sh rate --seconds 10 --label idle"
#   sudo tools/perf/fbperf.sh latency --count 40 move:1600,540 move:1660,620
#
# The run directory is the armed run's ($BERINGIA_WIN_DIR/run/armed, the way tests/e2e finds it; with
# BERINGIA_INSTANCE=N instance N's, runN/armed, and fbperf takes that instance's devices); BERINGIA_PERF_OUT names
# another directory for the results. Either way the hosted CPUs come from the armed run's meta.txt, for their
# busy share and so that fbperf keeps off them (without a run it uses the last Linux CPU). Run as root:
# /dev/beringia-fb and /dev/beringia-input are root-only. Build the tool first, as the tree's owner: make -C tools/perf
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=../../scripts/lib/env.sh
. "$here/../../scripts/lib/env.sh"
bin=$here/fbperf
[ -x "$bin" ] || die "no $bin: build it first (make -C tools/perf, as the tree's owner)"
rd=
arm=${BERINGIA_WIN_RUN:+$BERINGIA_WIN_RUN/armed}
if [ -n "$arm" ] && [ -f "$arm" ]; then
	rd=$(sed -n 's/^run_dir_wsl=//p' "$arm")
	[ -n "$rd" ] && [ -d "$rd" ] || rd=
fi
out=${BERINGIA_PERF_OUT:-${rd:+$rd/perf}}
args=()
if [ -n "$out" ]; then args=(--out "$out"); else log "no armed run and no BERINGIA_PERF_OUT: results to the terminal only"; fi
# the Linux CPUs that run the hosted CPUs (boot.sh records them), for their busy share
if [ -n "$rd" ] && [ -f "$rd/meta.txt" ]; then
	first=$(sed -n 's/^linux_cpu=//p' "$rd/meta.txt") count=$(sed -n 's/^ncpus=//p' "$rd/meta.txt")
	if [ -n "$first" ] && [ -n "$count" ]; then args+=(--hosted "$first-$((first + count - 1))"); fi
fi
exec "$bin" "${args[@]}" "$@"
