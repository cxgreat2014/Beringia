<!-- SPDX-License-Identifier: GPL-2.0-only -->
# The fresh install's login: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `beringia start` in a distribution installed from the runtime package reaches the desktop within 60 s, and
the reason it does not today is known and recorded.

**Architecture:** The cause is not known, so the plan is a bisection with a fixed order: compare without booting,
swap the image between the two distributions (one boot splits "image" from "environment"), then narrow inside the
half that fails. Each boot answers one written question and ends in a row of `r0/experiments.tsv`. The fix is a task
of its own, written into this plan when Task 3 names the cause, test first.

**Tech Stack:** `beringia desktop` / `beringia start`, `beringia image mount`, `beringia exec` over the channel mux,
the distributions `Ubuntu-24.04` (the user's, logs in) and `BeringiaTest` (fresh install, does not), `r0/runq.sh`.

**Spec:** `docs/current-issues.md`, row "A fresh install from the runtime package does not reach the login";
`r0/experiments.tsv`, the 2026-12-17 rows; the no-Python plan's Task 6 bar (desktop within 60 s).

## Global Constraints

- Every desktop in `BeringiaTest` is started from a session that stays (`wsl.exe -d BeringiaTest -u beringia -- bash
  -c "beringia start --json"` as a background job): a `wsl.exe` call that exits takes the window with it (the
  mistake of 2026-12-17).
- One distribution boots at a time; `r0/runq.sh pause` in Ubuntu-24.04 while `BeringiaTest` boots, `resume` after.
- The user's golden image is never written: desktops boot a snapshot; anything else mounts it read-only.
- The DSMOS key is never printed. No Apple binary or run output enters the repository.
- Nothing in `/home/solar/wt/gpu-main` is touched. `BeringiaTest` is removed only with the user's yes.
- Commits `type(scope): ...`, no Co-Authored-By or Claude/Anthropic line, `git add` by file name; the docs checks
  (`cargo xtask docs`, `cargo xtask docs evidence`) clean.

## Review Focus

1. **A boot that logs in once**: one success is not the answer for a fault whose rate is unknown; every "it logs in"
   in this plan is 2 boots of 2. (Tasks 2, 3, 5.)
2. **The harness again**: before reading a "no login", check that the window's Windows process lives and the relay's
   `acks` grow (the 2026-12-17 artifact). (Task 2, step 3.)
3. **Two differences at once**: an experiment that changes the image and the kernel collection together answers
   nothing; each boot changes one thing against a named baseline. (Task 3.)
4. **A cause in setup's own steps** (the image is sealed in a state the desktop's patch then breaks): the fix must
   make setup fail, not only make this image work. (Task 4.)
5. **The user's existing image**: a fix must leave Ubuntu-24.04's desktop logging in (2 of 2). (Task 5.)

---

### Task 1: Compare without booting

**Files:** none in the repository; a table in `r0/scratchpad/sdd/2026-12-17-fresh-install-login/compare.md`.

- [x] **Step 1: The two images' macOS.** Mount each read-only (`beringia image mount`, as the 2026-12-17
  `imgstate.sh` did) and record: `SystemVersion.plist`'s build; the sizes and sha256 of
  `/Library/Preferences/com.apple.loginwindow.plist`, `/var/db/.AppleSetupDone`, the system `TCC.db`,
  `/var/db/com.apple.xpc.launchd/disabled*.plist`, `/Library/LaunchAgents` and `/Library/LaunchDaemons` listings, the
  account's `~/Library/Preferences` listing, `/var/db/dslocal/nodes/Default/users/beringia.plist`'s keys (not its
  hash data). Expected: a table with every difference named.
- [x] **Step 2: What each desktop patches in.** sha256 of the four patch inputs in each distribution
  (`XnuCpuMetal.bundle`'s binary, `BeringiaAudio.driver`'s binary, `beringia-chand`, `beringia-displays-agent`) and
  of the kernel collection and kernel each boots; `beringia --version` and the release's commit.
- [x] **Step 3: The environments.** In each distribution, the resolved settings the desktop uses (`beringia config
  show` or the environment `scripts/lib/env.sh` gives): instance, hosted CPUs, carve, display path, network, boot
  arguments, `BERINGIA_WIN_DIR`, `BERINGIA_SYSTEM_UUID`. Expected: a diff with every differing key.
- [x] **Step 4: Record.** `compare.md`, and one row in `r0/experiments.tsv`. A difference that explains the login by
  itself (another macOS build; an account key missing) goes straight to Task 4.

