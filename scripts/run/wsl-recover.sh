#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Restart a wedged WSL2 VM from Windows-side tooling (Git Bash): the one restart path, scripts/run/wsl-restart.ps1, as
# scripts/run/install-watchdog.ps1 installs it, with -Force (`wsl --shutdown --force`: plain `wsl --shutdown` waits for
# the instance and can block forever when the guest kernel is stuck). It rotates the console log between the shutdown
# and the start. Not from inside the distribution it restarts: the shutdown would end this shell before the start.
set -u
exec powershell.exe -NoProfile -ExecutionPolicy Bypass \
	-File "${USERPROFILE:?run this from Windows (Git Bash): USERPROFILE is not set}\\xnu-work\\beringia-wsl-restart.ps1" \
	-Force -Reason wsl-recover.sh "$@"
