#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The display acceptance test: a real-machine run (a runq job; runs as root) of the capture probe on the pipe+present2
# GPU variant, the display path a customer uses. It puts its probes on the screen (a red and green test window, a
# screen-capture permission prompt) and has the viewer draw its frame-rate badge. To use the desktop, without any of
# that: scripts/run/desktop.sh.
#
#   bash tests/acceptance/display-acceptance.sh       no arguments; the switches are the ACCEPT_* variables below
#
# It works in the tree it is in (the repository root is two directories up). That tree needs:
#   - its own local.env: scripts/lib/env.sh takes BERINGIA_BUILD, BERINGIA_WIN_DIR and BERINGIA_RUNS_DIR from it
#     (without one the build root falls back to $BERINGIA_WORK/build and BERINGIA_RUNS_DIR is empty);
#   - a built tools/viewer/beringia-viewer (make -C tools/viewer, docs/usage.md): the boot is never headless.
# The evidence goes to $BERINGIA_WORK/acceptance/display-<time>/ (docs/development/testing.md).
#
# The boot is the acceptance note's variant: beringia_pci=1 beringia_accel=1 beringia_metal=2
# beringia_present=2, with the XnuCpuMetal bundle and the CoreDisplay prefs in the per-run image, and
# beringia-gpud serving the display ring to the live viewer. WindowServer takes the remote device (its ring): no
# shader compiler runs in it, so its sandbox stays as macOS ships it, JIT denied (run 20261207-155131: WindowServer's
# ring open, no device-open failure, 2414 frames shown).
#
# Phases:
#   A. boot with redwindow (steady, layer 0) + capture-probe --owner redwindow --delay 30 --seconds 60,
#      a system-TCC path grant for ScreenCapture and sshd (remote-login.py); the account and the hosted settings
#      are the golden image's (tools/disk/warm-golden.sh), and the two display tools run only as overrides;
#      keep the live viewer (beringia-viewer --view-only --fps) up for the whole run.
#   B. over ssh: kickstart tccd (grant survival), seed the user TCC database with the same row if phase A
#      shows preflight=0, start redwindow2 (wait-go.sh + redwindow --resize/--hide/--show/--close)
#      and relaunch the probe agent: second start after the tccd restart, plus window geometry/hide/close handling.
#   Then stop the run, harvest the guest logs, and print a summary. ACCEPT_KEEP_RUN=1 leaves it running instead.
set -uo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd) || exit 1
cd "$repo" || exit 1
. scripts/lib/env.sh
ev=$BERINGIA_WORK/acceptance/display-$(date +%Y%m%d-%H%M%S)
mkdir -p "$ev" || exit 1
say() { printf '%s %s\n' "$(date +%H:%M:%S)" "$*" | tee -a "$ev/run.log"; }
say "evidence=$ev"

