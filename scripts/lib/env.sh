# SPDX-License-Identifier: GPL-2.0-only
# shellcheck shell=bash
# Common environment for Beringia's scripts. Source it; do not run it.
#
# Everything Beringia downloads or builds lives under BERINGIA_WORK (default ~/beringia-work), never in the
# repository. Any path below can be overridden from the environment or from a local file, $BERINGIA_ROOT/local.env
# (git-ignored), e.g. to reuse a toolchain that is already built elsewhere. BERINGIA_LOCAL_ENV names another such file;
# set and empty, none is read (the tests: their result must not depend on the machine's own settings).

BERINGIA_ROOT=${BERINGIA_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}
_beringia_local=${BERINGIA_LOCAL_ENV-$BERINGIA_ROOT/local.env}
[ -n "$_beringia_local" ] && [ -f "$_beringia_local" ] && . "$_beringia_local"
unset _beringia_local

# User-facing configuration (~/.config/beringia/config.toml, docs/config.md).
# Only fills variables not already set by the caller or local.env.
# The user's home: the caller's, also when it is root through sudo (`beringia start` from the control panel runs as the
# distribution's user and goes through sudo, which sets HOME to root's): the configuration and BERINGIA_WORK are theirs.
if [ "$(id -u)" = 0 ] && [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != root ]; then
	_beringia_home=$(getent passwd "$SUDO_USER" 2>/dev/null | cut -d: -f6)
fi
: "${_beringia_home:=$HOME}"
_beringia_cfg=${BERINGIA_CONFIG:-$_beringia_home/.config/beringia/config.toml}
if [ -f "$_beringia_cfg" ] && command -v python3 >/dev/null 2>&1; then
	_beringia_cfg_env=$(BERINGIA_CONFIG="$_beringia_cfg" python3 -I "$BERINGIA_ROOT/tools/beringia/beringia" config env 2>/dev/null) || true
	[ -n "$_beringia_cfg_env" ] && eval "$_beringia_cfg_env"
fi
unset _beringia_cfg _beringia_cfg_env

# The machine's hosted CPUs, for a caller, a local.env and a configuration that say nothing: eight, or half of Linux's
# CPUs where that is fewer (the rule of tools/beringia/config.py, default_cpus). The one default: no script has its own.
_beringia_n=$(($(nproc --all) / 2))
[ "$_beringia_n" -le 8 ] || _beringia_n=8
[ "$_beringia_n" -ge 1 ] || _beringia_n=1
: "${BERINGIA_NCPUS:=$_beringia_n}"
unset _beringia_n

: "${BERINGIA_WORK:=$_beringia_home/beringia-work}"
unset _beringia_home
: "${BERINGIA_JOBS:=$(nproc)}"

# Pinned upstreams.
: "${XNU_GIT:=https://github.com/apple-oss-distributions/xnu.git}"
: "${XNU_TAG:=xnu-12377.121.6}"                                  # macOS 26.5.1, build 25F80 (its kernel: xnu-12377.121.6~2)
: "${XNU_COMMIT:=ac9718fb1af618d5ce8678d0dc6e8a58f252216f}"
: "${XNU_PROJECT_VERSION:=12377.121.6}"
: "${XNU_DARWIN_VERSION:=25.5.0}"
: "${MACOS_BUILD:=25F80}"
: "${DROIDVM_GIT:=https://github.com/Droid-VM/macOS-DroidVM}"  # Linux-hosted Darwin toolchain (cctools, MIG, tool shims)
: "${DROIDVM_COMMIT:=524d27b}"
: "${LLVM_BIN:=/usr/lib/llvm-21/bin}"
: "${OPENCORE_GIT:=https://github.com/acidanthera/OpenCorePkg.git}"  # OcAppleKernelLib, the kext linker (tools/kc)
: "${OPENCORE_COMMIT:=ebea824880706ac9faa8ee45604245de62be658b}"
: "${AUDK_GIT:=https://github.com/acidanthera/audk.git}"              # the EDK2 headers OpenCorePkg builds against
: "${AUDK_COMMIT:=dfd5516702b4911f1fc1919a429d637b456df913}"
: "${APFSPROGS_GIT:=https://github.com/eafer/apfsprogs.git}"           # mkapfs and apfsck, for the system image
: "${APFSPROGS_COMMIT:=3721463ba7f539e532907bc1d10ed5b9a97d0449}"      # v0.2.1, + tools/disk/apfsprogs/*.patch
: "${UNIFIEDLOGS_GIT:=https://github.com/mandiant/macos-UnifiedLogs.git}"  # unifiedlog_iterator, for harvest.sh
: "${UNIFIEDLOGS_COMMIT:=8d543d98acdee2ecb6aecdad7044b304f8378ec6}"     # main of 2025 (docs/debugging.md); Apache-2.0

