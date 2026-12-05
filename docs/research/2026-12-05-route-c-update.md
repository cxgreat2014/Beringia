# Route C V1: end-to-end runner and real-run gates (2026-12-05)

Status: **local loopback stages PASS; every real gate is PENDING.** This note records the
executable-on-this-machine part of C3 and the exact P1/P2/P3/soak preconditions and commands.
No macOS guest was booted, `runq` was not used, no VM was started, and no Apple binary or
pseudocode is included. The real gates need the run-queue machine and the user's authorization;
they must not be inferred from the local run.

Branch `work-144hz`; base `2ce547a`. The runner and this note are the C3 deliverables.

## What the local run proves

`tests/gpu/route-c-e2e.py` builds the stage artifacts and runs the five suites that do not need a
guest. It reports PASS/FAIL per stage, writes each log and `summary.txt` under `--out`, and exits 0
only when all five pass. It never reports a real gate as PASS.

The five stages:

| stage | suite | what it covers |
|---|---|---|
| `capture-ring` | `gpu/remote/test/capture_ring_test.c` | capture wire format, chunk send/parse, `-EPIPE`, `-ETIMEDOUT`, 1080p through a 64 KiB ring |
| `capture-surface` | `gpu/remote/test/capture_surface_test.c` | two-slot registry, partial frames, epoch, ACK, 500 ms STALLED, per-ring unmap |
| `viewer-link2` | `tests/gpu/viewer-link2.sh` | viewer-link v2 SETUP/FRAME/UNMAP and ACK/STOP, no guest |
| `vail-relay2` | `tools/winview/vail_relay2_test.py` | relay into a VAIL v2 section: seqlock, slots, ACK forwarding, stall, input records |
| `vail2-present` | `tools/winview/vail2_present_test.py` | native presenter: mapper validation, one window per surface, Present-then-ACK, lifecycle, eviction |

Build steps (skipped with `--skip-build`):

- `gpu/remote/scripts/build.sh` — `capture-ring-test`, `capture-surface-test` and gpud.
- `tests/gpu/build-agent-check.sh` — cross-build and Mach-O/dylib check of `beringia-capture`.
- `tools/winview/build.sh` — `vail-relay2`, `vail-map2.exe`, `beringia-presenter.exe`.

## Local evidence

Run from Windows (Git Bash or PowerShell), because `vail2-present` needs real HWNDs; the Linux
stages go through `wsl.exe -d Ubuntu-24.04 --exec bash -lc ...`:

```
python -I //wsl.localhost/Ubuntu-24.04/home/solar/wt/gpu-main/tests/gpu/route-c-e2e.py \
  --out //wsl.localhost/Ubuntu-24.04/home/solar/beringia-work/build/route-c/e2e
```

Result on 2026-12-05 from `work-144hz` at base `2ce547a` (logs kept outside git under
`/home/solar/beringia-work/build/route-c/e2e/`):

```
PASS build/gpu-remote 5.5s
PASS build/agent-check 1.4s
PASS build/winview 6.3s
PASS capture-ring 0.2s
PASS capture-surface 0.1s
PASS viewer-link2 0.7s
PASS vail-relay2 3.2s
PASS vail2-present 26.1s
result: PASS (5/5 local stages)
```

A deliberately missing `capture-ring-test` produced `FAIL capture-ring`, printed the failing tail,
still ran the other stages, reported `FAIL (4/5 local stages)` and exited 1; the artifact was
restored afterwards. `--list` prints the five stage names and exits 0. `--real` prints the checklist
below and exits 0 without booting.

## Real-run gates — ALL PENDING

Every gate below is unrun. P1 is the first go/no-go: if it fails, stop and evaluate C2/C3 before
building or running P2/P3.

### Preconditions for every gate

- Run on the run-queue machine with the user's authorization. `runq` only; never headless.
- Keep the trial's normal live viewer on. `scripts/run/experiment.sh --keep-running` keeps it live;
  `gpu/dxg/scripts/ws-metal-trial.sh` starts the view-only `beringia-viewer`.
- Boot variant `pipe+present2`:
  `beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2`.
- Full-screen stays on the existing viewer/winview process; the window presenter runs beside it.
- Windows display settings are unchanged (1920x1080 / 2560x1440 active signal as they are).
- Image edits are made on the per-run disk copy by `experiment.sh --image-patch`; never on the
  golden image. TCC for offline probes is granted by path with `tools/disk/tcc-grant.py`; the
  product path is the system prompt.

### P1 — capture-probe (first go/no-go)

```
bash tools/macos/build.sh capture-probe
python3 -I tools/disk/probe-daemon.py --agent org.beringia.capture-probe \
    tools/macos/build/capture-probe --window-id <ID> --seconds 60 "$MNT"
python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture \
    /usr/local/libexec/beringia/capture-probe "$MNT"
scripts/run/experiment.sh --note "P1 capture-probe" --keep-running \
    --image-patch "<install capture-probe + tcc-grant>" --do "20:<launch redwindow>"
```

