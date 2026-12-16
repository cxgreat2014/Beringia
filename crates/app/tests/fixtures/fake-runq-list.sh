#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Stands in for r0's runq-list.py in tests/wsl.rs: prints what it printed (runq-list.json beside it).
cat "$(dirname "$0")/runq-list.json"
