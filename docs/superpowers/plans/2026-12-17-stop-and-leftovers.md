<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Stop means stopped, and leftovers do not break the next boot: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** After `beringia stop` macOS is not running and nothing of the run is left; when that cannot be done the
command says so and fails; and a process an earlier run left behind is ended or named before the next boot.

**Architecture:** Four small faults, each fixed where it lives, each with a pure function that tests on Linux.
`beringia stop` checks the modules after asking the desktop to end and falls back to `stop --run`; the display side
records the processes it starts so that `stop --run` can end them when their parent is gone; the preflight reads a
process's state and skips zombies; `net up` looks at who holds its address. It replaces Tasks 4-6 of the stopped
plan `2026-12-17-run-owns-its-pieces.md`; that plan's Tasks 2-3 (section names, the window ending itself) are
withdrawn.

**Tech Stack:** Rust, `crates/cli` only; `cargo test -p beringia`; boots on the user's PC through `r0/runq.sh`.

**Spec:** `docs/current-issues.md` rows "A dnsmasq can outlive its run" and "The macOS window stays open on its last
frame after macOS shuts down" (GitHub issue #1 with its two comments); `r0/experiments.tsv` 2026-12-17 (the last
row: `beringia stop` printed `stopped` while XNU ran on; runq `20261217-045733`: the preflight refused a zombie
`beringia-gpud`).

## Global Constraints

