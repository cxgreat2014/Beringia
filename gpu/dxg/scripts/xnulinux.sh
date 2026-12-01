# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck shell=bash
# xnulinux (github.com/AFK-surf/xnulinux, GPL-2.0-or-later) at the commit gpu/dxg pins, for its gpu/xnu-m2v-remote:
# test-m2v-remote.sh builds the server and the Linux client in the checkout, build-remote-client.sh the macOS client
# from a copy. Fetched (a 4 MB tree at depth 1) into $BERINGIA_WORK/gpu/dzn/xnulinux, never committed. Source it after
# scripts/lib/env.sh, then call fetch_xnulinux.
xnulinux=$BERINGIA_WORK/gpu/dzn/xnulinux
xnulinux_commit=4a9ff2df47e2b7cc7305e366b17efa377bc348d9   # gpu/xnu-m2v-remote last changed in 0d79856

# The checkout at the pinned commit, fetched again if it is anything else; the remote, and gpu/xnu-drm's header that
# client.c includes
fetch_xnulinux() {
	if [ "$(git -C "$xnulinux" rev-parse -q --verify HEAD 2> /dev/null)" != "$xnulinux_commit" ]; then
		rm -rf "$xnulinux"
		git init -q "$xnulinux"
		git -C "$xnulinux" remote add origin https://github.com/AFK-surf/xnulinux.git
		for try in 1 2 3 4; do
			git -C "$xnulinux" fetch -q --depth 1 origin "$xnulinux_commit" && break
			[ "$try" = 4 ] && die "fetching xnulinux $xnulinux_commit failed"
			sleep $((try * 5))
		done
		git -C "$xnulinux" checkout -q "$xnulinux_commit"
	fi
	echo "xnulinux at $xnulinux_commit"
}
