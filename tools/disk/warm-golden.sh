#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# Make the golden image a warm one: boot the container tools/disk/build-container.sh built, log its user in, let the
# first boot's and the first login's work finish, shut it down, and boot it again until a boot finds no first-time
# work left; then seal the result (as root; a job that holds the whole machine: r0's runq.sh submit --slot whole --
# ...).
#
#   tools/disk/warm-golden.sh COLD_IMAGE OUTPUT_IMAGE
#
# Why (docs/research/2026-12-08-first-login-black-screen.md): a container that was never booted makes every run its
# first boot and first login. loginwindow then waits for UserAccountUpdater, which runs for a new user only and sits
# behind LaunchServices seeding its database: about 27 s of black screen after the login, and hosted CPUs with no idle
# time for minutes. The same disk booted a second time starts Dock 1 s after the session. So the first boot is made
# here, once, and every run's snapshot starts from its result.
# One boot is not enough (docs/research/2026-12-12-boot-record.md, section 9): what the first boot fetches or builds
# in the background can leave first-time work for the boot after it. The aerial wallpaper's full-length video arrives
# during the first boot; from the next boot on the wallpaper is that file, and its first frame is cached only once a
# boot has decoded it. A Mac pays that on its second boot; a golden image sealed after one boot makes every run pay
# it (the Dock's desktop-ready came 40 s after the login, and loginwindow's two waits for it ran into their timeouts).
#
# What it does:
#  1. copies COLD_IMAGE (only read) to OUTPUT_IMAGE.tmp, a sparse file;
#  2. writes what every entry used to write into each run's copy: the hosted settings, the CoreDisplay preferences, the
#     account with automatic login (tools/disk/hosted-settings.py, core-display-prefs.py, gui-user.py), and the CPU
#     Metal bundle of this tree, which the boot below needs (a run installs its own tree's over it);
#  3. boots it on the GPU display path with a live viewer (scripts/lib/display.sh), the network up as the entries have
#     it, and waits until the hosted CPUs are idle (tools/disk/warm_settle.py: WARM_WINDOWS windows in a row with every
#     CPU at WARM_MIN_IDLE percent or more; default 2 and 85), at least WARM_MIN_SECS (300; WARM_NEXT_MIN_SECS, 120,
#     for the boots after the first) and at most WARM_MAX_SECS (2400): past that nothing is sealed;
#  4. shuts macOS down orderly (scripts/run/stop.sh must say so), keeps that boot's logs in its run directory and
#     clears them from the image (tools/debug/harvest.sh --clear): a run's logs are its own;
#  5. reads that boot's unified log for first-time work (tools/disk/warm-converged.py) and goes back to 3 while there
#     is some, WARM_MAX_BOOTS (3) boots at most: an image that has not converged by then is not sealed. Then every
#     other diagnostic report is cleared;
#  6. checks the image (tools/disk/warm-check.py: the account, automatic login, the login keychain, no logs) and the
#     container's volumes (tools/disk/apfs-volumes.py; apfsck cannot read a container macOS has booted: "Keybag entry:
#     is too big.");
#  7. writes OUTPUT_IMAGE.provenance (the cold image's sha256, this tree's commit, the warm-up runs, how long they took,
#     the idle windows it saw), moves the image into place and makes it immutable (chattr +i).
#
# The machine identity is a constant of the loader (native/linux/loader/boot.c, system-id), so the warm-up boot and every run are
# the same machine to macOS; if it becomes per installation, the warm-up has to be made per installation too.
# Evidence: $BERINGIA_WORK/evidence/warm-golden-<time>/ and the run directories of the warm-up boots.
set -euo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root"
[ $# = 2 ] || die "usage: $0 COLD_IMAGE OUTPUT_IMAGE"
cold=$(realpath "$1") out=$(realpath -m "$2")
root=$BERINGIA_ROOT
min_idle=${WARM_MIN_IDLE:-85} windows=${WARM_WINDOWS:-2} min_secs=${WARM_MIN_SECS:-300} max_secs=${WARM_MAX_SECS:-2400}
next_min_secs=${WARM_NEXT_MIN_SECS:-120} max_boots=${WARM_MAX_BOOTS:-3}
user=${WARM_USER:-beringia}
[ -f "$cold" ] || die "no $cold"
[ ! -e "$out" ] && [ ! -e "$out.tmp" ] || die "$out or $out.tmp exists (remove it first: chattr -i, rm)"
: "${BERINGIA_WIN_DIR:?set BERINGIA_WIN_DIR (local.env): the run directories of the warm-up boots go there}"
beringia_active && die "a run is active: end it with scripts/run/stop.sh"
for m in "native/linux/host/$BERINGIA_HOST_MOD.ko" "native/linux/loader/$BERINGIA_XNU_MOD.ko"; do
	[ -f "$root/$m" ] || die "no $m: build the modules first"
done
python3 -I "$root/tools/disk/apfs-volumes.py" --require preboot "$cold" || die "$cold is no container image (no Preboot volume)"
# shellcheck source=scripts/lib/display.sh
. "$root/scripts/lib/display.sh"
why=$(display_prereq) || die "$why"
bundle=${WARM_BUNDLE_DIR:-$BERINGIA_WORK/gpu/dzn/remote-client}/XnuCpuMetal.bundle
[ -d "$bundle" ] || die "no $bundle (scripts/build/artifacts.sh --gate display-acceptance)"
# as the owner of the tree: the checker asks git for the commit, and git refuses a repository of another user
owner=$(stat -c %U "$root")
runuser -u "$owner" -- python3 -I "$root/tools/build/check_artifacts.py" --gate display-acceptance > /dev/null ||
	die "the display-acceptance artifacts are stale (as $owner: scripts/build/artifacts.sh --gate display-acceptance)"
grep -q '^apfs ' /proc/modules || { if [ -n "${BERINGIA_APFS_KO:-}" ]; then insmod "$BERINGIA_APFS_KO"; else modprobe apfs; fi; }

ev=$BERINGIA_WORK/evidence/warm-golden-$(date +%Y%m%d-%H%M%S)
mkdir -p "$ev"
say() { printf '%s %s\n' "$(date +%T)" "$*" | tee -a "$ev/warm.log"; }
tmp=$out.tmp
fail() { say "FAILED: $*"; say "nothing sealed; $tmp is kept for a look (remove it before the next try)"; exit 1; }

say "cold image $cold; evidence $ev"
cold_sha=$(sha256sum "$cold" | cut -d' ' -f1)
say "sha256 $cold_sha; copying to $tmp"
cp --sparse=always "$cold" "$tmp"

say "the account, the hosted settings and this tree's CPU Metal bundle"
unshare -m --propagation private bash -c 'set -e; m=$(mktemp -d) g=$(mktemp -d) cm=$1/tools/disk/container-mount.sh
	trap "set +e; for d in \"$m\" \"$g\"; do if mountpoint -q \"\$d\"; then \"$cm\" -u \"\$d\"; fi; done; rmdir \"$m\" \"$g\"" EXIT
	"$cm" -o readwrite "$2" "$m"
	# the System volume from the cold image, another device: linux-apfs-rw must not write a container with another mount
	"$cm" -o ro "$3" "$g"; export BERINGIA_SYSTEM_ROOT=$g
	grep -q " $m apfs rw" /proc/mounts || { echo "the copy did not mount read-write" >&2; exit 1; }
	cd "$1"
	python3 -I tools/disk/copy-into.py "$4" /Library/GPUBundles/XnuCpuMetal.bundle "$m"
	python3 -I tools/disk/core-display-prefs.py "$m" 1 0
	python3 -I tools/disk/hosted-settings.py "$m"
	python3 -I tools/disk/gui-user.py "$m"' _ "$root" "$tmp" "$cold" "$bundle" > "$ev/patch.log" 2>&1 ||
	{ tail -5 "$ev/patch.log" >&2; fail "writing the account and settings (patch.log)"; }
sync; echo 1 > /proc/sys/vm/drop_caches 2> /dev/null || true

runs=() secs_all=()
n=0
while :; do
	n=$((n + 1))
	run_id=$(date +%Y%m%d-%H%M%S)
	run_dir=${BERINGIA_RUNS_DIR:-$BERINGIA_WIN_DIR/runs}/$run_id
	runs+=("$run_id")
	need=$min_secs; [ "$n" = 1 ] || need=$next_min_secs
	say "warm-up boot $n is run $run_id; host load $(cut -d' ' -f1-3 /proc/loadavg)"
	display_side_start "$ev" "warm$n" --view-only
	env BERINGIA_RUN_ID="$run_id" BERINGIA_DISK="$tmp" BERINGIA_NO_BUILD=1 BERINGIA_BOOT_ARGS="$BERINGIA_DESKTOP_BOOT_ARGS" \
		BERINGIA_NOTE="warm-golden: boot $n of $cold" \
		"$root/scripts/run/boot.sh" 1 > "$ev/boot-$n.log" 2>&1 ||
		{ display_side_stop; "$root/scripts/run/stop.sh" > /dev/null 2>&1 || true; fail "boot $n (boot-$n.log)"; }
	t0=$(date +%s)
	sleep 3; "$root/tools/net/beringia-net.sh" up > "$ev/net-up-$n.log" 2>&1 || say "warning: the network did not come up (net-up-$n.log)"

	settled=0
	while :; do
		sleep 15
		secs=$(( $(date +%s) - t0 ))
		beringia_panicked && { say "XNU panicked"; break; }
		[ -d "/sys/module/$BERINGIA_XNU_MOD" ] || { say "the run ended by itself"; break; }
		if [ "$secs" -ge "$need" ] &&
			python3 -I "$root/tools/disk/warm_settle.py" --min-idle "$min_idle" --windows "$windows" "$run_dir/trace.txt" > "$ev/settle-$n.txt" 2>&1; then
			settled=1; break
		fi
		[ "$secs" -lt "$max_secs" ] || break
	done
	python3 -I "$root/tools/disk/warm_settle.py" --min-idle "$min_idle" --windows "$windows" "$run_dir/trace.txt" > "$ev/settle-$n.txt" 2>&1 || true
	secs_all+=("$secs")
	say "boot $n after $secs s: $(tail -1 "$ev/settle-$n.txt")"
	"$root/tools/net/beringia-net.sh" down > "$ev/net-down-$n.log" 2>&1 || true
	"$root/scripts/run/stop.sh" 2>&1 | tee "$ev/stop-$n.log" | sed 's/^/  stop: /' | tee -a "$ev/warm.log"
	display_side_stop
	grep -q "XNU shut down and halted" "$ev/stop-$n.log" || fail "macOS did not shut down orderly (stop-$n.log)"
	[ "$settled" = 1 ] || fail "the hosted CPUs did not settle within $max_secs s (settle-$n.txt)"

	say "boot $n's logs: kept in $run_dir/macos-logs, cleared from the image"
	"$root/tools/debug/harvest.sh" --clear "$tmp" "$run_dir/macos-logs" > "$ev/harvest-$n.log" 2>&1 || fail "harvest --clear (harvest-$n.log)"
	rc=0
	python3 -I "$root/tools/disk/warm-converged.py" "$run_dir/macos-logs/unifiedlog.jsonl.gz" > "$ev/converged-$n.txt" 2>&1 || rc=$?
	sed "s/^/  boot $n: /" "$ev/converged-$n.txt" | tee -a "$ev/warm.log"
	[ "$rc" = 0 ] && break
	[ "$rc" = 1 ] || fail "boot $n's unified log could not be judged (converged-$n.txt; harvest-$n.log)"
	[ "$n" -lt "$max_boots" ] || fail "boot $n still did first-time work (converged-$n.txt); WARM_MAX_BOOTS is $max_boots"
done
# harvest --clear removes the crash reports (*.ips); the warm-up boot leaves other reports there too (an analytics
# census, a .diag), and they would turn up in every run's harvest as if they were the run's own
unshare -m --propagation private bash -c 'set -e; m=$(mktemp -d) cm=$1/tools/disk/container-mount.sh
	trap "set +e; if mountpoint -q \"$m\"; then \"$cm\" -u \"$m\"; fi; rmdir \"$m\"" EXIT
	"$cm" -o readwrite "$2" "$m"
	for d in "$m"/Library/Logs/DiagnosticReports "$m"/Users/*/Library/Logs/DiagnosticReports; do
		[ -d "$d" ] || continue
		find "$d" -mindepth 1 -type f -print -delete
	done' _ "$root" "$tmp" > "$ev/reports-cleared.txt" 2>&1 || fail "clearing the diagnostic reports (reports-cleared.txt)"
unshare -m --propagation private bash -c 'set -e; m=$(mktemp -d) cm=$1/tools/disk/container-mount.sh
	trap "set +e; if mountpoint -q \"$m\"; then \"$cm\" -u \"$m\"; fi; rmdir \"$m\"" EXIT
	"$cm" -o ro "$2" "$m"
	python3 -I "$1/tools/disk/warm-check.py" --user "$3" "$m"' _ "$root" "$tmp" "$user" > "$ev/warm-check.txt" 2>&1 ||
	{ cat "$ev/warm-check.txt" >&2; fail "the image is not warm (warm-check.txt)"; }
sed 's/^/  check: /' "$ev/warm-check.txt" | tee -a "$ev/warm.log"
python3 -I "$root/tools/disk/apfs-volumes.py" --require preboot "$tmp" > "$ev/volumes.txt" 2>&1 || fail "the container's volumes (volumes.txt)"

{
	echo "made=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
	echo "cold_image=$cold"
	echo "cold_sha256=$cold_sha"
	echo "commit=$(runuser -u "$owner" -- git -C "$root" rev-parse HEAD 2>/dev/null || echo unknown)"
	echo "warm_runs=${runs[*]}"
	echo "warm_seconds=${secs_all[*]}"
	echo "settle=min_idle $min_idle, windows $windows: $(grep -c '^window' "$ev/settle-$n.txt") windows seen in the last boot"
	echo "user=$user"
	echo "bundle=$bundle"
	echo "boot_args=$BERINGIA_DESKTOP_BOOT_ARGS"
	echo "evidence=$ev"
	sed 's/^/idle: /' "$ev/settle-$n.txt"
} > "$out.provenance"
mv "$tmp" "$out"
chattr +i "$out" 2> /dev/null || say "warning: chattr +i failed on $out"
# its digest now, kept beside it (tools/build/golden_digest.py), so that no boot's preflight reads the whole image
python3 -I "$root/tools/build/golden_digest.py" "$out" > /dev/null || say "warning: no digest of $out"
say "sealed $out ($(du -h "$out" | cut -f1) used); provenance $out.provenance"
