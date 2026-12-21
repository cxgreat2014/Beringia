#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The display acceptance test: a real-machine run (a runq job; runs as root) of the capture probe on the pipe+present2
# GPU variant, the display path a customer uses. It puts its probes on the screen (a red and green test window, a
# screen-capture permission prompt) and has the desktop's window log its frame rate each second. To use the desktop,
# without any of that: beringia desktop.
#
#   bash tests/acceptance/display-acceptance.sh       no arguments; the switches are the ACCEPT_* variables below
#
# It works in the tree it is in (the repository root is two directories up). That tree needs:
#   - its own local.env: scripts/lib/env.sh takes BERINGIA_BUILD, BERINGIA_WIN_DIR and BERINGIA_RUNS_DIR from it
#     (without one the build root falls back to $BERINGIA_WORK/build and BERINGIA_RUNS_DIR is empty);
#   - the Windows side built (cargo xtask windows: beringia-windows.exe and beringia-relay, beringia display's
#     display_prereq): the boot is never headless.
# The evidence goes to $BERINGIA_WORK/acceptance/display-<time>/ (docs/development/testing.md).
#
# The boot is the acceptance note's variant: beringia_pci=1 beringia_accel=1 beringia_metal=2
# beringia_present=2, with the XnuCpuMetal bundle and the CoreDisplay prefs in the per-run image, and
# beringia-gpud serving the display ring to the desktop's window. WindowServer takes the remote device (its ring): no
# shader compiler runs in it, so its sandbox stays as macOS ships it, JIT denied (run 20261207-155131: WindowServer's
# ring open, no device-open failure, 2414 frames shown).
#
# Phases:
#   A. boot with redwindow (steady, layer 0) + capture-probe --owner redwindow --delay 30 --seconds 60,
#      a system-TCC path grant for ScreenCapture and sshd (image patch remote-login); the account and the hosted settings
#      are the golden image's (beringia image warm), and the two display tools run only as overrides;
#      keep the desktop's window (beringia display side: beringia-windows.exe --view-only --fps) up for the whole run.
#   B. over ssh: kickstart tccd (grant survival), seed the user TCC database with the same row if phase A
#      shows preflight=0, start redwindow2 (wait-go.sh + redwindow --resize/--hide/--show/--close)
#      and relaunch the probe agent: second start after the tccd restart, plus window geometry/hide/close handling.
#   C. the input check: poke (crates/windows/examples/poke.rs) moves the window's pointer to (200, 200) and (1500, 800)
#      and clicks each; gpud's inputs counter rises, the host's input ring is drained by macOS (queued 0), and macOS's
#      input kext logs its first record (console.log). ACCEPT_INPUT_CHECK=0 skips it.
#   D. the sound check: afplay plays a system sound twice over ssh; beringia-audiod (crates/audiod) has the window as
#      its player, and the window's received milliseconds grow. ACCEPT_SOUND_CHECK=0 skips it.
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
#   ACCEPT_BOOT_ONLY=1      boot to the desktop and stop; no probe phases (boot UI runs)
#   ACCEPT_BOOT_SECONDS=N   short verification: one shot at N s and stop at once, no orderly shutdown
#   ACCEPT_GATE=NAME        the preflight gate (unset: display-acceptance); ACCEPT_GATE= (set and empty) boots with no gate, as the
#                       boot UI runs do
read_whole=${ACCEPT_READ_WHOLE:-0}
boot_only=${ACCEPT_BOOT_ONLY:-0}
boot_seconds=${ACCEPT_BOOT_SECONDS:-0}
bundle_dir=${ACCEPT_BUNDLE_DIR:-$perf_rc}
export BERINGIA_GATE=${ACCEPT_GATE-display-acceptance}
export BERINGIA_BOOT_ARGS="-v debug=0x8 serial=3 -pmap_pcid_disable keepsyms=1 startup_debug=1 rd=disk0 beringia_no_coredump=1 beringia_pci=1 beringia_accel=1 amfi_get_out_of_my_way=1 beringia_probe=1 beringia_metal=2 beringia_present=2"
say "golden: $BERINGIA_GOLDEN"
say "boot args: $BERINGIA_BOOT_ARGS"
[ -e "$bundle_dir/XnuCpuMetal.bundle" ] || { say "missing GPU prerequisite: $bundle_dir/XnuCpuMetal.bundle"; exit 1; }

