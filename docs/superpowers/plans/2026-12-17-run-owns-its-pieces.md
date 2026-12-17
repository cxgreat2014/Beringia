<!-- SPDX-License-Identifier: GPL-2.0-only -->
# A run owns all its pieces: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

> **2026-12-17: stopped at Task 1, step 1.** The check did not confirm the claim: no stale section exists, and the
> window that died was killed by how the test started the desktop (a `wsl.exe` call that exited). The fresh install's
> login failure is something else (`docs/current-issues.md`). Tasks 2-3 are withdrawn; Tasks 4-6 (a bounded wait on
> the window, stop ending the display side, zombies, dnsmasq) still describe real faults and wait for a revised plan.

**Goal:** A run's display section, window, daemons and network are its own: a new run never attaches to an old
run's section, every piece ends when the run ends, and what an earlier run left behind is found and named before a
boot instead of breaking it.

**Architecture:** Every display-side start gets a run tag (the name of its log directory, unique per start). The
VAIL v2 section is named from the instance and that tag, so the relay and the window meet on a name no earlier run,
no other distribution and no stale reader can hold; the name is written to a state file the control panel's preview
reads. The window ends itself when its run is over; the desktop's wait on the window is bounded and judged by the
Windows process, not its WSL proxy. `beringia stop --run` ends the display side from a pid file; the preflight skips
zombies; `net up` and `net down` handle a dnsmasq they did not start.

**Tech Stack:** Rust (crates/wire, crates/windows, crates/cli, crates/app, crates/relay), cargo test on Linux, the
`windows-cross` CI job for the Windows crates, boots on the user's PC through `r0/runq.sh`.

**Spec:** `docs/current-issues.md` rows "A fresh install from the runtime package does not reach the login", "A
desktop window that never sees the relay's surface", "The macOS window stays open on its last frame after macOS
shuts down" (GitHub issue #1, and its comment on the WSL proxy), "A dnsmasq can outlive its run"; the zombie
`beringia-gpud` the preflight refused on 2026-12-17 (runq `20261217-045733`, its job log).

## Global Constraints

