# Route C V1 — final whole-branch fix report

Branch `work-144hz`, base `827cf0f`. Commits (local only, never pushed):

- `6f1e8fd` — `gpu: publish capture surfaces over viewer-link v2` (code, tests, agent,
  Windows tools)
- `834eefe` — `docs: correct the Route C V1 runbook, TCC and input claims`
- `f37fdee` — `docs: record the committed-tree capture-chain rate`
- `0c66cb3` — `docs: record the Route C V1 final fix report` (this file, plus a follow-up
  edit; added with `git add -f` because `.superpowers/sdd/.gitignore` ignores the SDD work
  artifacts, and this report was explicitly required in git)

No macOS guest, runq or VM was booted. No Apple binary or pseudocode was added. The untracked
`tools/perf/link-fps` and `tools/perf/vk-probe` were not touched. The display ring / B7 path and
the frozen VAIL layout were not changed beyond the findings (the VAIL surface record is untouched;
only its wire version moved).

## Findings and fixes

### Critical 1 — gpud did not create viewer-link v2; build.sh did not link it

Fixed:

- `gpu/remote/scripts/build.sh:53` links `viewer_link2.c` into `beringia-gpud`.
- `gpu/remote/gpud.c:2271-2312` (`link2_socket_path`) picks
  `/mnt/wslg/beringia-vail2.sock` when `/mnt/wslg` is writable (the path the WSLg system
  distribution sees), else the v1 directory convention with `viewer2.sock`, with
  `$BERINGIA_VIEWER_LINK2_SOCK` as a test override.
- `gpu/remote/gpud.c:2351-2370` creates the server at startup (unless
  `BERINGIA_CAPTURE_SINK=1`/`BERINGIA_VIEWER_LINK2=0`), installs the ACK callback and prints
  `beringia-gpud: viewer link v2 READY path=<socket>`.
- `gpu/remote/gpud.c:1787-1818` — `capture_link_publish` calls
  `bgr_link2_server_publish`; `capture_link_ack` forwards `{surface_id, frame, epoch}` to
  `capture_ack`; `capture_link_unmap` calls `bgr_link2_server_unmap`.
- `gpu/remote/capture_surface.c:192-203,250-280,327-339,372-394` adds `ops.unmap` and calls it
  for an UNMAP, a ring close and an epoch change (the three cases become link2 UNMAP).
- `gpu/remote/gpud.c:1978-1986` selects the real link by default; the A3 sink is kept only
  behind `BERINGIA_CAPTURE_SINK=1` (documented as the capture-only P2 mode).