# ---- pipe+present2 GPU variant (docs/research/2026-12-05-route-c-v1-acceptance.md) ---------------
owner=$(stat -c %U "$repo")
gpud=$BERINGIA_GPUD_OUT/beringia-gpud	# the gpud artifact (scripts/lib/env.sh)
dzn=$BERINGIA_WORK/gpu/dzn
rc=$BERINGIA_WORK/gpu/dzn/remote-client
# Instrumented variant: XCM PERF is compiled in (BERINGIA_XCM_PERF_DEFAULT=1). The WindowServer job's
# EnvironmentVariables did not reach the process (2026-12-06: the run disk's plist carries the key, the
# decoded unified log has zero XCM PERF lines; the 15 display acceptance runs that set it, 2026-12-06 to 12-07, logged "not in
# WindowServer env" over ssh), so the runtime opt-in is not usable for this job and the image patch does not set it.
perf_rc=$BERINGIA_WORK/gpu/dzn/remote-client-perf
# Run-level switches (docs/superpowers/plans/2026-12-06-readback-cost-runs.md):
#   ACCEPT_READ_WHOLE=0|1   put /var/tmp/xm2v-read-whole in the run image (whole-surface readback vs changed pages)
#   ACCEPT_BUNDLE_DIR=DIR   use this remote-client variant (perf / flush / fused)
#   ACCEPT_FLUSH_TRACE=1    harvest the compile-time XCM FLUSH trace through log show
#   ACCEPT_DISPLAY=default|stable   stable disables the login-time display configuration jobs (boot UI A/B)
#   ACCEPT_BOOT_ONLY=1      boot to the desktop and stop; no probe phases (boot UI runs)
#   ACCEPT_BOOT_SECONDS=N   short verification: one shot at N s and stop at once, no orderly shutdown
#   ACCEPT_COREDISPLAY=default|iop  iop turns on the DisplaySurfacePool prefs (useIOP + displaySurfaceUsesIOSurface)
#   ACCEPT_GATE=NAME        the preflight gate (unset: display-acceptance); ACCEPT_GATE= (set and empty) boots with no gate, as the
#                       boot UI runs do
read_whole=${ACCEPT_READ_WHOLE:-0}
display=${ACCEPT_DISPLAY:-default}
boot_only=${ACCEPT_BOOT_ONLY:-0}
boot_seconds=${ACCEPT_BOOT_SECONDS:-0}
coredisplay=${ACCEPT_COREDISPLAY:-default}
bundle_dir=${ACCEPT_BUNDLE_DIR:-$perf_rc}
export BERINGIA_GATE=${ACCEPT_GATE-display-acceptance}
export BERINGIA_BOOT_ARGS="-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_no_coredump=1 beringia_pci=1 beringia_accel=1 amfi_get_out_of_my_way=1 beringia_probe=1 beringia_metal=2 beringia_present=2"
say "golden: $BERINGIA_GOLDEN"
say "boot args: $BERINGIA_BOOT_ARGS"
for f in "$gpud" "$dzn/dzn_icd.json" "$bundle_dir/XnuCpuMetal.bundle"; do
  [ -e "$f" ] || { say "missing GPU prerequisite: $f"; exit 1; }
done

# ---- live viewer: the boot must never be headless ------------------------------------------------
# It starts in the background once the boot has published the framebuffer: check before the boot that it can start
# (built, not older than its sources, takes --fps), or refuse the run (scripts/lib/viewer.sh).
. scripts/lib/viewer.sh
why=$(viewer_check "$repo") || { say "viewer: $why"; exit 1; }
# --fps: the frame-rate badge, and with it a commit every second while the screen stands still. viewer.log's rate
# counts those commits; tools/debug/rates.py reports it and tests/gpu/display_write_check.py gates it against the
# 7.4 fps baseline measured with them (docs/research/2026-12-06-zero-copy-protocol.md), so the display acceptance test keeps the badge.
( for _ in $(seq 300); do [ -c /dev/beringia-fb ] && break; sleep 1; done
  [ -c /dev/beringia-fb ] || { echo "viewer: no /dev/beringia-fb appeared" >&2; exit 0; }
  exec env XDG_RUNTIME_DIR=/mnt/wslg/runtime-dir WAYLAND_DISPLAY=wayland-0 \
    "$repo/tools/viewer/beringia-viewer" --instance 0 --view-only --fps
) >"$ev/viewer.log" 2>&1 &
viewer=$!
say "viewer pid=$viewer"

# beringia-gpud serves the display ring (present2) for the viewer; start it as soon as the loader's
# device is there, as gpu/dxg/scripts/ws-metal-trial.sh does.
(
  for _ in $(seq 1200); do
    [ -c /dev/beringia-gpu ] && [ -d /sys/module/beringia_xnu ] &&
      [ "$(stat -c %U /dev/beringia-gpu 2>/dev/null)" = "$owner" ] && break
    sleep 0.5
  done
  [ -d /sys/module/beringia_xnu ] || { echo "gpud: no run to serve"; exit 1; }
  first=$(cat /sys/module/beringia_xnu/parameters/linux_cpu)
  count=$(cat /sys/module/beringia_xnu/parameters/ncpus)
  others=$(seq 0 $(($(nproc) - 1)) | awk -v a="$first" -v b="$((first + count - 1))" '$1 < a || $1 > b' | paste -sd,)
  echo "$(date +%T) beringia-gpud -i 0 on Linux CPUs $others (hosted: $first-$((first + count - 1)))"
  XM2V_STATS=1 taskset -c "$others" setpriv --reuid="$owner" --regid="$(id -g "$owner")" --init-groups \
    env HOME="$(getent passwd "$owner" | cut -d: -f6)" USER="$owner" \
    "$gpud" -i 0 /usr/lib/x86_64-linux-gnu/libvulkan.so.1 "$dzn/dzn_icd.json" "$dzn/cache/m2v"
) >>"$ev/gpud.log" 2>&1 &
gpud_waiter=$!
say "gpud waiter pid=$gpud_waiter"

