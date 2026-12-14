#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# One experiment, start to finish, as one command: boot a fresh snapshot of the golden image (optionally patched), take
# screenshots, dump the threads of chosen processes with their user stacks, stop, harvest macOS's own logs, and write
# summary.json / summary.txt into the run directory. Run as root (wsl -u root). With BERINGIA_INSTANCE (boot.sh), the
# run is that instance's, and another instance can run an experiment at the same time (docs/adr/0009-two-instances.md).
#
#   scripts/run/experiment.sh [options]
#     --note TEXT          what the experiment tests (meta.txt, summary)
#     --shots T1,T2,...    seconds after the modules are loaded at which to take a screenshot (default 60,120,180):
#                          fb-<T>s.png and a line in frames.tsv; a shot with the pixels of the one before is the line
#                          alone, "=prev" (tools/debug/fbshot.py --series, the format of tools/debug/shots.py)
#     --dump P1,P2,...     after the last screenshot, dump the threads of these processes (process-name substrings)
#     --image-patch CMD    before booting, run the shell command line CMD with the run's copy mounted read-write and its
#                          mount point appended as the last argument, from the repository root (for a container,
#                          its Data volume, and BERINGIA_SYSTEM_ROOT the golden image's System volume, read-only:
#                          tools/disk/container-mount.sh); for example
#                          --image-patch "python3 -I tools/disk/launchd-disabled.py com.apple.InstallerProgress"
#     --grep REGEX         put unified-log messages (or processes) matching REGEX into the summary; repeatable
#     --settle SECS        wait this long after the last screenshot before stopping, so logd persists more (default 30)
#     --do SECS:COMMAND    at SECS seconds (the same clock as --shots), run the shell command line COMMAND from the
#                          repository root, e.g. --do "90:python3 -I tools/input/inject.py move 0.5 0.5"; repeatable;
#                          output in actions.log
#     --keep-running       leave XNU running at the end (no stop, no harvest)
#
# Needs BERINGIA_GOLDEN (each run's disk is a snapshot or a copy of it, scripts/run/disk-copy.sh) and the usual boot.sh
# settings (local.env, BERINGIA_BOOT_ARGS, BERINGIA_KERNEL, ...). Optional: BERINGIA_APFS_KO (linux-apfs-rw, for
# --image-patch and the harvest), BERINGIA_UNIFIEDLOG (log decoder), BERINGIA_DYLD_CACHE (to name user frames; default:
# the extracted system tree's cache under $BERINGIA_ASSETS/final-root). The evidence is in the run directory
# ($BERINGIA_WIN_DIR/runs/<id>/); the run's disk stays in $BERINGIA_WORK/runs/<id>/ until disk-copy.sh prunes it.
set -euo pipefail
. "$(dirname "$0")/../lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"

note= shots=60,120,180 dumps= patch= settle=30 keep=0
greps=() actions=()
while [ $# -gt 0 ]; do
	case $1 in
	--note) note=$2; shift 2 ;;
	--shots) shots=$2; shift 2 ;;
	--dump) dumps=$2; shift 2 ;;
	--image-patch) patch=$2; shift 2 ;;
	--grep) greps+=(--grep "$2"); shift 2 ;;
	--settle) settle=$2; shift 2 ;;
	--do) case $2 in [0-9]*:*) actions+=("$2") ;; *) die "--do wants SECS:COMMAND" ;; esac; shift 2 ;;
	--keep-running) keep=1; shift ;;
	*) die "unknown option $1 (see the header of $0)" ;;
	esac
done
: "${BERINGIA_GOLDEN:?BERINGIA_GOLDEN is empty: no golden image to copy (scripts/lib/env.sh)}"
: "${BERINGIA_WIN_DIR:?set BERINGIA_WIN_DIR (local.env): the evidence goes there}"
# One experiment per instance at a time, from the disk copy on: boot.sh's lock covers only the module load, so two
# experiments started close together both made (and patched) a 30 GB copy before the second was refused (2026-11-28).
mkdir -p "$BERINGIA_STATE"
exec 8>"$BERINGIA_STATE/experiment.lock"
flock -n 8 || die "another experiment.sh is running ($BERINGIA_STATE/experiment.lock)"
beringia_active && die "a run of instance $bi is still active: end it with${BERINGIA_INSTANCE:+ BERINGIA_INSTANCE=$bi} scripts/run/stop.sh"
# boot.sh runs with BERINGIA_NO_BUILD=1 below, so the modules are built here, before the disk copy, as the tree's
# owner (root-owned objects break the owner's next build). Built, not only found: the runs of 2026-12-14 loaded the
# loader of 12-13 (its build failed unseen once the host module gained a symbol), which answered the disk's unmaps with
# EINVAL. make rebuilds only what changed; a failed build ends the experiment.
owner=$(stat -c %U "$BERINGIA_ROOT")
for d in native/linux/host native/linux/loader; do
	if [ "$owner" != root ]; then
		runuser -u "$owner" -- make -s -C "$BERINGIA_ROOT/$d" KDIR="$LINUX_KDIR" > /dev/null
	else
		make -s -C "$BERINGIA_ROOT/$d" KDIR="$LINUX_KDIR" > /dev/null
	fi || die "building $d failed (make -C $d KDIR=\$LINUX_KDIR as $owner shows why)"
