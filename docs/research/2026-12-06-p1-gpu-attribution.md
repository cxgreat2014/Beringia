<!-- SPDX-License-Identifier: GPL-2.0-only -->
# P1 GPU capture rate attribution (2026-12-06)

Status: **PENDING.** One controlled `p1-gpu` run on a quiet host. The checker
(`tests/gpu/p1_check.py`) exits 2 with three reasons: both probe phases captured about
6-7 frames/s against the 55/s rule, and one required P1 observation was not exercised - the
tccd restart that phase B was meant to follow failed, so grant survival across a tccd restart
is still open (section 1). The checker's hide/show rule passes: the real `redwindow.log`
records the `hidden` event together with `resized`, `shown` and `closed`. This note records
the run, the measured rates and their attribution; the P1 gate row in
`docs/research/2026-12-05-route-c-v1-acceptance.md` is unchanged.

The run used the `pipe+present2` GPU variant from the acceptance note
(`beringia_pci=1 beringia_accel=1 beringia_metal=2 beringia_present=2`,
`system.cryptex.img`), booted through `runq` with the live viewer up for the whole run
(never headless), and ran `/home/solar/beringia-work/p1/run-p1.sh` as-is (phase A, then the
attempted tccd kickstart and phase B).

## 1. Run record

| Field | Value |
|---|---|
| run id | `20261206-013301` (runq job `20261206-013258-p1-gpu-attribution-1132294`) |
| commit | `73cf78fad0143e87a953f432ea3ad79f785ba7c9` (`work-144hz`, `git_dirty=0`) |
| gate / artifacts | `p1-gpu`; `macos` `443ef2d9bdfc1bd69072899995ac2665ef3a2a25e7c8d763262aae9fb0e8ecb0`, `cpu-bundle` `d16b8bc0295219bd249015357d519a71ed813b685c1c9f3a90d7d5cf4ea61397`, `remote-client` `edb437f235fdec2b2070689b796c09192c88dc433517396ddb0affd93b3c7ddd`, `m2v-bridge` `6847ff12ca4f3ecee844cef6c2275e4f24cf74b6191c61f190db77483f25500e`, `gpud` `ddeb906edca1aecac3943fa9d4f879501b0cf5071594085cde86182d5b0e9766` |
| golden | `system.cryptex.img`, sha256 `c42eb255a395e175c7207832ec42ef610e31488425dc24e5ed5182c681079ae5` |
| host load1 | 0.36 at preflight; no `beringia_*` module loaded and no stray `beringia-gpud`/`beringia-viewer` process |
| phase A start attempts | `start attempt 1/2: started (45s)` — 1 attempt, no retry |
| phase B start attempts | `start attempt 1/2: started (45s)` — 1 attempt, no retry |
| probe rate | A 5.7/s (346 frames, avg_fps 5.7); B 7.4/s (448 frames, avg_fps 7.4) |
| seed_changes/s | 4.0/s (phase B: 240 seed changes over 60.5 s) |
| guest presents | 1703 display-ring frames sent = answered = shown, 0 unknown, 0 dropped; about 5.6/s over the viewer's measured 304.1 s |
| viewer fps | 6.5 fps (1974 frames in 304.1 s), per frame 0.06 ms of copying |
| gpud display_process | 0.961 ms mean (n=48; p50 <= 0.750 ms, p95 <= 1.500 ms, max 7.786 ms) |
| checker verdict | `PENDING` (exit 2): `phase A: rate 5.70 below 55`, `phase B: rate 7.40 below 55`, `phase B: tccd restart failed: Password:Could not find service "com.apple.tccd" in domain for system` |

The three reasons above are the only ones the checker printed: rate A, rate B, and the failed
tccd restart. Its hide/show rule passes. The rest of the checker's rules passed:

- `capture-probe: TCC preflight=1` in both phases. Phase B followed the attempted
  `launchctl kickstart -k system/com.apple.tccd`; the kickstart itself failed
  (`tccd-restart.log`: `Could not find service "com.apple.tccd" in domain for system`), so
  no tccd restart happened (the checker now reports this; the missing observation is
  recorded below).
- Both phases selected the expected window: `selected id=28 owner='redwindow'` (A) and
  `selected id=36 owner='redwindow'` (B), 640x400.
- Both SUMMARY lines have `complete=frames`, `idle=0`, `no_surface=0`, `lock_failed=0`,
  `stoppedWithError=0`, and `seed_changes` 211/240 (non-zero). Both SUMMARY lines end with
  `last_dirty=2`, and every observed `dirty=` count while the window changes is non-empty
  (>=1), not a single fixed value: phase A logs `dirty=1` 38 times, `dirty=2` 304,
  `dirty=3` 3 and `dirty=4` 2; phase B logs 35 / 411 / 2 / 1.