- `gpu/remote/gpud.c:2423-2431` polls `bgr_link2_server_poll(disp_link2, 0)` every supervisor
  pass (the loop's timeout is 1 ms while capture rings are open), and `:2260,2387` destroys the
  server at shutdown/device failure; `:2168` gives a forked Metal child
  `bgr_link2_server_child` (new in `viewer_link2.c`, so the child does not hold the relay's
  fds/socket).
- Integrated test: `gpu/remote/test/capture_chain_test.c` + `tests/gpu/route-c-chain.sh` starts
  the real `beringia-gpud` on `loop:SOCK`, has a synthetic capture producer publish 1080p
  frames through the real capture ring/registry, and a fake relay (real
  `bgr_link2_client_*`) asserts SETUP, FRAME geometry/pixels, ACK effects, explicit UNMAP,
  epoch-change UNMAP and ring-close UNMAP, plus a >=55 fps end-to-end rate case.
  `tests/gpu/route-c-e2e.py` has a new `capture-chain` stage (and `--list` reports six
  stages).
- The acceptance note now records the fix and the six-stage local evidence
  (`docs/research/2026-12-05-route-c-v1-acceptance.md:36-47,83-112`).

### Important 2 — P3 runbook used the wrong distribution and section namespace

All four places fixed:

- `docs/research/2026-12-05-route-c-v1-acceptance.md:299-318,452-461`
- `docs/research/2026-12-05-route-c-update.md:204-224`
- `tests/gpu/route-c-e2e.py:388-402` (`REAL_CHECKLIST`)
- `tools/winview/README.md:307-335`

The relay now runs in the WSLg **system distribution** (`wsl.exe --system`, user `wslg`);
`gpud`'s `viewer link v2 READY path=` is the `--link` source of truth. The Windows section
object is `WSL\<VM-GUID>\wslg\<name>` under the session's `BaseNamedObjects`;
`tools/winview/presenter_v2.cpp:740-749` derives it from `--vm` when `--section` has no
backslash, and the relay's printed `path=` can be passed verbatim. Verified locally (no guest):
a relay started with `wsl.exe --system` attached to gpud's `/mnt/wslg/beringia-vail2.sock` and
its `VAIL2_RELAY_DONE` reported `setups=1`; a presenter run showed it opening
`\Sessions\1\BaseNamedObjects\WSL\<GUID>\wslg\<section>`.

### Important 3 — product agent ran only 60 s, no delay, no KeepAlive

- `tools/macos/beringia-capture.m:20-34` documents and `:1085-1101,1174-1186` implements
  `--delay N` (interruptible sleep before enumeration; out of range ignored) and
  `--seconds 0` = run until SIGINT/SIGTERM (`:1096-1099`, `:966-979`, `:1292-1298`).
- `tools/disk/probe-daemon.py:73-77` adds `--keepalive` (`KeepAlive {Crashed: true}` +
  `ThrottleInterval 10`, so a crash restarts but exit 3/8 or a deliberate stop does not loop),
  parsed at `:33-45`.
- P2/P3 image patches use `--delay 20` / `--delay 30`
  (`acceptance.md:243-248,284-290` and the same in `update.md`, `route-c-e2e.py`).
- The product install uses `--aqua --keepalive ... --all --delay 20 --seconds 0 --request`
  (`acceptance.md:407-422`, `tools/disk/README.md:98-115`).
- The gates install one session with `--aqua`; `--agent` (LoginWindow + Aqua) is documented as
  the racing two-session mode (`probe-daemon.py:18-19`, `acceptance.md:280-282,397`).

### Important 4 — 10 ms capture poll was the ceiling; the agent never rang the doorbell

- `gpu/remote/gpud.c:1720` `CAPTURE_POLL_MS 1`.
- `gpu/remote/capture_ring.h:38-46` and `capture_ring.c:49-83` add a kick callback; it is
  called when `bgr_publish` reports the consumer waiting.
- `tools/macos/beringia-capture.m:236-249,260-264,408-416,471-476` implements
  `ring_kick` via `CAPTURE_METHOD_KICK` and passes it through `bgr_capture_send`; `kicks=` is
  in both summaries.
- Unit test `gpu/remote/test/capture_ring_test.c:test_kick` asserts a waiting host is rung and
  an awake one is not.
- Rate case: `capture_chain_test.c:59,437-480` sends 60 measured 1920x1080 BGRA frames through
  the real chain and requires >=55 fps (committed-tree run: 100.5 fps). The header explains the
  419 MB/s ceiling of a 10 ms poll versus 497 MB/s for 1080p60.

### Important 5 — `stride * height` was not checked against `total_len`

- `gpu/remote/capture_surface.c:186-203` (`capture_meta_sane`: width/height 1..16384, format
  `BGR_CAPTURE_FMT_BGRA`, `width*4 <= stride <= 16384*4`, `stride*height == total_len`).
- `capture_surface.c:274-284` validates at `offset == 0` before a slot/buffer exists, drops the
  frame whole (`dropped++`) and marks it so all its later chunks are ignored.
- `gpu/remote/capture.h:40-42` adds the one V1 format constant; `capture_surface.h:34-46`
  documents the contract and the new `unmap` op.
- Unit test `gpu/remote/test/capture_surface_test.c:test_geometry` covers a mismatched
  `total_len`, a too-small stride, a wrong format, a zero dimension, and recovery on the next
  valid frame.

### Important 6 — Alt+Enter could take a surface window exclusive-fullscreen

- `tools/winview/window_manager.cpp:278-284` calls
  `factory_->MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)` for every surface HWND after
  the swapchain is created, and fails the window creation if it cannot.
  The v1 full-screen path was intentionally left untouched (see judgment calls).
- The presenter test (real HWNDs) still passes.

### Important 7 — product TCC prompt had no gate and was described as delivered

- `docs/research/2026-12-05-route-c-v1-acceptance.md:166-170` adds a PENDING row for
  "Product TCC (P1b/P2b)"; `:364-388` adds the runbook (install with `--request`, approve the
  prompt, confirm `preflight=1` and a stream, relaunch and confirm the saved grant, record it).
- `:397` marks the section-5 TCC row **PENDING** and states P1/P2 only used path grants.
- The same PENDING status/runbook is in `docs/research/2026-12-05-route-c-update.md:181-189`,
  `tests/gpu/route-c-e2e.py:373-379`, `tools/disk/README.md:98-106` and
  `docs/current-issues.md` (Route C TCC bullet).

### Important 8 — input had no real gate and per-surface targeting does not exist

- `docs/research/2026-12-05-route-c-v1-acceptance.md:396` replaces the false "keyboard only to
  the focused surface" claim with global HID routing, occlusion and no guest-side activation,
  and `:336-344` adds the P3 input observation (click/type, then click an occluded window and
  confirm the occluder receives it).
- `tools/winview/README.md:254-266,344-350` and `tools/disk/README.md:124-130` say the same.
- Code comments at `tools/winview/input_bridge.cpp:105-108` and
  `tools/winview/vail_relay2.c:620-624` state that the surface id is carried but not used for
  routing.

### Must-fix deferred minors

| Minor | Fix |
|---|---|
| `gpud.c` said "88-byte descriptor" | now 96 (`gpu/remote/gpud.c:1716`) |
| stale "narrow drag strip" comment | `tools/winview/window_manager.cpp:2-9` now Alt+drag over the whole client |
| 500 ms stall reuse exception not documented | `tools/winview/vail_pool_v2.h:15-21` and `presenter_v2.cpp:11-20` |
| `unknown=0` is a full-screen counter | checklists now name the full-screen `display_stats` line and the capture `dropped=`/relay counters (`acceptance.md:328-331`, `update.md:223-227`, `route-c-e2e.py:404-408`, soak text in both) |
| "select exactly two with `--window-id`" impossible | P3 uses `--all --owner redwindow` (acceptance, update, e2e checklist, README where relevant) |
| agent exit 8 / relay BYE wording | corrected in `acceptance.md:471-475`, `tools/winview/README.md:343-346`, `tools/disk/README.md:132-136`, `current-issues.md` |
| `BGR_LINK2_VERSION`/`VAIL2_VERSION` stayed 2 | both bumped to 3 with the lockstep rule in `gpu/remote/viewer_link2.h:98-104` and `tools/winview/vail_pool_v2.h:38-42`; the two Python test mirrors updated |
| `WindowManager::counted_` never pruned | `tools/winview/window_manager.cpp:212-221` erases a missing id from `counted_` with `blocked_` |
| `probe-daemon --agent` runs two sessions | the gates use `--aqua`; `probe-daemon.py` documents the race and the one-session choice |
| relay control read could block 30 s; short input write kept fd; FIFO open blocked | control `SO_RCVTIMEO` is 250 ms (`vail_relay2.c:718-725`); input opens `O_NONBLOCK`, keeps the fd on EAGAIN, and closes it on a short/error write (`vail_relay2.c:578-615`) |
| P3 fps source unclear | presenter per-surface `presenter: surface id=N presented=COUNT` (and/or relay `published=`) named in all checklists; both counts must grow |
| P2 must record `pointPixelScale` | P2 observations in acceptance/update/e2e |
| agent silently normalizes fps/seconds; "focused application's window" | documented in `--help`, agent header, acceptance §5/§6.1 and disk README; wording is "every window of the frontmost application" |
| presenter uses a fixed cascade, not the guest origin | stated as a V1 limit in acceptance/README/disk/current-issues |
| P3 must require presenter per-surface counts to grow, not just gpud capture counters | required observation in acceptance/update/e2e/soak |

## Tests and commands (all run on this machine, no boot)

Committed-tree evidence, in this order:

1. `bash gpu/remote/scripts/build.sh` — PASS, no warnings. Builds `beringia-gpud`
   (with `viewer_link2.c`), `capture-ring-test`, `capture-surface-test`,
   `capture-chain-test`, etc.
2. `$BERINGIA_WORK/gpu/remote/capture-ring-test` — PASS:
   `kick: a publish with the host waiting rings it; an awake host is not rung`,
   `stream: 8294400 bytes in 8 messages through a 64 KiB ring, checksum ... as the source`.
3. `$BERINGIA_WORK/gpu/remote/capture-surface-test` — PASS (11/11), including
   `geometry: a frame whose total_len/stride/format/dimensions disagree is dropped whole (4),
   and the surface recovers`.
4. `bash tests/gpu/route-c-chain.sh` — PASS:
   `PASS READY viewer link v2 on /tmp/.../viewer2.sock`;
   `capture-chain-test: frame 1 sum=045cd43a38f45383; 65 frames, 100.5 fps, kicks=0 over the
   1080p rate case`;
   `PASS gpud published the producer's frame 1 (sum 045cd43a38f45383)`;
   `PASS rate 100.5 fps (floor 55)`.
   (The test also asserts explicit UNMAP, epoch-change UNMAP and ring-close UNMAP; see
   `capture_chain_test.c:483-502`.)
5. `bash tests/gpu/viewer-link2.sh` — `viewer-link2: overall PASS` (wire version 3).
6. `python3 -I tools/winview/vail_relay2_test.py --out /tmp/...` — `vail_relay2_test: PASS`
   (all phases, including input with the non-blocking device).
7. `python -I tools/winview/vail2_present_test.py --out ...` (Windows, real HWNDs) — `PASS`,
   with the rebuilt presenter/mapper/window manager.
8. `bash tests/gpu/build-agent-check.sh` — PASS:
   Mach-O magic, dylibs (ScreenCaptureKit/IOSurface), usage strings including `--delay`.
9. `python -I tests/gpu/route-c-e2e.py --out <outside repo>` (Windows) —
   `PASS build/gpu-remote`, `build/agent-check`, `build/winview`, `capture-ring`,
   `capture-surface`, `capture-chain`, `viewer-link2`, `vail-relay2`, `vail2-present`;
   `result: PASS (6/6 local stages)`; summary still reports P1/P2/P3/soak PENDING.
10. `python -I tests/gpu/route-c-docs-check.py` and the same with
    `--work-dir /home/solar/beringia-work --out-dir <e2e out>` — `PASS (0 failures)`, including
    six expected `--list` stages and the six PENDING gates/tasks.
11. `python -I tests/gpu/route-c-e2e.py --self-test` — PASS (failure path still exits 1).
12. `bash gpu/remote/scripts/test-loopback.sh capture-open` and `capture-rings` — both PASS
    with the A3 sink selected explicitly (`BERINGIA_CAPTURE_SINK=1`), so the existing loopback
    suites stay green.
13. Cross-distribution check (no guest): gpud bound `/mnt/wslg/beringia-vail2.sock`; a
    `vail-relay2` started with `wsl.exe --system` attached to it; its
    `VAIL2_RELAY_DONE ... setups=1` line confirms the relay reached the v2 server from the
    system distribution. The socket was visible in the system distro and both ends are uid
    1000 (`wslg`), satisfying the server's `SO_PEERCRED` rule.
14. Presenter object-path check: `beringia-presenter.exe --section route-c-derive-test
    --control-port 47839 --vm <GUID>` failed only at
    `NtOpenSection \Sessions\1\BaseNamedObjects\WSL\<GUID>\wslg\route-c-derive-test`,
    confirming the `--vm` derivation.

The command output above is quoted from the committed-tree run under
`C:\Users\solar\.claude\jobs\b3eead4b\tmp\route-c-e2e-committed\` (outside the repository); the
same suites were also run repeatedly during the fix and were green each time.

## Still PENDING (no boot was performed)

- **P1** capture-probe real run (TCC preflight, layer-0 window, 60 s >=55 fps, IOSurface
  checksum, resize/minimize/close).
- **P2** agent + gpud real run (with `BERINGIA_CAPTURE_SINK=1` for the capture-only measurement,
  `CAPTURE surfaces=1 dropped=0`, >=55 fps, `pointPixelScale`, T5/T6 unchanged, tccd restart).
- **P3** relay + presenter + full-screen regression (system-distribution relay, two windows,
  per-surface `presented=` growth, full-screen `unknown=0`, input observation).
- **30-minute soak.**
- **P1b/P2b product TCC prompt** (`--request` from an Aqua LaunchAgent, saved grant).
- The local suites are evidence for the local suites only; none of the above was inferred from
  them.

## Judgment calls

1. **P2 uses the explicit test sink.** With the real link as the default, P2's agent+gpud setup
   (no relay/presenter) would fill both slots and count drops. The vendor-specified escape is
   the explicit `BERINGIA_CAPTURE_SINK=1`; the product default remains viewer-link v2 and a
   missing relay is visible as drops/STALLED, never silently ACKed. P3 runs the real link.
2. **Wire versions 3, module names v2.** Rather than only documenting the lockstep, I bumped
   both `BGR_LINK2_VERSION` and `VAIL2_VERSION` so a pre-C0 peer is refused by the version check
   instead of misreading the 80->88-byte surface table. The Python test mirrors were updated;
   the module/protocol names stay "v2" as the product name.
3. **Socket path.** `/mnt/wslg` is chosen when writable because that is the one path both WSLg
   distributions see without extra mounts; the v1 directory convention (`viewer2.sock`) is the
   non-WSL fallback, and `$BERINGIA_VIEWER_LINK2_SOCK` exists for tests. The cross-distro check
   above validates it.
4. **Alt+Enter fix limited to surface HWNDs.** The finding says "for every surface HWND (and
   consider the full-screen v1 path)"; the hard constraint says not to change the display/B7
   path beyond what the findings require, so the v1 full-screen window was left untouched. This
   is recorded here as a known residual rather than silently changed.
5. **KeepAlive uses `Crashed: true`, not `SuccessfulExit: false`.** Both restart after a crash,
   but `SuccessfulExit: false` would also restart after exit 3 (no TCC grant) or exit 8 (host
   absent) in a throttled loop. A crash-only policy matches the product intent; the runbook
   still says how to kickstart after an ordinary exit.
6. **Gates use `--aqua`, not `--agent`.** This installs one user-session instance and removes
   the LoginWindow/Aqua race; `--agent` remains for bring-up but is documented as two
   instances.
7. **The doorbell may fire zero times on a fast local loop.** The chain run reports `kicks=0`
   because gpud's 1 ms drain was never asleep at a publish. The kick path is unit-tested
   (`capture-ring-test`) and the rate case passes; I did not assert a nonzero kick count in the
   integrated test to avoid a timing-dependent flake. On a real guest run the agent's summary
   now reports `kicks=`, so P2/P3 can observe it.
8. **Rate floor 55 fps on 1080p.** This is the P3 per-window floor and directly exercises the
   ring/poll/copy path; the measured local rate was 92-101 fps, so the floor is conservative
   and not machine-tuned.
9. **No new capture "unknown" counter.** The checklists now name the full-screen counter and the
   capture `dropped=`/relay counters instead of inventing a second semantic. The finding allowed
   either.
10. **Relay control timeout 250 ms.** A presenter that cannot finish a 32/64-byte record in
    250 ms is treated as gone and may reconnect; this bounds the ACK path's stall without a new
    incremental-record state machine (the finding allowed "non-blocking or bounded").