- Commits `type(scope): ...` with a body; no Co-Authored-By or any Claude/Anthropic line; `git add` by file name.
- SPDX line on every new file (`// SPDX-License-Identifier: GPL-2.0-only`); `bash scripts/check-spdx.sh` clean.
- `cargo fmt --all --check`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo xtask docs` and
  `cargo xtask docs evidence` (no dangling path or commit) clean.
- The Windows crates must pass CI's `windows-cross` job: `cargo clippy --locked --target x86_64-pc-windows-gnu -p
  beringia-windows -p beringia-app -p beringia -p beringia-winhost --all-targets -- -D warnings`.
- Pure logic (names, parsing, state machines) lives in modules that compile and test on Linux; the Windows-only code
  only calls it.
- Boots run on the user's PC only through `r0/runq.sh` (memory `boots-on-user-pc`), in the check tree
  `/home/solar/wt/check` and the distribution `BeringiaTest`.
- Status statements cite a run id, a commit or a file:line (CLAUDE.md, D7).

## Review Focus

1. **A second instance** (`BERINGIA_INSTANCE=1`): its section name must differ from instance 0's at the same moment.
   Test in Task 1 (`section_names_differ_by_instance_and_tag`).
2. **A display side started by an entry other than the desktop** (`beringia display side DIR acceptance`, the
   experiment's `--window-only`): it must get a run tag and pass the same name to the relay and the window. Test in
   Task 2 (`relay_and_window_get_the_same_section`).
3. **The control panel open with no run going**: its preview must wait quietly, not open a stale section. Test in
   Task 2 (`no_state_file_is_no_section`).
4. **A window started by hand or by an older entry without `--section`** (the user's own shortcut): it keeps today's
   fixed name and must not exit at once for lack of a run; the run-over rule applies only to a window given
   `--section`. Test in Task 3 (`a_window_without_a_run_never_ends_itself`).
5. **A dnsmasq of another WSL distribution** holding PREFIX.1 (pid not visible here): `net up` must say what holds it
   and how to free it, not "Address already in use". Test in Task 6 (`a_foreign_dnsmasq_is_named`).

---

### Task 1: Confirm the cause on the machine, and the section name

The plan's fix rests on one claim: the fresh install's window opened (or waited on) a section that was not its run's.
Check it before building on it, then add the shared name.

**Files:**
- Create: `crates/wire/src/vail2.rs`
- Modify: `crates/wire/src/lib.rs` (`pub mod vail2;`)
- Test: `crates/wire/tests/vail2_names.rs`

**Interfaces:**
- Produces: `beringia_wire::vail2::section_name(instance: u32, tag: &str) -> String`;
  `beringia_wire::vail2::object_name(vm: &str, name: &str) -> String` (the Windows name; the same text as
  `crates/windows/src/section.rs:41`, which then calls this one); `beringia_wire::vail2::run_tag(dir: &Path) -> String`
  (the log directory's file name, characters outside `[A-Za-z0-9-]` replaced by `-`).

- [ ] **Step 1: Reproduce on the user's PC (no code).** In `BeringiaTest`, start `beringia desktop` as in
  `r0/experiments.tsv`'s 2026-12-17 login rows; while it waits at the login window, from Windows run
  `beringia-windows.exe --view-only --seconds 3 --instance 0 --vm <wslinfo --vm-id>` and note whether it opens a
  section and how many surfaces it has; in both distributions' system distributions (`wsl -d D --system -u root -- ls
  -la /mnt/wslg/`) list every `beringia-vail2*` file with its size and time. Expected for the claim: a
  `beringia-vail2` file of an earlier run (or of Ubuntu-24.04) that the window opens, or the window waiting while the
  relay's file is in the other system distribution. Write the result as a row in `r0/experiments.tsv`. If neither
  shows, stop and report: Tasks 2-3 do not then fix the login, though Tasks 4-6 still stand.
- [ ] **Step 2: Write the failing tests** in `crates/wire/tests/vail2_names.rs`:
  - `section_names_differ_by_instance_and_tag`: `section_name(0, "20261217-045144") == "beringia-vail2-0-20261217-045144"`,
    `section_name(1, "20261217-045144") != section_name(0, "20261217-045144")`,
    `section_name(0, "a") != section_name(0, "b")`;
  - `object_name_is_wslgs`: `object_name("{C2AE8C6A-572F-42CD-952F-B06FC7BA5ECA}", "x") ==
    "WSL\\C2AE8C6A-572F-42CD-952F-B06FC7BA5ECA\\wslg\\x"`;
  - `run_tag_is_the_directory_name_made_safe`: `run_tag(Path::new("/w/desktop/20261217-045143")) ==
    "20261217-045143"`, `run_tag(Path::new("/w/acceptance/display 1")) == "display-1"`.
- [ ] **Step 3: Run** `cargo test -p beringia-wire --test vail2_names`; expected: FAIL (no module `vail2`).
- [ ] **Step 4: Implement** the three functions in `crates/wire/src/vail2.rs`; make `beringia_windows::section::object_name`
  call `beringia_wire::vail2::object_name`.
- [ ] **Step 5: Run** the test again (PASS) and `cargo test -p beringia-windows` (PASS).
- [ ] **Step 6: Commit** `feat(wire): the VAIL v2 section's name per instance and run`.

### Task 2: The display side names its section, and says which it is

**Files:**
- Modify: `crates/cli/src/desktop/display.rs` (`Side::window`, `Side::start`, `Side::stop`)
- Modify: `crates/cli/src/cli.rs` (subcommand `display section`)
- Modify: `crates/app/src/backend/wsl.rs` (`preview_loop`)
- Test: `crates/cli/tests/display_section.rs`

**Interfaces:**
- Consumes: `section_name`, `object_name`, `run_tag` (Task 1).
- Produces: `display::relay_args(inst: u32, vm: &str, section: &str) -> Vec<String>` and
  `display::window_args(inst: u32, vm: &str, object: &str, options: &[String]) -> Vec<String>` (pure: what
  `Side::window` passes to `beringia-relay` and `beringia-windows.exe`); the state file
  `$BERINGIA_STATE/vail2.section` holding the full object name, written by `Side::window` before it starts either
  program and removed by `Side::stop`; `beringia display section [-i N]` printing that file's line, exit 1 with
  `no display section: no run's display side is going` when it is missing.