- Both phases' `capture-probe: sample` lines show the same IOSurface pixels: red top-left
  `(0,0)=0100feff`, blue `(10,0)=0000ffff`, green `mid=03ff05ff` and `mid+1=03ff06ff`. The
  `rows=` checksum changes with the window geometry rather than staying one constant: phase A
  is `rows=9417317b500af94e` on frame 1 and `rows=b4d58dcc94e7f85e` for frames 2-346, while phase B is
  `rows=b4d58dcc94e7f85e` for frames 1-130 and then `rows=034141d386365991` for the majority of the
  stream (313 frames across 132-448), with a few transitional values (frames 131 and
  230-233). The phase-B change is mid-stream, near the 45 s resize, not at the start. Each
  phase's checksum matches its own window content, which is the acceptance's "IOSurface
  checksum matches the guest".
- `redwindow.log` records `resized to 800x500 at 45s`, `hidden (ordered out) at 55s`,
  `shown (ordered front) at 60s`, `closed at 85s`, so the checker's four-event hide/show
  rule passes. `summary.txt`'s `redwindow_events` carries only `resized`, `shown` and
  `closed`, which is why `redwindow.log` is authoritative when present.

One required P1 observation is therefore missing beyond the rate: the grant-survival check
across a tccd restart. `run-p1.sh` attempted the restart and the guest answered
`Could not find service "com.apple.tccd" in domain for system`, so no restart happened;
phase B's `preflight=1` after the agent relaunch proves the path grant survives a fresh
`capture-probe` launch only. The acceptance note's P1 procedure requires the restart (and a
second agent start) before P1 can pass.

The 45 s first attempt is the new probe default from Task 4. Both phases started on
attempt 1/2, so the retry (2/2) path was not exercised; the 2026-12-05 phase-A timeout under
the old 10 s window did not recur.

## 2. Attribution

The lowest rate in this run is the guest's own display-present rate: gpud's display ring
forwarded 1703 frames over the viewer's 304.1 s window (about 5.6/s), the viewer consumed
them at 6.5 fps, and probe A (5.7/s) sits on the same line, with probe B (7.4/s) just above
it. gpud's per-frame display work is 0.961 ms mean (p95 <= 1.5 ms), roughly 0.6% of the
154 ms period a 6.5 fps stream implies, and the ring reports 1703 sent = 1703 shown with
0 unknown and 0 dropped. The host was quiet (load1 0.36, no `beringia_*` module, no stray
gpud/viewer). That rules out capture-probe overhead, gpud processing, viewer backpressure
and host load as the cause of the sub-55 result, and points at the guest-side
present/composite path: under this `metal=2`/`present=2` variant WindowServer presents the
guest display at only about 6 frames/s, and the probe rate tracks that rate (A 5.7/s and B
7.4/s against a 5.6/s present rate).

That tracking is an observation of this run, not a hard source ceiling. The display-ring
rate does not limit what the probe can capture: the earlier 2026-12-05 run recorded a phase
B at 13.4/s while its viewer held 6.4 fps, so the probe ran ahead of the ring. In this run
it did not, which is why the probe rate and the ring rate coincide. What this run does not
establish is the capture path's own ceiling: with the source at about 6-7 frames/s the probe
is never driven hard enough to separate "SCK is slow" from "the guest presents slowly".
Raising the guest display-present rate to at least 55/s is the prerequisite for meeting the
55/s rule; the same two commands then measure capture itself.

## 3. Evidence and commands

Evidence lives outside the repository in
`/home/solar/beringia-work/p1/evidence-20261206-013301` (probe logs, `summary.txt`,
`gpud.log`, `viewer.log`, harvested guest logs under `run-files/`).

```
ev=/home/solar/beringia-work/p1/evidence-20261206-013301
python3 -I tools/debug/rates.py "$ev"
python3 -I tests/gpu/p1_check.py --evidence "$ev"
```

`rates.py` printed:

```
probe A: 5.7/s frames=346 idle=0 avg_fps=5.7 seed_changes=211 seconds=60
probe B: 7.4/s frames=448 idle=0 avg_fps=7.4 seed_changes=240 seconds=60
seed_changes: 4.0/s
guest presents: 1703 (5.6/s over viewer)
gpud display_process: 0.961 ms
viewer: 6.5 fps (1974 frames in 304.1 s)
```

`p1_check.py` printed (exit 2):

```
PENDING
phase A: rate 5.70 below 55
phase B: rate 7.40 below 55
phase B: tccd restart failed: Password:Could not find service "com.apple.tccd" in domain for system
```

The checker now gates the verdict on two further observations beyond the rate: the
`tccd-restart.log` must be present and record a successful kickstart (it is present and
records a failure, so it is the third reason above), and `redwindow.log` must record
`resized`, `hidden`, `shown` and `closed` (it does, so that rule passes). The PENDING
picture is therefore rate A, rate B and the failed/unexercised tccd restart.