# Layout under BERINGIA_WORK.
: "${BERINGIA_DROIDVM:=$BERINGIA_WORK/deps/macOS-DroidVM}"
: "${BERINGIA_SDK:=$BERINGIA_DROIDVM/toolchains/sdks/MacOSX26.1.sdk}"
: "${BERINGIA_TOOLCHAIN:=$BERINGIA_WORK/toolchain/x86_64}"      # cctools/MIG for x86_64-apple-darwin, tool shims
: "${BERINGIA_KDK:=$BERINGIA_WORK/kdk/$MACOS_BUILD}"           # headers and libraries from Apple's KDK (not shipped here)
: "${BERINGIA_KDK_EXTENSIONS:=$BERINGIA_KDK/System/Library/Extensions}"  # its kexts (M4)
: "${BERINGIA_OPENCORE:=$BERINGIA_WORK/deps/OpenCorePkg}"           # tools/kc dependencies
: "${BERINGIA_AUDK:=$BERINGIA_WORK/deps/audk}"
: "${BERINGIA_APFSPROGS:=$BERINGIA_WORK/deps/apfsprogs}"           # tools/disk/build-apfsprogs.sh
: "${BERINGIA_UNIFIEDLOGS:=$BERINGIA_WORK/deps/macos-UnifiedLogs}"  # tools/debug/build-unifiedlog.sh
: "${BERINGIA_UNIFIEDLOG:=$BERINGIA_UNIFIEDLOGS/unifiedlog_iterator}"  # harvest.sh's decoder (a release ships it)
: "${BERINGIA_FAKEROOT:=$BERINGIA_WORK/fakeroot}"               # the header-only SDK root XNU compiles against
: "${BERINGIA_XNU_SRC:=$BERINGIA_WORK/src/xnu}"                 # pristine tag + patches/xnu/series applied
: "${BERINGIA_BUILD:=$BERINGIA_WORK/build}"
: "${BERINGIA_ASSETS:=$BERINGIA_WORK/assets/$MACOS_BUILD}"      # your own macOS 26 assets (never committed)
: "${BERINGIA_XNU_MK:=$BERINGIA_TOOLCHAIN/xnu-linux-x86.mk}"
: "${BERINGIA_IIG:=$BERINGIA_DROIDVM/k27/iig}"                  # pre-generated iig outputs (Apple's iig is not public)
: "${BERINGIA_AUDIOD:=$BERINGIA_BUILD/target/release/beringia-audiod}"   # the sound's Linux end (crates/audiod; cargo xtask build --release)
: "${BERINGIA_FSD:=$BERINGIA_BUILD/target/release/beringia-fsd}"         # BeringiaFS's Linux server (crates/fsd; the same)
: "${BERINGIA_GPUD_OUT:=$BERINGIA_BUILD/gpud}"                   # beringia-gpud and its tests (cargo xtask gpud; per worktree;
                                                                # exported: the gpud artifact's {gpud_out}, tools/build/artifacts.py)

