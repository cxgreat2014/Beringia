#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Every source file must name its license (see LICENSE). Files without a comment syntax are exempt: binary and empty
# files (their licenses are in NOTICE.md), the tests' input files read byte for byte, and license texts.
set -euo pipefail
cd "$(dirname "$0")/.."
bad=0
while IFS= read -r f; do
	case "$f" in
	LICENSES/*|LICENSE|*-OFL.txt|*.patch|*.json|*.plist|*Cargo.lock|series|.gitignore|.editorconfig|*/series|README.md|ROADMAP.md|NOTICE.md|CONTRIBUTING.md|*/README.md|tests/results/*) continue ;;
	*/tests/fixtures/*.sh | */tests/fixtures/*.py) ;;
	*/tests/fixtures/*) continue ;;
	esac
	grep -Iq . "$f" || continue # binary or empty
	# not grep -q: it would stop reading at the match, and head, killed writing a long line, fail the pipe
	if ! head -n 5 "$f" | grep 'SPDX-License-Identifier:' > /dev/null; then
		echo "missing SPDX-License-Identifier: $f"
		bad=1
	fi
done < <(git ls-files)
exit $bad