- Commits `type(scope): ...` with a body; no Co-Authored-By or Claude/Anthropic line; `git add` by file name.
- `cargo fmt --all --check`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo test -p
  beringia`; `cargo xtask docs` and `cargo xtask docs evidence` clean.
- A signal goes only to a pid whose `/proc/PID/comm` is the name recorded for it.
- `beringia stop` on a stopped instance stays exit 0 with `stopped (already stopped)`.
- Boot checks start desktops from a session that stays, one distribution at a time, the queue paused meanwhile.

## Review Focus

1. **A recycled pid**: `side.pids` names pid 4242 as `beringia-gpud`, and 4242 is now a shell: it must not be
   signalled. Test in Task 2 (`a_pid_with_another_name_is_left_alone`).
2. **A second instance**: instance 1's stop must not end instance 0's display side; the file is in the instance's
   own `BERINGIA_STATE`. Test in Task 2 (`each_instance_has_its_own_file`).
3. **A garbled or missing `side.pids`**: `stop --run` goes on and stops XNU. Test in Task 2
   (`a_bad_file_is_no_error`).
4. **Stop while the desktop is still shutting macOS down** (a slow but healthy shutdown): `beringia stop` waits for
   it and does not start a second `stop --run` beside it before 120 s. Test in Task 3 (`a_slow_stop_is_waited_for`).
5. **Another resolver on port 53** (systemd-resolved on `127.0.0.53`): `net up` does not take it for a dnsmasq on
   its address. Test in Task 4 (`other_addresses_do_not_count`).

---

### Task 1: The preflight does not count zombies

**Files:**
- Modify: `crates/cli/src/run/preflight.rs` (`Host::read`, near line 62; tests at the file's end)

**Interfaces:**
- Produces: `preflight::process_state(stat: &str) -> Option<char>`: the state field of a `/proc/PID/stat` line (the
  field after the last `)`; the name may hold spaces and parentheses).

- [x] **Step 1: Write the failing tests:**
  - `the_state_is_after_the_last_parenthesis`: `process_state("340889 (beringia-gpud) Z 340270 1 1") == Some('Z')`;
    `process_state("12 (a (b) c) S 1 1") == Some('S')`; `process_state("") == None`.
  - `zombies_are_not_running`: a `Host` whose `processes` came from a fake `/proc` directory (a temp dir with
    `77/comm` = `beringia-gpud` and `77/stat` = `77 (beringia-gpud) Z 1 ...`) gives `host_problems(&host, false).0`
    empty; with state `S` it holds `host: beringia-gpud is running (pid 77)`.
- [x] **Step 2: Run** `cargo test -p beringia --bin beringia preflight`; expected: FAIL (`process_state` not found).
- [x] **Step 3: Implement** `process_state`; make the `/proc` reader take its root as a parameter (`/proc` in
  `Host::read`) and skip a pid whose state is `Z`.
- [x] **Step 4: Run** the tests; expected: PASS.
- [x] **Step 5: Commit** `fix(preflight): a zombie beringia-gpud is not a running one`.

### Task 2: `stop --run` ends the display side

**Files:**
- Modify: `crates/cli/src/desktop/display.rs` (`Side::start`, `Side::window`: record; `Side::stop`: remove the file)
- Modify: `crates/cli/src/run/stop.rs` (`stop`, after XNU's stop and before the final `stopped`)
- Test: `crates/cli/tests/stop_side.rs`

**Interfaces:**
- Produces: `display::record(state: &Path, name: &str, pid: u32)` (appends `name pid\n` to `state/side.pids`);
  `stop::end_side(state: &Path, grace: Duration) -> Vec<String>`: for each line whose pid's `/proc/PID/comm` equals
  the name (comm's 15-character limit applied to both), SIGTERM, then SIGKILL after `grace`; returns `ended NAME
  (pid N)` per process; removes the file. Names recorded: `beringia-gpud`, `beringia-audiod`, `wsl.exe` (the
  relay's), and the window's proxy under the name its `/proc/PID/comm` shows.

- [x] **Step 1: Write the failing tests** in `crates/cli/tests/stop_side.rs`:
  - `stop_ends_what_the_side_started`: two `sleep 60` children recorded as `sleep`; `end_side(dir, 1 s)` returns two
    lines, both children are gone (`try_wait` is `Some`), `side.pids` does not exist.
  - `a_pid_with_another_name_is_left_alone`: a `sleep 60` child recorded as `beringia-gpud`; after `end_side` it
    still runs and the result is empty.
  - `a_bad_file_is_no_error`: `side.pids` containing `x\n\nberingia-gpud notanumber\n`: an empty result, the file
    removed; no file at all: an empty result.
  - `each_instance_has_its_own_file`: `record` into two directories; `end_side` on the first leaves the second's
    file and child.
- [x] **Step 2: Run** `cargo test -p beringia --test stop_side`; expected: FAIL (no `end_side`).
- [x] **Step 3: Implement** `record` and `end_side`; call `record` after each spawn in the side; `stop::stop` calls
  `end_side(BERINGIA_STATE, 5 s)` and prints its lines.
- [x] **Step 4: Run** the tests and `cargo test -p beringia`; expected: PASS.
- [x] **Step 5: Commit** `fix(stop): stop --run ends the display side a dead desktop left`.

### Task 3: `beringia stop` says stopped only when it is

**Files:**
- Modify: `crates/cli/src/desktop/runner.rs` (`cmd_stop`, line 220)
- Test: unit tests in `crates/cli/src/desktop/runner.rs`

**Interfaces:**
- Produces: `runner::settle(loaded: &mut dyn FnMut() -> bool, force: &mut dyn FnMut() -> bool, wait: Duration, step:
  Duration) -> Result<bool, String>`: polls `loaded` every `step` until false or `wait` passed; still loaded →
  `force()` once (true: it ran and succeeded), then `loaded` once more. `Ok(false)`: ended by itself; `Ok(true)`:
  ended by the force; `Err("macOS is still running: 'beringia stop --run' did not end it (as root: beringia stop
  --run)")` otherwise. `pub const STOP_WAIT: Duration = Duration::from_secs(120)`.