- [ ] **Step 1: Write the failing tests** in `crates/cli/tests/display_section.rs`:
  - `relay_and_window_get_the_same_section`: for `inst = 1`, `vm = "V"`, `name = section_name(1, "t")`:
    `relay_args(1, "V", &name)` contains `["--section", &name]`; `window_args(1, "V", &object_name("V", &name),
    &[])` contains `["--section", &object_name("V", &name)]`; both contain `["--instance", "1"]`.
  - `no_state_file_is_no_section`: `beringia display section` with `BERINGIA_STATE` an empty directory exits 1 and
    prints `no display section: no run's display side is going` on stderr.
  - `the_state_file_is_the_section`: with `$BERINGIA_STATE/vail2.section` containing `WSL\V\wslg\n\n`, it prints
    `WSL\V\wslg\n` and exits 0.
- [ ] **Step 2: Run** `cargo test -p beringia --test display_section`; expected: FAIL.
- [ ] **Step 3: Implement** `relay_args`, `window_args`, the state file and the subcommand. `Side::window` takes the
  tag from `run_tag(dir)`; the relay's `--section` is the short name (the relay makes the file under /mnt/wslg), the
  window's the full object name.
- [ ] **Step 4: Implement** the preview: `preview_loop` asks `beringia display section` through its `WslCommand` each
  time it would open a section, opens what it prints, and waits 2 s (as now) when it fails or prints nothing.
- [ ] **Step 5: Run** the tests (PASS), `cargo test -p beringia -p beringia-app` (PASS) and the `windows-cross`
  clippy command (clean).
- [ ] **Step 6: Commit** `fix(display): each run's section has its own name, which the relay, the window and the panel share`.

### Task 3: The window ends when its run is over

**Files:**
- Create: `crates/windows/src/runover.rs` (no Windows API: compiles and tests on Linux)
- Modify: `crates/windows/src/lib.rs` (`pub mod runover;` with no `cfg(windows)`, beside `fps`, `input`, `vail`)
- Modify: `crates/windows/src/app.rs` (the main loop; the first output line)
- Test: unit tests in `crates/windows/src/runover.rs`

**Interfaces:**
- Produces: `runover::RunOver::new(applies: bool, grace: Duration) -> RunOver`;
  `RunOver::update(&mut self, section_stopped: bool, control_connected: bool, now: Instant) -> bool` (true: end the
  window); `pub const GRACE: Duration = Duration::from_secs(10)`. The window's first line becomes
  `beringia-windows: pid <Windows pid>, section <name>, instance <n>, <input on|view only>` (Task 4 reads the pid).

- [ ] **Step 1: Write the failing tests** in `runover.rs`:
  - `the_run_is_over_after_the_grace`: `RunOver::new(true, GRACE)`; `update(true, false, t0)` is false,
    `update(true, false, t0 + 9 s)` is false, `update(true, false, t0 + 10 s)` is true;
  - `a_new_relay_in_time_keeps_the_window`: after `update(true, false, t0)`, `update(false, true, t0 + 5 s)` is false
    and resets, so `update(true, false, t0 + 12 s)` is false and `update(true, false, t0 + 22 s)` is true;
  - `a_window_without_a_run_never_ends_itself`: `RunOver::new(false, GRACE)` returns false for
    `update(true, false, t0 + 1 h)`.
- [ ] **Step 2: Run** `cargo test -p beringia-windows runover`; expected: FAIL.
- [ ] **Step 3: Implement** `RunOver`; in `app.rs` build it with `applies = o.section.is_some()`, feed it each loop
  turn (the section's stopped flag, the control link's state), and on true print `beringia-windows: the run is over`
  and end as WM_CLOSE does (its last summary line included). Print the new first line.
