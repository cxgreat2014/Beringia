# SPDX-License-Identifier: GPL-2.0-or-later
# shellcheck shell=bash
# xnulinux (github.com/AFK-surf/xnulinux, GPL-2.0-or-later) at the commit gpu/dxg pins, for its gpu/xnu-m2v-remote:
# all three consumers use the same patched checkout: test-m2v-remote.sh builds the TCP server and Linux client,
# build-remote-client.sh copies the macOS sources, and `cargo xtask gpud` builds beringia-gpud and its loopback client. Fetched
# (a 4 MB tree at depth 1) into $BERINGIA_WORK/gpu/dzn/xnulinux, never committed. Source after env.sh, then fetch.
xnulinux=$BERINGIA_WORK/gpu/dzn/xnulinux
xnulinux_commit=4a9ff2df47e2b7cc7305e366b17efa377bc348d9   # gpu/xnu-m2v-remote last changed in 0d79856
xnulinux_patches=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../patches/xnulinux" && pwd)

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
	# A patch-set hash is more reliable than reverse-checking an earlier patch after later patches changed its context.
	# Only these generated-build sources are reset on a patch-set change; the real work tree is never touched.
	patch_set_id=$(cd "$xnulinux_patches" && sha256sum ./*.patch | sha256sum)
	patch_set_id=${patch_set_id%% *}
	patch_state=$xnulinux/.beringia-patch-set
	if [ ! -f "$patch_state" ] || [ "$(<"$patch_state")" != "$patch_set_id" ]; then
		git -C "$xnulinux" checkout -- gpu/xnu-m2v-remote/client.c gpu/xnu-m2v-remote/switch.c \
			gpu/xnu-m2v-remote/server.c gpu/xnu-m2v-remote/gen.py
		for p in "$xnulinux_patches"/*.patch; do
			git -C "$xnulinux" apply --check "$p" && git -C "$xnulinux" apply "$p" ||
				die "$(basename "$p") does not apply cleanly to xnulinux $xnulinux_commit"
		done
		printf '%s\n' "$patch_set_id" > "$patch_state"
	fi
	echo "xnulinux at $xnulinux_commit (Beringia patches applied)"
}
