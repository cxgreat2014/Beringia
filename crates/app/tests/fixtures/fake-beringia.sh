#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Stands in for `beringia` in tests/wsl.rs: prints what the real command printed (the fixtures beside it).
d=$(dirname "$0")
case "$1" in
start) cat "$d/start_ok.jsonl" ;;
status) cat "$d/status_running.json" ;;
doctor) cat "$d/doctor.json" ;;
stats) printf '%s\n' '{"cpu_user": 14.0, "cpu_system": 9.0, "cores": [], "mem_used": 5120000000, "pressure": "normal"}' '{"cpu_user": 15.0, "cpu_system": 8.0, "cores": []}' ;;
logs) echo '{"run_id": "20261214-040000", "line": "loginwindow login complete"}' ;;
config)
	case "$2" in
	get) [ "$3" = dev.queue ] && echo "$d/fake-runq-list.sh" ;;
	show) cat "$d/config-show.json" ;;
	limits) echo '{"carve_gib": 8, "linux_cpus": 20}' ;;
	# what was set, for the test that sent it (this script's parent is the test process)
	set) echo "$3=$4" >> "${TMPDIR:-/tmp}/fake-beringia-set-$PPID.log" ;;
	esac ;;
exec) [ "$*" = "exec -n -- /usr/bin/sw_vers" ] && printf 'ProductName:\t\tmacOS\nProductVersion:\t\t26.5.1\nBuildVersion:\t\t25F80\n' ;;
setup)
	if [ "$3" = --only ]; then
		echo "noise" >&2
		echo "sudo: a password is required" >&2
		exit 1
	fi
	echo "{\"step\": \"runtime.link\", \"state\": \"running\", \"progress\": 0.0, \"message\": \"starting runtime.link $4 $6\"}"
	echo 'make: not a JSON line'
	echo '{"step": "runtime.link", "state": "done", "progress": 1.0, "message": "runtime.link complete"}'
	echo '{"step": "image.prepare", "state": "done", "progress": 1.0, "message": "image.prepare complete"}'
	;;
stop) echo '{"state": "stopped", "run_id": "", "instance": 0}' ;;
*) echo "fake-beringia: $*" >&2; exit 2 ;;
esac