- [ ] **Step 4: Run** the tests (PASS) and the `windows-cross` clippy command (clean).
- [ ] **Step 5: Commit** `fix(windows): the window closes itself when its run is over (issue #1)`.

### Task 4: The desktop's wait on its window is bounded and looks at Windows

**Files:**
- Modify: `crates/cli/src/desktop/display.rs` (`Side::window_open`, `Side::stop`)
- Test: unit tests in `crates/cli/src/desktop/display.rs` (a `#[cfg(test)] mod window_tests`)

**Interfaces:**
- Consumes: the window's first line (Task 3).
- Produces: `display::window_pid(log_line: &str) -> Option<u32>`; `display::tasklist_has(csv: &str, pid: u32) -> bool`
  (parses `tasklist.exe /FI "PID eq N" /FO CSV /NH`); `Side::stop` waits on the Windows process for at most 10 s
  after its WM_CLOSE (and 5 s after `taskkill /F`), then kills the WSL proxy with SIGKILL and logs
  `window: its WSL proxy did not end; killed` when it had to.

- [ ] **Step 1: Write the failing tests**: `window_pid("beringia-windows: pid 4242, section X, instance 0, input on")
  == Some(4242)`, `window_pid("beringia-windows: section X") == None`; `tasklist_has("\"beringia-windows.exe\",\"4242\",
  \"Console\",\"1\",\"40,000 K\"\r\n", 4242)` is true, `tasklist_has("INFO: No tasks are running which match the
  specified criteria.\r\n", 4242)` is false.
