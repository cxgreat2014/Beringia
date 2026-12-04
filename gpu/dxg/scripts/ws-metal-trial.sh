#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
# T12's trial (ADR 0008 stage 2): does WindowServer composite with Metal once every process has the remote device?
# One boot per VARIANT of the desktop with Chrome, as root, from the repository (instance 0, the whole machine):
#
#   gpu/dxg/scripts/ws-metal-trial.sh VARIANT...
#
#   cpu       beringia_metal=1: the CPU device, as before (the baseline for the numbers)
#   res       beringia_metal=2: every process asks for the remote device first; the accelerator on IOResources
#   gpu       beringia_metal=2 beringia_metal_gpu=1: the accelerator under the display's virtual PCI GPU, where
#             GPUWrangler pairs it with the framebuffer
#   pipe      beringia_accel=1 beringia_metal=2 (T13): one accelerator, the display's, with the display pipe, the Metal
#             plugin and the rings; CoreDisplay presents through the pipe (BeringiaDisplayPipe logs presents per 10 s)
#   pipe-cpu  beringia_accel=1 beringia_metal=1: the same accelerator with the CPU device
#   +fbcache  appended to any of them (res+fbcache): beringia_fbcache=1, the write-back framebuffer
#   +reconnect beringia_fbreconnect=1: after the userspace mode set, destroy/recreate the IODisplayConnect nubs so
#             WindowServer re-runs display setup once the display pipe exists (T13, off by default)
#   +probe    beringia_probe=2: the accelerators take every user-client type as a logging client (pipe: type 0)
#   +fbassoc  beringia_fbassoc=1: the accelerator logs the IOFB, accelerator and display pipe registry IDs and the
#             client at the type-4 display-pipe open, copyCapabilities and pipe creation (T13, off by default)
#   +fbattr   beringia_fbattr=1: the framebuffer logs every attribute call and answer for 60 s after the presentment
#             ctor's CopyCapabilities, to see which connect state WindowServer asks for (T13, off by default)
#   +fbmsg    beringia_fbmsg=1: the framebuffer logs the IOService messages it receives and every user client open for
#             the same 60 s (the notifier and connect-ref-creation side of the online gate; T13, off by default)
#   +present  beringia_present=1: the pipe also sends each present's IOSurface id to the host's display ring (ADR 0008
#             stage 3, draft), which a host without it refuses: then it only logs that
#
# - Each boot: the remote-capable bundle ($BERINGIA_REMOTE_CLIENT_OUT, build-remote-client.sh), Chrome on the offline
#   page with software rendering (scripts/run/chrome-demo.sh's flags), beringia_probe=1 (the kext logs each process's
#   ring: "AGXDISC ... ring N open"), tools/perf/macos-top.sh from 240 s, and tools/perf/chrome-set.sh at 250 s (the
#   viewer part skipped). beringia0 gets DHCP/DNS/NAT at 3 s, as in chrome-demo.sh; BERINGIA_TRIAL_NET=0 opts out.
#   BERINGIA_TRIAL_PROXY=socks5://192.168.77.1:1080 sends Chrome through a SOCKS listener on the Linux end and installs
#   netprobe.sh to compare direct and proxied HTTPS. Empty (the default) leaves Chrome on the direct NAT path.
# - With beringia_metal=2, beringia-gpud ($BERINGIA_GPUD, default $BERINGIA_WORK/build/gpu/remote/beringia-gpud) serves
#   the instance from the moment the loader is in, as the tree's owner, on the Linux CPUs the hosted ones do not use,
#   with XM2V_STATS=1 (each serving process prints its ring's counters every 10 s). /sys/class/misc/beringia-gpu/stats
#   is sampled every 5 s.
# - After each boot, in the run directory's trial/: gpud.log, gpu-stats.txt, agxdisc.txt (the probe's lines), pipe.txt
#   (the display accelerator's, the pipe's and the user client's own lines),
#   ws.txt (WindowServer's unified-log lines about the compositor, Metal, CoreDisplay and the GPU), top.log, perf/
#   (chrome-set's results) and summary.txt. "trial VARIANT: run ID" lines go to stdout.
set -euo pipefail
. "$(dirname "$0")/../../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
[ $# -gt 0 ] || die "usage: $0 VARIANT... (cpu, res, gpu, pipe, pipe-cpu, each with +fbcache, +reconnect, +pipereg, +t4probe, +t4steal, +connects, +fbprobe, +noap, +probe, +fbassoc, +fbattr, +fbmsg, +present)"
[ -z "${BERINGIA_INSTANCE:-}" ] || die "instance 0 with the whole machine only (unset BERINGIA_INSTANCE)"
root=$BERINGIA_ROOT
rc=${BERINGIA_REMOTE_CLIENT_OUT:-$BERINGIA_WORK/gpu/dzn/remote-client}
gpud=${BERINGIA_GPUD:-$BERINGIA_WORK/build/gpu/remote/beringia-gpud}
dzn=$BERINGIA_WORK/gpu/dzn
app=$BERINGIA_WORK/apps/Google\ Chrome.app
owner=$(stat -c %U "$root")
for f in "$rc/XnuCpuMetal.bundle/Contents/Frameworks/libxnu_m2v_local.dylib" "$gpud" "$dzn/dzn_icd.json" \
	"$root/tools/perf/fbperf"; do
	[ -e "$f" ] || die "no $f"
done
[ -d "$app" ] || die "no $app (scripts/apps/fetch-chrome.sh)"
export BERINGIA_GOLDEN=${BERINGIA_REMOTE_GOLDEN:-$BERINGIA_ASSETS/system.cryptex.img}
export BERINGIA_NCPUS=${BERINGIA_NCPUS:-4}
desktop="-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_hide_preboot=1 beringia_no_coredump=1 beringia_pci=1 beringia_accel=0 amfi_get_out_of_my_way=1 beringia_probe=1"
flags="--user-data-dir=/tmp/beringia-chrome --no-first-run --no-default-browser-check --use-mock-keychain --disable-gpu --disable-gpu-compositing --disable-updater-scheduler --disable-component-update --disable-background-networking --disable-features=MachPortRendezvousValidatePeerRequirements --enable-logging=stderr --v=1"
proxy=${BERINGIA_TRIAL_PROXY:-}
# Chrome resolves and connects through SOCKS5. This is a per-run guest setting, not a Windows proxy/firewall change.
[ -z "$proxy" ] || [ "$proxy" = 0 ] || flags+=" --proxy-server=$proxy"

q() { printf '%q' "$1"; }
patch="python3 -I tools/disk/copy-into.py $(q "$rc/XnuCpuMetal.bundle") /Library/GPUBundles/XnuCpuMetal.bundle \"\$MNT\""
patch+=" && python3 -I tools/disk/hosted-settings.py \"\$MNT\""
# E7 (online-decision): BERINGIA_TRIAL_GPUWRANGLER=0 writes com.apple.CoreDisplay useGPUWrangler=false, so
# CGXMappedDisplayStart takes the IOFramebuffer producer instead of GPUWrangler's GPU objects.
patch+=" && python3 -I tools/disk/core-display-prefs.py \"\$MNT\" ${BERINGIA_TRIAL_GPUWRANGLER:-1} ${BERINGIA_TRIAL_IOPRESENTMENT:-0}"
# T13 diagnostic (image copy only): force CGX's online byte in CoreDisplay; see the tool's header.
patch+=" && python3 -I tools/disk/core-display-online-patch.py \"\$MNT\" ${BERINGIA_COREDISPLAY_ONLINE_PATCH:-0}"
patch+=" && python3 -I tools/disk/framework-links.py \"\$MNT\""
# WindowServer's sandbox denies dynamic code generation, so llvmpipe cannot JIT and the Metal plugin fails its device
# open with OutOfMemory(Host); CoreDisplay needs that device to create a display with a pipe. Test images only.
patch+=" && python3 -I tools/disk/sandbox-allow-jit.py com.apple.WindowServer \"\$MNT\""
patch+=" && python3 -I tools/disk/copy-into.py $(q "$app") $(q "/Applications/Google Chrome.app") \"\$MNT\""
# Safari is not on the system volume (macOS 13+): it ships in the App cryptex and the Dock's default tile points into
# it, so without this step the tile is a question mark and Safari cannot start. chrome-demo.sh does the same step.
[ -z "${BERINGIA_APP_CRYPTEX:-}" ] || patch+=" && bash tools/disk/safari-app.sh \"\$MNT\""
patch+=" && python3 -I tools/disk/copy-into.py tools/macos/beringia.html /Users/Shared/beringia.html \"\$MNT\""
# shellcheck disable=SC2086  # the flags are separate words
patch+=" && python3 -I tools/disk/probe-daemon.py --aqua org.beringia.openapp tools/macos/open-app.sh"
patch+=" $(q "Google Chrome") $flags file:///Users/Shared/beringia.html \"\$MNT\""
# macos-top.sh's DELAY COUNT INTERVAL: the default starts after the soak's first minute; a short soak or a CPU
# measurement wants it earlier (BERINGIA_TRIAL_TOP="60 20 2").
patch+=" && python3 -I tools/disk/probe-daemon.py org.beringia.top tools/perf/macos-top.sh ${BERINGIA_TRIAL_TOP:-240 40 4} \"\$MNT\""
# A/B for client.c's changed-page readback fingerprints: the guest file selects its whole-texture path instead.
[ -z "${BERINGIA_TRIAL_READ_WHOLE:-}" ] || patch+=" && python3 -I tools/disk/probe-daemon.py org.beringia.readwhole tools/macos/read-whole.sh \"\$MNT\""
if [ -n "$proxy" ] && [ "$proxy" != 0 ]; then
	# socks5h for curl and socks5 for Chrome name the same listener; the h makes curl's DNS remote too.
	probeproxy=$proxy
	[ "${probeproxy#socks5://}" = "$probeproxy" ] || probeproxy=socks5h://${probeproxy#socks5://}
	patch+=" && python3 -I tools/disk/probe-daemon.py org.beringia.netprobe tools/macos/netprobe.sh 20 $(q "$probeproxy") \"\$MNT\""
fi
patch+=" && python3 -I tools/disk/gui-user.py"	# experiment.sh appends the mount point to the last command

# WindowServer's own unified-log lines about compositing, Metal, CoreDisplay and the GPU
wslog() {
	python3 -I - "$1" "$2" << 'EOF'
import collections, gzip, json, re, sys
src, out = sys.argv[1], sys.argv[2]
want = re.compile(r"composit|Metal|MTL|ccelerat|IOGPU|GPU|IOSurface|CoreDisplay|CARenderServer|render|m2v|vulkan|"
                  r"device open|xm2v|dzn|Direct3D|capabilit|display pipe|DisplayPipe|transaction|IOP", re.I)
skip = re.compile(r"iohid|HIDMouse|HIDPointer|HIDScroll|HIDTrackpad", re.I)
seen, first = collections.Counter(), {}
with gzip.open(src, "rt", errors="replace") as f:
    for line in f:
        try:
            e = json.loads(line)
        except ValueError:
            continue
        if "WindowServer" not in str(e.get("process", "")):
            continue
        msg = str(e.get("message", "")).replace("\n", " ")
        if not want.search(msg) or skip.search(msg):
            continue
        key = (str(e.get("subsystem", ""))[:40], re.sub(r"0x[0-9a-f]+|\b\d{3,}\b", "#", msg)[:500])
        seen[key] += 1
        first.setdefault(key, str(e.get("timestamp", ""))[11:19])
with open(out, "w") as o:
    for key, n in sorted(seen.items(), key=lambda kv: first[kv[0]]):
        o.write("%s %5d %s: %s\n" % (first[key], n, key[0], key[1]))
print("%d distinct WindowServer lines" % len(seen))
EOF
}

# The display pipe's decision counters as "presents submit validate perform", from trial/pipe.txt (the trace lines the
# loop below greps out): the 10 s counter line and the step lines carry the running begin/end/validate/perform/submit,
# and the counters line and the present line carry the running total presents ("N in all"). All 0 when the pipe never
# logged them (a variant without the pipe).
displaycounts() {
	python3 -I - "$1" << 'EOF'
import re, sys
try:
    with open(sys.argv[1], "r", errors="replace") as f:
        text = f.read()
except OSError:
    text = ""
n = {"presents": 0, "submit": 0, "validate": 0, "perform": 0}
for m in re.finditer(r"begin \d+ end \d+ validate (\d+) perform (\d+) submit (\d+)", text):
    n["validate"] = max(n["validate"], int(m.group(1)))
    n["perform"] = max(n["perform"], int(m.group(2)))
    n["submit"] = max(n["submit"], int(m.group(3)))
for m in re.finditer(r"\bpresents (\d+)", text):
    n["presents"] = max(n["presents"], int(m.group(1)))
for m in re.finditer(r"\b(\d+) in all\b", text):
    n["presents"] = max(n["presents"], int(m.group(1)))
print("%d %d %d %d" % (n["presents"], n["submit"], n["validate"], n["perform"]))
EOF
}

gpud_pid='' watch_pid='' net_configured=0
stop_gpud() {
	# the watcher has usually ended with the run (the module went): kill finds nothing then
	[ -z "$watch_pid" ] || { kill "$watch_pid" 2> /dev/null || true; wait "$watch_pid" 2> /dev/null || true; watch_pid=; }
	pkill -TERM -f "$gpud" 2> /dev/null && sleep 2
	pkill -KILL -f "$gpud" 2> /dev/null || true
	if [ "$net_configured" = 1 ]; then
		"$root/tools/net/beringia-net.sh" down > /dev/null 2>&1 || true
		net_configured=0
	fi
}
trap stop_gpud EXIT

# A live window onto the trial, so the screen can be watched while it runs (BERINGIA_TRIAL_VIEW=0 turns it off).
# View-only by default: it never injects input into a trial. A demo kept for use (BERINGIA_TRIAL_KEEP plus
# BERINGIA_TRIAL_VIEW_INPUT) runs it with input instead. It waits for the framebuffer the boot publishes, then
# attaches; with the link fixed it takes beringia-gpud's frames, else the framebuffer.
viewer_pid=
start_viewer() {
	local vo=--view-only

	[ "${BERINGIA_TRIAL_VIEW:-1}" = 0 ] && return 0
	[ -z "${BERINGIA_TRIAL_VIEW_INPUT:-}" ] || vo=
	( for _ in $(seq 180); do [ -c /dev/beringia-fb ] && break; sleep 1; done
	  [ -c /dev/beringia-fb ] || exit 0
	  exec env XDG_RUNTIME_DIR=/mnt/wslg/runtime-dir WAYLAND_DISPLAY=wayland-0 \
	      "$root/tools/viewer/beringia-viewer" --instance 0 $vo ) &
	viewer_pid=$!
}
stop_viewer() {
	[ -z "$viewer_pid" ] || { kill "$viewer_pid" 2> /dev/null || true; wait "$viewer_pid" 2> /dev/null || true; viewer_pid=; }
}

failed=0
for v in "$@"; do
	args="$desktop" fbcache=0 present=0 label=${v//+/-}
	while [[ $v == *+* ]]; do
		case ${v##*+} in
		fbcache) fbcache=1; args+=" beringia_fbcache=1" ;;
		reconnect) args+=" beringia_fbreconnect=1" ;;
		pipereg) args+=" beringia_pipereg=1" ;;
		t4probe) args+=" beringia_t4probe=1" ;;
		t4steal) args+=" beringia_t4probe=1 beringia_t4steal=1" ;;
		connects) args+=" beringia_earlyopen=0 beringia_connects=1" ;;
		fbprobe) args+=" beringia_fbprobe=1" ;;
		noap) args+=" beringia_noaperture=1" ;;
		probe) args=${args/beringia_probe=1/beringia_probe=2} ;;
		fbassoc) args+=" beringia_fbassoc=1" ;;
		fbattr) args+=" beringia_fbattr=1" ;;
		fbmsg) args+=" beringia_fbmsg=1" ;;
		present) present=1; args+=" beringia_present=1" ;;
		present2) present=1; args+=" beringia_present=2" ;;	# send first; copy into the framebuffer only when the send fails
		*) die "variant $v: +${v##*+}? (+fbcache, +reconnect, +pipereg, +t4probe, +t4steal, +connects, +fbprobe, +noap, +probe, +fbassoc, +fbattr, +fbmsg, +present, +present2)" ;;
		esac
		v=${v%+*}
	done
	case $v in
	cpu) args+=" beringia_metal=1" ;;
	res) args+=" beringia_metal=2" ;;
	gpu) args+=" beringia_metal=2 beringia_metal_gpu=1" ;;
	pipe) args=${args/beringia_accel=0/beringia_accel=1}; args+=" beringia_metal=2" ;;
	pipe-cpu) args=${args/beringia_accel=0/beringia_accel=1}; args+=" beringia_metal=1" ;;
	*) die "variant $v: want cpu, res, gpu, pipe or pipe-cpu" ;;
	esac
	export BERINGIA_BOOT_ARGS="$args"
	tmp=$(mktemp -d)
	chmod 755 "$tmp"
	if [[ $args == *beringia_metal=2* ]]; then
		# the daemon serves only rings opened after it started: start it as soon as the loader is in
		(
			for _ in $(seq 1200); do
				[ -c /dev/beringia-gpu ] && [ -d /sys/module/beringia_xnu ] &&
					[ "$(stat -c %U /dev/beringia-gpu)" = "$owner" ] && break
				sleep 0.5
			done
			[ -d /sys/module/beringia_xnu ] || { echo "trial: no run to serve"; exit 1; }
			first=$(cat /sys/module/beringia_xnu/parameters/linux_cpu) count=$(cat /sys/module/beringia_xnu/parameters/ncpus)
			others=$(seq 0 $(($(nproc) - 1)) | awk -v a="$first" -v b="$((first + count - 1))" '$1 < a || $1 > b' | paste -sd,)
			echo "$(date +%T) beringia-gpud -i 0 on Linux CPUs $others (hosted: $first-$((first + count - 1)))" > "$tmp/gpud.log"
			XM2V_STATS=1 taskset -c "$others" setpriv --reuid="$owner" --regid="$(id -g "$owner")" --init-groups \
				env HOME="$(getent passwd "$owner" | cut -d: -f6)" USER="$owner" "$gpud" -i 0 \
				/usr/lib/x86_64-linux-gnu/libvulkan.so.1 "$dzn/dzn_icd.json" "$dzn/cache/m2v" >> "$tmp/gpud.log" 2>&1 &
			g=$!
			while [ -d /sys/module/beringia_xnu ]; do
				echo "$(date +%T) $(cat /sys/class/misc/beringia-gpu/stats 2> /dev/null)" >> "$tmp/gpu-stats.txt"
				kill -0 "$g" 2> /dev/null || { echo "$(date +%T) trial: beringia-gpud exited" >> "$tmp/gpud.log"; break; }
				sleep 5
			done
			wait "$g" 2> /dev/null
		) &
		watch_pid=$!
	fi
	status=0
	nf=
	[ "$fbcache" = 0 ] || nf=BERINGIA_PERF_NO_FLUSH=1	# the write-back framebuffer needs no flush (chrome-set.sh)
	start_viewer
	# Fast iteration: BERINGIA_TRIAL_SHOTS/SETTLE/DO shorten the soak and can skip the Chrome
	# measurement (the full run's defaults are unchanged).  A probe boot that only needs the pipe's
	# first minutes can use, for example, BERINGIA_TRIAL_SHOTS=90,150 BERINGIA_TRIAL_SETTLE=3
	# BERINGIA_TRIAL_DO= (empty skips the --do action).
	shots=${BERINGIA_TRIAL_SHOTS:-120,240,480}
	settle=${BERINGIA_TRIAL_SETTLE:-15}
	if [ -n "${BERINGIA_TRIAL_DO+x}" ]; then
		doarg=$BERINGIA_TRIAL_DO
	else
		doarg="250:env BERINGIA_PERF_VIEWER=0 $nf tools/perf/chrome-set.sh $label"
	fi
	exp=( "$root/scripts/run/experiment.sh" --note "T12 trial $label: $args" --shots "$shots" --settle "$settle"
		--image-patch "$patch" )
	# chrome-demo.sh brings the guest link up here too. Without this, en0 gets no DHCP/DNS and Chrome has no
	# default route or NAT. BERINGIA_TRIAL_NET=0 is an explicit offline-only experiment, not the desktop default.
	if [ "${BERINGIA_TRIAL_NET:-1}" != 0 ]; then
		net_configured=1
		exp+=( --do "3:tools/net/beringia-net.sh up" )
	fi
	[ -z "$doarg" ] || exp+=( --do "$doarg" )
	[ -z "${BERINGIA_TRIAL_KEEP:-}" ] || exp+=( --keep-running )
	"${exp[@]}" 2>&1 | tee "$tmp/experiment.log" || status=$?
	if [ -n "${BERINGIA_TRIAL_KEEP:-}" ]; then
		# The run is kept on purpose: the daemon and the window belong to it (Metal commands from a kept
		# guest must still be served; without beringia-gpud every present falls back to the CPU copy).
		echo "trial: keeping beringia-gpud and the viewer with the run; stop with scripts/run/stop.sh"
	else
		stop_viewer
		stop_gpud
	fi
	run_id=$(sed -n 's/^==> experiment \([0-9]\{8\}-[0-9]\{6\}\(-i[0-9]\)\{0,1\}\).*/\1/p' "$tmp/experiment.log" | head -1)
	run_dir=${BERINGIA_RUNS_DIR:-$BERINGIA_WIN_DIR/runs}/$run_id
	[ -n "$run_id" ] && [ -d "$run_dir" ] || { rm -rf "$tmp"; die "$label: experiment.sh made no run directory (exit $status)"; }
	mkdir -p "$run_dir/trial"
	cp "$tmp"/*.log "$tmp"/*.txt "$run_dir/trial/" 2> /dev/null || true
	[ -n "${BERINGIA_TRIAL_KEEP:-}" ] || rm -rf "$tmp"	# kept: gpud still writes $tmp/gpud.log
	"$root/tools/debug/run-files.sh" "$run_id" /var/tmp/org.beringia.top.log || true
	cp "$run_dir/files/var_tmp_org.beringia.top.log" "$run_dir/trial/top.log" 2> /dev/null || true
	if [ -n "$proxy" ] && [ "$proxy" != 0 ]; then
		"$root/tools/debug/run-files.sh" "$run_id" /var/tmp/org.beringia.netprobe.log || true
		cp "$run_dir/files/var_tmp_org.beringia.netprobe.log" "$run_dir/trial/netprobe.log" 2> /dev/null || true
	fi
	grep -a 'AGXDISC' "$run_dir/trial/../trace.txt" | sed 's/\r$//' > "$run_dir/trial/agxdisc.txt" || true
	grep -a -E 'Beringia(Accelerator|DisplayPipe|DisplayMachine|DisplayHost|MetalAccelerator|GPUControl|Type4)|AGXDeviceUserClient' \
		"$run_dir/trace.txt" | sed 's/\r$//' > "$run_dir/trial/pipe.txt" || true
	[ ! -f "$run_dir/macos-logs/unifiedlog.jsonl.gz" ] || wslog "$run_dir/macos-logs/unifiedlog.jsonl.gz" "$run_dir/trial/ws.txt" || true
	read -r d_presents d_submit d_validate d_perform <<< "$(displaycounts "$run_dir/trial/pipe.txt")"
	{
		echo "trial $label: run $run_id ($args), experiment.sh exit $status"
		grep -a -E 'Software compositor|compositor' "$run_dir/trial/ws.txt" 2> /dev/null | head -5 || true
		grep -a -E 'XnuCpuMetal|xm2v|device open' "$run_dir/trial/ws.txt" 2> /dev/null | head -5 || true
		echo "rings opened: $(grep -c ' ring #1 ring ' "$run_dir/trial/agxdisc.txt" 2> /dev/null || echo 0)"
		grep -a ' WindowServer ring ' "$run_dir/trial/agxdisc.txt" 2> /dev/null | head -5 || true
		grep -a -E 'WindowServer open' "$run_dir/trial/agxdisc.txt" 2> /dev/null | head -8 || true
		echo "pipe: $(grep -c 'presents (' "$run_dir/trial/pipe.txt" 2> /dev/null || true) windows with presents"
		grep -a -E 'presents \(|display ring|Metal device is on|presenting IOSurface|step |attribute ' "$run_dir/trial/pipe.txt" \
			2> /dev/null | tail -12 || true
		echo "display: presents=$d_presents submit=$d_submit validate=$d_validate perform=$d_perform"
		case $v in
		pipe|pipe-cpu)
			# the pipe is the variant that does present through the accelerator: no presents at all is a failure, not a quiet pass
			if [ "$d_presents" = 0 ]; then
				echo "FAILLINE: display: no presents"
				failed=1
			fi ;;
		esac
		if [ "$present" = 1 ]; then
			ppath=none
			if [ -f "$run_dir/trial/gpud.log" ] && \
				grep -a -i -E 'present|display|plane' "$run_dir/trial/gpud.log" > /dev/null 2>&1; then
				ppath=daemon
			elif grep -a -E 'display ring ([0-9]+ )?open' "$run_dir/trial/pipe.txt" > /dev/null 2>&1; then
				ppath=kext
			fi
			echo "present-path: $ppath"
		fi
		tail -2 "$run_dir/trial/gpu-stats.txt" 2> /dev/null || true
		# The Dock's Safari tile points into the App cryptex; without the image step it is a question mark. A run
		# that has BERINGIA_APP_CRYPTEX must show the step's line in the image patch output.
		if [ -n "${BERINGIA_APP_CRYPTEX:-}" ]; then
			if grep -q "safari-app: Safari installed" "$run_dir/trial/experiment.log" 2> /dev/null; then
				echo "safari: installed from the App cryptex"
			else
				echo "FAILLINE: safari: the App cryptex step did not install Safari"
				failed=1
			fi
		fi
		grep -E '^(kernel|screenshots|crash reports)' "$run_dir/summary.txt" 2> /dev/null || true
		ls "$run_dir/perf" 2> /dev/null | head -30 || true
	} > "$run_dir/trial/summary.txt"
	cat "$run_dir/trial/summary.txt"
	if [ -n "${BERINGIA_TRIAL_KEEP:-}" ]; then
		# Stay in the job so the daemon supervisor (and thus the display ring) and the viewer live as long
		# as the kept run does; runq keeps the slot until scripts/run/stop.sh ends the run, which unloads
		# the module and ends this wait.
		echo "trial: kept run; waiting for the module to go (scripts/run/stop.sh ends it)"
		while [ -d /sys/module/beringia_xnu ]; do sleep 5; done
	fi
	# the drag measurement's frame rate, when drag-fps.sh and its input are there: keep its numbers with the run's
	if [ -x "$root/gpu/dxg/scripts/drag-fps.sh" ] && [ -f "$run_dir/trial/drag.json" ]; then
		mkdir -p "$run_dir/perf"
		"$root/gpu/dxg/scripts/drag-fps.sh" "$run_dir/trial/drag.json" >> "$run_dir/perf/perf.txt" 2>&1 || true
	fi
	echo "trial $label: run $run_id"
done
exit "$failed"
