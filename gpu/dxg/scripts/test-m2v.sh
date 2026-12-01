#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# Run metal2vulkan's own tests on dzn (build-dzn.sh) on Linux, and the same on Ubuntu's lavapipe for comparison.
# The tree is a copy of $BERINGIA_WORK/gpu/src/metal2vulkan (fetch-sources.sh's pin, with
# gpu/cpu-metal/patches/metal2vulkan applied) in $BERINGIA_WORK/gpu/dzn/metal2vulkan: the tree the CPU Metal build
# uses is only read. Rust is rustup's, with RUSTUP_HOME and CARGO_HOME under $BERINGIA_WORK/gpu/dzn/rust: the dated
# nightly the tree's rust-toolchain.toml names (its .cargo/config.toml takes -Z flags) and cargo-nextest. The tree
# keeps no Cargo.lock; gpu/dxg/metal2vulkan.Cargo.lock is the one these runs resolved.
#
#   test-m2v.sh setup            rustup, the nightly, cargo-nextest, the copy (network: static.rust-lang.org,
#                                index.crates.io, github.com; ALL_PROXY/HTTPS_PROXY and CARGO_HTTP_PROXY are honoured)
#   test-m2v.sh examples         the runtime's five documented examples, on dzn and on lavapipe
#   test-m2v.sh lane [OPTIONS]   the --cfg m2v_gpu device lane on dzn (scripts/device-lane/device-lane --profile debug;
#                                OPTIONS go to it, e.g. --list-only or --filter EXPR)
#   test-m2v.sh conformance      the conformance suite's replay against its committed Metal recordings: --gpu on dzn,
#                                --cpu on lavapipe
#   test-m2v.sh all              setup, examples, lane, conformance
# Output: $BERINGIA_WORK/gpu/dzn/results/.
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
here=$(cd "$(dirname "$0")/.." && pwd)
gpu=$BERINGIA_WORK/gpu
dzn=$gpu/dzn
src=$gpu/src/metal2vulkan
tree=$dzn/metal2vulkan
results=$dzn/results
rustup_version=1.29.3
rustup_sha256=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55   # x86_64-unknown-linux-gnu rustup-init
nextest_version=0.9.152
nextest_sha256=d039b43c3e0958441b6ad0a39c8884d018b3d2e8fb9928f209074b1100b5e17a   # x86_64-unknown-linux-gnu.tar.gz
dzn_icd=$dzn/dzn_icd.json
# Ubuntu's mesa-vulkan-drivers names it lvp_icd.json, Mesa's own install lvp_icd.x86_64.json
lvp_icd=${LVP_ICD:-}
for f in /usr/share/vulkan/icd.d/lvp_icd.json /usr/share/vulkan/icd.d/lvp_icd.x86_64.json; do
	[ -n "$lvp_icd" ] || [ ! -f "$f" ] || lvp_icd=$f
done
export RUSTUP_HOME=$dzn/rust/rustup CARGO_HOME=$dzn/rust/cargo
export PATH=$CARGO_HOME/bin:$PATH
if [ -d /usr/lib/llvm-21/bin ]; then export PATH=/usr/lib/llvm-21/bin:$PATH; fi   # llvm-as, llvm-dis (.ll fixtures)
# Mesa's shader cache under $BERINGIA_WORK, not ~/.cache
export MESA_SHADER_CACHE_DIR=$dzn/cache/mesa
export CARGO_BUILD_JOBS=${BERINGIA_JOBS:-4} CARGO_NET_RETRY=10 RUSTUP_MAX_RETRIES=10 CARGO_TERM_COLOR=never
# The workspace's rustc wrapper (scripts/rustc-wrapper, for kache) is a #!/bin/sh script, and dash leaves out of the
# environment it passes on a variable whose name holds a hyphen: CARGO_BIN_EXE_scratch-holder, without which a
# conformance test does not compile. An empty RUSTC_WRAPPER runs rustc itself (the tree's .cargo/config.toml).
export RUSTC_WRAPPER=
plain=$tree/target/plain
cfg=$tree/target/gpucfg

setup() {
	command -v rsync > /dev/null || die "rsync is missing"
	mkdir -p "$dzn/rust"
	if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
		local url=https://static.rust-lang.org/rustup/archive/$rustup_version/x86_64-unknown-linux-gnu/rustup-init
		curl -fsSL --retry 5 -o "$dzn/rust/rustup-init" "$url"
		echo "$rustup_sha256  $dzn/rust/rustup-init" | sha256sum -c --quiet - ||
			die "rustup-init does not match its pinned checksum (the one static.rust-lang.org published)"
		chmod +x "$dzn/rust/rustup-init"
		"$dzn/rust/rustup-init" -y --no-modify-path --default-toolchain none --profile minimal
	fi
	[ -d "$src" ] || die "run gpu/cpu-metal/scripts/fetch-sources.sh first"
	mkdir -p "$tree"
	rsync -a --delete --exclude /target --exclude /Cargo.lock "$src/" "$tree/"
	cp "$here/metal2vulkan.Cargo.lock" "$tree/Cargo.lock"   # the pinned crates; the builds below take --locked
	(cd "$tree" && rustup toolchain install)   # the nightly rust-toolchain.toml names
	local have url
	have=$(cargo-nextest nextest --version 2> /dev/null | sed -n '1s/^cargo-nextest \([^ ]*\).*/\1/p')
	if [ "$have" != "$nextest_version" ]; then
		# the release publishes no checksum: this is the one these runs used
		url=https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-$nextest_version
		curl -fsSL --retry 5 -o "$dzn/rust/nextest.tar.gz" \
			"$url/cargo-nextest-$nextest_version-x86_64-unknown-linux-gnu.tar.gz"
		echo "$nextest_sha256  $dzn/rust/nextest.tar.gz" | sha256sum -c --quiet - ||
			die "cargo-nextest $nextest_version does not match its pinned checksum"
		tar -xzf "$dzn/rust/nextest.tar.gz" -C "$CARGO_HOME/bin"
	fi
	(cd "$tree" && rustc --version && cargo nextest --version | sed -n 1p &&
		git log -1 --format='metal2vulkan %h %s' && git status --short)
}

