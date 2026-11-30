#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Build the Microsoft WSL2 kernel at the running version and configuration (plus KALLSYMS_ALL), so that Beringia's
# modules can be built against a tree with a matching Module.symvers and the resulting bzImage can be booted.
#   scripts/host/wsl-kernel.sh            -> $LINUX_KDIR (default $BERINGIA_WORK/src/wsl-kernel) and its bzImage
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"

kdir=${LINUX_KDIR_SRC:-$BERINGIA_WORK/src/wsl-kernel}
ver=$(uname -r)
tag=linux-msft-wsl-${ver%-microsoft-standard-WSL2}
case "$ver" in *microsoft-standard-WSL2*) ;; *) die "not a WSL2 kernel ($ver)";; esac
if [ ! -d "$kdir/.git" ]; then
	log "cloning microsoft/WSL2-Linux-Kernel $tag"
	git clone -q --depth 1 --branch "$tag" https://github.com/microsoft/WSL2-Linux-Kernel.git "$kdir"
fi
cd "$kdir"
# The running configuration exactly, plus KALLSYMS_ALL (Beringia's own kernel has it already). Nothing else may change:
# options such as DEBUG_INFO_BTF_MODULES change the layout of struct module, and the running kernel then refuses every
# module built here (".gnu.linkonce.this_module section size must match the kernel's built struct module size").
# BTF needs pahole (Debian/Ubuntu: dwarves).
zcat /proc/config.gz > .config
scripts/config -e KALLSYMS_ALL
make LOCALVERSION= olddefconfig > /dev/null
cfg() { grep -E '^CONFIG_' | grep -v '^CONFIG_KALLSYMS_ALL=' | sort; }
changed=$(diff <(zcat /proc/config.gz | cfg) <(cfg < .config) | grep -E '^[<>]' || true)
if [ -n "$changed" ]; then
	# What the toolchain reports about itself (its versions, CC_HAS_*, AS_*, TOOLS_SUPPORT_*, ...) may differ with
	# another gcc, binutils, pahole or rustc. Anything else, such as CC_OPTIMIZE_FOR_SIZE, DEBUG_INFO_BTF or RUST, is
	# a difference in what is built.
	toolchain='CONFIG_([A-Z0-9_]*VERSION(_TEXT)?|(CC|LD)_(HAS|CAN|IS)_[A-Z0-9_]+|(AS|GCC|CLANG|RUSTC|BINDGEN|PAHOLE)_[A-Z0-9_]+|TOOLS_SUPPORT_[A-Z0-9_]+|RUST_IS_AVAILABLE)='
	echo "$changed" | grep -v -E "^[<>] $toolchain" >&2 &&
		die "the configuration differs from the running kernel's (above; is pahole installed for BTF?)"
	echo "warning: only what the toolchain reports about itself differs from the running kernel's configuration:" >&2
	echo "$changed" >&2
fi
# LOCALVERSION set but empty: scripts/setlocalversion does not recognise the linux-msft-wsl-* tag and would append
# "+", and the modules' vermagic must name the running kernel's release exactly.
log "building (this takes a while)"
make -j"$BERINGIA_JOBS" LOCALVERSION= bzImage modules > "$BERINGIA_WORK/wsl-kernel-build.log" 2>&1 || die "build failed ($BERINGIA_WORK/wsl-kernel-build.log)"
rel=$(make -s LOCALVERSION= kernelrelease)
[ "$rel" = "$ver" ] || die "the tree's release is $rel, the running kernel's $ver: modules built against it will not load"
log "done: $kdir/arch/x86/boot/bzImage ($rel)"
echo "Copy it to Windows (e.g. C:\\Users\\<you>\\wsl-x86\\bzImage), point .wslconfig at it (docs/setup/wsl2.md),"
echo "and set LINUX_KDIR=$kdir in local.env."