- [ ] **Step 2: Run** `cargo test -p beringia --bin beringia window_tests`; expected: FAIL.
- [ ] **Step 3: Implement** both functions; `window_open` is true while `tasklist_has` says the Windows pid lives (the
  proxy's state when no pid was read yet); `Side::stop` as in Interfaces.
- [ ] **Step 4: Run** the tests (PASS); `cargo clippy -p beringia --all-targets -- -D warnings` (clean).
- [ ] **Step 5: Commit** `fix(desktop): the window's end is the Windows process's, and the wait on it is bounded`.

### Task 5: Leftovers: stop ends the display side; the preflight skips zombies

**Files:**
- Modify: `crates/cli/src/desktop/display.rs` (write `$BERINGIA_STATE/side.pids`: one `name pid` line per process it
  starts on Linux: gpud, audiod, the relay's `wsl.exe`, the window's proxy)
- Modify: `crates/cli/src/run/stop.rs` (`stop --run` ends what `side.pids` names, then removes it)
- Modify: `crates/cli/src/run/preflight.rs` (`Host::read` skips processes whose `/proc/PID/stat` state is `Z`)
- Test: `crates/cli/src/run/preflight.rs` tests, `crates/cli/tests/stop_side.rs`

**Interfaces:**
- Produces: `stop::end_side(state: &Path, grace: Duration) -> Vec<String>` (SIGTERM to each named pid whose
  `/proc/PID/comm` still matches the name, SIGKILL after `grace`; returns one line per process ended; removes the
  file); `preflight::process_state(stat: &str) -> Option<char>` (the state field of a `/proc/PID/stat` line, whose
  second field may hold spaces and parentheses).

- [ ] **Step 1: Write the failing tests**:
  - `zombies_are_not_running`: `process_state("340889 (beringia-gpud) Z 340270 ...") == Some('Z')`,
    `process_state("12 (a (b) c) S 1 ...") == Some('S')`; a `Host` built from a fake /proc where `beringia-gpud` is a
    zombie gives `host_problems` no error.
  - `stop_ends_what_the_side_started` (`crates/cli/tests/stop_side.rs`): spawn two `sleep 60` children, write their
    pids to `side.pids` as `sleep PID` lines, call `end_side(dir, 1 s)`; both are gone, the file is gone, and a line
    naming a pid whose comm is not `sleep` is left alone.
- [ ] **Step 2: Run** the two tests; expected: FAIL.
- [ ] **Step 3: Implement** `process_state`, the zombie skip, `side.pids` and `end_side`; `stop --run` calls `end_side`
  with a 5 s grace after XNU's stop.
- [ ] **Step 4: Run** the tests (PASS) and `cargo test -p beringia` (PASS).
- [ ] **Step 5: Commit** `fix(run): stop ends the run's display side, and the preflight does not count zombies`.

### Task 6: dnsmasq that net up did not start

**Files:**
- Modify: `crates/cli/src/run/net.rs` (`up`, `down`, `stop_dnsmasq`)
- Test: unit tests in `crates/cli/src/run/net.rs`

**Interfaces:**
- Produces: `net::holders(ss_output: &str, addr: &str) -> Vec<Holder>` with
  `pub enum Holder { Here { pid: u32 }, Elsewhere }` (from `ss -lunpH`: a socket bound to `addr:53` or `addr:67`
  with a `users:((...pid=N...))` field is `Here`, one without is `Elsewhere`, another distribution's);
  `up` refuses with `net up: PREFIX.1 is taken by a dnsmasq of another WSL distribution (a run there that did not
  stop): run 'beringia net down' in that distribution` for `Elsewhere`, and ends a `Here` dnsmasq whose command line
  has `--interface=beringiaN` before it starts its own; `down` ends such a dnsmasq even when the pid file is gone.

- [ ] **Step 1: Write the failing tests**:
  - `a_foreign_dnsmasq_is_named`: `holders("UNCONN 0 0 192.168.77.1:53 0.0.0.0:*\n", "192.168.77.1") ==
    [Holder::Elsewhere]`;
  - `our_dnsmasq_is_ours`: `holders("UNCONN 0 0 192.168.77.1:53 0.0.0.0:* users:((\"dnsmasq\",pid=341935,fd=6))\n",
    "192.168.77.1") == [Holder::Here { pid: 341935 }]`;
  - `other_addresses_do_not_count`: `holders("UNCONN 0 0 127.0.0.53%lo:53 0.0.0.0:*\n", "192.168.77.1")` is empty.
- [ ] **Step 2: Run** `cargo test -p beringia --bin beringia net::`; expected: FAIL.
- [ ] **Step 3: Implement** `holders`, the refusal and the ending of our own stray dnsmasq.
- [ ] **Step 4: Run** the tests (PASS).
- [ ] **Step 5: Commit** `fix(net): a dnsmasq up did not start is ended when it is ours and named when it is not`.

### Task 7: The boots that prove it, and the records

No code: four checks on the user's PC, one run job each in the check tree with this branch, and `BeringiaTest`
updated the panel's way (`crates/app/src/selfupdate.rs`'s script) from a new 0.1.0 package (`cargo xtask release`).

- [ ] **Step 1: Fresh install.** In `BeringiaTest`: `beringia start --json` reaches `desktop` with `t` under 60 (the
  no-Python plan's Task 6 bar). Expected: the login and desktop phases print.
- [ ] **Step 2: Back to back.** In Ubuntu-24.04: a desktop run, `beringia stop`, at once a second desktop run; the
  second reaches `desktop`; after each stop `pgrep -f 'beringia-(gpud|audiod|relay)|display side'` prints nothing and
  no `beringia-windows.exe` is in `tasklist.exe`.
- [ ] **Step 3: Shutdown from inside.** In Ubuntu-24.04: a desktop run, then `beringia exec -u root -n --
  /sbin/shutdown -h now`; within 15 s of the halt the window is gone from `tasklist.exe` and `beringia desktop` has
  ended (issue #1's case).
- [ ] **Step 4: A foreign dnsmasq.** Leave a run's network up in `BeringiaTest` (`beringia net up` there, no down),
  then in Ubuntu-24.04 `beringia net up`: it refuses with Task 6's message; `beringia net down` in `BeringiaTest`, and
  the next `net up` succeeds.
- [ ] **Step 5: Records.** A row per check in `r0/experiments.tsv`; in `docs/current-issues.md`, move the four rows this
  fixes to `docs/history.md`'s removed problems with these run ids (or keep each that failed, with its evidence);
  close GitHub issue #1 with a comment naming the commits and runs; this plan's row in
  `docs/superpowers/plans/INDEX.md` set to done.