# The golden image, chosen here and nowhere else: every run boots a copy of it (scripts/run/disk-copy.sh), and the entry
# points (scripts/run, gpu/dxg/scripts, tests) only read it. It is the warm image tools/disk/warm-golden.sh seals: the
# APFS container tools/disk/build-container.sh makes (System and Data volumes in one group, Preboot with the cryptexes,
# VM), with the account and the hosted settings, booted and logged in to once, so that no run is a first boot
# (docs/adr/0013-warm-golden.md). Its provenance file is beside it. local.env or the caller may name another image;
# set and empty (BERINGIA_GOLDEN=) means none, so that boot.sh boots no copy.
: "${BERINGIA_GOLDEN=$BERINGIA_ASSETS/system.warm.img}"

# The Linux kernel tree the host modules build against (needs Module.symvers), and linux-apfs-rw's module: the runtime
# package's for the running kernel when it brings them (cargo xtask release: $BERINGIA_ROOT/kernel/<release>/), else
# the distribution's tree and `modprobe apfs` (scripts/run/experiment.sh).
_beringia_kernel=$BERINGIA_ROOT/kernel/$(uname -r)
if [ -d "$_beringia_kernel/build" ]; then
	: "${LINUX_KDIR:=$_beringia_kernel/build}"
	: "${BERINGIA_APFS_KO:=$_beringia_kernel/apfs.ko}"
fi
unset _beringia_kernel
: "${LINUX_KDIR:=/lib/modules/$(uname -r)/build}"

export BERINGIA_ROOT BERINGIA_WORK BERINGIA_BUILD BERINGIA_JOBS XNU_TAG XNU_COMMIT MACOS_BUILD BERINGIA_GOLDEN BERINGIA_GPUD_OUT
export BERINGIA_AUDIOD BERINGIA_FSD

die() { echo "error: $*" >&2; exit 1; }
log() { echo "==> $*"; }

# beringia_cmdline_carve [FILE]: the ranges a kernel command line (default /proc/cmdline) reserves with
# memmap=SIZE$BASE (a comma-separated list in one parameter too, as arch/x86/kernel/e820.c parse_memmap_opt reads it;
# memmap's other kinds reserve nothing), as BERINGIA_CARVE's BASE:SIZE,... (tools/beringia/doctor.py memmap_reserved
# reads them the same way).
beringia_cmdline_carve() {
	local t one size base n bytes out=
	local -a parts
	for t in $(cat "${1:-/proc/cmdline}" 2>/dev/null); do
		[[ $t == memmap=* ]] || continue
		IFS=, read -ra parts <<<"${t#memmap=}"
		for one in "${parts[@]}"; do
			[[ $one == *'$'* ]] || continue
			size=${one%%\$*} base=${one#*\$}
			n=${size%[KkMmGg]}
			[[ $n =~ ^[0-9]+$ && $base =~ ^(0x[0-9a-fA-F]+|[0-9]+)$ ]] || continue
			case $size in
			*[Gg]) bytes=$((n << 30)) ;; *[Mm]) bytes=$((n << 20)) ;; *[Kk]) bytes=$((n << 10)) ;; *) bytes=$n ;;
			esac
			out+=${out:+,}$(printf '0x%x:0x%x' "$((base))" "$bytes")
		done
	done
	echo "$out"
}
# BERINGIA_CARVE unset (a machine without local.env, as a user's): what the kernel's command line reserves, which is
# what beringia.exe writes into .wslconfig (kernelCommandLine) when the user gives macOS more memory.
: "${BERINGIA_CARVE:=$(beringia_cmdline_carve)}"