done
for m in "native/linux/host/$BERINGIA_HOST_MOD.ko" "native/linux/loader/$BERINGIA_XNU_MOD.ko"; do
	[ -f "$BERINGIA_ROOT/$m" ] || die "no $m after the build"
done
root=$BERINGIA_ROOT
cache=${BERINGIA_DYLD_CACHE:-$BERINGIA_ASSETS/final-root/System/Library/dyld/dyld_shared_cache_x86_64h}

apfs_loaded() {
	grep -q '^apfs ' /proc/modules && return
	# another instance's experiment may be loading it at the same moment
	if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi || grep -q '^apfs ' /proc/modules
}

run_id=$(date +%Y%m%d-%H%M%S)${BERINGIA_SFX:+-i$BERINGIA_SFX}
run_dir=${BERINGIA_RUNS_DIR:-$BERINGIA_WIN_DIR/runs}/$run_id
log "experiment $run_id${note:+: $note}"
if [ -n "${BERINGIA_GATE:-}" ]; then
	python3 -I "$root/tests/gates/preflight.py" --gate "$BERINGIA_GATE" \
		--repo "$root" --work "$BERINGIA_WORK" --build "$BERINGIA_BUILD" \
		--run-dir "$run_dir" --boot-args "${BERINGIA_BOOT_ARGS:-}" \
		--golden "${BERINGIA_GOLDEN:-}" || die "the $BERINGIA_GATE preflight failed"
	prep_mark "preflight"
fi
copy=$("$root/scripts/run/disk-copy.sh" "$run_id")
prep_mark "disk (snapshot of the golden image)"
if [ -n "$patch" ]; then
	apfs_loaded
	log "patching the run's disk: $patch"
	# a snapshot is a block device of its own, a copy a file, mounted as tools/disk/container-mount.sh does it; for a
	# container (docs/adr/0011-apfs-container-image.md) that is its Data volume alone, and the System volume is read
	# from the golden image (another device: linux-apfs-rw must not write a container that has another mount)
	unshare -m --propagation private bash -c 'set -e; m=$(mktemp -d) g=$(mktemp -d) cm=$3/tools/disk/container-mount.sh
		# before the first mount, so that a failed one leaves no directories; only what is mounted is unmounted
		trap "set +e; for d in \"$m\" \"$g\"; do if mountpoint -q \"\$d\"; then \"$cm\" -u \"\$d\"; fi; done
			rmdir \"$m\" \"$g\"" EXIT
		"$cm" -o readwrite "$1" "$m"
		if [ ! -e "$m/usr/share/firmlinks" ]; then "$cm" -o ro "$4" "$g"; export BERINGIA_SYSTEM_ROOT=$g; fi
		grep -q " $m apfs rw" /proc/mounts || { echo "error: the copy did not mount read-write" >&2; exit 1; }
		cd "$3"; MNT=$m bash -c "$2 \"\$MNT\""' _ "$copy" "$patch" "$root" "$BERINGIA_GOLDEN" || die "the image patch failed"
	prep_mark "image patch (mount, write, unmount)"
fi
# Copying the 30 GB image fills Linux's page cache, which WSL's VM keeps from Windows until it is freed; on a 32 GB
# host that has run Windows out of memory (2026-11-29). Drop the clean cache before booting and after the run.
drop_caches() { sync; echo 1 > /proc/sys/vm/drop_caches 2> /dev/null || true; }
drop_caches
prep_mark "sync and drop caches"

# The host-side console log is one file that WSL appends to at every VM start and never truncates (2.9 GB of 120 boots
# by 2026-12-07; scripts/run/wsl-restart.ps1 rotates it when it restarts WSL): remember where this run starts, so the
# extraction below reads only this run's part (scanning the log from the beginning held the queue for minutes).
console_path=${BERINGIA_CONSOLE_LOG:-$BERINGIA_WIN_DIR/logs/wsl-console.log}
console_start=0
[ -f "$console_path" ] && console_start=$(stat -c %s "$console_path" 2>/dev/null || echo 0)

env BERINGIA_RUN_ID="$run_id" BERINGIA_DISK="$copy" BERINGIA_NOTE="$note" BERINGIA_NO_BUILD=1 \
	"$root/scripts/run/boot.sh" 1 > /dev/null
t0=$(date +%s)
[ -d "$run_dir" ] || die "boot.sh made no run directory $run_dir"
[ -z "$patch" ] || echo "image_patch=$patch" >> "$run_dir/meta.txt"
if [ -n "${BERINGIA_GATE:-}" ]; then
	cat "$run_dir/preflight.env" >> "$run_dir/meta.txt"
