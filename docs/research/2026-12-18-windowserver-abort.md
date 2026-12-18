<!-- SPDX-License-Identifier: GPL-2.0-only -->
# WindowServer's abort on 2026-12-18: `beringia start` died of a hangup and took the renderer with it

2026-12-18. macOS 26.5.1 (25F80), distribution `BeringiaFirstRun` (package of `f9931e1f`). Evidence: runs
`20261218-073825` and `20261218-075104` (the two aborts first seen), `20261218-122843` and `20261218-123957` (the
cause reproduced), `20261218-125423` and `20261218-125646` (the fix). The crash reports, the log extracts and the
scripts are on the PC under `r0/scratchpad/sdd/2026-12-18-wscrash/`.

## What was seen

Twice WindowServer died with SIGABRT 11 and 12 minutes after it started, and every WindowServer launchd started
after that died within ten seconds. The first report of each session (`WindowServer-2026-12-18-044926.ips`,
`…050340.ips`): termination namespace `COREANIMATION`, code 7, details `function=fixed_frag_lph_cph spec=A2Xhf` (the
second: `spec=TlrpA2Xhf_Isrc_Iclr`) and `no renderer`; the crashed thread is in
`CA::OGL::MetalContext::create_fragment_shader` ← `create_pipeline_state`. The later reports are an assertion in
`CoreDisplay_CreateDisplayForCGXDisplayDevice` ← `CGXDisplayDriverInitialize` ← `WSInitialize`.

A first reading of `…050340.ips` named `-[XcmCommandBuffer commit]`. That frame is on a thread that did not crash:
the crashed thread is the one the report marks `triggered`, and `termination.details` says why.

## The cause

`no renderer` is the answer of the Metal plugin's remote client once its link to beringia-gpud is dead
(`gpu/dzn/remote-client/src/client.c`, `xm2v_last_error`, `xr_die`). The guest's log has it one second before each
abort and earlier: `XnuCpuMetal: command buffer error …: the renderer is gone` on every frame, then `Metal failed to
specialize fragment function` when CoreAnimation needed a shader it had not compiled yet. So the abort is the end of
it; the renderer went first.

gpud's log has no death in either run: its serving process for WindowServer answers normally up to the log's last
line. What ended it was outside: both runs were started by a script (`beringia start --json &`) in a `wsl.exe`
session, and the renderer went in the second that session ended.

Reproduced on purpose, run `20261218-123957`: session A starts macOS and ends at 12:40:37. `beringia start` exits
with 129 (SIGHUP) at 12:40:37, gpud's serving processes are zombies at 12:40:38 and gone at 12:40:39, the XNU module
stays loaded, no `stop.log` is written, and the guest has `WindowServer-2026-12-18-094132.ips`, `…094153.ips`,
`…094203.ips` (09:41:32 in the guest is 12:41:32 on the host, 55 s after).

`crates/cli/src/desktop/signals.rs` caught SIGINT and SIGTERM only. A closed terminal, a closed `wsl.exe` or an
ended session sends SIGHUP to the foreground process group: start and the display side under it die at once, and
nothing shuts macOS down. macOS goes on with no renderer and no window.

## The fix

start (and `beringia display side`) catch SIGHUP as they catch the other two: the run is ended in order (macOS shut
down, the network down, the logs harvested). The handler also sends standard output and standard error that are not
files to `/dev/null`, because a write to a terminal that is gone fails and `println!` panics on that, which would
stop the ending half way.

- Test: `desktop::signals::tests::a_hangup_is_caught_and_what_is_printed_after_it_is_dropped` (first red with
  `signal: 1 (SIGHUP)`, then red on the write, then green).
- Run `20261218-125423`: the session ended at 12:55:03; `stop.log`: `XNU shut down and halted (launchd's path)`,
  `stopped in 6 s`; no new crash report.
- Run `20261218-125646`: start's output redirected as the control panel's is, `wsl.exe` killed at 12:57:30;
  `stopped in 11 s`.

The display side still dies of the same hangup before macOS has shut down; the shutdown took 6 s and 11 s without
it. WindowServer lasted 55 s without a renderer in run `20261218-123957` and a few seconds in the first two runs:
it goes when CoreAnimation next needs a new shader.

## Not done

- WindowServer without gpud for another reason (start killed with SIGKILL, gpud's own death) still aborts and still
  cannot start again; why the restarted WindowServer cannot open the display is 未核实. The row in
  [../current-issues.md](../current-issues.md) stays for that.
- The control panel closed while macOS runs was not tried with the panel itself, only with a killed `wsl.exe`.
- At the login window audiomxd, WindowServer and configd together used about two CPUs and WindowServer wrote about
  430 log lines a second (run `20261218-114744`); not looked into.