# ---- Instances (docs/adr/0009-two-instances.md)
# BERINGIA_INSTANCE unset: one run with all of the machine, as before (instance 0's names, BERINGIA_CARVE, BERINGIA_RAM,
# Linux CPUs from BERINGIA_LINUX_CPU). Set to 0 or 1: that instance, with its share of the machine, so that the other
# one can run at the same time: BERINGIA_CARVE_N (default: beringia_share N), BERINGIA_RAM_N (default none), Linux CPUs
# from BERINGIA_LINUX_CPU_N and as many as BERINGIA_NCPUS_N (default: beringia_instance_cpus N, an equal part of
# BERINGIA_NCPUS). The names below follow from the number; the user's own settings are left as they are, and what this
# run uses is in BERINGIA_RUN_CARVE, BERINGIA_RUN_RAM, BERINGIA_RUN_LINUX_CPU and BERINGIA_RUN_NCPUS.
BERINGIA_INSTANCES=2		# instances the machine is shared between (beringia_share halves the reservations)
# bi: this run's instance number, 0 when BERINGIA_INSTANCE is unset
case ${BERINGIA_INSTANCE-} in
'') bi=0 ;;
[0-1]) bi=$BERINGIA_INSTANCE; export BERINGIA_INSTANCE ;;
*) die "BERINGIA_INSTANCE=$BERINGIA_INSTANCE: want 0 or 1 (docs/adr/0009-two-instances.md)" ;;
esac
BERINGIA_SFX=${bi#0}			# "" for instance 0, as before; "1" for instance 1
BERINGIA_HOST_MOD=beringia_host$BERINGIA_SFX
BERINGIA_XNU_MOD=beringia_xnu$BERINGIA_SFX
BERINGIA_FB_DEV=/dev/beringia-fb$BERINGIA_SFX
BERINGIA_FB_GEOMETRY=/sys/class/misc/beringia-fb$BERINGIA_SFX/geometry
BERINGIA_CHAN_DEV=/dev/beringia-chan$BERINGIA_SFX	# the console channel (tools/beringia)
BERINGIA_GPU_DEV=/dev/beringia-gpu$BERINGIA_SFX	# remote Metal devices' rings, for beringia-gpud (crates/gpud)
BERINGIA_FS_DEV=/dev/beringia-fs$BERINGIA_SFX		# BeringiaFS's server end (tools/fs)
BERINGIA_INPUT_DEV=/dev/beringia-input$BERINGIA_SFX	# keyboard and pointer records, written by beringia-gpud (crates/gpud)
BERINGIA_AUDIO_DEV=/dev/beringia-audio$BERINGIA_SFX	# the sound macOS plays (crates/audiod)
BERINGIA_NETDEV=beringia$bi
BERINGIA_LOG_PREFIX="beringia$BERINGIA_SFX:"	# beringia_host's lines in the kernel log
BERINGIA_STATE=/run/beringia$BERINGIA_SFX		# this instance's locks and network state on the Linux side
# What belongs to the machine, not to one instance: the boot lock, the saved host settings, IPv4 forwarding's saved
# value. In the tmpfs every WSL2 distribution of the VM shares (/mnt/wsl), since a run in another distribution shares
# the kernel; /run/beringia where there is none.
if grep -q ' /mnt/wsl ' /proc/mounts 2>/dev/null; then BERINGIA_MACHINE_STATE=/mnt/wsl/beringia
else BERINGIA_MACHINE_STATE=/run/beringia; fi
BERINGIA_WIN_RUN=${BERINGIA_WIN_DIR:+$BERINGIA_WIN_DIR/run$BERINGIA_SFX}	# its watchdog marker (armed) and run/last
BERINGIA_WIN_LOCK=${BERINGIA_WIN_DIR:+$BERINGIA_WIN_DIR/run$BERINGIA_SFX.lock}
# Run output (trace, console copy, screenshots, macos-logs) need not live on the Windows mount the watchdog
# needs: BERINGIA_RUNS_DIR puts it on ext4 when set (local.env), and defaults to the old WIN_DIR/runs; a machine with
# neither (a user's, no local.env) keeps them in BERINGIA_WORK/runs.
BERINGIA_RUNS_DIR=${BERINGIA_RUNS_DIR:-${BERINGIA_WIN_DIR:+$BERINGIA_WIN_DIR/runs}}; BERINGIA_RUNS_DIR=${BERINGIA_RUNS_DIR:-$BERINGIA_WORK/runs}
export BERINGIA_RUNS_DIR

# beringia_share N: instance N's share of BERINGIA_CARVE, as BASE:SIZE,... The first range below 4 GiB gives each
# instance in turn 256 MiB from its start (its kernel's range, which must start low enough for XNU's bootstrap page
# tables to reach the kernel: NKPT 500 x 2 MiB), then each a half of the rest; every other range is halved. No two
# ranges of one share are neighbours (XNU would merge them, and bh_phys cannot follow a buffer across carve-outs).
beringia_share() {
	local n=$1 r base size half k=$((256 << 20)) low=0 out=
	local IFS=,
	for r in ${BERINGIA_CARVE:-}; do
		base=$((${r%%:*})) size=$((${r#*:}))
		if [ "$low" = 0 ] && [ $((base + size)) -le $((4 << 30)) ]; then
			low=1
			# instance 1's kernel (staged in at most 64 MiB) and its boot data must end below 1000 MiB
			[ "$size" -ge $((4 * k)) ] && [ $((base + k + (64 << 20))) -le $((1000 << 20)) ] || return 1
			half=$(( (size - 2 * k) / 2 & ~0x1fffff ))
			out+=$(printf ',%#x:%#x,%#x:%#x' $((base + n * k)) "$k" $((base + 2 * k + n * half)) "$half")
		else
			half=$(( size / 2 & ~0x1fffff ))
			out+=$(printf ',%#x:%#x' $((base + n * half)) "$half")
		fi
	done
	[ "$low" = 1 ] || return 1
	printf '%s\n' "${out#,}"
}

# beringia_half SIZE: half of a size as ram= takes it (4G, 4096M, 4294967296), in MiB; nothing below 512 MiB.
beringia_half() {
	local n=${1%[kKmMgG]} u=${1#"${1%[kKmMgG]}"}
	case $n in ''|*[!0-9]*) return 1 ;; esac
	case $u in k|K) n=$((n >> 10)) ;; m|M) ;; g|G) n=$((n << 10)) ;; '') n=$((n >> 20)) ;; esac
	[ $((n / 2)) -ge 512 ] || return 1
	echo "$((n / 2))M"
}

