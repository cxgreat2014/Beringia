#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The WSL side of .github/workflows/wsl-probe.yml, run as root in the runner's WSL distribution:
#   scripts/ci/wsl-probe.sh kernel     the build tools, Rust, a copy of the tree in ext4 (/root/src/beringia), the
#                                      beringia program, and the running WSL kernel's tree (scripts/host/wsl-kernel.sh)
#   scripts/ci/wsl-probe.sh selftest   beringia selftest (it builds the host module against that tree first)
# A file rather than text on wsl's command line: that text reaches bash with Windows line ends.
set -euo pipefail
src=$(cd "$(dirname "$0")/../.." && pwd)
export BERINGIA_WORK=/root/bw
case ${1:-} in
kernel)
	export DEBIAN_FRONTEND=noninteractive
	pkgs=(build-essential bc bison flex libelf-dev libssl-dev cpio dwarves git curl kmod)
	# a mirror between two updates answers 404 for a package the index names: update and try once more
	apt-get update -qq
	apt-get install -y -qq "${pkgs[@]}" > /dev/null || { apt-get update -qq && apt-get install -y -qq "${pkgs[@]}" > /dev/null; }
	curl -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal > /dev/null
	mkdir -p /root/src
	cp -a "$src" /root/src/beringia
	cd /root/src/beringia
	# shellcheck source=/dev/null
	. /root/.cargo/env
	cargo build --locked -q -p beringia
	nproc
	free -g
	uname -r
	time scripts/host/wsl-kernel.sh
	;;
selftest)
	cd /root/src/beringia
	export LINUX_KDIR=$BERINGIA_WORK/src/wsl-kernel
	target/debug/beringia selftest 10 1
	;;
*)
	echo "usage: $0 kernel|selftest" >&2
	exit 2
	;;
esac