# ---- image patch --------------------------------------------------------------------------------
mac=$BERINGIA_BUILD/tools/macos
# One && chain, the short boot's window list and the last step grouped into it: experiment.sh stops the run when the
# command fails, so no step may sit behind an || or before a command whose success would stand for it
# (tests/tools/test_display_acceptance_image_patch.py). The mount is the golden container's Data volume alone (experiment.sh,
# tools/disk/container-mount.sh), so every step writes the Data volume: test instrumentation, preferences, TCC, the
# account; nothing here changes the operating system on the System volume (tests/tools/test_image_patch_data_only.py).
patch="patch() { m=\$1; \
python3 -I tools/disk/copy-into.py \"$bundle_dir/XnuCpuMetal.bundle\" /Library/GPUBundles/XnuCpuMetal.bundle \"\$m\" && \
python3 -I tools/disk/copy-into.py \"$mac/windowlist\" /usr/local/bin/beringia-windowlist \"\$m\" && \
{ [ ! -d \"$BERINGIA_BUILD/tools/audio/BeringiaAudio.driver\" ] || python3 -I tools/disk/copy-into.py \"$BERINGIA_BUILD/tools/audio/BeringiaAudio.driver\" /Library/Audio/Plug-Ins/HAL/BeringiaAudio.driver \"\$m\"; } && \
{ [ $boot_seconds -le 0 ] || python3 -I tools/disk/probe-daemon.py --aqua org.beringia.windowlist \"$mac/windowlist\" \"\$m\"; } && \
{ [ \"$coredisplay\" != iop ] || python3 -I tools/disk/core-display-prefs.py \"\$m\" 1 1; } && \
{ [ \"$display\" = default ] || python3 -I tools/disk/display-stable.py \"\$m\" $display; } && \
python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow \"$mac/redwindow\" --level 0 --seconds 300 --animate 120 \"\$m\" && \
python3 -I tools/disk/probe-daemon.py --aqua org.beringia.redwindow2 \"$repo/tools/macos/wait-go.sh\" /var/tmp/redwindow2-go --level 0 --seconds 120 --animate 120 --resize 45 --hide 55 --show 60 --close 85 \"\$m\" && \
python3 -I tools/disk/probe-daemon.py --aqua org.beringia.capture-probe \"$mac/capture-probe\" --owner redwindow --delay 30 --seconds 60 --fps 120 --verbose \"\$m\" && \
python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe \"\$m\" && \
python3 -I tools/disk/tcc-grant.py --user kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe \"\$m\" && \
python3 -I tools/disk/remote-login.py \"\$m\" && \
if [ \"$read_whole\" = 1 ]; then touch \"\$m/private/var/tmp/xm2v-read-whole\"; else rm -f \"\$m/private/var/tmp/xm2v-read-whole\"; fi; }; patch"

say "booting (experiment.sh --keep-running)"
shots=60,120,180
[ "$boot_only" = 1 ] && shots=60,120
[ "$boot_seconds" -gt 0 ] && shots=$boot_seconds
# Short verification boots also sample the guest's login window and capture the display-association
# evidence in-guest (docs/research/2026-12-07-display-association-and-login-rootcause.md).
actions=(--do "3:tools/net/beringia-net.sh up")
if [ "$boot_seconds" -gt 0 ]; then
  actions+=(--do "4:tools/debug/boot-window-diag.sh $ev")
  actions+=(--do "10:tools/debug/boot-window-diag.sh $ev")
  actions+=(--do "20:tools/debug/boot-window-diag.sh $ev")
  actions+=(--do "34:tools/debug/boot-window-diag.sh $ev")
  actions+=(--do "36:tools/debug/boot-display-diag.sh $ev")
fi
scripts/run/experiment.sh --note "display acceptance" --keep-running --shots "$shots" \
  "${actions[@]}" --image-patch "$patch" 2>&1 | tee -a "$ev/experiment.log"