# beringia_instance_cpus N: instance N's Linux CPUs as FIRST:COUNT. BERINGIA_NCPUS is the machine's hosted CPUs, as
# BERINGIA_CARVE is its memory: each instance has an equal part of them, one part after the other from Linux CPU 1
# (BERINGIA_NCPUS_N and BERINGIA_LINUX_CPU_N say otherwise).
beringia_instance_cpus() {
	local part=$((BERINGIA_NCPUS / BERINGIA_INSTANCES)) f=BERINGIA_LINUX_CPU_$1 c=BERINGIA_NCPUS_$1
	[ "$part" -ge 1 ] || part=1
	echo "${!f:-$((1 + part * $1))}:${!c:-$part}"
}

BERINGIA_RUN_CARVE=${BERINGIA_CARVE:-} BERINGIA_RUN_RAM=${BERINGIA_RAM:-} BERINGIA_RUN_LINUX_CPU=${BERINGIA_LINUX_CPU:-1}
BERINGIA_RUN_NCPUS=$BERINGIA_NCPUS
if [ -n "${BERINGIA_INSTANCE-}" ]; then
	v=BERINGIA_CARVE_$bi; BERINGIA_RUN_CARVE=${!v:-}
	# not fatal here: only boot.sh needs it (stop.sh, the network and the tools must work whatever the memory is)
	[ -n "$BERINGIA_RUN_CARVE" ] || [ -z "${BERINGIA_CARVE:-}" ] || BERINGIA_RUN_CARVE=$(beringia_share "$bi") || true
	# BERINGIA_RAM is shared out like the reservation: half each, unless BERINGIA_RAM_N says otherwise
	v=BERINGIA_RAM_$bi; BERINGIA_RUN_RAM=${!v:-}
	[ -n "$BERINGIA_RUN_RAM" ] || [ -z "${BERINGIA_RAM:-}" ] || BERINGIA_RUN_RAM=$(beringia_half "$BERINGIA_RAM") || true
	v=$(beringia_instance_cpus "$bi"); BERINGIA_RUN_LINUX_CPU=${v%:*} BERINGIA_RUN_NCPUS=${v#*:}
	unset v
fi

# The module names of the instances that have a module loaded, one "N MODULE" per line.
beringia_loaded() {
	local m _
	while read -r m _; do
		case $m in
		beringia_host|beringia_xnu) echo "0 $m" ;;
		beringia_host[1-9]) echo "${m#beringia_host} $m" ;;
		beringia_xnu[1-9]) echo "${m#beringia_xnu} $m" ;;
		esac
	done < /proc/modules
	return 0
}
# Whether this instance has a module loaded; whether another one has. (Not `beringia_loaded | grep -q`: under pipefail,
# grep's early exit can end the function with SIGPIPE, and 141 would read as "no".)
beringia_active() { local l; l=$(beringia_loaded); grep -q "^$bi " <<< "$l"; }
beringia_others_active() { local l; l=$(beringia_loaded); grep -q -v -e "^$bi " -e '^$' <<< "$l"; }
# BASE:SIZE,... as "START END" lines (bytes).
beringia_ranges() {
	local r
	local IFS=,
	for r in $1; do [ -n "$r" ] && echo "$((${r%%:*})) $((${r%%:*} + ${r#*:}))"; done
	return 0
}
# beringia_check_others FIRST COUNT [CARVE]: refuse (die) when another loaded instance has one of the Linux CPUs
# FIRST..FIRST+COUNT-1 (its loader's linux_cpu and ncpus) or memory in CARVE (its host module's carve=). The other
# instances' CPUs are left in BERINGIA_OTHER_CPUS ("FIRST:COUNT" each). Callers hold the machine's boot lock, so no
# other instance is between its two insmods.
beringia_check_others() {
	local first=$1 count=$2 carve=${3:-} i m c f n a1 a2 b1 b2 l
	BERINGIA_OTHER_CPUS=()
	l=$(beringia_loaded)
	while read -r i m; do
		[ -n "$i" ] && [ "$i" != "$bi" ] || continue
		case $m in
		beringia_host*)
			[ -n "$carve" ] || continue
			c=$(cat "/sys/module/$m/parameters/carve" 2>/dev/null || true)
			while read -r a1 a2; do
				while read -r b1 b2; do
					[ "$a1" -ge "$b2" ] || [ "$b1" -ge "$a2" ] || die "instance $i ($m) holds memory this run" \
						"needs ($c; this run: $carve): share the machine with BERINGIA_INSTANCE=0 and 1"
				done < <(beringia_ranges "$c")
			done < <(beringia_ranges "$carve") ;;
		beringia_xnu*)
			f=$(cat "/sys/module/$m/parameters/linux_cpu" 2>/dev/null || echo -1)
			n=$(cat "/sys/module/$m/parameters/ncpus" 2>/dev/null || echo 0)
			[ "$f" -ge $((first + count)) ] || [ $((f + n)) -le "$first" ] ||
				die "instance $i ($m) runs on Linux CPUs $f-$((f + n - 1)); this run wants $first-$((first + count - 1))"
			BERINGIA_OTHER_CPUS+=("$f:$n") ;;
		esac
	done <<< "$l"
	return 0
}
# beringia_panicked [LOG]: whether this instance's run logged an XNU panic: the loader's "XNU PANIC" line
# (native/linux/loader/hostcalls.c, BERINGIA_CALL_PANIC) under this instance's prefix, after the last "run ID begins" marker boot.sh
# wrote (all of LOG when it has none). LOG is a saved kernel log or a console copy (dmesg-stop.txt, console.log; CR line
# ends too); without it, the kernel log now. A panic halts XNU as its own halt does (the loader's state is "halted"
# either way), so a halted run is not a clean one until this says no.
beringia_panicked() {
	awk -v p="$BERINGIA_LOG_PREFIX " '
		index($0, p) { if (index($0, p "run ") && $0 ~ / begins\r?$/) n = 0; else if (index($0, p "XNU PANIC")) n++ }
		END { exit !n }' < <(if [ $# -gt 0 ]; then cat -- "$1"; else dmesg; fi 2> /dev/null)
}
# The module name of instance N's host or loader: beringia_mod host|xnu N.
beringia_mod() { if [ "$2" = 0 ]; then echo "beringia_$1"; else echo "beringia_$1$2"; fi; }