### Task 2: Swap the image (one boot, twice)

Question: with Ubuntu-24.04's environment and artifacts, does the fresh image log in?

- [x] **Step 1: Make the fresh image visible.** In a `BeringiaTest` session that stays: bind-mount the directory of
  its golden image read-only under `/mnt/wsl/beringiatest-image` (`/mnt/wsl` is shared by all distributions). In
  Ubuntu-24.04, check the file's size and first 4 KiB's sha256 against `BeringiaTest`'s.
- [x] **Step 2: Boot it from Ubuntu-24.04**, in the check tree `/home/solar/wt/check`, through the queue:
  `BERINGIA_GOLDEN=/mnt/wsl/beringiatest-image/<file> DESKTOP_SECONDS=60 beringia desktop`, twice. The snapshot keeps
  the image unwritten.
- [x] **Step 3: Read it.** `phases.log` (login, desktop), macOS's `last -3` through the channel, the window log's
  `section open` and the relay's `acks`. Expected: one of two outcomes, written in `r0/experiments.tsv`:
  - **no login, 2 of 2** → the image carries the fault: Task 3A;
  - **login, 2 of 2** → the environment does: Task 3B;
  - 1 of 2 → two more boots before deciding; a rate is then part of the answer.

### Task 3: Narrow inside the failing half

Only the branch Task 2 chose. Each boot changes one thing against the baseline that fails; stop at the first change
that makes it log in 2 of 2.

**3A: the image.** (Not run: Task 2 pointed at 3B.)
- [ ] **Step 1:** From Task 1's table, order the image differences by how directly they touch the login (account
  record, loginwindow's preferences, TCC, launchd's disabled lists, then the rest).
- [ ] **Step 2:** While a failing boot is up, ask macOS: `launchctl print system/com.apple.loginwindow`,
  `launchctl print gui/501` (does the session exist), `log show --last 3m --predicate 'process == "loginwindow" OR
  process == "opendirectoryd" OR process == "securityd"'` (run with a 60 s limit, its output to a file in the guest,
  then `tail`), `/usr/bin/sample loginwindow 2 -file /var/tmp/lw.txt`. Expected: the call loginwindow waits in, or
  the error it logged.
- [ ] **Step 3:** For the first difference that Step 2 points at: boot once with that one file set, in the snapshot,
  to the other image's content (an `--image-patch` `copy-into` beside the desktop's own). Expected: login, or the
  next difference.
- [ ] **Step 4:** Trace the difference back to the setup step that made it (`crates/cli/src/install/`), with
  file:line. That is the cause Task 4 fixes.

**3B: the environment.**
- [x] **Step 1:** In `BeringiaTest`, one boot each, in this order (cheapest and likeliest first):
  1. `BERINGIA_NETWORK_ENABLED=0` (the network was this install's known trouble);
  2. Ubuntu-24.04's kernel collection and kernel in place of its own (bind-mounted under `/mnt/wsl`, by the
     settings' kernel and collection paths);
  3. the patch inputs replaced one at a time by Ubuntu-24.04's file (the bundle, the sound driver, the channel
     daemon, the displays agent);
  4. `display.path=software`.