# ---- the display side: the boot must never be headless ---------------------------------------------
# The desktop's window, gpud, the relay and the sound, as beringia desktop starts them (beringia display),
# the window with --view-only (nothing typed here reaches macOS; it opens behind the focused window) and --fps (its rate
# each second in windows-acceptance.log; beringia perf rates reads its last line). Checked before the boot, so that a
# run never boots with no window.
why=$("$BERINGIA_CLI" display prereq 2>&1) || { say "$why"; exit 1; }
side_t0=$(date +%s)
"$BERINGIA_CLI" display side "$ev" acceptance --view-only --fps > "$ev/side-acceptance.txt" 2>&1 &
side_pid=$!
display_window_pid=
for _ in $(seq 150); do
  display_window_pid=$(sed -n 's/^window pid=//p' "$ev/side-acceptance.txt")
  if [ -n "$display_window_pid" ] || ! kill -0 "$side_pid" 2>/dev/null; then break; fi
  sleep 0.2
done
[ -n "$display_window_pid" ] && [ "$display_window_pid" != 0 ] ||
  { say "the display side did not start: $(tail -1 "$ev/side-acceptance.txt")"; exit 1; }
say "window pid=$display_window_pid display side pid=$side_pid"
stop_side() { kill -TERM "$side_pid" 2>/dev/null; wait "$side_pid" 2>/dev/null || true; }

# ---- image patch --------------------------------------------------------------------------------
mac=$BERINGIA_BUILD/tools/macos
# One && chain, the short boot's window list and the last step grouped into it: beringia experiment stops the run when the
# command fails, so no step may sit behind an || or before a command whose success would stand for it
# (xtask/tests/scripts.rs, display_acceptance_image_patch). The mount is the golden container's Data volume alone (beringia experiment,
# beringia image mount), so every step writes the Data volume: test instrumentation, preferences, TCC, the
# account; nothing here changes the operating system on the System volume (xtask/tests/scripts.rs, image_patch_data_only).
patch="patch() { m=\$1; \
\"\$BERINGIA_CLI\" image patch copy-into \"$bundle_dir/XnuCpuMetal.bundle\" /Library/GPUBundles/XnuCpuMetal.bundle \"\$m\" && \
\"\$BERINGIA_CLI\" image patch copy-into \"$mac/windowlist\" /usr/local/bin/beringia-windowlist \"\$m\" && \
{ [ ! -d \"$BERINGIA_BUILD/tools/audio/BeringiaAudio.driver\" ] || \"\$BERINGIA_CLI\" image patch copy-into \"$BERINGIA_BUILD/tools/audio/BeringiaAudio.driver\" /Library/Audio/Plug-Ins/HAL/BeringiaAudio.driver \"\$m\"; } && \
{ [ $boot_seconds -le 0 ] || \"\$BERINGIA_CLI\" image patch probe-daemon --aqua org.beringia.windowlist \"$mac/windowlist\" \"\$m\"; } && \
\"\$BERINGIA_CLI\" image patch probe-daemon --aqua org.beringia.redwindow \"$mac/redwindow\" --level 0 --seconds 480 --animate 120 \"\$m\" && \
\"\$BERINGIA_CLI\" image patch probe-daemon --aqua org.beringia.redwindow2 \"$repo/tools/macos/wait-go.sh\" /var/tmp/redwindow2-go --level 0 --seconds 120 --animate 120 --resize 45 --hide 55 --show 60 --close 85 \"\$m\" && \
\"\$BERINGIA_CLI\" image patch probe-daemon --aqua org.beringia.redwindow3 \"$repo/tools/macos/wait-go.sh\" /var/tmp/redwindow3-go --level 0 --seconds 120 --animate 120 \"\$m\" && \
\"\$BERINGIA_CLI\" image patch probe-daemon --aqua org.beringia.capture-probe \"$mac/capture-probe\" --owner redwindow --delay 30 --seconds 60 --fps 120 --verbose \"\$m\" && \
\"\$BERINGIA_CLI\" image patch tcc-grant kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe \"\$m\" && \
\"\$BERINGIA_CLI\" image patch tcc-grant --user kTCCServiceScreenCapture /usr/local/libexec/beringia/capture-probe \"\$m\" && \
\"\$BERINGIA_CLI\" image patch remote-login \"\$m\" && \
if [ \"$read_whole\" = 1 ]; then touch \"\$m/private/var/tmp/xm2v-read-whole\"; else rm -f \"\$m/private/var/tmp/xm2v-read-whole\"; fi; }; patch"