# beringia_disk_id PATH: what a disk is whatever the path that names it (a symlink, /dev/mapper/X or /dev/dm-N, a
# relative path): "b MAJ:MIN" for a block device, "f DEV:INODE" for a file.
beringia_disk_id() {
	local p
	p=$(realpath -e "$1" 2>/dev/null) || return 1
	if [ -b "$p" ]; then stat -L -c 'b %t:%T' "$p"; else stat -L -c 'f %d:%i' "$p"; fi
}
# beringia_disk_in_use PATH: whether a loaded loader, of any instance, has that disk (its disk= parameter).
beringia_disk_in_use() {
	local id p d
	id=$(beringia_disk_id "$1") || return 1
	for p in /sys/module/beringia_xnu*/parameters/disk; do
		[ -r "$p" ] || continue
		d=$(cat "$p" 2>/dev/null) || continue
		[ -n "$d" ] && [ "$(beringia_disk_id "$d" 2>/dev/null)" = "$id" ] && return 0
	done
	return 1
}
# beringia_build_modules: build the host and loader modules in the tree against LINUX_KDIR, as the tree's owner
# (root-owned objects break the owner's next build). Built, not only found: make rebuilds only what changed, and a
# loader left from an older build once answered the disk's unmaps with EINVAL (runs of 2026-12-14); a runtime update
# replaces the tree, objects and all. A failed build ends the caller.
beringia_build_modules() {
	local owner d
	owner=$(stat -c %U "$BERINGIA_ROOT")
	for d in native/linux/host native/linux/loader; do
		if [ "$owner" != root ] && [ "$owner" != "$(id -un)" ]; then
			runuser -u "$owner" -- make -s -C "$BERINGIA_ROOT/$d" KDIR="$LINUX_KDIR" > /dev/null
		else
			make -s -C "$BERINGIA_ROOT/$d" KDIR="$LINUX_KDIR" > /dev/null
		fi || die "building $d failed (make -C $d KDIR=\$LINUX_KDIR as $owner shows why)"
	done
}

