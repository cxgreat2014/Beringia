#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Runs inside the hosted macOS, installed as a LaunchDaemon by tools/disk/probe-daemon.py: after DELAY seconds, the
# twenty processes using the most CPU, COUNT samples INTERVAL seconds apart, into the probe's log (/var/tmp/LABEL.log).
# It tells which processes keep the hosted CPUs busy while tools/perf/fbperf measures from Linux.
#
#   macos-top.sh [DELAY [COUNT [INTERVAL]]]          default 240 30 4
#   BERINGIA_CHROME_EXTRA_PATCH='python3 -I tools/disk/probe-daemon.py org.beringia.top tools/perf/macos-top.sh "$MNT"'
#   tools/debug/run-files.sh RUN_ID /var/tmp/org.beringia.top.log     (after the run)
sleep "${1:-240}"
exec /usr/bin/top -l "${2:-30}" -s "${3:-4}" -n 20 -o cpu -stats pid,command,cpu,time,threads,state