say "booting (beringia experiment --keep-running)"
shots=60,120,180
[ "$boot_only" = 1 ] && shots=60,120
[ "$boot_seconds" -gt 0 ] && shots=$boot_seconds
# Short verification boots also sample the guest's login window and capture the display-association
# evidence in-guest (docs/research/2026-12-07-display-association-and-login-rootcause.md).
actions=(--do '3:"$BERINGIA_CLI" net up')
if [ "$boot_seconds" -gt 0 ]; then
  actions+=(--do "4:tools/debug/boot-window-diag.sh $ev")
  actions+=(--do "10:tools/debug/boot-window-diag.sh $ev")
  actions+=(--do "20:tools/debug/boot-window-diag.sh $ev")
  actions+=(--do "34:tools/debug/boot-window-diag.sh $ev")
  actions+=(--do "36:tools/debug/boot-display-diag.sh $ev")
fi
"$BERINGIA_CLI" experiment --note "display acceptance" --keep-running --shots "$shots" \
  "${actions[@]}" --image-patch "$patch" 2>&1 | tee -a "$ev/experiment.log"
rc=${PIPESTATUS[0]}
say "experiment exit=$rc"
if [ "$rc" -ne 0 ]; then
  say "display acceptance abort: the run did not boot"
  stop_side; exit "$rc"