fi
log "running; run directory $run_dir"

# One timeline: screenshots and --do actions, in time order (an action and a shot at the same second: the action first).
IFS=, read -r -a times <<< "$shots"
timeline=$( { for t in "${times[@]}"; do printf '%s\t1\tshot\n' "$t"; done
	for a in "${actions[@]}"; do printf '%s\t0\t%s\n' "${a%%:*}" "${a#*:}"; done; } | sort -t $'\t' -k1,1n -k2,2n)
while IFS=$'\t' read -r t _ what; do
	[ -n "$t" ] || continue
	while [ $(( $(date +%s) - t0 )) -lt "$t" ]; do
		beringia_panicked && break 2
		sleep 1
	done
	if [ "$what" = shot ]; then
		python3 -I "$root/tools/debug/fbshot.py" --series "$run_dir" "fb-${t}s.png" > /dev/null ||
			log "screenshot at ${t}s failed"
	else
		# A failing action must not end this script (set -e) with XNU still running, and an action must not read
		# the timeline from stdin.
		rc=0
		{ echo "== ${t}s: $what"; (cd "$root" && bash -c "$what") < /dev/null 2>&1 || rc=$?; echo "== exit $rc"; } \
			>> "$run_dir/actions.log"
		[ "$rc" = 0 ] || log "action at ${t}s exited $rc (actions.log)"
	fi
done <<< "$timeline"
if beringia_panicked; then
	log "XNU panicked"
fi

if [ -n "$dumps" ] && ! beringia_panicked; then
	dmesg > "$run_dir/dmesg-before-dumps.txt"
	IFS=, read -r -a procs <<< "$dumps"
	for p in "${procs[@]}"; do
		# from a marker on, and only this instance's lines: the kernel log is not cleared while another instance runs
		mark="$BERINGIA_LOG_PREFIX dump $p of run $run_id"
		echo "$mark" > /dev/kmsg
		echo "$p" > "/sys/module/$BERINGIA_XNU_MOD/parameters/dump"
		sleep 3
		dmesg | awk -v m="$mark" 'index($0, m) { on = 1 } on' | grep -a -F "$BERINGIA_LOG_PREFIX" | grep -a "BERINGIA dump" |
			sed 's/^.*BERINGIA dump: //' > "$run_dir/dump-$p.txt" || true
		if [ -f "$cache" ]; then
			python3 -I "$root/tools/debug/dyldsym.py" "$cache" < "$run_dir/dump-$p.txt" > "$run_dir/dump-$p-sym.txt" ||
				log "symbolizing the dump of $p failed"
		fi
	done
fi

if [ "$keep" = 1 ]; then
	log "left running (--keep-running): end it with${BERINGIA_INSTANCE:+ BERINGIA_INSTANCE=$bi} scripts/run/stop.sh, then tools/debug/harvest.sh"
	exit 0
fi
beringia_panicked || sleep "$settle"
"$root/scripts/run/stop.sh" > /dev/null
# The host-side console log (.wslconfig wsl2.debugConsoleLogFile) holds every VM start since it was last rotated. Keep
# this run's part, read from the live file: the watchdog's copy of the part in the run directory (console.log) lags by
# a poll and stops at 64 MB. Without the live file, that copy, from its start (console_start is the live file's offset).
console=${BERINGIA_CONSOLE_LOG:-$BERINGIA_WIN_DIR/logs/wsl-console.log}
[ -f "$console" ] || { console=$run_dir/console.log; console_start=0; }
if [ -f "$console" ]; then
	# this run's part only: the log holds many boots and reaches gigabytes
	[ "${console_start:-0}" -gt 0 ] 2>/dev/null || console_start=0
	tail -c +$((console_start + 1)) "$console" | LC_ALL=C awk -v m="$BERINGIA_LOG_PREFIX run $run_id begins" 'index($0, m) { on = 1 } on' > "$run_dir/console-run.log" ||
		log "warning: reading $console failed"
	[ -s "$run_dir/console-run.log" ] || log "warning: no 'run $run_id begins' marker in $console; console-run.log is empty"
fi
apfs_loaded || log "no apfs module: the harvest will fail"
"$root/tools/debug/harvest.sh" "$copy" "$run_dir/macos-logs" > /dev/null 2>&1 || log "harvest failed"
# The run's console copies hold only its own bytes (the watchdog's last copy came within a poll of stop.sh, before the
# harvest ended): a line in meta.txt either way, and a warning when they do not.
check=$("$root/scripts/run/console-check.sh" "$run_dir" "$run_id" "$BERINGIA_LOG_PREFIX") ||
	log "warning: ${check#console_check=} (scripts/run/console-check.sh)"
echo "$check" >> "$run_dir/meta.txt"
python3 -I "$root/tools/debug/run-summary.py" "$run_dir" "${greps[@]}"
drop_caches