# beringia_kernel: what a boot loads — BERINGIA_KERNEL, else the kernel collection scripts/kc/build-full.sh links
# (beringia setup's kc.link): macOS's own kexts start only from it, and corecrypto among them installs the kernel's
# PRNG (register_and_init_prng, osfmk/prng/prng_random.c:333); a bare kernel panics in random_cpu_init (:364). Else the
# bare kernel (bring-up, before any collection). A new machine has no local.env to name it.
beringia_kernel() {
	if [ -n "${BERINGIA_KERNEL:-}" ]; then
		echo "$BERINGIA_KERNEL"
	elif [ -f "$BERINGIA_BUILD/kc/prelinkedkernel" ]; then
		echo "$BERINGIA_BUILD/kc/prelinkedkernel"
	else
		echo "$BERINGIA_BUILD/xnu/obj/DEVELOPMENT_X86_64/kernel.development.unstripped"
	fi
}

# beringia_runs [N]: instance N's run directories under $BERINGIA_RUNS_DIR (default this run's instance), oldest
# first (run ids are timestamps; instance N >= 1's end in -iN).
beringia_runs() {
	local n=${1:-$bi} d i
	[ -n "${BERINGIA_RUNS_DIR:-}" ] && [ -d "$BERINGIA_RUNS_DIR" ] || return 0
	# (every command ends with status 0: under set -e and pipefail, a last "no" would fail the caller's assignment)
	for d in "$BERINGIA_RUNS_DIR"/2*; do
		[ -d "$d" ] || continue
		case ${d##*/} in *-i[0-9]) i=${d##*-i} ;; *) i=0 ;; esac
		if [ "$i" = "$n" ]; then echo "$d"; fi
	done | sort
	return 0
}

# This WSL distribution's name, also under sudo, whose env_reset drops WSL_DISTRO_NAME: the UNC path of / names it
# (\\wsl.localhost\NAME\). Empty outside WSL.
wsl_distro() {
	local n=${WSL_DISTRO_NAME:-}
	[ -n "$n" ] || n=$(wslpath -w / 2>/dev/null | sed -n -E 's/^\\\\wsl(\.localhost|\$)\\([^\\]+).*/\2/p') || true
	printf '%s\n' "$n"
}

# Put back the host settings scripts/run/boot.sh changed for a run (fail-fast panics, the RCU stall timeout, the
# console log level), from what it saved in $BERINGIA_MACHINE_STATE/host-settings. Used by stop.sh and by a failed
# boot.sh. They are the machine's, not one run's: the last instance to stop puts them back, under the lock boot.sh
# saves them under, and not while another boot.sh is loading its modules (it holds the boot lock; BERINGIA_BOOTING=1
# is that boot.sh itself, after a failed load).
restore_host_settings() {
	local settings=$BERINGIA_MACHINE_STATE/host-settings kind key value lk
	[ -f "$settings" ] || return 0
	mkdir -p "$BERINGIA_MACHINE_STATE"
	exec {lk}>"$BERINGIA_MACHINE_STATE/host-settings.lock"
	flock -w 60 "$lk" || { echo "host settings left: cannot lock $BERINGIA_MACHINE_STATE/host-settings.lock" >&2; return 0; }
	if [ ! -f "$settings" ]; then
		exec {lk}>&-
		return 0
	fi
	if beringia_others_active; then
		echo "host settings left as the runs need them: another instance is still loaded" >&2
		exec {lk}>&-
		return 0
	fi
	if [ "${BERINGIA_BOOTING:-0}" != 1 ] && ! flock -n "$BERINGIA_MACHINE_STATE/boot.lock" true 2>/dev/null; then
		echo "host settings left as the runs need them: another instance is booting" >&2
		exec {lk}>&-
		return 0
	fi
	while read -r kind key value; do
		case $kind in
		sysctl) sysctl -qw "$key=$value" ;;
		rcu_cpu_stall_timeout) echo "$key" > /sys/module/rcupdate/parameters/rcu_cpu_stall_timeout ;;
		console_loglevel) dmesg -n "$key" ;;
		esac
	done < "$settings"
	rm -f "$settings"
	exec {lk}>&-
}

# prep_mark STEP: when a step of a boot's preparation ended (seconds since the epoch, then the step), appended to
# BERINGIA_PREP_LOG when the entry set it (scripts/run/desktop.sh: its log directory's prep.log, then the run's;
# tools/perf/prep-times.py turns the marks into each step's seconds).
prep_mark() { [ -z "${BERINGIA_PREP_LOG:-}" ] || printf '%s %s\n' "$(date +%s.%N)" "$1" >> "$BERINGIA_PREP_LOG"; }
