#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Every shell script in the tree through shellcheck -S error: the ones git tracks and new ones it does not ignore.
#
#   scripts/ci/shellcheck.sh
#
# A file is a shell script by its first line or, without one, by its name (*.sh: a sourced library). POSIX sh scripts
# (#!/bin/sh: what runs inside the hosted macOS, gpu/cpu-metal's compiler drivers) are checked as sh, the rest as bash.
# Symbolic links are skipped (darwin-c++ is darwin-cc).
set -euo pipefail
cd "$(dirname "$0")/../.."
bash=() sh=() lib=()
while IFS= read -r -d '' f; do
	[ -f "$f" ] && [ ! -L "$f" ] || continue
	first=$(head -n 1 "$f" 2> /dev/null || true)
	case $first in
	'#!/bin/sh'* | '#!/usr/bin/env sh'*) sh+=("$f") ;;
	'#!'*bash*) bash+=("$f") ;;
	'#!'*) ;;   # python, perl, ...
	*) case $f in *.sh) lib+=("$f") ;; esac ;;
	esac
done < <(git -c safe.directory='*' ls-files -z --cached --others --exclude-standard)
echo "shellcheck $(shellcheck --version | sed -n 's/^version: //p'): ${#bash[@]} bash, ${#sh[@]} sh, ${#lib[@]} sourced"
rc=0
[ ${#bash[@]} = 0 ] || shellcheck -S error "${bash[@]}" || rc=1
[ ${#sh[@]} = 0 ] || shellcheck -S error -s sh "${sh[@]}" || rc=1
[ ${#lib[@]} = 0 ] || shellcheck -S error -s bash "${lib[@]}" || rc=1
exit "$rc"
