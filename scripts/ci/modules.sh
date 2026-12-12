#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# CI: the host and loader modules of both instances, and the test modules (tests/*/kmod), built with W=1 against the
# WSL2 kernel's tree, with every symbol they use checked by modpost.
#
#   scripts/ci/modules.sh [KDIR]
#
# KDIR: a prepared kernel tree. Without it the script prepares one in $BERINGIA_WORK/ci/wsl-kernel, the way
# scripts/host/wsl-kernel.sh does on a WSL machine, minus what CI cannot have:
# - microsoft/WSL2-Linux-Kernel at BERINGIA_WSL_KERNEL_TAG (default linux-msft-wsl-6.18.58.1, the kernel the
#   repository is developed on), depth 1;
# - its own Microsoft/config-wsl (CI has no running WSL kernel's /proc/config.gz), plus scripts/ci/wsl-kernel.config:
#   KALLSYMS_ALL, as wsl-kernel.sh adds, and the options the development machine's kernel has beyond config-wsl (CMA:
#   native/linux/host/mem.c's ram= path compiles in only with it);
# - debug information off: it adds -g and BTF to the kernel and nothing to what the modules compile against;
# - vmlinux built once, for its symbols (vmlinux.symvers as Module.symvers: modpost then fails on a symbol the kernel
#   does not export), then the objects and sources dropped, so that what is left is a tree for out-of-tree builds only
#   (CI caches it).
# A warning other than objtool's fails the build (the world switch is not objtool-validated on purpose: native/linux/host/Kbuild).
# It cleans each module directory first, so that every file is compiled with W=1: run it on a copy, not on a run tree.
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"
root=$BERINGIA_ROOT
tag=${BERINGIA_WSL_KERNEL_TAG:-linux-msft-wsl-6.18.58.1}
kdir=${1:-}
jobs=${BERINGIA_JOBS:-$(nproc)}

prepare() {   # prepare DIR
	local d=$1
	log "WSL2 kernel $tag in $d"
	rm -rf "$d"
	mkdir -p "$(dirname "$d")"
	local try
	for try in 1 2 3 4; do      # a large pack over a flaky link: retry, as gpu/cpu-metal/scripts/fetch-sources.sh does
		git clone -q --depth 1 --branch "$tag" https://github.com/microsoft/WSL2-Linux-Kernel.git "$d" && break
		rm -rf "$d"
		[ "$try" = 4 ] && die "cloning microsoft/WSL2-Linux-Kernel $tag failed"
		sleep $((try * 10))
	done
	cd "$d"
	cp Microsoft/config-wsl .config
	scripts/kconfig/merge_config.sh -m .config "$root/scripts/ci/wsl-kernel.config" > /dev/null
	scripts/config -d DEBUG_INFO -d DEBUG_INFO_DWARF_TOOLCHAIN_DEFAULT -e DEBUG_INFO_NONE -d DEBUG_INFO_BTF
	make -s LOCALVERSION= olddefconfig
	# every option of the fragment must have survived olddefconfig (a dependency missing would drop it silently)
	grep -E '^CONFIG_' "$root/scripts/ci/wsl-kernel.config" | while read -r line; do
		grep -qxF "$line" .config || die "the fragment's $line did not take"
	done
	log "building vmlinux for its symbols ($jobs jobs)"
	make -s -j"$jobs" LOCALVERSION= vmlinux modules_prepare > "$d.build.log" 2>&1 || {
		tail -20 "$d.build.log"
		die "the kernel did not build ($d.build.log)"
	}
	cp vmlinux.symvers Module.symvers
	# a tree for out-of-tree modules: headers, Makefiles, the configuration, the built scripts and objtool
	find . -path ./scripts -prune -o -path ./tools -prune -o \( -name '*.o' -o -name '*.a' -o -name '*.c' -o -name '*.S' \
		-o -name '.*.cmd' -o -name '*.ko' \) -type f -print0 | xargs -0 rm -f
	rm -rf .git vmlinux vmlinux.o .tmp_vmlinux* Documentation
	cd - > /dev/null
	log "prepared: $(du -sh "$d" | cut -f1)"
}
if [ -z "$kdir" ]; then
	kdir=$BERINGIA_WORK/ci/wsl-kernel
	[ -f "$kdir/Module.symvers" ] && [ -f "$kdir/.ci-tag" ] && [ "$(cat "$kdir/.ci-tag")" = "$tag" ] || {
		prepare "$kdir"
		echo "$tag" > "$kdir/.ci-tag"
	}
fi
[ -f "$kdir/Module.symvers" ] || die "no $kdir/Module.symvers: not a prepared kernel tree"
log "modules against $kdir ($(make -s -C "$kdir" LOCALVERSION= kernelrelease 2> /dev/null))"

fails=0
build() {   # build NAME DIR [MAKE-ARGS...]: make with W=1; any warning but objtool's fails
	local name=$1 dir=$2 logf w
	shift 2
	logf=$(mktemp)
	make -C "$dir" clean > /dev/null 2>&1 || true
	if ! make -C "$dir" KDIR="$kdir" W=1 "$@" > "$logf" 2>&1; then
		echo "FAIL $name: the build failed"
		grep -E 'error|Error|undefined' "$logf" | head -20
		fails=$((fails + 1))
	elif w=$(grep -E 'warning:' "$logf" | grep -v 'objtool:') && [ -n "$w" ]; then
		echo "FAIL $name: $(echo "$w" | wc -l) warnings"
		echo "$w" | head -20
		fails=$((fails + 1))
	else
		echo "PASS $name: $(cd "$dir" && find . -name '*.ko' | sort | tr '\n' ' ')($(grep -c 'objtool:' "$logf") objtool lines)"
	fi
	rm -f "$logf"
}
build host "$root/native/linux/host"
build loader "$root/native/linux/loader"
for k in "$root"/tests/*/kmod; do
	[ -d "$k" ] || continue
	build "${k#"$root"/}" "$k"
done
echo "$fails failed"
exit "$fails"