- [x] **Step 1: Write the failing tests:**
  - `a_run_that_ended_needs_no_force`: `loaded` false at once → `Ok(false)`, `force` not called.
  - `a_slow_stop_is_waited_for`: `loaded` true 3 times then false, `wait` 1 s, `step` 10 ms → `Ok(false)`, `force`
    not called.
  - `a_dead_desktop_is_forced`: `loaded` true until `force` is called (which returns true), `wait` 50 ms → `Ok(true)`.
  - `a_failed_force_is_an_error`: `loaded` always true, `force` returns false → `Err` whose text starts `macOS is
    still running`.
- [x] **Step 2: Run** `cargo test -p beringia --bin beringia runner::`; expected: FAIL (no `settle`).
- [x] **Step 3: Implement** `settle`. In `cmd_stop`, after the entry's stop (or `term()`): `settle(modules_loaded,
  run 'beringia stop --run' with the elevation the start path uses, STOP_WAIT, 1 s)`. On `Ok` write `stopped` and
  print as now; on `Err` leave the status `running`, print the error on stderr (JSON: the status line with state
  `running` and the error), exit 1.
- [x] **Step 4: Run** the tests and `cargo test -p beringia`; expected: PASS.
- [x] **Step 5: Commit** `fix(stop): beringia stop ends a run whose desktop died, and fails when it cannot`.

### Task 4: A dnsmasq that `net up` did not start

**Files:**
- Modify: `crates/cli/src/run/net.rs` (`up` near line 158, `down`, `stop_dnsmasq` line 140; tests in the file)

**Interfaces:**
- Produces: `#[derive(Debug, PartialEq)] pub enum Holder { Here { pid: u32 }, Elsewhere }`;
  `net::holders(ss: &str, addr: &str) -> Vec<Holder>` over the output of `ss -H -lunp`: a line whose local address
  is `addr:53` or `addr:67` gives `Here` when it has `pid=N`, `Elsewhere` when it has no `users:` field (a socket
  of another WSL distribution: same network, other pid namespace). `up`: for `Here` whose `/proc/PID/cmdline` holds
  `--interface=<this instance's device>`, end it (as `stop_dnsmasq` does) and go on; for `Elsewhere`, fail with
  `net up: <addr> is taken by a dnsmasq of another WSL distribution (a run there that did not stop): run 'beringia
  net down' there`. `down`: also ends a `Here` dnsmasq of this instance's device when the pid file is gone.

- [x] **Step 1: Write the failing tests:**
  - `a_foreign_dnsmasq_is_named`: `holders("UNCONN 0 0 192.168.77.1:53 0.0.0.0:*\n", "192.168.77.1") ==
    [Holder::Elsewhere]`.
  - `our_dnsmasq_is_ours`: `holders("UNCONN 0 0 192.168.77.1:53 0.0.0.0:* users:((\"dnsmasq\",pid=341935,fd=6))\n",
    "192.168.77.1") == [Holder::Here { pid: 341935 }]`.
  - `other_addresses_do_not_count`: `holders("UNCONN 0 0 127.0.0.53%lo:53 0.0.0.0:*\nUNCONN 0 0 192.168.77.10:53
    0.0.0.0:*\n", "192.168.77.1")` is empty.
- [x] **Step 2: Run** `cargo test -p beringia --bin beringia net::`; expected: FAIL (no `holders`).
- [x] **Step 3: Implement** `holders` and the two uses.
- [x] **Step 4: Run** the tests; expected: PASS.
- [x] **Step 5: Commit** `fix(net): a stray dnsmasq is ended when it is this instance's and named when it is not`.

### Task 5: The boot checks, and issue #1 seen properly

One session in Ubuntu-24.04's check tree on this branch (the queue paused for the `BeringiaTest` step only); each
check a row in `r0/experiments.tsv`.

- [x] **Step 1: Back to back.** A desktop to `desktop`, `beringia stop`, at once a second desktop to `desktop`,
  `beringia stop`. After each stop: `pgrep -f 'beringia-(gpud|audiod|relay)'` prints nothing, `tasklist.exe` has no
  `beringia-windows.exe`, `lsmod` has no `beringia`.