rc=${PIPESTATUS[0]}
say "experiment exit=$rc"
if [ "$rc" -ne 0 ]; then
  say "display acceptance abort: the run did not boot"
  kill "$gpud_waiter" 2>/dev/null; pkill -f "$gpud" 2>/dev/null
  kill "$viewer" 2>/dev/null; wait "$viewer" 2>/dev/null; exit "$rc"
fi
rundir=$(ls -dt "${BERINGIA_RUNS_DIR:-$BERINGIA_WIN_DIR/runs}"/*/ 2>/dev/null | head -1)
runid=$(basename "$rundir")
say "run id $runid (dir $rundir)"
cp "$rundir/meta.txt" "$ev/meta.txt" 2>/dev/null || say "no meta.txt in $rundir"

# Boot UI runs: the boot is the experiment; give the desktop a moment, stop, and keep the evidence
# (the viewer/fb captures and gpud.log's FRAME trace already hold what the run is for).
if [ "$boot_only" = 1 ] || [ "$boot_seconds" -gt 0 ]; then
  if [ "$boot_seconds" -gt 0 ]; then
    say "short-boot: ${boot_seconds} s up; stopping without an orderly shutdown"
    BERINGIA_SHUTDOWN=0 scripts/run/stop.sh > /dev/null 2>&1
  else
    say "boot-only: settling 20 s, then stopping"
    sleep 20
    scripts/run/stop.sh > /dev/null 2>&1
  fi
  kill "$gpud_waiter" 2>/dev/null; pkill -f "$gpud" 2>/dev/null
  kill "$viewer" 2>/dev/null; wait "$viewer" 2>/dev/null
  say "boot-only done; evidence $ev (run $runid)"
  exit 0
fi

# ---- guest ssh ----------------------------------------------------------------------------------
cat >"$ev/askpass.sh" <<'EOF'
#!/bin/sh
printf '%s\n' "${BERINGIA_GUEST_PASSWORD:-beringia}"
EOF
chmod 700 "$ev/askpass.sh"
export BERINGIA_GUEST_PASSWORD=beringia
export SSH_ASKPASS="$ev/askpass.sh" SSH_ASKPASS_REQUIRE=force DISPLAY=:0
ssh_run() { ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
  -o PreferredAuthentications=password -o PubkeyAuthentication=no -o ConnectTimeout=5 \
  "beringia@$ip" "$1"; }
ip=
for _ in $(seq 180); do
  ip=$(awk '{print $3}' /run/beringia/dnsmasq.leases 2>/dev/null | grep '^192\.168\.77\.' | tail -1)
  if [ -n "$ip" ] && timeout 3 bash -c "echo >/dev/tcp/$ip/22" 2>/dev/null; then break; fi
  ip=; sleep 2
done
if [ -z "$ip" ]; then
  say "no ssh to the guest (leases: $(tr '\n' ' ' < /run/beringia/dnsmasq.leases 2>/dev/null))"
  kill "$gpud_waiter" 2>/dev/null; pkill -f "$gpud" 2>/dev/null
  kill "$viewer" 2>/dev/null; wait "$viewer" 2>/dev/null; exit 1
fi
for _ in $(seq 20); do ssh_run 'echo ssh-ok' >/dev/null 2>&1 && break; sleep 2; done
say "guest ssh at $ip"
ssh_run 'echo beringia | sudo -S -v 2>/dev/null; echo sudo-ready' >"$ev/sudo.log" 2>&1
ssh_run 'hostname; id; sysctl -n hw.model 2>/dev/null; system_profiler SPDisplaysDataType 2>/dev/null | head -30; launchctl print gui/501 2>&1 | head -5; ls -la /var/tmp/*.log 2>/dev/null; ps aux | grep -i "[r]edwindow"' >"$ev/guest-diag.log" 2>&1
ssh_run 'shasum -a 256 /Library/GPUBundles/XnuCpuMetal.bundle/Contents/MacOS/XnuCpuMetal 2>/dev/null' >"$ev/guest-bundle.sha256" 2>&1

# ---- phase A: the probe agent's first run -------------------------------------------------------
plog=/var/tmp/org.beringia.capture-probe.log
say "waiting for the first probe run"
for _ in $(seq 120); do
  txt=$(ssh_run "tail -n 6 $plog 2>/dev/null")
  [ -n "$txt" ] && printf '%s\n' "$txt" >>"$ev/probe1-tail.log"
  printf '%s\n' "$txt" | grep -Eq 'SUMMARY|no matching window|shareable content (failed|timed out)|SCStream init|startCapture failed|Assertion failed|Abort trap' && break
  sleep 5
done
ssh_run "cat $plog 2>/dev/null" >"$ev/probe1.log" 2>&1
say "run 1 log: $(grep -c . "$ev/probe1.log") lines; $([ -f "$ev/probe1.log" ] && grep -m1 'TCC preflight' "$ev/probe1.log")"

# ---- phase B: tccd restart, second agent start, window events -----------------------------------
tccd_restarted=0
if grep -q 'TCC preflight=0' "$ev/probe1.log" 2>/dev/null; then
  say "run 1 TCC preflight=0: seeding the user TCC database (system-TCC row alone did not apply)"
  ssh_run 'set -x; D="$HOME/Library/Application Support/com.apple.TCC"; mkdir -p "$D"; cp "/Library/Application Support/com.apple.TCC/TCC.db" "$D/TCC.db" && chown 501:20 "$D/TCC.db"' >"$ev/userdb-seed.log" 2>&1
else
  say "run 1 preflight=1: restarting tccd to test grant survival"
fi
before=$(ssh_run 'pgrep -x tccd' 2>/dev/null | tr -d '[:space:]')
say "phase B: tccd before=${before:-none}"
ssh_run 'echo beringia | sudo -S pkill -9 -x tccd; sleep 3' >"$ev/tccd-kill.log" 2>&1
after=$(ssh_run 'pgrep -x tccd' 2>/dev/null | tr -d '[:space:]')
printf 'before=%s after=%s\n' "${before:-none}" "${after:-none}" >"$ev/tccd-restart.log"
if [ -n "$before" ] && [ -n "$after" ] && [ "$before" != "$after" ]; then
  tccd_restarted=1
fi
say "phase B: tccd after=${after:-none} restarted=$tccd_restarted"
off=$(ssh_run "wc -c < $plog" | tr -d ' ')
off=${off:-0}
say "phase B: redwindow2 + probe relaunch (log offset $off)"
ssh_run 'date; touch /var/tmp/redwindow2-go; sleep 2; launchctl kickstart -k gui/501/org.beringia.capture-probe 2>&1 || echo beringia | sudo -S launchctl kickstart -k gui/501/org.beringia.capture-probe 2>&1' >"$ev/phase-b.log" 2>&1
sleep 3
ssh_run 'launchctl print gui/501/org.beringia.capture-probe 2>&1 | head -30; tail -n 5 /var/tmp/org.beringia.redwindow2.log 2>/dev/null' >>"$ev/phase-b.log" 2>&1
sleep 30
ssh_run 'hostname; sysctl -n hw.ncpu; top -l 2 -s 1 -o cpu' >"$ev/guest-top.log" 2>&1
ssh_run 'echo beringia | sudo -S sample WindowServer 3 1 -file /var/tmp/ws.sample >/dev/null 2>&1; cat /var/tmp/ws.sample' >"$ev/windowserver-sample.txt" 2>&1
say "waiting for the second probe run"
for _ in $(seq 60); do
  txt=$(ssh_run "tail -c +$((off + 1)) $plog 2>/dev/null | tail -n 6")
  [ -n "$txt" ] && printf '%s\n' "$txt" >>"$ev/probe2-tail.log"
  printf '%s\n' "$txt" | grep -Eq 'SUMMARY|no matching window|shareable content (failed|timed out)|SCStream init|startCapture failed|Assertion failed|Abort trap' && break
  sleep 5
done
ssh_run "tail -c +$((off + 1)) $plog 2>/dev/null" >"$ev/probe2.log" 2>&1
ssh_run 'cat /var/tmp/org.beringia.redwindow2.log 2>/dev/null; echo ---; tail -n 10 /var/tmp/org.beringia.redwindow.log 2>/dev/null' >"$ev/redwindow.log" 2>&1
ssh_run 'echo beringia | sudo -S log show --last 20m --info --debug --predicate "eventMessage CONTAINS \"XCM PERF\"" 2>/dev/null | tail -n 300' >"$ev/xcm-perf.log" 2>&1
if [ "${ACCEPT_FLUSH_TRACE:-0}" = 1 ]; then
  ssh_run 'echo beringia | sudo -S log show --last 30m --predicate "eventMessage CONTAINS \"XCM FLUSH\"" 2>/dev/null | tail -n 5000' >"$ev/xcm-flush.log" 2>&1
  say "flush trace: $(grep -c 'XCM FLUSH' "$ev/xcm-flush.log" 2>/dev/null) lines"
fi
say "run 2 log: $(grep -c . "$ev/probe2.log") lines; $(grep -m1 'TCC preflight' "$ev/probe2.log")"

# ---- summary ------------------------------------------------------------------------------------
{
  echo "run_id=$runid"
  echo "read_whole=$read_whole"
  echo "display=$display"
  echo "coredisplay=$coredisplay"
  echo "bundle_dir=$bundle_dir"
  echo "preflight_meta=$(grep -E '^(gate|commit|git_dirty|artifacts|golden_sha256|boot_args)=' "$ev/meta.txt" 2>/dev/null | tr '\n' ';')"
  echo "phaseA_preflight=$(grep -m1 -o 'TCC preflight=[01]' "$ev/probe1.log" 2>/dev/null)"
  echo "phaseA_selected=$(grep -m1 -o "selected id=[0-9]* owner='[^']*'" "$ev/probe1.log" 2>/dev/null)"
  echo "phaseA_summary=$(grep -m1 'SUMMARY' "$ev/probe1.log" 2>/dev/null)"
  echo "phaseA_min_fps=$(awk '/ t=.* fps=/{match($0,/fps=[0-9.]+/); f=substr($0,RSTART+4,RLENGTH-4)+0; if(n==0||f<min)min=f; n++} END{if(n)printf "%.1f",min}' "$ev/probe1.log" 2>/dev/null)"
  echo "phaseA_dirty_max=$(awk '/dirty=/{for(i=1;i<=NF;i++) if($i ~ /^dirty=/){split($i,a,"="); if(a[2]+0>m)m=a[2]+0}} END{print m+0}' "$ev/probe1.log" 2>/dev/null)"
  echo "phaseB_preflight=$(grep -m1 -o 'TCC preflight=[01]' "$ev/probe2.log" 2>/dev/null)"
  echo "phaseB_selected=$(grep -m1 -o "selected id=[0-9]* owner='[^']*'" "$ev/probe2.log" 2>/dev/null)"
  echo "phaseB_summary=$(grep -m1 'SUMMARY' "$ev/probe2.log" 2>/dev/null)"
  echo "phaseB_min_fps=$(awk '/ t=.* fps=/{match($0,/fps=[0-9.]+/); f=substr($0,RSTART+4,RLENGTH-4)+0; if(n==0||f<min)min=f; n++} END{if(n)printf "%.1f",min}' "$ev/probe2.log" 2>/dev/null)"
  echo "redwindow_events=$(grep -E 'resize|hide|show|close|done' "$ev/redwindow.log" 2>/dev/null | tr '\n' ';')"
  echo "tccd_restarted=$tccd_restarted"
} | tee "$ev/summary.txt"

if [ "${ACCEPT_KEEP_RUN:-0}" = 1 ]; then
  say "kept running: stop with scripts/run/stop.sh; viewer pid $viewer"
  wait "$viewer"
  exit 0
fi
say "stopping the run"
scripts/run/stop.sh >"$ev/stop.log" 2>&1 || true
sleep 2
pkill -f "$gpud" 2>/dev/null || true
kill "$gpud_waiter" 2>/dev/null || true
kill "$viewer" 2>/dev/null; wait "$viewer" 2>/dev/null
mkdir -p "$ev/run-files"
if tools/debug/run-files.sh "$runid" /var/tmp/org.beringia.capture-probe.log \
    /var/tmp/org.beringia.redwindow.log /var/tmp/org.beringia.redwindow2.log >"$ev/run-files.log" 2>&1; then
  cp -a "$BERINGIA_WIN_DIR/runs/$runid/files/." "$ev/run-files/" 2>/dev/null || true
  say "harvested guest logs into $ev/run-files"
else
  say "run-files failed (see run-files.log); the ssh copies above are the evidence"
fi
say "display acceptance job done"