fi
rundir=$(ls -dt "${BERINGIA_RUNS_DIR:-$BERINGIA_WIN_DIR/runs}"/*/ 2>/dev/null | head -1)
runid=$(basename "$rundir")
say "run id $runid (dir $rundir)"
cp "$rundir/meta.txt" "$ev/meta.txt" 2>/dev/null || say "no meta.txt in $rundir"

# Boot UI runs: the boot is the experiment; give the desktop a moment, stop, and keep the evidence
# (the window's and fb captures and gpud's FRAME trace already hold what the run is for).
if [ "$boot_only" = 1 ] || [ "$boot_seconds" -gt 0 ]; then
  if [ "$boot_seconds" -gt 0 ]; then
    say "short-boot: ${boot_seconds} s up; stopping without an orderly shutdown"
    BERINGIA_SHUTDOWN=0 "$BERINGIA_CLI" stop --run > /dev/null 2>&1
  else
    say "boot-only: settling 20 s, then stopping"
    sleep 20
    "$BERINGIA_CLI" stop --run > /dev/null 2>&1
  fi
  stop_side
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
  ip=$(awk '{print $3}' "$BERINGIA_STATE/dnsmasq.leases" 2>/dev/null | grep '^192\.168\.77\.' | tail -1)
  if [ -n "$ip" ] && timeout 3 bash -c "echo >/dev/tcp/$ip/22" 2>/dev/null; then break; fi
  ip=; sleep 2
done
if [ -z "$ip" ]; then
  say "no ssh to the guest (leases: $(tr '\n' ' ' < "$BERINGIA_STATE/dnsmasq.leases" 2>/dev/null))"
  stop_side; exit 1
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
if [ "$tccd_restarted" = 0 ] && [ -n "$before" ]; then
  after=$(ssh_run 'pgrep -x tccd' 2>/dev/null | tr -d '[:space:]')
  printf 'before=%s after=%s\n' "${before:-none}" "${after:-none}" >"$ev/tccd-restart.log"
  if [ -n "$after" ] && [ "$before" != "$after" ]; then
    tccd_restarted=1
  fi
  say "phase B: tccd after-probe=${after:-none} restarted=$tccd_restarted"
fi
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

# ---- phase B2: no-capture desktop frame rate (Task 13) -----------------------------------------
# redwindow continues animating with no capture-probe running; measure host FRAME sent delta and
# viewer per-second fps over ACCEPT_NOCAPTURE_SECONDS (default 60 s).
nocapture_fps='' nocapture_viewer_fps=''
nc_sec=${ACCEPT_NOCAPTURE_SECONDS:-60}
if [ "$nc_sec" -gt 0 ]; then
  glog=$ev/gpud-acceptance.log
  wlog=$ev/windows-acceptance.log
  say "phase B2: measuring no-capture frame rate for ${nc_sec}s"
  ssh_run 'touch /var/tmp/redwindow3-go; for _ in $(seq 15); do grep -q "animating a layer" /var/tmp/org.beringia.redwindow3.log 2>/dev/null && break; sleep 1; done' >/dev/null 2>&1 || true
  sleep 2
  nc_sent0=$(grep ' FRAME ' "$glog" 2>/dev/null | tail -1 | grep -o 'sent=[0-9]*' | cut -d= -f2)
  nc_wlines0=$(wc -l < "$wlog" 2>/dev/null || echo 0)
  nc_t0=$(date +%s%N)
  sleep "$nc_sec"
  nc_t1=$(date +%s%N)
  nc_sent1=$(grep ' FRAME ' "$glog" 2>/dev/null | tail -1 | grep -o 'sent=[0-9]*' | cut -d= -f2)
  if [ -n "$nc_sent0" ] && [ -n "$nc_sent1" ] && [ "$nc_sent1" -ge "$nc_sent0" ]; then
    nocapture_fps=$(awk -v d="$((nc_sent1 - nc_sent0))" -v dt="$((nc_t1 - nc_t0))" 'BEGIN { if (dt > 0) printf "%.1f", d * 1e9 / dt }')
  fi
  nocapture_viewer_fps=$(tail -n +"$((nc_wlines0 + 1))" "$wlog" 2>/dev/null | awk '/beringia-windows: [0-9.]+ fps$/ { s += $2; n++ } END { if (n > 0) printf "%.1f", s / n }')
  say "phase B2: nocapture_fps=${nocapture_fps:-?} viewer_fps=${nocapture_viewer_fps:-?} (sent ${nc_sent0:-?} -> ${nc_sent1:-?})"
fi

metaltest_iosurface=''
if [ "${ACCEPT_METALTEST_IOSURFACE:-0}" = 1 ]; then
  if [ -x "$bundle_dir/macos/metaltest" ]; then
    ssh_run 'cat > /tmp/metaltest-ios && chmod +x /tmp/metaltest-ios && /tmp/metaltest-ios --iosurface' < "$bundle_dir/macos/metaltest" >"$ev/metaltest-iosurface.log" 2>&1 || true
    ok_n=$(grep -c 'metaltest: iosurface .* -> ok' "$ev/metaltest-iosurface.log" 2>/dev/null || true)
    fail_n=$(grep -c 'metaltest: iosurface .* -> FAIL' "$ev/metaltest-iosurface.log" 2>/dev/null || true)
    metaltest_iosurface="ok=${ok_n:-0} fail=${fail_n:-0}"
    say "metaltest --iosurface: $metaltest_iosurface"
  else
    metaltest_iosurface="missing"
  fi
fi

# ---- summary ------------------------------------------------------------------------------------
# ---- phase C: the input check ------------------------------------------------------------------
# poke posts the window's pointer as a real mouse would, at two points of macOS's display, and clicks the empty desktop
# there: the records go up the relay to gpud, which writes them to the input device. Three readings, each further along:
# gpud's inputs counter (its 10 s stats line), the host's input ring drained (queued 0: macOS took the records), and
# macOS's input kext's first record in the guest console.
input_inputs='' input_queued='' input_kext=''
if [ "${ACCEPT_INPUT_CHECK:-1}" = 1 ]; then
  poke=$BERINGIA_WIN_DIR/poke$BERINGIA_SFX.exe
  cp "$BERINGIA_BUILD/windows/poke.exe" "$poke" 2>/dev/null || say "cannot copy poke to $poke"
  glog=$ev/gpud-acceptance.log
  before=$(grep -o ' inputs=[0-9]*' "$glog" 2>/dev/null | tail -1 | cut -d= -f2)
  for xy in "200 200" "1500 800"; do
    (cd "$BERINGIA_WIN_DIR" && "$poke" --instance "${BERINGIA_INSTANCE:-0}" click $xy) >>"$ev/input-check.log" 2>&1
    sleep 1
  done
  sleep 11	# gpud's next stats line
  input_inputs=$(( $(grep -o ' inputs=[0-9]*' "$glog" 2>/dev/null | tail -1 | cut -d= -f2) - ${before:-0} ))
  input_queued=$(sed -n 's/^queued \([0-9]*\).*/\1/p' "/sys/class/beringia/beringia${bi}-input/stats" 2>/dev/null)
  # the guest's kernel lines reach the Linux kernel log (and the run's console.log); this run's only
  input_kext=$( { journalctl -k --since "@$side_t0" --no-pager 2>/dev/null; cat "$rundir"/console*.log 2>/dev/null; } |
    grep -c 'BeringiaHIDDevice: first input record')
  say "input check: gpud inputs +$input_inputs, host ring queued ${input_queued:-?}, kext first record lines $input_kext"
fi

# ---- phase D: the sound check ------------------------------------------------------------------
# The sound path end to end: afplay in macOS, BeringiaAudio, the host's /dev/beringia-audio, beringia-audiod, the
# desktop's window (WASAPI). Two readings: audiod's log has the window as its player, and the window's 10 s line
# ("sound: received N ms") grows across the two plays.
sound_player='' sound_received=''
if [ "${ACCEPT_SOUND_CHECK:-1}" = 1 ]; then
  sound_rx() { grep -o 'sound: received [0-9]* ms' "$ev/windows-acceptance.log" 2>/dev/null | tail -1 | grep -o '[0-9][0-9]*'; }
  before=$(sound_rx)
  ssh_run 'afplay /System/Library/Sounds/Ping.aiff; afplay /System/Library/Sounds/Ping.aiff' >>"$ev/sound-check.log" 2>&1
  sleep 11	# the window's next 10 s line
  sound_received=$(( $(sound_rx || echo 0) - ${before:-0} ))
  sound_player=$(grep -c 'player: connected' "$ev/audiod-acceptance.log" 2>/dev/null)
  say "sound check: audiod player connected ${sound_player:-0} time(s), the window received +$sound_received ms"
fi

{
  echo "run_id=$runid"
  echo "read_whole=$read_whole"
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
  echo "nocapture_fps=$nocapture_fps"
  echo "nocapture_viewer_fps=$nocapture_viewer_fps"
  echo "metaltest_iosurface=$metaltest_iosurface"
  echo "redwindow_events=$(grep -E 'resize|hide|show|close|done' "$ev/redwindow.log" 2>/dev/null | tr '\n' ';')"
  echo "tccd_restarted=$tccd_restarted"
  echo "input_inputs=$input_inputs"
  echo "input_queued=$input_queued"
  echo "input_kext_first_record=$input_kext"
  echo "sound_player_connected=$sound_player"
  echo "sound_received_ms=$sound_received"
} | tee "$ev/summary.txt"
"$BERINGIA_CLI" check display-check --evidence "$ev" > "$ev/check.txt" 2>&1
say "check: $(head -1 "$ev/check.txt")$(tail -n +2 "$ev/check.txt" | sed 's/^/; /' | tr -d '\n')"

if [ "${ACCEPT_KEEP_RUN:-0}" = 1 ]; then
  say "kept running: stop with beringia stop --run; window pid $display_window_pid"
  while kill -0 "$display_window_pid" 2>/dev/null; do sleep 2; done
  stop_side
  exit 0
fi
say "stopping the run"
"$BERINGIA_CLI" stop --run >"$ev/stop.log" 2>&1 || true
sleep 2
stop_side
mkdir -p "$ev/run-files"
if tools/debug/run-files.sh "$runid" /var/tmp/org.beringia.capture-probe.log \
    /var/tmp/org.beringia.redwindow.log /var/tmp/org.beringia.redwindow2.log >"$ev/run-files.log" 2>&1; then
  cp -a "$BERINGIA_WIN_DIR/runs/$runid/files/." "$ev/run-files/" 2>/dev/null || true
  say "harvested guest logs into $ev/run-files"
else
  say "run-files failed (see run-files.log); the ssh copies above are the evidence"
fi
say "display acceptance job done"
