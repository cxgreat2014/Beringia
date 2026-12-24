#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Stateful fake beringia CLI for GUI power-cycle E2E tests (Start -> Restart -> Shutdown).
set -euo pipefail

STATE_DIR="${BERINGIA_FAKE_POWER_DIR:?missing BERINGIA_FAKE_POWER_DIR}"
STATE_FILE="$STATE_DIR/state"
SEQ_FILE="$STATE_DIR/seq"
LOG_FILE="$STATE_DIR/calls.log"
mkdir -p "$STATE_DIR"
[ -f "$STATE_FILE" ] || printf 'stopped\n' > "$STATE_FILE"
[ -f "$SEQ_FILE" ] || printf '0\n' > "$SEQ_FILE"

cmd="${1:-}"
shift || true

case "$cmd" in
  status)
    st="$(cat "$STATE_FILE")"
    seq="$(cat "$SEQ_FILE")"
    if [ "$st" = "running" ]; then
      printf '{"state":"running","run_id":"20261224-01000%s"}\n' "$seq"
    else
      printf '{"state":"stopped","run_id":""}\n'
    fi
    ;;
  doctor)
    printf '[{"id":"wsl","name":"WSL","ok":true,"detail":"ok"}]\n'
    ;;
  config)
    if [ "${1:-}" = "get" ]; then
      printf '\n'
    else
      printf '{}\n'
    fi
    ;;
  start)
    printf 'start\n' >> "$LOG_FILE"
    seq=$(( $(cat "$SEQ_FILE") + 1 ))
    printf '%s\n' "$seq" > "$SEQ_FILE"
    printf 'running\n' > "$STATE_FILE"
    printf '{"run_id":"20261224-01000%s"}\n' "$seq"
    printf '{"phase":"modules","state":"done","t":0.1,"detail":""}\n'
    printf '{"phase":"kernel","state":"done","t":0.2,"detail":""}\n'
    printf '{"phase":"desktop","state":"done","t":0.3,"detail":""}\n'
    ;;
  stop)
    printf 'stop\n' >> "$LOG_FILE"
    printf 'stopped\n' > "$STATE_FILE"
    printf '{"state":"stopped","run_id":""}\n'
    ;;
  exec)
    printf '26.5.1\n25F80\n'
    ;;
  logs|stats)
    exit 0
    ;;
  *)
    exit 0
    ;;
esac