Required observations:

- `CGPreflightScreenCaptureAccess` is true before any stream, and the grant survives
  `launchctl kickstart -k system/com.apple.tccd` and a second agent start.
- One visible window's SCK stream runs 60 s at >=55 frames/s; the IOSurface checksum matches the guest.
- Resize, minimize and close are handled without a crash or a stalled stream.
- PASS only if all of the above hold.

### P2 — agent + `beringia-gpud` (one window)

```
bash tests/gpu/build-agent-check.sh                      # executable locally, already PASS
python3 -I tools/disk/probe-daemon.py --agent org.beringia.capture \
    "$BERINGIA_BUILD/tools/macos/beringia-capture" --owner redwindow --seconds 60 --fps 60 "$MNT"
python3 -I tools/disk/tcc-grant.py kTCCServiceScreenCapture \
    /usr/local/libexec/beringia/beringia-capture "$MNT"
# isolate the transport first: beringia-capture --synthetic --seconds 60 --fps 60 (no SCK/TCC)
scripts/run/experiment.sh --note "P2 agent one window" --keep-running \
    --image-patch "<install agent + tcc-grant>" --do "20:<launch redwindow>" --do "30:<agent start>"
```

Required observations:

- gpud counters `CAPTURE surfaces=1 dropped=0`.
- >=55 frames/s for 60 s; the agent log reports `sent=`/`avg_fps=` and exits 0.
- Full-screen T5/T6 counters unchanged from the P0 baseline (143.5/s and the T5/T6 counts).
- Restart tccd, rerun, and confirm the path grant still produces `surfaces=1`; record both runs here.

### P3 — relay + presenter + full-screen regression (two windows)

```
bash tools/winview/build.sh "$OUT/winview.exe" "$OUT/feed-server" "$OUT/shm-server" \
    "$OUT/winfeed" "$OUT/vail-relay2" "$OUT/vail-map2.exe" "$OUT/beringia-presenter.exe"
# in the user distribution, with the guest's viewer-link v2 socket:
<vail-relay2> --link /mnt/wslg/beringia-vail2.sock --section beringia-vail2 \
    --mount /mnt/shared_memory --port 47839 --vm <VM-GUID>
# on Windows, beside the existing full-screen process:
beringia-presenter.exe --section beringia-vail2 --control-port 47839 --vm <VM-GUID> --seconds 240
```

Guest workload: two visible windows (for example `redwindow` and a second app),
`beringia-capture --all --seconds 300 --fps 60`.

Required observations:

- `CAPTURE surfaces=2`; each window >=55 frames/s.
- `unknown=0`, `dropped=0`. A bounded drop of NEW frames is allowed only when the log proves no OLD
  frame was overwritten; an unacknowledged slot is never reused.
- Full-screen T5/T6 counters unchanged and the full-screen rate still about 143.5/s while both
  windows run.
- No duplicate, stale or wrong-epoch ACK; presenter RSS flat.
- T-P2 uses one window (`surfaces=1`); T-P3 uses two windows (`surfaces=2`).

### Soak — 30 minutes

Repeat the P3 setup with `--seconds 1800` for the presenter and the agent, sampling every 60 s:

- presenter RSS and thread/handle counts;
- gpud `CAPTURE` lines (surfaces, dropped, stalled, unknown);
- full-screen T5/T6 counters and frame rate.

Required observations: 30 minutes continuous with no crash or restart; RSS and slot counts bounded
and flat (no monotonic growth, no unACKed-slot growth); both window rates and the full-screen rate
hold; `unknown=0` throughout. Record run id, commit, commands and observations here before the next
boot.

## Runner behaviour and limits

- `--list` prints the five stage names and exits 0. `--real` prints this checklist (and writes
  `real-run-checklist.txt` when `--out` is given) and exits 0; it never boots, never calls `runq`
  and never starts a VM.
- Default mode builds, then runs the five stages in order; `--skip-build` skips the runner's build
  steps (a stage may still build its own binaries). A build failure prints the failing step, marks
  the stages not run and exits 1.
- Logs and `summary.txt` go under `--out`; a failing stage's last 40 lines are printed, so a
  failure is never hidden.
- The runner has no local `--soak` mode. A fake-producer soak would not exercise the guest, gpud or
  the real VAIL section, so the 30-minute soak exists only in the real-run checklist above until
  the run-queue machine is available.
- The full runner must be started from Windows (Git Bash or PowerShell): `vail2-present` opens real
  windows. From a WSL shell stages 1-4 run natively and stage 5 reports that it needs Windows.

## References

- `docs/research/2026-12-05-route-c-capture-plan.md`
- `docs/superpowers/plans/2026-12-05-route-c-v1.md`
- `tools/winview/README.md`
- `tools/disk/README.md`
