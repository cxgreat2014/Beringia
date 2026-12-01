#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# xnulinux's gpu/xnu-m2v-remote (github.com/AFK-surf/xnulinux, GPL-2.0-or-later) on Linux: the Metal plugin's C
# interface (xnu_m2v.h) sent over TCP to xm2v-server, which makes the calls on the bridge library on this machine's
# Vulkan driver. Its tests t2 and t3 run against the bridge itself (t2-local, t3-local) and through xm2v-server on
# 127.0.0.1 (t2-remote, t3-remote), on dzn and on lavapipe.
# - The bridge is gpu/cpu-metal/src/m2v-bridge (xnulinux's xnu-m2v-bridge, unchanged), built for Linux against the
#   tree test-m2v.sh copies ($BERINGIA_WORK/gpu/dzn/metal2vulkan), with that tree's nightly: run test-m2v.sh setup
#   first.
# - t2 and t3 read t2.metal's library, and Linux has no Metal compiler: gpu/dxg/test/t2/*.ll are its three functions
#   written as AIR by hand, assembled by llvm-as (LLVM 21) and put in a metallib by gpu/dxg/test/mkmetallib
#   (metal2vulkan-devtools' metallib writer).
# - The bridge and mkmetallib build with --locked from gpu/dxg/m2v-bridge.Cargo.lock and test/mkmetallib/Cargo.lock.
# - xm2v-server and Mesa keep their caches under $BERINGIA_WORK/gpu/dzn/cache; t2-local and t3-local write
#   /tmp/m2v-cache, which xnulinux's t2.c and t3.c hard-code.
# Output: $BERINGIA_WORK/gpu/dzn/results/remote/.
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")/.." && pwd)
dzn=$BERINGIA_WORK/gpu/dzn
tree=$dzn/metal2vulkan
xnulinux=$dzn/xnulinux
xnulinux_commit=4a9ff2df47e2b7cc7305e366b17efa377bc348d9   # gpu/xnu-m2v-remote last changed in 0d79856
remote=$xnulinux/gpu/xnu-m2v-remote
results=$dzn/results/remote
loader=${VULKAN_LOADER:-/usr/lib/x86_64-linux-gnu/libvulkan.so.1}
lvp_icd=${LVP_ICD:-}   # as test-m2v.sh
for f in /usr/share/vulkan/icd.d/lvp_icd.json /usr/share/vulkan/icd.d/lvp_icd.x86_64.json; do
	[ -n "$lvp_icd" ] || [ ! -f "$f" ] || lvp_icd=$f
done
port=${XM2V_PORT:-17001}
export RUSTUP_HOME=$dzn/rust/rustup CARGO_HOME=$dzn/rust/cargo
export PATH=$CARGO_HOME/bin:$PATH
if [ -d /usr/lib/llvm-21/bin ]; then export PATH=/usr/lib/llvm-21/bin:$PATH; fi
export MESA_SHADER_CACHE_DIR=$dzn/cache/mesa
export CARGO_BUILD_JOBS=${BERINGIA_JOBS:-4} CARGO_NET_RETRY=10 CARGO_TERM_COLOR=never
[ -f "$tree/rust-toolchain.toml" ] || die "run gpu/dxg/scripts/test-m2v.sh setup first"
[ -f "$dzn/dzn_icd.json" ] || die "run gpu/dxg/scripts/build-dzn.sh first"
[ -f "$lvp_icd" ] || die "no lavapipe ICD manifest (Debian/Ubuntu: mesa-vulkan-drivers; or set LVP_ICD)"
command -v llvm-as > /dev/null || die "llvm-as is missing (Debian/Ubuntu: llvm-21)"
RUSTUP_TOOLCHAIN=$(sed -n 's/^channel = "\(.*\)"/\1/p' "$tree/rust-toolchain.toml")
export RUSTUP_TOOLCHAIN

# xnulinux at the pinned commit (a 4 MB tree at depth 1): the remote, and gpu/xnu-drm's header it includes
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