- [x] **Step 2: A dead desktop.** A desktop to `desktop`, then `kill -9` the `beringia desktop` process; `beringia
  stop` exits 0 after ending XNU and the side (its output names what `end_side` ended), and Step 1's three checks
  hold. Before this plan it printed `stopped` with XNU running.
- [x] **Step 3: Shut down from inside macOS, three times** (`beringia exec -u root -n -- /sbin/shutdown -h now`),
  with a Windows-side watch of the window's process each second. Expected: within 30 s of the command the desktop
  logs `macOS shut down`, the window is gone and `beringia desktop` has ended. Classify each run:
  - all three end → issue #1 does not reproduce under `beringia desktop`: say so on the issue and ask its reporter
    how the run was started;
  - XNU never halts (the shutdown stall, `docs/current-issues.md`'s first row) → the window staying is that stall's
    face: link the two, keep its evidence (the stall's threads file) for the shutdown plan, and leave issue #1 open
    under it;
  - XNU halts and the desktop does not notice → a fault in `desktop.rs`'s loop (`machine::halted`, line 430): write
    its failing test and fix as a Task 6 of this plan.
- [x] **Step 4: A foreign dnsmasq.** `beringia net up` in `BeringiaTest` without a down; in Ubuntu-24.04 `beringia
  net up` fails with Task 4's message; after `beringia net down` in `BeringiaTest` it succeeds.
- [x] **Step 5: Records.** `docs/current-issues.md`: the dnsmasq row to `docs/history.md` with the run ids; issue
  #1's row per Step 3; a comment on the GitHub issue; this plan's row in `docs/superpowers/plans/INDEX.md` set to
  done.

**Results (2026-12-17, check tree on `tmp/first-user` `7db30be`, runq `20261217-094427-stop-checks` and
`20261217-095804-inside-again`):**

- Step 1: runs `20261217-094432`, `20261217-094511`: desktop at 18.7 s and 18.5 s, `beringia stop` exit 0 in 4 s
  and 12 s, nothing left after either.
- Step 2: run `20261217-094552`: the desktop killed with `kill -9`; `beringia stop` exit 0 in 7 s; no module, daemon,
  window or dnsmasq left. Its output is `stopped` only: the forced `stop --run`'s lines are not shown (a ruling).
- Step 3: the first try (run `20261217-094627`) sent no shutdown: `beringia exec` was refused ("Device or resource
  busy", a new row in `docs/current-issues.md`), and the run was stopped with `beringia stop` instead (exit 0,
  nothing left). Three shutdowns from inside followed, the command retried until the channel took it: runs
  `20261217-094934` (window gone in 17.0 s, the desktop's process in 29.3 s), `20261217-095124` (the shutdown
  panicked XNU in `is_ept_pmap`; window gone in 6.7 s, process in 19.3 s) and `20261217-095811` (9.6 s, 24.9 s).
  All three end: issue #1 does not reproduce under `beringia desktop`; said on the issue.
- Step 4: with a run of `BeringiaTest` holding 192.168.77.1, `beringia net up` in Ubuntu-24.04 exited 1 with Task
  4's message and left that dnsmasq alone. "After `net down` there it succeeds" was not run as its own step: the
  next boot in Ubuntu-24.04 (run `20261217-095811`), after that run's stop, brought its network up.
- An addition found by the login plan's boots: the forced path of `beringia stop` also takes the network down
  (`75c3d66`, test `the_forced_end_takes_the_network_down_too`).
- The review's fix pass (`43c4725`: the forced commands get the instance, no `net down` when the run could not be
  ended, `desktop.pid` with its start time, a side left without a run is ended) ran the first two steps again
  (runq `20261217-101954-stop-checks-3`, runs `20261217-102000`, `20261217-102040`, `20261217-102129`): the same
  results (stop in 4 s and 14 s; the killed desktop's run ended in 8 s, nothing left). On the way a cancelled boot
  left its run lock, which `beringia stop` does not clear: a new row in `docs/current-issues.md`.
