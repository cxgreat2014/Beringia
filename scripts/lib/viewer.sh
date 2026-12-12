# SPDX-License-Identifier: GPL-2.0-only
# Sourced by the entries that start the live viewer before a boot (tests/acceptance/display-acceptance.sh,
# gpu/dxg/scripts/ws-metal-trial.sh): the boot must never be headless.
#
#   viewer_check ROOT     0 when ROOT/tools/viewer/beringia-viewer can be started as the entries start it; otherwise
#                         prints why, naming the fix, and returns 1
#
# The viewer is built by hand in the tree (make -C tools/viewer, docs/usage.md), not by the artifact builds, so a tree
# can hold one older than its source. Such a binary refuses an option the entries pass (--fps, 2026-12-08: it prints its
# usage and exits at once), and the entries start the viewer in the background while the boot goes on: without this
# check the run boots with no window and nobody notices until its evidence is read.
viewer_check() {
	local dir=$1/tools/viewer
	local bin=$dir/beringia-viewer fix="build it as the tree's owner: make -C $dir"

	if [ ! -x "$bin" ]; then
		echo "no $bin: $fix"
		return 1
	fi
	# make -q: 0 when the binary is up to date with the sources the Makefile names, 1 when it is older than one
	if command -v make > /dev/null && ! make -q -s -C "$dir" beringia-viewer > /dev/null 2>&1; then
		echo "$bin is older than its sources (or they cannot be checked): $fix"
		return 1
	fi
	# its usage line (--help exits 2: no pipe, which pipefail in the entries would fail on that status)
	case $("$bin" --help 2>&1) in
	*"[--fps]"*) ;;
	*)
		echo "$bin takes no --fps (built before 2026-12-08): $fix"
		return 1
		;;
	esac
	return 0
}