# The bridge beside the tree (its manifest names ../metal2vulkan), in place of xnulinux's copy of it (the same
# source), where build.sh looks for it
mkdir -p "$dzn/m2v-bridge" "$xnulinux/gpu/xnu-cpu-metal/src"
rsync -a "$here/../cpu-metal/src/m2v-bridge/" "$dzn/m2v-bridge/"
[ -L "$xnulinux/gpu/xnu-cpu-metal/src/xnu-m2v-bridge" ] || rm -rf "$xnulinux/gpu/xnu-cpu-metal/src/xnu-m2v-bridge"
ln -sfn "$dzn/m2v-bridge" "$xnulinux/gpu/xnu-cpu-metal/src/xnu-m2v-bridge"
cp "$here/m2v-bridge.Cargo.lock" "$dzn/m2v-bridge/Cargo.lock"
(cd "$dzn/m2v-bridge" && cargo build --release --locked)
rsync -a "$here/test/mkmetallib/" "$dzn/mkmetallib/"
(cd "$dzn/mkmetallib" && cargo build --release --locked)

cd "$remote"
for f in vecadd vb_vertex vb_fragment; do
	llvm-as -o "$f.bc" "$here/test/t2/$f.ll"
done
"$dzn/mkmetallib/target/release/mkmetallib" t2.metallib \
	vecadd:kernel:vecadd.bc vb_vertex:vertex:vb_vertex.bc vb_fragment:fragment:vb_fragment.bc
bash build.sh server
bash build.sh client
# t3 ends the renderer with pkill -f xm2v-server.t3: a server by that name
ln -sf xm2v-server xm2v-server.t3

mkdir -p "$results"
summary=$results/summary.txt
: > "$summary"
check() {   # check NAME COMMAND...: run, log, record the exit status and the time
	local name=$1 t0 rc=0
	shift
	t0=$(date +%s%N)
	timeout 300 "$@" > "$results/$name.log" 2>&1 || rc=$?
	printf '%-18s exit %-3s %6d ms  %s\n' "$name" "$rc" $((($(date +%s%N) - t0) / 1000000)) \
		"$(grep -E 'as expected|WRONG|FAILED' "$results/$name.log" | tail -1 | cut -c1-100)" | tee -a "$summary"
}
# The server forks a child per connection: stop those too
stop_server() {
	[ -n "$server" ] || return 0
	pkill -P "$server" 2> /dev/null || true
	kill "$server" 2> /dev/null || true
	wait "$server" 2> /dev/null || true
	server=
}
server=
trap stop_server EXIT
mkdir -p "$dzn/cache/m2v"
for icd in dzn lvp; do
	[ "$icd" = dzn ] && file=$dzn/dzn_icd.json || file=$lvp_icd
	check "$icd-t2-local" ./t2-local "$loader" "$file" t2.metallib
	check "$icd-t3-local" ./t3-local "$loader" "$file" t2.metallib
	[ -z "$(ss -Hltn "sport = :$port")" ] || die "something already listens on port $port (set XM2V_PORT)"
	./xm2v-server.t3 "127.0.0.1:$port" "$loader" "$file" "$dzn/cache/m2v" > "$results/$icd-server.log" 2>&1 &
	server=$!
	for _ in $(seq 50); do   # listening once it has logged its port
		grep -q "port $port" "$results/$icd-server.log" && break
		kill -0 "$server" 2> /dev/null || die "xm2v-server exited: $(tail -3 "$results/$icd-server.log")"
		sleep 0.2
	done
	grep -q "port $port" "$results/$icd-server.log" || die "xm2v-server did not start on port $port"
	check "$icd-t2-remote" env XM2V_REMOTE="127.0.0.1:$port" ./t2-remote - - t2.metallib
	# with the server's pid: the renderer dies at the end (part 5)
	check "$icd-t3-remote" env XM2V_REMOTE="127.0.0.1:$port" ./t3-remote - - t2.metallib "$server"
	stop_server
done
log "results in $results"
