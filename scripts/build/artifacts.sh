#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The single artifact build entrypoint. Sources the machine environment, then
# runs the registry-driven builder:
#
#   scripts/build/artifacts.sh --list
#   scripts/build/artifacts.sh --gate display-acceptance
#   scripts/build/artifacts.sh gpud winview
#   scripts/build/artifacts.sh --gate display-acceptance --dry-run
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/scripts/lib/env.sh"
exec python3 -I "$root/tools/build/build_artifacts.py" "$@"
