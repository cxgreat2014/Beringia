<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Self-setup by default Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A new install no longer makes a ready-made `beringia` account in a 14-minute warm-up: the user's first start shows macOS's own Setup Assistant, the user makes their account, and what they set up is kept.

**Architecture:** `beringia setup` gets an account mode, `own` (the new default) or `ready` (today's behaviour). In `own` mode the step `image.warm` is replaced by `image.prepare`, which writes only the hosted settings into a copy of the built container; the first start copies that image once into a persistent system disk that every later start boots as it is. The desktop entry learns a `setup` phase, waits without a time limit while the user sets macOS up, and finds the account the user made instead of assuming `beringia`.

**Tech Stack:** Rust (`crates/cli`, `crates/image`, `crates/core`, `crates/app`), the existing `beringia image patch` writers, boot checks on the PC through the queue.

**Spec:** the user's decision of 2026-12-17 ("self-setup should become the default"), with the findings below. There is no separate spec document; this section and "Findings" are the binding text.

## Findings this plan rests on

All from 2026-12-17, distribution `BeringiaE2E`, package of `552662ef`; record in `r0/experiments.tsv`.

- The warm-up took 13 min 49 s of a 33 min 08 s setup (three boots: 396 s, 126 s, 126 s).
- A never-warmed image cannot be booted by the desktop entry today. Two tries, neither reached macOS:
  1. `crates/cli/src/run/preflight.rs:180` refuses a golden image not named `system.warm.img`;
  2. `crates/image/src/patch.rs:371` (`tcc_grant`, called by the displays agent's patch) fails with "no TCC database … (has the image booted once?)".
- Read in the code, not yet hit: `crates/cli/src/run/disk.rs:338` refuses a golden image without `.provenance`; the default disk is a snapshot thrown away at stop (`disk.rs:8`); the boot is ended after `DESKTOP_BOOT_TIMEOUT` (600 s, `desktop.rs:312`); the hosted settings and the account are written only by `beringia image warm` (`crates/cli/src/install/warm.rs:556-570`); the login phase accepts any account with uid 501 or more (`phases.rs:39`).
- **未核实:** whether Setup Assistant comes up and can be completed under Beringia. Task 1 answers it before any other code is written.

## Global Constraints

- Existing installs keep working unchanged: an install that has `system.warm.img` and no `setup.account` in its configuration stays in `ready` mode.
- `ready` mode stays fully supported: the acceptance gates, `beringia image warm` and the development trees use it.
- The user's golden image and `/home/solar/wt/gpu-main` are never written. Boot checks run in `BeringiaE2E` or `BeringiaTest`, one macOS at a time, through the queue.
- Never print the DSMOS key. No Apple binaries, run outputs or personal data in the repository.
- Commits: `type(scope): …`, no Claude/Anthropic lines, `git add` by file name, work on a `tmp/self-setup` branch, fast-forward to main.
- Before each merge: `cargo fmt --all --check`, both clippy runs with `-D warnings`, `cargo test -p beringia -p beringia-image -p beringia-core`, `cargo xtask docs` with 0 findings.
- Boots cost time: every task's boot check is collected into Task 8's two boot sessions, except Task 1's.

## Review Focus

1. A user who closes the window in the middle of Setup Assistant: the next start must resume Setup Assistant on the same disk, not start from a fresh copy and not report a failure. (Task 4's test `a_start_after_an_unfinished_setup_boots_the_same_disk`.)
2. A user whose account is not uid 501, or whose short name has a space or non-ASCII letters: the per-account patches must find it or skip, never fail the boot. (Task 5's test `the_account_is_found_by_uid_and_odd_names_are_kept`.)
3. An existing install upgraded to this version: no step re-runs, the mode stays `ready`, `beringia doctor` stays clean. (Task 2's test `an_install_with_a_warm_image_stays_ready`.)
4. A user who chose no automatic login in Setup Assistant: every start stops at the login window; the boot must not be ended by a timeout and the phases must say `login` only after they log in. (Task 6's test `no_time_limit_at_the_login_window_in_own_mode`.)
5. Disk space: the persistent disk is a second 40 GiB sparse file. A first start with too little free space must refuse before copying, with the figure. (Task 4's test `the_system_disk_is_refused_without_room`.)

---

### Task 1: Does Setup Assistant work? (boot spike; a gate for the rest)

**Files:**
- Create: `r0/scratchpad/sdd/2026-12-17-self-setup/spike.sh` (working file, not committed)
- Modify: `r0/experiments.tsv` (one row)

No product code. The spike builds the smallest image that can boot by hand, in `BeringiaE2E`:

- [ ] **Step 1:** copy `system.container.img` sparse to a scratch file; with `beringia image mount` read-write, write `hosted-settings`, the CPU Metal bundle (`copy-into`), `chan-daemon`; no `gui-user`, no `displays-agent`.
- [ ] **Step 2:** boot it with `beringia display side … --view-only` and `BERINGIA_DISK=<copy> beringia boot 1`, the boot arguments of run `20261217-113955` (`meta.txt`), then `beringia net up`: the way `warm.rs:593-630` boots.
- [ ] **Step 3:** record every 15 s for 10 minutes over `beringia exec -u root`: the owner of `/dev/console`, whether `Setup Assistant` runs, a `screencapture`. Then drive Setup Assistant by hand through the window (language, region, skip Apple ID, account `tester`), and record how long it takes and where it sticks.
- [ ] **Step 4:** shut down from inside, boot the same file again: the account is there, the desktop is reached; record the time to the desktop and the settle time (the first-login work of `docs/adr/0013-warm-golden.md`).

Expected: Setup Assistant's first screen within 2 minutes, an account made, a second boot to the desktop.

**Gate:** if Setup Assistant does not appear or cannot be finished, stop, write what was seen in `docs/current-issues.md`, and bring it to the user: the remaining tasks assume it works. If it works only with a change (for example a setting that must be written first), add that to Task 3's `image.prepare`.

**Result (2026-12-17): the gate first failed, then passed.** At first Setup Assistant crashed at the account screen in Apple's avatar renderer on Beringia's Metal layer (runs `20261217-131312` to `20261217-141409`). The user chose to fix what blocks it. With five fixes (NVRAM `lca_has_keyboard=1`/`lca_has_mouse=1`, `AppleDiskImages2.kext`, the compute-stage input, `syncToIOSurfaceUnlessSuperseded:`, tessellation with `maxTessellationFactor` 64) run `20261217-162339` went from the welcome screen to the desktop with an account made in the window, and run `20261217-163705` logged that account in on the next boot. Tasks 2 to 8 followed; the end-to-end result is at the end of Task 8.

### Task 2: The account mode

**Files:**
- Modify: `crates/core/src/config.rs` (key), `crates/core/src/rules.rs:320` (golden default), `crates/cli/src/install/setup.rs`
- Test: in the same files

**Interfaces:**
- Produces: config key `setup.account`, `Check::Choice(&["own", "ready"])`, default `""` (unset);
  `pub enum Account { Own, Ready }` and `pub fn account(configured: &str, warm_image: bool) -> Account` in `setup.rs`: `"own"`/`"ready"` win; unset with a warm image and its provenance present is `Ready`; unset without is `Own`.
  `pub fn steps(a: Account) -> [&'static str; 10]`: the last step is `image.prepare` for `Own`, `image.warm` for `Ready`. `STEPS` goes.
  `BERINGIA_GOLDEN` default: `$BERINGIA_ASSETS/system.own.img` for `Own`, `system.warm.img` for `Ready`; `BERINGIA_ACCOUNT_MODE` (`own`/`ready`) exported beside it.
  `beringia setup --account own|ready` writes the key before the steps run.

- [ ] **Step 1: failing tests** `a_new_install_sets_itself_up` (`account("", false) == Own`, last step `image.prepare`), `an_install_with_a_warm_image_stays_ready` (`account("", true) == Ready`, steps as today, golden default `system.warm.img`), `the_configured_mode_wins` (both directions), and in `crates/cli/tests/envsh.rs` the golden default per mode.
- [ ] **Step 2:** run, see them fail. **Step 3:** implement. **Step 4:** `cargo test -p beringia -p beringia-core`, all pass. **Step 5:** commit `feat(setup): the account mode, own by default on a new install`.

### Task 3: `image.prepare`

**Files:**
- Create: `crates/cli/src/install/prepare.rs`
- Modify: `crates/cli/src/install/setup.rs` (the step, its stamp hash: the container and the key), `crates/cli/src/cli.rs` (`beringia image prepare COLD OUTPUT`), `crates/cli/src/run/disk.rs:336-342`, `crates/cli/src/run/preflight.rs:170-183`

**Interfaces:**
- Consumes: `Account`, `steps` (Task 2).
- Produces: `pub fn run(cold: &Path, out: &Path, env: &Env, sys: &Sys) -> Result<ExitCode, String>`: sparse copy to `OUT.tmp`, `settings::hosted_settings` written with `in_own_mounts`/`with_mount` as `warm.rs:556` does, no account, plus whatever Task 1 found necessary; `OUT.provenance` with `kind=own`, the cold image's sha256 and the commit; moved into place, immutable.
  `pub fn kind(golden: &str) -> Option<String>` in `disk.rs`: the provenance file's `kind` (`own`; a file without the line is `warm`).
  The preflight's expected golden name comes from the mode; `disk.rs`'s refusal text names both commands.

- [ ] **Step 1: failing tests** `a_prepared_image_has_the_settings_and_no_account` (on a scratch tree, as `warm.rs`'s `warm_tree` test does), `its_provenance_says_own`, `the_preflight_accepts_the_mode's_image_and_refuses_the_other`.
- [ ] **Step 2–4:** fail, implement, pass. **Step 5:** commit `feat(image): prepare, the image a user sets up themselves`.

### Task 4: The persistent system disk

**Files:**
- Modify: `crates/cli/src/run/disk.rs`, `crates/cli/src/desktop/desktop.rs:285-289`, `crates/cli/src/cli.rs` (`beringia disk reset --yes`)

**Interfaces:**
- Produces: disk mode `file` (`BERINGIA_DISK_MODE=file`): the disk is `$BERINGIA_WORK/system/macos.img`; `pub fn system_file(env, sys) -> Result<String, String>` makes it on first use by a sparse copy of the golden image (refused with the figures when less than the image's used size plus `BERINGIA_DISK_FREE_GIB` is free), and returns it as it is afterwards; it is never counted or removed by `BERINGIA_KEEP_COPIES`.
  The desktop chooses: a configured `disk.uuid` → `device` (as today); else mode `own` → `file`; else the snapshot.
  `beringia disk reset --yes` removes `macos.img` (refused while a run is loaded); `beringia disk status` names the file and its size.
- First step of the task: read `experiment.rs:234-260` and state in the commit message how a `device` disk is patched today; the `file` mode is patched the same way (the patch runs on every start, on the disk itself).

- [ ] **Step 1: failing tests** `the_first_start_copies_the_image_once`, `a_start_after_an_unfinished_setup_boots_the_same_disk` (second call returns the same file, its content untouched), `the_system_disk_is_refused_without_room`, `old_run_disks_go_but_the_system_disk_stays`, `reset_is_refused_while_a_run_is_loaded`.
- [ ] **Step 2–4:** fail, implement, pass. **Step 5:** commit `feat(disk): the user's system as a file that every start boots`.

### Task 5: The user's account, not `beringia`

**Files:**
- Modify: `crates/image/src/account.rs`, `crates/image/src/patch.rs:340-365,461`, `crates/cli/src/desktop/desktop.rs` (`image_patch`), every non-test use of `account::DEFAULT`, `patch::ACCOUNT`, `settings::GUI_UID` that runs at start (list them with `grep` first; the warm-up's own uses stay)

**Interfaces:**
- Produces: `pub fn find(mount: &Path) -> Result<Option<(String, Owner)>, String>` in `account.rs`: the lowest uid ≥ 501 among `private/var/db/dslocal/nodes/Default/users/*.plist`, with its short name and gid; `None` when there is none yet.
  `displays_agent` takes `Option<(String, Owner)>`: the LaunchAgent and the program are always written; with no TCC database the grant line is `grant pending: no TCC database yet (granted on the next start)` and the result is `Ok`; with no account `spans_displays` is skipped with a line saying so.

- [ ] **Step 1: failing tests** `the_account_is_found_by_uid_and_odd_names_are_kept` (uids 501 and 502 → 501; a name with a space; none → `None`), `the_displays_agent_goes_in_before_a_first_boot` (no TCC database, no account: `Ok`, both "pending" lines), `the_grant_is_made_once_the_database_exists`.
- [ ] **Step 2–4:** fail, implement, pass. **Step 5:** commit `feat(image): the per-account patches find the account the user made`.

### Task 6: The `setup` phase and no time limit while the user sets up

**Files:**
- Modify: `crates/cli/src/desktop/phases.rs`, `crates/cli/src/desktop/desktop.rs:305-330`, `crates/cli/src/desktop/runner.rs` (the `start --json` lines), `crates/app/src` (the status text; find the phase names with `grep -rn '"login"' crates/app/src`)

**Interfaces:**
- Produces: `PHASES` gains `setup` between `windowserver` and `login`; it is printed only when a process named `Setup Assistant` is seen before the login (`GUEST` gets the test in the login wait), so a boot without it prints the five lines of today.
  In mode `own` the boot's time limit ends at `windowserver`: after it the desktop entry waits for `login` and `desktop` as long as the run lives. Mode `ready` keeps `DESKTOP_BOOT_TIMEOUT` as it is.
  `start --json` emits `{"phase": "setup", "state": "waiting", "hint": "finish macOS's setup in the window"}`; the control panel shows that hint.

- [ ] **Step 1: failing tests** in `crates/cli/tests/desktop.rs` with the stand-in scripts: `a_first_start_reports_setup_and_waits` (phases stand-in prints `setup` then nothing for longer than a 2 s test timeout: the run is not ended), `no_time_limit_at_the_login_window_in_own_mode`, `ready_mode_keeps_its_time_limit`, `a_boot_without_setup_assistant_prints_no_setup_line`.
- [ ] **Step 2–4:** fail, implement, pass. **Step 5:** commit `feat(desktop): a setup phase, and no time limit while the user sets macOS up`.

### Task 7: Doctor, the control panel's setup page, the documents

**Files:**
- Modify: `crates/cli/src/host_check/doctor.rs:577-620` (`check_golden_image` by mode: `own` wants `system.own.img` with provenance, and reports the system disk's state: "not made yet", "being set up", "set up"), `crates/app/src` (the step list from `steps(account)`; a choice "ready-made test account" that sets `setup.account=ready`), `README.md:102`, `docs/usage.md:37`, `docs/image-deviations.md` section 1, `docs/plan.md:40`
- Create: `docs/adr/0018-the-user-sets-macos-up.md` (the decision, the findings above, what `ready` mode is still for, the cost: the first login's work now happens in front of the user)

- [ ] **Step 1: failing tests** `doctor_wants_the_mode's_image`, `doctor_says_where_the_user's_setup_stands`.
- [ ] **Step 2–4:** fail, implement, pass; `cargo xtask docs` 0 findings. **Step 5:** commit `feat(doctor): the image and the system disk by account mode` and `docs: the user sets macOS up (ADR 0018)`.

### Task 8: End-to-end test of self-setup

A new user's path from nothing, on the PC, in a new distribution `BeringiaSelf` made by `wsl --import` (its removal afterwards needs the user's yes). Working files in `r0/scratchpad/sdd/2026-12-17-self-setup/`; the script is `e2e.sh`, modelled on `r0/scratchpad/sdd/2026-12-17-e2e-new-user/e2e.sh`, and it records the time of every step. The Ubuntu queue is paused for the session and resumed after.

**Session A: install and first start (one boot)**

| # | Step | Passes when |
|---|---|---|
| A1 | import the distribution, install the package of the branch's head | `beringia --version` names the commit |
| A2 | `beringia setup` with the KDK, the key and the update package given | exit 0; the last step is `image.prepare`; no `image.warm` line; the total under 21 minutes (33 min 08 s before); every step's time recorded |
| A3 | `beringia doctor` | clean; the system disk "not made yet" |
| A4 | `beringia start --json` from a session that stays | `modules`, `kernel`, `windowserver`, then `setup` with the hint; the run is still alive 12 minutes later with nobody touching it (past the old 600 s limit) |
| A5 | Setup Assistant in the window, driven with real keyboard and pointer input from Windows (`SendInput` through a PowerShell helper; a person if a screen cannot be passed that way): language, region, no Apple ID, account `Ada Tester` / short name `ada`, automatic login off | each screen answers the input; the account is made; a screenshot of each screen is kept |
| A6 | the desktop | phases `login` and `desktop` follow; the window acknowledges frames (relay `acks` > 0, the log has no "minimized" line) |
| A7 | inside macOS, over `beringia exec` | `id ada` is uid 501; the network answers (an HTTPS request returns 200); TextEdit and Safari open; no crash report |
| A8 | `beringia stop` | exit 0, nothing left (modules, processes, the run lock) |

**Session B: what was set up is kept (two boots)**

| # | Step | Passes when |
|---|---|---|
| B1 | `beringia start` again | no `setup` phase; it stops at the login window and is not ended while it waits there (checked for 11 minutes); after logging in as `ada` by input, `desktop` |
| B2 | the displays agent | its log says the grant was made on this start (it was pending on the first) |
| B3 | a file made on `ada`'s desktop in session A | still there |
| B4 | stop, then close the window mid-boot on a third start and start a fourth | the fourth reaches the desktop on the same disk; `ada` and the file are there |
| B5 | `beringia doctor` | clean; the system disk "set up" |

**Session C: the old path still works (no new boot if avoidable)**

| # | Step | Passes when |
|---|---|---|
| C1 | in `BeringiaE2E` (has `system.warm.img`, no `setup.account`), install the same package | `beringia setup` re-runs nothing; mode `ready`; doctor clean |
| C2 | one start there | the desktop as before, account `beringia`, 5 phase lines, about 13 s |
| C3 | the acceptance gate's preflight in the check tree | passes with `setup.account=ready` |

**Recorded for the user:** a timing table of every step beside the 2026-12-17 one; the time from `beringia start` to Setup Assistant's first screen; how long the first login's work keeps the CPUs busy (the settle measurement of `warm.rs`, read from the loader's per-CPU lines); every screen of Setup Assistant that needed a second try.

**The run fails** on any row that does not pass. A row that cannot be driven by input and needs a person is reported as such, not counted as passed.

- [ ] **Step 1:** write `e2e.sh` and the input helper. **Step 2:** sessions A, B, C through the queue. **Step 3:** rows into `r0/experiments.tsv`; results section in this plan; `docs/current-issues.md` for anything that failed and is not fixed. **Step 4:** fix pass for failures (each with a failing test first), re-run only the failed session.

**Result of the end-to-end test (2026-12-17, the package of the branch's head, a new distribution on the user's PC; evidence `r0/scratchpad/sdd/2026-12-17-self-setup/e2e/`: `a-result.txt`, `b-result.txt`, `b1-result.txt`, `c-result.txt`, `c3.txt`, `a-setup.log`):**

| Row | Result |
|---|---|
| A1 | passed: `beringia --version` names the commit |
| A2 | passed: setup 17 min 08 s (33 min 08 s before), last step `image.prepare`, no `image.warm` line |
| A3 | passed: doctor clean, "the system disk: not made yet (the first start makes it)" |
| A4 | passed: `setup`, `waiting` with its hint 41 s after the start (run `20261217-222617`); alive 775 s after the start with nobody at the window |
| A5 | **in two parts.** On the session's own first start (distribution `BeringiaSelf`) the user went through Setup Assistant by hand, so that start does not count as driven by input. Driven by input on another install of the same package line (distribution `BeringiaSelf2`, package of `74ffafde`, 2026-12-18): a script that reads each screen with Windows' OCR and answers it with pointer and keyboard input (`r0/scratchpad/sdd/2026-12-17-self-setup/e2e/sa-auto.ps1`) went from the welcome screen to the desktop in one go (run `20261218-004118`, log `sa-auto-mac1.log`: `login` 171 s and `desktop` 355 s after the start, no crash report), and once more pieced together while the script was being corrected (run `20261218-002515`). The account it made is uid 501 (`u-result.txt`: `uid=501(adatester)`), and on the next start its password typed at the login window logged it in (`desktop` at 95 s, no setup phase). One walk before these ended with Setup Assistant crashing at the account screen; the cause is gpud's, not the walk's (`docs/current-issues.md`, "gpud's serving process sometimes dies…") |
| A6 | passed: phases `login` and `desktop` followed; relay `acks` 18359. The window's log has three "minimized" lines: the user minimized the window (their answer) |
| A7 | passed: the account is uid 501, an HTTPS request returns 200, TextEdit and Safari open, no crash report |
| A8 | passed: stop in 35 s, no module, process or window left |
| B1 | passed in two parts: on the second start (run `20261217-225813`) there is no `setup` phase and the desktop came 67 s after the start, after the password was typed at the login window (by the user); the wait at the login window was checked on a start of its own (`b1-result.txt`): 703 s after the start (run `20261217-231559`) nobody is logged in, there is no `login` line and the run is alive |
| B2 | passed: the displays agent says "AX trusted false" on the first start and "AX trusted true" on the second |
| B3 | passed: the file made in session A is there |
| B4 | passed: the third start ended with exit 0 when its window was closed mid-boot, nothing left; the fourth start booted the same disk, the password was typed by input, desktop 89 s after the start |
| B5 | passed: doctor clean, "the system disk: set up" |
| C1 | run in the distribution `BeringiaTest` (the one planned had been moved off a full disk). Mode `ready` found and written to the configuration; doctor clean as the user. **Not passed as written**: `kc.link` ran again (8 s), because the kext list is that step's input and gained `AppleDiskImages2`; no image step ran again |
| C2 | passed: desktop 75 s after the start (58 s of it the modules, after a WSL restart), account `beringia`, five phase lines, no disk file made |
| C3 | passed for the image: with the boot arguments cut short so that no boot follows, the `display-acceptance` preflight in the check tree names only the missing arguments in mode `ready`, and adds "golden is system.warm.img, expected system.own.img" in mode `own` |

Setup's steps in session A: `kdk.import` 13 s, `toolchain` 176 s, `xnu.build` 164 s, `kc.link` 20 s, `update.unpack` 116 s, `cryptexes` 283 s, `image.build` 173 s, `image.prepare` 83 s. Setup Assistant's first screen was up within 74 s of `beringia start` (first screenshot). The settle measurement of the first login was not taken (a person was at the window): 未核实. No screen needed a second try in Task 1's walk by input; the first click after a screenshot is sometimes lost (the helper's, not macOS's).

**After the test (2026-12-18):** three deferred findings were fixed and checked on the same install (`s-result.txt`): a start whose golden image is gone says so and how to make it again; the first start's copy of the golden image is outside the boot's time limit (the copy took 57 to 66 s there); `image patch fs-mount` and `windows-share` take the image's account. The check itself found two more, fixed too: a user's `beringia disk reset --yes` failed with "Permission denied" (the disk is root's; it now goes through sudo), and a failed start's JSON error named only the log (it now carries the experiment's own last error).

## After the tasks

- One fresh reviewer over the whole branch with the Review Focus list; Critical and Important fixed in one pass.
- Fast-forward main, push, CI green; INDEX row to done; the README quick start says what the first start looks like.

## Not in this plan

- Removing `ready` mode or the warm-up code.
- Making the first login faster (the 27 s behind UserAccountUpdater and the busy minutes after it, `docs/adr/0013-warm-golden.md`): the user now sees them once; measured in Task 8, fixed elsewhere if it matters.
- Apple ID sign-in during Setup Assistant: the test skips it; whether it works is recorded as 未核实.
