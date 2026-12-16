#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# A distribution without beringia, as wsl.exe answers for it: bash's "command not found".
echo "/bin/bash: line 1: beringia: command not found" >&2
exit 127
