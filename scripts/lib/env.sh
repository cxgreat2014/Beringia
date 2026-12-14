# SPDX-License-Identifier: GPL-2.0-only
# shellcheck shell=bash
# Common environment for Beringia's scripts. Source it; do not run it.
#
# Everything Beringia downloads or builds lives under BERINGIA_WORK (default ~/beringia-work), never in the
# repository. Any path can be overridden from the environment or from a local file, $BERINGIA_ROOT/local.env
# (git-ignored; NAME=VALUE and : "${NAME:=VALUE}" lines), e.g. to reuse a toolchain that is already built elsewhere.
# BERINGIA_LOCAL_ENV names another such file; set and empty, none is read (the tests: their result must not depend on
# the machine's own settings). The user's configuration (~/.config/beringia/config.toml, docs/config.md) fills what
# neither says.
#
# The rules are beringia-core's (crates/core/src/rules.rs, the pinned upstreams included): this file asks
# `beringia env --shell` for the variables, with the shell's own variables that the rules read, and evaluates the
# answer. What is left here are the helpers the scripts call.
BERINGIA_ROOT=${BERINGIA_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}
# the program (BERINGIA_CLI, the scripts' `beringia`): the caller's, else cargo xtask build's link, else a runtime
# package's or a plain cargo build's
_beringia_cli=${BERINGIA_CLI:-}
[ -n "$_beringia_cli" ] || for _beringia_c in "$BERINGIA_ROOT/target/beringia" "$BERINGIA_ROOT/target/release/beringia" "$BERINGIA_ROOT/target/debug/beringia"; do
	if [ -x "$_beringia_c" ]; then _beringia_cli=$_beringia_c; break; fi
done
if [ -z "$_beringia_cli" ]; then
	echo "error: no beringia program in $BERINGIA_ROOT/target: cargo xtask build --release" >&2
	exit 1
fi
_beringia_in=()
for _beringia_c in $(compgen -v); do
	case $_beringia_c in
	BERINGIA_* | XNU_* | MACOS_BUILD | DROIDVM_* | LLVM_BIN | OPENCORE_* | AUDK_* | APFSPROGS_* | UNIFIEDLOGS_* | LINUX_KDIR | SUDO_USER | HOME)
		_beringia_in+=("$_beringia_c=${!_beringia_c}") ;;
	esac
done
_beringia_out=$(env "${_beringia_in[@]}" BERINGIA_ROOT="$BERINGIA_ROOT" BERINGIA_SHELL_EXPORTED="$(compgen -e)" "$_beringia_cli" env --shell) || exit 1
eval "$_beringia_out"
BERINGIA_CLI=$_beringia_cli
export BERINGIA_CLI
unset _beringia_cli _beringia_c _beringia_in _beringia_out

die() { echo "error: $*" >&2; exit 1; }
log() { echo "==> $*"; }

# _beringia_of N NAME: NAME as instance N's run has it (the rules with BERINGIA_INSTANCE=N).
_beringia_of() { (BERINGIA_INSTANCE=$1; export BERINGIA_INSTANCE; . "$BERINGIA_ROOT/scripts/lib/env.sh" > /dev/null && printf '%s\n' "${!2}"); }
# beringia_share N: instance N's share of BERINGIA_CARVE (BASE:SIZE,...), as its run has it; nothing, and status 1,
# when the reservation cannot be shared (crates/core/src/rules.rs, share).
beringia_share() { local s; s=$(_beringia_of "$1" BERINGIA_RUN_CARVE) && [ -n "$s" ] && echo "$s"; }
# beringia_instance_cpus N: instance N's Linux CPUs as FIRST:COUNT, as its run has them.
beringia_instance_cpus() { echo "$(_beringia_of "$1" BERINGIA_RUN_LINUX_CPU):$(_beringia_of "$1" BERINGIA_RUN_NCPUS)"; }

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

# Put back the host settings beringia boot changed for a run (fail-fast panics, the RCU stall timeout, the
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
# BERINGIA_PREP_LOG when the entry set it (beringia desktop: its log directory's prep.log, then the run's;
# beringia's desktop turns the marks into each step's seconds: prep-times.txt).
prep_mark() { [ -z "${BERINGIA_PREP_LOG:-}" ] || printf '%s %s\n' "$(date +%s.%N)" "$1" >> "$BERINGIA_PREP_LOG"; }