- [x] **Step 2:** For the change that makes it log in: the same Step 2 as 3A in a failing boot, to see what
  loginwindow waited on, and the file:line that makes the fresh install differ there.

  As run: the list's order was not kept. The boots were the verbose boot arguments, Ubuntu-24.04's kernel
  collection, the network working (a stray dnsmasq ended) and the default framebuffer size, none of which logged
  in; items 3 and 4 were not tried, because the thread dump of a failing boot (the stop code's `dump` parameter)
  showed the wait directly.

- [x] **Last step (either branch): write the cause** into `docs/current-issues.md`'s row with the run ids, and write
  Task 4's steps into this plan: the failing test (named, with its assertions), the files, the change.

### Task 4: The fix

**The cause (Task 3B, 2026-12-17).** The boot had no DSMOS key. A thread dump of a failing boot (module parameter
`dump`, symbolized with `beringia debug symbolize`) shows loginwindow's one thread, `mds` and a `sample` started to
look at them all blocked in `apple_protect_pager_data_request+0x8cc` under `vm_fault_page`: the pager that decrypts
Apple's protected programs waits for the key, for good. `beringia setup` had the key from the caller's environment
(`BERINGIA_OSK_FILE` on the test's command line), so its warm-up boots logged in; nothing recorded it, the
configuration had no `paths.osk_file`, and every later `beringia start` booted without it (`osk none` in the run's
meta). With the key file given and nothing else changed the same install logs in at 12.2 s and shows the desktop at
13.1 s (run `20261217-093734`; without it `20261217-091956`). Ruled out on the way, one boot each: the image (it
logs in from the user's distribution, runq `20261217-085949-login-swap-image`, 2 of 2), the verbose boot arguments
(`20261217-092400`), the kernel collection (`20261217-092559`), the network and the framebuffer setting. The
comparison of Task 1 missed it because its script dropped every line with "osk" or "key" to keep the key out of
its output.

So the install was the test's own mistake, and two gaps made it silent; a first user who gives the key the same way
meets both.

**Files:**
- Modify: `crates/cli/src/desktop/desktop.rs` (`key_problem`, called in `desktop` after `display::prereq`)
- Modify: `crates/cli/src/install/setup.rs` (`Paths::config`, `record_key`, the `key.check` step)

**Interfaces:**
- Produces: `desktop::key_problem(osk: &str) -> Option<String>`: for an empty path `no DSMOS key: paths.osk_file is
  not set (beringia config set paths.osk_file FILE); without it macOS cannot start its own programs and the desktop
  never appears`; for a path that is no file, a message naming it; `None` for a file.
  `setup::record_key(config: &Path, osk: &Path, linux_cpus: u32) -> Result<bool, String>`: writes the key file's
  absolute path as `paths.osk_file` when the configuration names none (`true`), keeps a configured one (`false`).

- [x] **Step 1: the failing tests**: `a_desktop_without_a_key_is_refused` (desktop.rs: `""` gives a message with
  `paths.osk_file`, `/nonexistent/beringia-key` one with that path, a file `None`);
  `setup_records_a_key_the_configuration_lacks` (setup.rs: on no configuration `Ok(true)` and the file then holds
  the path; again `Ok(false)`; with another key `Ok(false)` and the first path kept).
- [x] **Step 2:** `cargo test -p beringia --bin beringia`: FAIL (`key_problem`, `record_key` not found).
- [x] **Step 3:** both functions; `beringia desktop` refuses before it starts anything; `key.check` records the key
  after it checked it and says so in the step's output (`Paths::config` is `None` in the tests, which must not write
  the developer's own configuration).
- [x] **Step 4:** `cargo test -p beringia`: PASS (333).
- [x] **Step 5:** commit `fix(desktop): no boot without the DSMOS key, and setup records the key it was given`.

### Task 5: Proof and records

- [x] **Step 1:** A new 0.1.0 package from the fix (`cargo xtask release --version 0.1.0`), put into `BeringiaTest`
  the control panel's way; when the image itself was at fault, the image step re-run (`beringia setup` redoes only
  what changed) rather than a hand repair.
- [x] **Step 2:** `beringia start --json` in `BeringiaTest`, twice: `desktop` with `t` under 60 both times.
- [x] **Step 3:** Ubuntu-24.04's desktop, twice: still logs in.
- [x] **Step 4:** Rows in `r0/experiments.tsv`; the issue's row moved to `docs/history.md` with the run ids; the
  no-Python plan's Task 6 desktop item closed; this plan's row in `docs/superpowers/plans/INDEX.md` set to done.

**Results (2026-12-17).** Tasks 1-2: the images are the same build with the same login files, and the fresh image
logs in from Ubuntu-24.04 (runq `20261217-085949-login-swap-image`, login at 17.6 s and 18.2 s): the environment,
so Task 3B, and Task 3A was not needed. Task 3B and the cause are under Task 4. Task 5: the package of `7db30be`
put into `BeringiaTest` the panel's way; `beringia start` without a key: `no DSMOS key: paths.osk_file is not set
…`, exit 1 in 0 s, no module loaded; `beringia setup --only key.check` with `BERINGIA_OSK_FILE` in the environment:
`paths.osk_file = … recorded in /home/beringia/.config/beringia/config.toml`; then `beringia start --json` twice:
desktop at 25.8 s and 12.7 s (runs `20261217-095404`, `20261217-095448`). Ubuntu-24.04 on the same code: the
desktop in 17.0 to 18.7 s, five boots (the stop plan's checks). Not checked on the machine: `28bb118` (the key step
due on an install that has its stamp and no key recorded) came after that package and has its unit test only; and
in the test the step's stamp could not be written (the harness ran it with root's home), which is the harness's.