need_tree() {
	[ -f "$tree/rust-toolchain.toml" ] || die "run $0 setup first"
	[ -f "$dzn_icd" ] || die "run gpu/dxg/scripts/build-dzn.sh first"
}
need_lvp() {
	[ -f "$lvp_icd" ] || die "no lavapipe ICD manifest (Debian/Ubuntu: mesa-vulkan-drivers; or set LVP_ICD)"
}
# Without llvm-as the conformance cases assemble nothing and pass vacuously, so it is required.
need_llvm_as() {
	command -v llvm-as > /dev/null || die "llvm-as is missing (Debian/Ubuntu: llvm-21)"
}
# The lane's runner calls cargo itself, without --locked: say so if it changed the pinned lock file.
lock_unchanged() {
	cmp -s "$here/metal2vulkan.Cargo.lock" "$tree/Cargo.lock" ||
		log "warning: cargo changed $tree/Cargo.lock from gpu/dxg/metal2vulkan.Cargo.lock"
}

examples() {
	need_tree
	need_lvp
	local out=$results/examples icd file example t0 rc
	mkdir -p "$out"
	(cd "$tree" && CARGO_TARGET_DIR=$plain cargo build --locked -p metal2vulkan-runtime --examples)
	: > "$out/summary.txt"
	for icd in dzn lvp; do
		[ "$icd" = dzn ] && file=$dzn_icd || file=$lvp_icd
		for example in compute_dispatch render_to_texture indirect_command_buffer heap_placement adopted_buffer; do
			t0=$(date +%s%N)
			rc=0
			(cd "$tree" && VK_DRIVER_FILES=$file timeout 180 "$plain/debug/examples/$example") \
				> "$out/$icd-$example.log" 2>&1 || rc=$?
			printf '%-3s %-23s exit %-3s %5d ms  %s\n' "$icd" "$example" "$rc" $((($(date +%s%N) - t0) / 1000000)) \
				"$(tail -1 "$out/$icd-$example.log" | cut -c1-110)" | tee -a "$out/summary.txt"
		done
	done
}

lane() {
	need_tree
	need_llvm_as
	local rc=0
	(cd "$tree" && VK_DRIVER_FILES=$dzn_icd nice -n 10 bash scripts/device-lane/device-lane --profile debug \
		--cfg-target "$cfg" --plain-target "$plain" --out "$results/lane-dzn" "$@") || rc=$?
	lock_unchanged
	return $rc
}

# Each case in a process of its own: the whole set in one process crashed on dzn (in NVIDIA's D3D12 driver, from
# vkResetCommandPool) and aborted on lavapipe, each some hundred cases in. A case's verdict is its row of the
# replay's matrix; the exit status also counts known-gaps.tsv rows, which name other venues.
conformance() {
	need_tree
	need_lvp
	need_llvm_as
	local venue out c rc t0
	(cd "$tree" && CARGO_TARGET_DIR=$plain cargo build --locked -p metal2vulkan-conformance --bin conformance)
	for venue in dzn lvp; do
		out=$results/conformance-$venue-cases
		mkdir -p "$out"
		(cd "$tree" && "$plain/debug/conformance" cases) | awk '{print $1}' > "$out/cases.txt"
		: > "$out/summary.tsv"
		while read -r c; do
			t0=$(date +%s%N)
			rc=0
			if [ "$venue" = dzn ]; then
				(cd "$tree" && VK_DRIVER_FILES=$dzn_icd timeout 600 "$plain/debug/conformance" replay --gpu "$c") \
					< /dev/null > "$out/$c.txt" 2>&1 || rc=$?
			else
				(cd "$tree" && VK_DRIVER_FILES=$lvp_icd LP_NUM_THREADS=1 timeout 600 \
					"$plain/debug/conformance" replay --cpu "$c") < /dev/null > "$out/$c.txt" 2>&1 || rc=$?
			fi
			printf '%s\t%s\t%s\t%d\n' "$c" "$rc" \
				"$(awk -v c="$c" '/^matrix$/ {m = 1; next} m && $1 == c {print $2; exit}' "$out/$c.txt")" \
				$((($(date +%s%N) - t0) / 1000000)) >> "$out/summary.tsv"
		done < "$out/cases.txt"
		log "conformance replay on $venue: $(wc -l < "$out/summary.tsv") cases; verdicts:"
		awk -F'\t' '{print ($3 == "" ? "none (exit " $2 ")" : $3)}' "$out/summary.tsv" | sort | uniq -c
	done
}

case ${1:-} in
setup) setup ;;
examples) examples ;;
lane) shift; lane "$@" ;;
conformance) conformance ;;
all) setup; examples; lane || true; conformance ;;
*) die "usage: $0 setup|examples|lane [device-lane options]|conformance|all" ;;
esac
