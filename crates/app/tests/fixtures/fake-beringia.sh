#!/bin/sh
# Stands in for `beringia` in tests/wsl.rs: prints what the real command printed (the fixtures beside it).
d=$(dirname "$0")
case "$1" in
start) cat "$d/start_ok.jsonl" ;;
status) cat "$d/status_running.json" ;;
doctor) cat "$d/doctor.json" ;;
stop) echo '{"state": "stopped", "run_id": "", "instance": 0}' ;;
*) echo "fake-beringia: $*" >&2; exit 2 ;;
esac
