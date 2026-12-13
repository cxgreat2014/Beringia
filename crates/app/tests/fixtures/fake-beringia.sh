#!/bin/sh
# Stands in for `beringia` in tests/wsl.rs: prints what the real command printed (the fixtures beside it).
d=$(dirname "$0")
case "$1" in
start) cat "$d/start_ok.jsonl" ;;
status) cat "$d/status_running.json" ;;
doctor) cat "$d/doctor.json" ;;
stats) printf '%s\n' '{"cpu_user": 14.0, "cpu_system": 9.0, "cores": [], "mem_used": 5120000000, "pressure": "normal"}' '{"cpu_user": 15.0, "cpu_system": 8.0, "cores": []}' ;;
logs) echo '{"run_id": "20261214-040000", "line": "loginwindow login complete"}' ;;
config) [ "$2 $3" = "get dev.queue" ] && echo "$d/fake-runq-list.py" ;;
stop) echo '{"state": "stopped", "run_id": "", "instance": 0}' ;;
*) echo "fake-beringia: $*" >&2; exit 2 ;;
esac
